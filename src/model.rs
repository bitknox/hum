//! The few types everything else shares.

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum Source {
    #[default]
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

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Track {
    pub source: Source,
    /// YouTube video id, or a `spotify:track:` URI.
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: Option<u64>,
    pub art: Option<String>,
    /// The first artist: a YouTube Music channel id or a Spotify id. None when the list that
    /// held the song didn't say; `Client::links` finds it then.
    #[serde(default)]
    pub artist_id: Option<String>,
    /// A YouTube Music album browse id or a Spotify album id.
    #[serde(default)]
    pub album_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CollectionKind {
    Playlist,
    Album,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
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
    /// Songs can be added to it: a playlist you own or edit with others.
    #[serde(default)]
    pub mine: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Artist {
    pub source: Source,
    /// A YouTube Music channel id, or a Spotify id.
    pub id: String,
    pub name: String,
}

/// A place in a service's Browse: a mood, a genre, the charts, new releases.
#[derive(Debug, Clone, PartialEq)]
pub struct Category {
    pub source: Source,
    /// A Spotify page URI, or a YouTube Music browse id with its params after a `|`.
    pub id: String,
    pub title: String,
}

/// An artist's page: their best-known songs, then shelves of their records and of artists fans
/// also play, titled as the service titles them.
#[derive(Debug, Clone, Default)]
pub struct ArtistPage {
    pub name: String,
    pub songs: Vec<Track>,
    /// Every song of theirs as one list, when the service has one.
    pub all_songs: Option<Collection>,
    /// Each holds `Row::Collection`s or `Row::Artist`s.
    pub shelves: Vec<(String, Vec<Row>)>,
}

/// Where a song's artist and album are.
#[derive(Debug, Clone, Default)]
pub struct SongLinks {
    pub artist: Option<Artist>,
    pub album: Option<Collection>,
}

impl SongLinks {
    /// What the song itself knows. The artist's name is a guess at the first of several; the
    /// artist's page brings the real one.
    pub fn of(t: &Track) -> Self {
        let name = t.artist.split(", ").next().unwrap_or_default().to_string();
        Self {
            artist: t.artist_id.clone().map(|id| Artist { source: t.source, id, name }),
            album: t.album_id.clone().map(|id| Collection {
                source: t.source,
                kind: CollectionKind::Album,
                id,
                title: t.album.clone(),
                subtitle: t.artist.clone(),
                artist: Some(t.artist.clone()),
                art: t.art.clone(),
                spotify_uri: None,
                mine: false,
            }),
        }
    }
}

/// One row in a list page.
#[derive(Debug, Clone)]
pub enum Row {
    Header(String),
    Track(Track),
    Collection(Collection),
    Artist(Artist),
    Category(Category),
    /// "Play this whole thing on Spotify" for playlists we can't list.
    PlayContext(Collection),
    Note(String),
}

impl Row {
    /// Where the song, album, playlist or artist is on its service's website.
    pub fn link(&self) -> Option<String> {
        let spotify = |uri: &str| {
            let mut parts = uri.splitn(3, ':').skip(1);
            Some(format!("https://open.spotify.com/{}/{}", parts.next()?, parts.next()?))
        };
        const YT: &str = "https://music.youtube.com";
        match self {
            Row::Track(t) => match t.source {
                Source::YouTube => Some(format!("{YT}/watch?v={}", t.id)),
                Source::Spotify => spotify(&t.id),
            },
            Row::Collection(c) | Row::PlayContext(c) => match c.source {
                Source::Spotify => match &c.spotify_uri {
                    Some(uri) => spotify(uri),
                    None if c.kind == CollectionKind::Album => spotify(&format!("spotify:album:{}", c.id)),
                    None => spotify(&format!("spotify:playlist:{}", c.id)),
                },
                Source::YouTube => match c.id.strip_prefix("VL") {
                    Some(list) => Some(format!("{YT}/playlist?list={list}")),
                    None => Some(format!("{YT}/browse/{}", c.id)),
                },
            },
            Row::Artist(a) => match a.source {
                Source::YouTube => Some(format!("{YT}/channel/{}", a.id)),
                Source::Spotify => spotify(&format!("spotify:artist:{}", a.id)),
            },
            Row::Category(c) => match c.source {
                Source::Spotify => {
                    c.id.strip_prefix("spotify:page:").map(|id| format!("https://open.spotify.com/genre/{id}"))
                }
                Source::YouTube => None,
            },
            Row::Header(_) | Row::Note(_) => None,
        }
    }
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

/// A song's words, from the service that plays it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Lyrics {
    pub lines: Vec<LyricLine>,
    /// Whether each line knows when it's sung.
    pub synced: bool,
    /// Who supplied them, as the service credits it (Musixmatch, LyricFind…).
    pub by: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LyricLine {
    pub at_ms: Option<u64>,
    pub text: String,
}

impl Lyrics {
    /// The line being sung at `pos_ms`, for synced lyrics.
    pub fn line_at(&self, pos_ms: u64) -> Option<usize> {
        if !self.synced {
            return None;
        }
        self.lines.iter().rposition(|l| l.at_ms.is_some_and(|t| t <= pos_ms))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_link_to_their_service() {
        let t = |source, id: &str| Row::Track(Track { source, id: id.into(), ..Default::default() });
        assert_eq!(t(Source::YouTube, "abc").link().unwrap(), "https://music.youtube.com/watch?v=abc");
        assert_eq!(t(Source::Spotify, "spotify:track:xyz").link().unwrap(), "https://open.spotify.com/track/xyz");
        let c = |source, kind, id: &str| {
            Row::Collection(Collection {
                source,
                kind,
                id: id.into(),
                title: String::new(),
                subtitle: String::new(),
                artist: None,
                art: None,
                spotify_uri: None,
                mine: false,
            })
        };
        assert_eq!(
            c(Source::YouTube, CollectionKind::Playlist, "VLPL1").link().unwrap(),
            "https://music.youtube.com/playlist?list=PL1"
        );
        assert_eq!(
            c(Source::YouTube, CollectionKind::Album, "MPREb_1").link().unwrap(),
            "https://music.youtube.com/browse/MPREb_1"
        );
        assert_eq!(
            c(Source::Spotify, CollectionKind::Album, "a1").link().unwrap(),
            "https://open.spotify.com/album/a1"
        );
        assert_eq!(Row::Header("x".into()).link(), None);
    }
}
