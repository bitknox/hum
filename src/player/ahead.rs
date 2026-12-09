//! The next YouTube Music song, looked up while this one plays.
//!
//! Left to itself, mpv asks yt-dlp for a song's stream only when the song starts (about two
//! seconds), and YouTube's stream addresses then only work some seconds after they are handed
//! out, which mpv waits out (about six more). Between songs that is eight seconds of silence.
//! Asking yt-dlp here, while the song before still plays, leaves mpv an address that already
//! works.

use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

/// A stream address yt-dlp found, with what mpv needs to open it.
#[derive(Clone, Debug, PartialEq)]
pub struct Ready {
    pub url: String,
    /// "Name: value" lines yt-dlp sent with its own requests.
    pub headers: Vec<String>,
    /// yt-dlp fetches YouTube's streams in pieces of this size; mpv must too.
    pub chunk: Option<u64>,
    /// When YouTube starts answering on the address.
    pub usable_at: SystemTime,
    /// When it stops.
    pub expires: SystemTime,
}

impl Ready {
    /// The address, from `yt-dlp -J` for one song with one audio format chosen. None when the
    /// answer needs more than an address and headers: cookies of its own, or separate streams.
    pub fn from_json(v: &Value) -> Option<Ready> {
        let url = v["url"].as_str()?.to_string();
        if v["cookies"].as_str().is_some_and(|c| !c.is_empty()) || v["requested_formats"].is_array() {
            return None;
        }
        let at = |secs: Option<u64>| secs.map(|s| SystemTime::UNIX_EPOCH + Duration::from_secs(s));
        let now = SystemTime::now();
        let expires =
            at(query_value(&url, "expire").and_then(|e| e.parse().ok())).unwrap_or(now + Duration::from_secs(3600));
        let headers = v["http_headers"]
            .as_object()
            .map(|h| h.iter().filter_map(|(k, v)| Some(format!("{k}: {}", v.as_str()?))).collect())
            .unwrap_or_default();
        Some(Ready {
            url,
            headers,
            chunk: v["downloader_options"]["http_chunk_size"].as_u64(),
            usable_at: at(v["available_at"].as_u64()).unwrap_or(now),
            expires,
        })
    }

    /// Still good for a whole song started now.
    pub fn fresh(&self) -> bool {
        self.expires > SystemTime::now() + Duration::from_secs(30 * 60)
    }

    /// mpv's per-file options for opening the address the way yt-dlp would.
    pub fn options(&self) -> Value {
        // A list option written as one string: commas split it, so commas inside are escaped.
        let headers: Vec<String> = self.headers.iter().map(|h| h.replace('\\', "\\\\").replace(',', "\\,")).collect();
        let mut o = serde_json::json!({ "http-header-fields": headers.join(","), "ytdl": "no" });
        if let Some(c) = self.chunk {
            o["stream-lavf-o"] = format!("request_size={c}").into();
        }
        o
    }
}

fn query_value<'a>(url: &'a str, key: &str) -> Option<&'a str> {
    let q = url.split_once('?')?.1;
    q.split('&').find_map(|kv| kv.strip_prefix(key)?.strip_prefix('='))
}

/// How to ask yt-dlp, the way mpv would: the same format, cookies and extra options.
#[derive(Clone)]
pub struct Asking {
    pub format: String,
    pub cookies: Option<PathBuf>,
    /// `key=value` pairs from the config, each becoming `--key value`.
    pub extra: Vec<String>,
}

impl Asking {
    fn args(&self, url: &str) -> Vec<String> {
        let mut a: Vec<String> =
            ["--no-warnings", "-J", "--no-playlist", "--format", &self.format].iter().map(|s| s.to_string()).collect();
        if let Some(c) = &self.cookies {
            a.extend(["--cookies".into(), c.display().to_string()]);
        }
        for pair in &self.extra {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            a.push(format!("--{}", k.trim()));
            if !v.is_empty() {
                a.push(v.to_string());
            }
        }
        a.extend(["--".into(), url.into()]);
        a
    }
}

#[derive(Default)]
struct Store {
    ready: HashMap<String, Ready>,
    asking: HashSet<String>,
    /// Raised when the format changes, so answers to older questions are dropped.
    round: u64,
}

/// Songs looked up ahead, shared between the player and the lookups it starts.
#[derive(Clone)]
pub struct Ahead {
    store: Arc<Mutex<Store>>,
    asking: Arc<Mutex<Asking>>,
}

/// Enough for the next song by ending and by `n`, and a few more for going back and forth.
const KEEP: usize = 8;

impl Ahead {
    pub fn new(asking: Asking) -> Self {
        Self { store: Arc::default(), asking: Arc::new(Mutex::new(asking)) }
    }

    /// Starts looking `video_id` up unless it is known or being looked up.
    pub fn look_up(&self, video_id: &str, url: String) {
        let round = {
            let mut s = self.store.lock().unwrap();
            if s.ready.get(video_id).is_some_and(Ready::fresh) || !s.asking.insert(video_id.to_string()) {
                return;
            }
            s.round
        };
        let args = self.asking.lock().unwrap().args(&url);
        let (store, id) = (self.store.clone(), video_id.to_string());
        tokio::spawn(async move {
            let found = ask(args).await;
            let mut s = store.lock().unwrap();
            s.asking.remove(&id);
            if s.round != round {
                return;
            }
            if let Some(r) = found {
                s.ready.retain(|_, r| r.fresh());
                if s.ready.len() >= KEEP {
                    let oldest = s.ready.iter().min_by_key(|(_, r)| r.expires).map(|(k, _)| k.clone());
                    if let Some(k) = oldest {
                        s.ready.remove(&k);
                    }
                }
                s.ready.insert(id, r);
            }
        });
    }

    /// The address for `video_id`, if one was looked up and still has a song's worth of time.
    pub fn take(&self, video_id: &str) -> Option<Ready> {
        self.store.lock().unwrap().ready.get(video_id).filter(|r| r.fresh()).cloned()
    }

    /// Forgets an address that didn't open.
    pub fn forget(&self, video_id: &str) {
        self.store.lock().unwrap().ready.remove(video_id);
    }

    /// A new format makes every address found so far the wrong one.
    pub fn set_format(&self, f: &str) {
        self.asking.lock().unwrap().format = f.to_string();
        let mut s = self.store.lock().unwrap();
        s.ready.clear();
        s.round += 1;
    }
}

async fn ask(args: Vec<String>) -> Option<Ready> {
    let mut cmd = tokio::process::Command::new("yt-dlp");
    cmd.args(&args).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(30), cmd.output()).await.ok()?.ok()?;
    if !out.status.success() {
        return None;
    }
    Ready::from_json(&serde_json::from_slice(&out.stdout).ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn answer() -> Value {
        json!({
            "url": "https://rr1.googlevideo.com/videoplayback?expire=1796826036&itag=251&x=1",
            "available_at": 1796804610u64,
            "http_headers": { "User-Agent": "Mozilla/5.0", "Accept": "text/html,application/xml" },
            "downloader_options": { "http_chunk_size": 10485760u64 },
        })
    }

    #[test]
    fn an_answer_becomes_an_address_mpv_can_open() {
        let r = Ready::from_json(&answer()).unwrap();
        assert_eq!(r.expires, SystemTime::UNIX_EPOCH + Duration::from_secs(1796826036));
        assert_eq!(r.usable_at, SystemTime::UNIX_EPOCH + Duration::from_secs(1796804610));
        let o = r.options();
        assert_eq!(o["stream-lavf-o"], "request_size=10485760");
        assert_eq!(o["ytdl"], "no");
        // The comma inside Accept is escaped; the one between headers isn't.
        assert_eq!(o["http-header-fields"], "Accept: text/html\\,application/xml,User-Agent: Mozilla/5.0");
    }

    #[test]
    fn answers_that_need_more_than_an_address_are_left_to_mpv() {
        let mut a = answer();
        a["cookies"] = "VISITOR=1; Domain=.googlevideo.com".into();
        assert_eq!(Ready::from_json(&a), None);
        let mut b = answer();
        b["requested_formats"] = json!([{}, {}]);
        assert_eq!(Ready::from_json(&b), None);
    }

    #[test]
    fn yt_dlp_is_asked_the_way_mpv_asks_it() {
        let a = Asking {
            format: "141/bestaudio".into(),
            cookies: Some("/c/cookies.txt".into()),
            extra: vec!["extractor-args=youtube:player_client=web".into(), "force-ipv4=".into()],
        };
        assert_eq!(
            a.args("https://music.youtube.com/watch?v=x").join(" "),
            "--no-warnings -J --no-playlist --format 141/bestaudio --cookies /c/cookies.txt \
             --extractor-args youtube:player_client=web --force-ipv4 -- https://music.youtube.com/watch?v=x"
        );
    }
}
