//! What you play, sent to ListenBrainz (listenbrainz.org), an open record of listens, once
//! Settings or `hum login listenbrainz` has your token. The token stays in a file only your user
//! can read and goes nowhere but ListenBrainz.

use crate::model::{Source, Track};
use anyhow::{Result, bail};
use serde_json::{Value, json};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::mpsc;

const API: &str = "https://api.listenbrainz.org/1";
/// Listens kept while ListenBrainz can't be reached. Older ones go first.
const KEEP: usize = 500;

fn token_path() -> PathBuf {
    crate::config::data_dir().join("listenbrainz-token")
}

pub fn load_token() -> Option<String> {
    let t = std::fs::read_to_string(token_path()).ok()?;
    Some(t.trim().to_string()).filter(|t| !t.is_empty())
}

/// Keeps the token, or forgets it with None.
pub fn save_token(token: Option<&str>) -> Result<()> {
    let path = token_path();
    match token {
        Some(t) => {
            let dir = crate::config::data_dir();
            std::fs::create_dir_all(&dir)?;
            crate::platform::make_private_dir(&dir);
            crate::platform::create_private(&path)?.write_all(t.as_bytes())?;
        }
        None if path.exists() => std::fs::remove_file(path)?,
        None => {}
    }
    Ok(())
}

/// The ListenBrainz user a token belongs to.
pub async fn check(http: &reqwest::Client, token: &str) -> Result<String> {
    let v: Value = http
        .get(format!("{API}/validate-token"))
        .header("Authorization", format!("Token {token}"))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    if v["valid"].as_bool() != Some(true) {
        bail!("ListenBrainz didn't accept that token");
    }
    Ok(v["user_name"].as_str().unwrap_or_default().to_string())
}

/// Sends in the background, so playing never waits on ListenBrainz.
pub struct ListenBrainz {
    tx: mpsc::UnboundedSender<(bool, Value)>,
    rejected: Arc<AtomicBool>,
}

impl ListenBrainz {
    pub fn start(http: reqwest::Client, token: String) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        let rejected = Arc::new(AtomicBool::new(false));
        tokio::spawn(run(http, token, rx, rejected.clone()));
        Self { tx, rejected }
    }

    /// The song that just started, shown on your profile while it plays.
    pub fn playing_now(&self, t: &Track) {
        let _ = self.tx.send((false, listen(t, None)));
    }

    /// A song you listened to, from `at` (seconds since 1970).
    pub fn listened(&self, t: &Track, at: u64) {
        let _ = self.tx.send((true, listen(t, Some(at))));
    }

    /// ListenBrainz turned the token down, and nothing more is sent.
    pub fn rejected(&self) -> bool {
        self.rejected.load(Ordering::Relaxed)
    }
}

fn listen(t: &Track, at: Option<u64>) -> Value {
    let service = match t.source {
        Source::Spotify => "spotify.com",
        Source::YouTube => "music.youtube.com",
    };
    let mut info = json!({
        "media_player": "hum",
        "submission_client": "hum",
        "submission_client_version": env!("CARGO_PKG_VERSION"),
        "music_service": service,
    });
    if let Some(d) = t.duration_ms {
        info["duration_ms"] = json!(d);
    }
    if let Some(link) = crate::model::Row::Track(t.clone()).link() {
        info["origin_url"] = json!(link);
    }
    let mut meta = json!({ "artist_name": t.artist, "track_name": t.title, "additional_info": info });
    if !t.album.is_empty() {
        meta["release_name"] = json!(t.album);
    }
    let mut l = json!({ "track_metadata": meta });
    if let Some(at) = at {
        l["listened_at"] = json!(at);
    }
    l
}

async fn run(
    http: reqwest::Client,
    token: String,
    mut rx: mpsc::UnboundedReceiver<(bool, Value)>,
    rejected: Arc<AtomicBool>,
) {
    let mut waiting: Vec<Value> = Vec::new();
    let mut retry = tokio::time::interval(Duration::from_secs(300));
    loop {
        tokio::select! {
            m = rx.recv() => match m {
                None => return,
                Some((false, now)) => {
                    if send(&http, &token, "playing_now", &[now]).await == Sent::Rejected {
                        rejected.store(true, Ordering::Relaxed);
                        return;
                    }
                }
                Some((true, l)) => waiting.push(l),
            },
            _ = retry.tick() => {}
        }
        if waiting.is_empty() {
            continue;
        }
        let kind = if waiting.len() == 1 { "single" } else { "import" };
        match send(&http, &token, kind, &waiting).await {
            Sent::Ok => waiting.clear(),
            Sent::Rejected => {
                rejected.store(true, Ordering::Relaxed);
                return;
            }
            Sent::Later => {
                let over = waiting.len().saturating_sub(KEEP);
                waiting.drain(..over);
            }
        }
    }
}

#[derive(PartialEq)]
enum Sent {
    Ok,
    Rejected,
    Later,
}

async fn send(http: &reqwest::Client, token: &str, kind: &str, payload: &[Value]) -> Sent {
    let r = http
        .post(format!("{API}/submit-listens"))
        .header("Authorization", format!("Token {token}"))
        .json(&json!({ "listen_type": kind, "payload": payload }))
        .timeout(Duration::from_secs(20))
        .send()
        .await;
    match r.map(|r| r.status()) {
        Ok(s) if s.is_success() => Sent::Ok,
        Ok(s) if s == reqwest::StatusCode::UNAUTHORIZED => Sent::Rejected,
        // A listen ListenBrainz can't take won't go later either.
        Ok(s) if s == reqwest::StatusCode::BAD_REQUEST => Sent::Ok,
        _ => Sent::Later,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_listen_says_the_song_the_service_and_when() {
        let t = Track {
            source: Source::Spotify,
            id: "spotify:track:abc".into(),
            title: "Glory Box".into(),
            artist: "Portishead".into(),
            album: "Dummy".into(),
            duration_ms: Some(306_000),
            ..Default::default()
        };
        let l = listen(&t, Some(1_700_000_000));
        assert_eq!(l["listened_at"], 1_700_000_000);
        let m = &l["track_metadata"];
        assert_eq!((m["track_name"].as_str(), m["artist_name"].as_str()), (Some("Glory Box"), Some("Portishead")));
        assert_eq!(m["release_name"], "Dummy");
        assert_eq!(m["additional_info"]["music_service"], "spotify.com");
        assert!(listen(&t, None).get("listened_at").is_none(), "playing now has no time");
    }
}
