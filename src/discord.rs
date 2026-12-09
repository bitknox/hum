//! What's playing, in your Discord status ("Listening to hum"), through the
//! Discord app's local IPC. Nothing goes over the network from hum; the
//! Discord app does that. When Discord isn't running, hum checks again now
//! and then and otherwise does nothing.

use crate::model::{Source, Track};
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::watch;

/// hum's application on Discord. Its name is what Discord shows after
/// "Listening to", and its "hum" art asset stands in for missing covers.
pub const CLIENT_ID: &str = "1580007214872010957";

const RETRY: Duration = Duration::from_secs(20);
/// Discord allows five status changes per 20 seconds.
const MIN_GAP: Duration = Duration::from_secs(4);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Link {
    Off = 0,
    Waiting = 1,
    Connected = 2,
}

/// What Discord should show. None clears the status.
#[derive(Clone)]
struct Presence {
    track: Track,
    /// When the song would have started, had it played straight through (ms
    /// since 1970). Moves when you seek.
    started_ms: u64,
}

pub struct Discord {
    tx: watch::Sender<Option<Presence>>,
    link: Arc<AtomicU8>,
}

impl Discord {
    /// Starts the background link. None when hum has no Discord application.
    pub fn start() -> Option<Self> {
        if CLIENT_ID.is_empty() {
            return None;
        }
        let (tx, rx) = watch::channel(None);
        let link = Arc::new(AtomicU8::new(Link::Waiting as u8));
        tokio::spawn(run(rx, link.clone()));
        Some(Self { tx, link })
    }

    pub fn link(&self) -> Link {
        match self.link.load(Ordering::Relaxed) {
            2 => Link::Connected,
            1 => Link::Waiting,
            _ => Link::Off,
        }
    }

    /// Called every loop. Only a new song, a pause or a seek reaches Discord.
    pub fn update(&self, track: Option<&Track>, playing: bool, pos_ms: u64) {
        let want = track.filter(|_| playing).map(|t| Presence { track: t.clone(), started_ms: now_ms() - pos_ms });
        self.tx.send_if_modified(|cur| {
            let same = match (&*cur, &want) {
                (None, None) => true,
                (Some(a), Some(b)) => a.track.id == b.track.id && a.started_ms.abs_diff(b.started_ms) < 2_000,
                _ => false,
            };
            if !same {
                *cur = want;
            }
            !same
        });
    }

    /// Clear the status, as when the setting is turned off.
    pub fn clear(&self) {
        self.tx.send_if_modified(|cur| cur.take().is_some());
    }
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

async fn run(mut rx: watch::Receiver<Option<Presence>>, link: Arc<AtomicU8>) {
    loop {
        if let Some((mut r, mut w)) = connect().await {
            link.store(Link::Connected as u8, Ordering::Relaxed);
            rx.mark_changed();
            let mut last_sent: Option<tokio::time::Instant> = None;
            let mut buf = Vec::new();
            loop {
                tokio::select! {
                    changed = rx.changed() => {
                        if changed.is_err() {
                            return;
                        }
                        if let Some(t) = last_sent {
                            tokio::time::sleep_until(t + MIN_GAP).await;
                        }
                        let p = rx.borrow_and_update().clone();
                        if write(&mut w, 1, &set_activity(p.as_ref())).await.is_err() {
                            break;
                        }
                        last_sent = Some(tokio::time::Instant::now());
                    }
                    frame = read(&mut r, &mut buf) => match frame {
                        // Ping: answer with a pong carrying the same body.
                        Some(3) => {
                            let body: Value = serde_json::from_slice(&buf).unwrap_or(Value::Null);
                            if write(&mut w, 4, &body).await.is_err() {
                                break;
                            }
                        }
                        Some(2) | None => break,
                        Some(_) => {}
                    },
                }
            }
        }
        link.store(Link::Waiting as u8, Ordering::Relaxed);
        tokio::time::sleep(RETRY).await;
    }
}

/// Find the Discord app and say hello. None when it isn't running.
async fn connect() -> Option<(crate::platform::IpcReader, crate::platform::IpcWriter)> {
    for path in crate::platform::discord_ipc_paths() {
        let Ok((mut r, mut w)) = crate::platform::ipc_connect(&path).await else { continue };
        if write(&mut w, 0, &json!({ "v": 1, "client_id": CLIENT_ID })).await.is_err() {
            continue;
        }
        let mut buf = Vec::new();
        let ready = tokio::time::timeout(Duration::from_secs(5), read(&mut r, &mut buf)).await;
        if matches!(ready, Ok(Some(1))) && buf.windows(7).any(|x| x == b"\"READY\"") {
            return Some((r, w));
        }
    }
    None
}

/// One frame: opcode and length as little-endian u32s, then JSON.
async fn write(w: &mut crate::platform::IpcWriter, op: u32, body: &Value) -> std::io::Result<()> {
    let data = serde_json::to_vec(body)?;
    let mut frame = Vec::with_capacity(8 + data.len());
    frame.extend_from_slice(&op.to_le_bytes());
    frame.extend_from_slice(&(data.len() as u32).to_le_bytes());
    frame.extend_from_slice(&data);
    w.write_all(&frame).await?;
    w.flush().await
}

/// Read one frame into `buf` and return its opcode. None when the
/// connection closed or sent nonsense.
async fn read(r: &mut crate::platform::IpcReader, buf: &mut Vec<u8>) -> Option<u32> {
    let mut head = [0u8; 8];
    r.read_exact(&mut head).await.ok()?;
    let op = u32::from_le_bytes(head[..4].try_into().ok()?);
    let len = u32::from_le_bytes(head[4..].try_into().ok()?) as usize;
    if len > 1 << 20 {
        return None;
    }
    buf.resize(len, 0);
    r.read_exact(buf).await.ok()?;
    Some(op)
}

fn set_activity(p: Option<&Presence>) -> Value {
    json!({
        "cmd": "SET_ACTIVITY",
        "args": { "pid": std::process::id(), "activity": p.map(activity) },
        "nonce": now_ms().to_string(),
    })
}

/// Discord wants 2 to 128 characters in each text field.
fn field(s: &str) -> String {
    let mut s: String = s.trim().chars().take(128).collect();
    while s.chars().count() < 2 {
        s.push(' ');
    }
    s
}

fn activity(p: &Presence) -> Value {
    let t = &p.track;
    let (service, link, label) = match t.source {
        Source::YouTube => {
            ("YouTube Music", format!("https://music.youtube.com/watch?v={}", t.id), "Open in YouTube Music")
        }
        Source::Spotify => {
            let id = t.id.rsplit(':').next().unwrap_or_default();
            ("Spotify", format!("https://open.spotify.com/track/{id}"), "Open in Spotify")
        }
    };
    // A cover's own URL works as the picture; Discord fetches it. Very long
    // ones don't fit, and then hum's logo stands in.
    let image = t.art.as_deref().filter(|u| u.starts_with("https://") && u.len() <= 256).unwrap_or("hum");
    let mut a = json!({
        "type": 2,
        "details": field(&t.title),
        "state": field(&t.artist),
        "timestamps": { "start": p.started_ms },
        "assets": {
            "large_image": image,
            "large_text": field(if t.album.is_empty() { service } else { &t.album }),
        },
        // Discord shows the buttons to everyone but you.
        "buttons": [{ "label": label, "url": link }, { "label": "Get hum", "url": "https://humtui.dev" }],
    });
    // On a cover, hum's logo sits in its corner.
    if image != "hum" {
        a["assets"]["small_image"] = json!("hum");
        a["assets"]["small_text"] = json!("hum");
    }
    if let Some(d) = t.duration_ms {
        a["timestamps"]["end"] = json!(p.started_ms + d);
    }
    a
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(source: Source, id: &str) -> Track {
        Track {
            source,
            id: id.into(),
            title: "Teardrop".into(),
            artist: "Massive Attack".into(),
            album: "Mezzanine".into(),
            duration_ms: Some(330_000),
            art: Some("https://i.scdn.co/image/ab67616d0000b273".into()),
            ..Default::default()
        }
    }

    #[test]
    fn a_spotify_song_reads_as_listening_with_a_link_and_a_timer() {
        let p = Presence { track: song(Source::Spotify, "spotify:track:67Hna13dNDkZvBpTXRIaOJ"), started_ms: 1_000 };
        let a = activity(&p);
        assert_eq!(a["type"], 2);
        assert_eq!(a["details"], "Teardrop");
        assert_eq!(a["state"], "Massive Attack");
        assert_eq!(a["timestamps"]["end"], 331_000);
        assert_eq!(a["buttons"][0]["url"], "https://open.spotify.com/track/67Hna13dNDkZvBpTXRIaOJ");
        assert_eq!(a["buttons"][1]["url"], "https://humtui.dev");
        assert_eq!(a["assets"]["small_image"], "hum");
        assert_eq!(a["assets"]["large_image"], "https://i.scdn.co/image/ab67616d0000b273");
    }

    /// Shows a song in the Discord status of whoever runs it, for 15 seconds.
    /// `cargo test discord_live -- --ignored --nocapture` with Discord open.
    #[tokio::test]
    #[ignore]
    async fn discord_live() {
        let (mut r, mut w) = connect().await.expect("Discord isn't running, or it refused hum's application id");
        let p = Presence {
            track: Track {
                art: Some("https://i.scdn.co/image/ab67616d0000b273d6e1e3b2fa4ec0c6d2a8c5a3".into()),
                ..song(Source::Spotify, "spotify:track:67Hna13dNDkZvBpTXRIaOJ")
            },
            started_ms: now_ms() - 42_000,
        };
        write(&mut w, 1, &set_activity(Some(&p))).await.unwrap();
        let mut buf = Vec::new();
        read(&mut r, &mut buf).await.unwrap();
        println!("Discord answered: {}", String::from_utf8_lossy(&buf));
        tokio::time::sleep(Duration::from_secs(15)).await;
        write(&mut w, 1, &set_activity(None)).await.unwrap();
    }

    #[test]
    fn short_and_missing_fields_still_fit() {
        let mut t = song(Source::YouTube, "abc");
        t.title = "X".into();
        t.album = String::new();
        t.art = None;
        let a = activity(&Presence { track: t, started_ms: 0 });
        assert_eq!(a["details"], "X ");
        assert_eq!(a["assets"]["large_text"], "YouTube Music");
        assert_eq!(a["assets"]["large_image"], "hum");
        assert!(a["assets"].get("small_image").is_none());
        assert_eq!(a["buttons"][0]["url"], "https://music.youtube.com/watch?v=abc");
    }
}
