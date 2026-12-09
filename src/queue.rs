//! hum's own play queue. It can hold songs from both services, so playback
//! moves between mpv and Soloist one track at a time.

use crate::model::Track;
use rand::seq::SliceRandom;

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum Repeat {
    Off,
    All,
    One,
}

impl Repeat {
    pub fn next(self) -> Self {
        match self {
            Repeat::Off => Repeat::All,
            Repeat::All => Repeat::One,
            Repeat::One => Repeat::Off,
        }
    }
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Queue {
    pub tracks: Vec<Track>,
    pub current: Option<usize>,
    pub shuffle: bool,
    pub repeat: Repeat,
    /// The order before shuffling, so turning shuffle off restores it.
    #[serde(default)]
    original: Vec<Track>,
}

impl Queue {
    pub fn new() -> Self {
        Self { tracks: Vec::new(), current: None, shuffle: false, repeat: Repeat::Off, original: Vec::new() }
    }

    /// Replace the queue with `tracks`, starting at `start`.
    pub fn replace(&mut self, tracks: Vec<Track>, start: usize) {
        self.original = tracks.clone();
        self.tracks = tracks;
        self.current = (!self.tracks.is_empty()).then_some(start.min(self.tracks.len() - 1));
        if self.shuffle {
            self.shuffle_around_current();
        }
    }

    pub fn add(&mut self, t: Track) {
        self.original.push(t.clone());
        self.tracks.push(t);
    }

    pub fn remove(&mut self, i: usize) -> Option<Track> {
        if i >= self.tracks.len() {
            return None;
        }
        let t = self.tracks.remove(i);
        if let Some(pos) = self.original.iter().position(|o| o.id == t.id) {
            self.original.remove(pos);
        }
        self.current = match self.current {
            Some(c) if c > i => Some(c - 1),
            Some(c) if c == i => None,
            other => other,
        };
        Some(t)
    }

    /// Moves a song one place up (`up`) or down, keeping the song playing where it is in the
    /// order. Where it went, or None at an end.
    pub fn shift(&mut self, i: usize, up: bool) -> Option<usize> {
        let j = if up { i.checked_sub(1)? } else { i + 1 };
        if i >= self.tracks.len() || j >= self.tracks.len() {
            return None;
        }
        self.tracks.swap(i, j);
        self.current = match self.current {
            Some(c) if c == i => Some(j),
            Some(c) if c == j => Some(i),
            other => other,
        };
        Some(j)
    }

    pub fn current(&self) -> Option<&Track> {
        self.current.and_then(|i| self.tracks.get(i))
    }

    fn next_index(&self) -> Option<usize> {
        let c = self.current?;
        if c + 1 < self.tracks.len() {
            Some(c + 1)
        } else if self.repeat != Repeat::Off && !self.tracks.is_empty() {
            Some(0)
        } else {
            None
        }
    }

    /// The track after this one, for the "Next" line.
    pub fn peek_next(&self) -> Option<&Track> {
        if self.repeat == Repeat::One {
            return self.current();
        }
        self.next_index().and_then(|i| self.tracks.get(i))
    }

    /// The songs that can play next: the one after this when it ends, and the one `n` goes to.
    pub fn coming(&self) -> Vec<&Track> {
        let mut v: Vec<&Track> = self.peek_next().into_iter().collect();
        if let Some(t) = self.next_index().and_then(|i| self.tracks.get(i))
            && !v.iter().any(|c| c.id == t.id)
        {
            v.push(t);
        }
        v
    }

    /// Move on. `auto` is true when a song ended by itself, which is when
    /// repeat-one replays it; pressing `n` always moves on.
    pub fn advance(&mut self, auto: bool) -> Option<&Track> {
        if auto && self.repeat == Repeat::One {
            return self.current();
        }
        self.current = self.next_index();
        self.current()
    }

    pub fn back(&mut self) -> Option<&Track> {
        let c = self.current?;
        self.current = if c > 0 {
            Some(c - 1)
        } else if self.repeat != Repeat::Off {
            Some(self.tracks.len() - 1)
        } else {
            Some(0)
        };
        self.current()
    }

    pub fn jump(&mut self, i: usize) {
        if i < self.tracks.len() {
            self.current = Some(i);
        }
    }

    pub fn toggle_shuffle(&mut self) {
        self.shuffle = !self.shuffle;
        if self.shuffle {
            self.original = self.tracks.clone();
            self.shuffle_around_current();
        } else {
            let playing = self.current().map(|t| t.id.clone());
            self.tracks = std::mem::take(&mut self.original);
            self.original = self.tracks.clone();
            self.current = playing.and_then(|id| self.tracks.iter().position(|t| t.id == id));
        }
    }

    /// Keep the current song first and shuffle everything else after it.
    fn shuffle_around_current(&mut self) {
        let mut rng = rand::rng();
        match self.current {
            Some(c) => {
                let cur = self.tracks.remove(c);
                self.tracks.shuffle(&mut rng);
                self.tracks.insert(0, cur);
                self.current = Some(0);
            }
            None => self.tracks.shuffle(&mut rng),
        }
    }

    pub fn total_ms(&self) -> u64 {
        self.tracks.iter().filter_map(|t| t.duration_ms).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Source;

    fn t(id: &str) -> Track {
        Track {
            source: Source::YouTube,
            id: id.into(),
            title: id.into(),
            artist: String::new(),
            album: String::new(),
            duration_ms: Some(1000),
            ..Default::default()
        }
    }

    #[test]
    fn advances_and_stops_at_the_end() {
        let mut q = Queue::new();
        q.replace(vec![t("a"), t("b")], 0);
        assert_eq!(q.advance(true).unwrap().id, "b");
        assert!(q.advance(true).is_none());
    }

    #[test]
    fn repeat_all_wraps_and_repeat_one_stays() {
        let mut q = Queue::new();
        q.replace(vec![t("a"), t("b")], 1);
        q.repeat = Repeat::All;
        assert_eq!(q.advance(true).unwrap().id, "a");
        q.repeat = Repeat::One;
        assert_eq!(q.advance(true).unwrap().id, "a");
        assert_eq!(q.advance(false).unwrap().id, "b");
    }

    #[test]
    fn shifting_a_song_keeps_the_playing_one_playing() {
        let mut q = Queue::new();
        q.replace((0..4).map(|i| t(&i.to_string())).collect(), 1);
        assert_eq!(q.shift(1, false), Some(2));
        assert_eq!(q.current().unwrap().id, "1", "the playing song moved with it");
        assert_eq!(q.shift(3, true), Some(2));
        assert_eq!(q.current, Some(3), "and moved again when another took its place");
        assert_eq!(q.shift(0, true), None);
        assert_eq!(q.shift(3, false), None);
        assert_eq!(q.tracks.iter().map(|t| t.id.as_str()).collect::<String>(), "0231");
    }

    #[test]
    fn whats_coming_is_the_next_song_and_with_repeat_one_also_this_one() {
        let mut q = Queue::new();
        q.replace(vec![t("a"), t("b")], 0);
        let ids = |q: &Queue| q.coming().iter().map(|t| t.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&q), ["b"]);
        q.repeat = Repeat::One;
        assert_eq!(ids(&q), ["a", "b"]);
        q.jump(1);
        q.repeat = Repeat::Off;
        assert!(ids(&q).is_empty());
    }

    #[test]
    fn shuffle_keeps_current_first_and_restores_order() {
        let mut q = Queue::new();
        q.replace((0..20).map(|i| t(&i.to_string())).collect(), 5);
        q.toggle_shuffle();
        assert_eq!(q.current().unwrap().id, "5");
        assert_eq!(q.current, Some(0));
        q.advance(false);
        let playing = q.current().unwrap().id.clone();
        q.toggle_shuffle();
        assert_eq!(q.tracks[0].id, "0");
        assert_eq!(q.current().unwrap().id, playing);
    }

    #[test]
    fn removing_before_current_keeps_it() {
        let mut q = Queue::new();
        q.replace(vec![t("a"), t("b"), t("c")], 2);
        q.remove(0);
        assert_eq!(q.current().unwrap().id, "c");
    }
}
