//! Where you left off: the queue, the song in it and how far in, and whether shuffle and repeat
//! were on. Kept in hum's data folder so the next start shows that song paused at the same
//! moment, ready to carry on.

use crate::queue::{Queue, Repeat};
use std::path::PathBuf;

fn path() -> PathBuf {
    crate::config::data_dir().join("session.json")
}

#[derive(serde::Deserialize)]
pub struct Session {
    pub queue: Queue,
    pub pos_ms: u64,
    /// Kept apart from the queue: they stay as they were set even when the queue was empty or a
    /// Spotify list was playing. Older files have neither, and the queue's own settings count.
    #[serde(default)]
    pub shuffle: Option<bool>,
    #[serde(default)]
    pub repeat: Option<Repeat>,
}

#[derive(serde::Serialize)]
struct Saving<'a> {
    queue: &'a Queue,
    pos_ms: u64,
    shuffle: bool,
    repeat: Repeat,
}

/// The last session.
pub fn load() -> Option<Session> {
    let b = std::fs::read(path()).ok()?;
    serde_json::from_slice(&b).ok()
}

/// Written whole to a file beside it, then moved over it, so a crash mid-write leaves the old one.
pub fn save(queue: &Queue, pos_ms: u64, shuffle: bool, repeat: Repeat) {
    let p = path();
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let Ok(json) = serde_json::to_vec(&Saving { queue, pos_ms, shuffle, repeat }) else { return };
    let tmp = p.with_extension("json.tmp");
    if std::fs::write(&tmp, json).is_ok() {
        let _ = std::fs::rename(&tmp, &p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Source, Track};

    #[test]
    fn a_saved_queue_reads_back_with_its_place() {
        let t = |id: &str| Track { source: Source::YouTube, id: id.into(), title: id.into(), ..Default::default() };
        let mut q = Queue::new();
        q.replace(vec![t("a"), t("b"), t("c")], 1);
        q.repeat = crate::queue::Repeat::All;
        let json = serde_json::to_vec(&Saving { queue: &q, pos_ms: 42_000, shuffle: false, repeat: q.repeat }).unwrap();
        let s: Session = serde_json::from_slice(&json).unwrap();
        assert_eq!(s.pos_ms, 42_000);
        assert_eq!(s.queue.current().map(|t| t.id.as_str()), Some("b"));
        assert_eq!(s.queue.tracks.len(), 3);
        assert_eq!(s.queue.repeat, crate::queue::Repeat::All);
    }

    #[test]
    fn shuffle_and_repeat_outlast_an_empty_queue() {
        let json = serde_json::to_vec(&Saving { queue: &Queue::new(), pos_ms: 0, shuffle: true, repeat: Repeat::One })
            .unwrap();
        let s: Session = serde_json::from_slice(&json).unwrap();
        assert_eq!((s.shuffle, s.repeat), (Some(true), Some(Repeat::One)));
    }

    #[test]
    fn a_file_from_before_still_reads() {
        let json = serde_json::to_vec(&serde_json::json!({ "queue": Queue::new(), "pos_ms": 5 })).unwrap();
        let s: Session = serde_json::from_slice(&json).unwrap();
        assert_eq!((s.shuffle, s.repeat), (None, None));
    }
}
