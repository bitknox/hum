//! Where you left off: the queue, the song in it and how far in. Kept in hum's data folder so
//! the next start shows that song paused at the same moment, ready to carry on.

use crate::queue::Queue;
use std::path::PathBuf;

fn path() -> PathBuf {
    crate::config::data_dir().join("session.json")
}

#[derive(serde::Deserialize)]
pub struct Session {
    pub queue: Queue,
    pub pos_ms: u64,
}

#[derive(serde::Serialize)]
struct Saving<'a> {
    queue: &'a Queue,
    pos_ms: u64,
}

/// The last session, when it had a song to come back to.
pub fn load() -> Option<Session> {
    let b = std::fs::read(path()).ok()?;
    let s: Session = serde_json::from_slice(&b).ok()?;
    s.queue.current().is_some().then_some(s)
}

/// Written whole to a file beside it, then moved over it, so a crash mid-write leaves the old one.
pub fn save(queue: &Queue, pos_ms: u64) {
    let p = path();
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let Ok(json) = serde_json::to_vec(&Saving { queue, pos_ms }) else { return };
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
        let json = serde_json::to_vec(&Saving { queue: &q, pos_ms: 42_000 }).unwrap();
        let s: Session = serde_json::from_slice(&json).unwrap();
        assert_eq!(s.pos_ms, 42_000);
        assert_eq!(s.queue.current().map(|t| t.id.as_str()), Some("b"));
        assert_eq!(s.queue.tracks.len(), 3);
        assert_eq!(s.queue.repeat, crate::queue::Repeat::All);
    }
}
