//! The few types everything else shares.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Source {
    YouTube,
    Spotify,
}

impl Source {
    pub fn name(self) -> &'static str {
        match self {
            Source::YouTube => "YouTube Music",
            Source::Spotify => "Spotify",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Track {
    pub source: Source,
    /// YouTube video id, or a `spotify:track:` URI.
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: Option<u64>,
    pub art: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CollectionKind {
    Playlist,
    Album,
}

#[derive(Debug, Clone)]
pub struct Collection {
    pub source: Source,
    pub kind: CollectionKind,
    /// YouTube browse id, or Spotify id (not URI).
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub artist: Option<String>,
    pub art: Option<String>,
    /// Spotify only hands out the tracks of playlists you own. Everything else
    /// can still be played as a whole, with Spotify running the track list.
    pub spotify_uri: Option<String>,
}

/// One row in a list page.
#[derive(Debug, Clone)]
pub enum Row {
    Header(String),
    Track(Track),
    Collection(Collection),
    /// "Play this whole thing on Spotify" for playlists we can't list.
    PlayContext(Collection),
    Note(String),
}

impl Row {
    pub fn selectable(&self) -> bool {
        !matches!(self, Row::Header(_) | Row::Note(_))
    }
}

pub fn fmt_duration(ms: u64) -> String {
    let s = ms / 1000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// "3:21" or "1:02:03" -> ms
pub fn parse_duration(s: &str) -> Option<u64> {
    let parts: Vec<&str> = s.trim().split(':').collect();
    if parts.len() < 2 || parts.len() > 3 {
        return None;
    }
    let mut total = 0u64;
    for p in parts {
        if p.is_empty() || !p.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        total = total * 60 + p.parse::<u64>().ok()?;
    }
    Some(total * 1000)
}
