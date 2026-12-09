//! How loud each YouTube Music song is, so it can be turned down to sit level with the next.
//!
//! YouTube measures every upload and puts the result in the watch page as `loudnessDb`: how many
//! dB the song is above its reference loudness, which is about where Spotify evens songs out to.
//! YouTube's own player turns a song down by that much and never up; hum does the same. Spotify's
//! player evens out its own songs, so with this a queue of both stays at one volume.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The most hum turns a song down.
const MOST: f32 = 20.0;
/// Enough for the songs looked up ahead and a few played lately.
const KEEP: usize = 32;

#[derive(Default)]
struct Store {
    gain: HashMap<String, f32>,
    asking: HashSet<String>,
}

#[derive(Clone)]
pub struct Loudness {
    store: Arc<Mutex<Store>>,
    http: reqwest::Client,
}

impl Loudness {
    pub fn new() -> Self {
        let http = reqwest::Client::builder().timeout(Duration::from_secs(15)).build().unwrap_or_default();
        Self { store: Arc::default(), http }
    }

    /// The gain in dB (0 or less) for a song, once known.
    pub fn gain(&self, video_id: &str) -> Option<f32> {
        self.store.lock().unwrap().gain.get(video_id).copied()
    }

    /// Finds out how loud a song is, then calls `done` with its gain. Does nothing if that's
    /// known or already being asked.
    pub fn look_up(&self, video_id: &str, done: impl FnOnce(f32) + Send + 'static) {
        {
            let mut s = self.store.lock().unwrap();
            if s.gain.contains_key(video_id) || !s.asking.insert(video_id.to_string()) {
                return;
            }
        }
        let (store, http, id) = (self.store.clone(), self.http.clone(), video_id.to_string());
        tokio::spawn(async move {
            let found = ask(&http, &id).await;
            let mut s = store.lock().unwrap();
            s.asking.remove(&id);
            // A page without the figure plays as it is.
            let gain = found.map_or(0.0, gain_for);
            if s.gain.len() >= KEEP {
                s.gain.clear();
            }
            s.gain.insert(id, gain);
            drop(s);
            done(gain);
        });
    }
}

/// YouTube's figure as a gain: down by however much the song is over, never up.
fn gain_for(loudness_db: f32) -> f32 {
    (-loudness_db).clamp(-MOST, 0.0)
}

async fn ask(http: &reqwest::Client, video_id: &str) -> Option<f32> {
    let page = http
        .get("https://www.youtube.com/watch")
        .query(&[("v", video_id), ("bpctr", "9999999999"), ("has_verified", "1")])
        .header("User-Agent", crate::youtube::UA)
        .header("Accept-Language", "en")
        .send()
        .await
        .ok()?
        .text()
        .await
        .ok()?;
    from_page(&page)
}

/// The first `"loudnessDb":N` in a watch page.
fn from_page(page: &str) -> Option<f32> {
    let at = page.find("\"loudnessDb\":")? + "\"loudnessDb\":".len();
    let rest = page[at..].trim_start();
    let end = rest.find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-')).unwrap_or(rest.len());
    rest[..end].parse().ok().filter(|v: &f32| v.is_finite())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_watch_pages_figure_turns_loud_songs_down_and_never_up() {
        let page = r#"..."audioConfig":{"loudnessDb":5.6599998,"perceptualLoudnessDb":-8.33},..."#;
        assert_eq!(from_page(page), Some(5.66));
        assert_eq!(gain_for(5.66), -5.66);
        assert_eq!(gain_for(-3.0), 0.0, "a quiet song stays as it is");
        assert_eq!(gain_for(40.0), -MOST);
        assert_eq!(from_page(r#""loudnessDb":-2.5}"#), Some(-2.5));
        assert_eq!(from_page("no figure here"), None);
    }
}
