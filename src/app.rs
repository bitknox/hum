//! Everything hum knows while it runs, and what each key, player event and
//! finished request does to it. Drawing lives in ui.rs.

use crate::config::{self, Config};
use crate::media::Media;
use crate::model::{Artist, ArtistPage, Category, Collection, CollectionKind, Lyrics, Row, SongLinks, Source, Track};
use crate::player::mpv::Mpv;
use crate::player::soloist::Soloist;
use crate::player::{Events, Kind, PlayerEvent, SoloistState};
use crate::queue::{Queue, Repeat};
use crate::settings::{Job, Settings};
use crate::spotify::{Device, Spotify};
use crate::theme::Theme;
use crate::youtube::YouTube;
use anyhow::Result;
use ratatui::buffer::{Buffer, Cell};
use ratatui::crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::{Position, Rect};
use ratatui::style::Color;
use ratatui_image::picker::Picker;
use ratatui_image::protocol::Protocol;
use souvlaki::{MediaControlEvent, SeekDirection};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{self, UnboundedSender};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum PageKey {
    /// Where hum opens: what you last played from, and Spotify's mixes.
    Home,
    Queue,
    Search,
    /// Spotify's Made For You shelves.
    ForYou(Source),
    Liked(Source),
    Playlists(Source),
    Albums(Source),
    /// Moods, genres, charts and new releases.
    Browse(Source),
    /// One place in Browse, by `Category::id`.
    Category(Source, String),
    Collection(Source, String),
    Artist(Source, String),
    Settings,
}

impl PageKey {
    pub fn source(&self) -> Option<Source> {
        match self {
            PageKey::ForYou(s)
            | PageKey::Liked(s)
            | PageKey::Playlists(s)
            | PageKey::Albums(s)
            | PageKey::Browse(s)
            | PageKey::Category(s, _)
            | PageKey::Collection(s, _)
            | PageKey::Artist(s, _) => Some(*s),
            _ => None,
        }
    }
}

/// Shown in the list pane instead of rows: something to set up or retry.
#[derive(Clone, Debug)]
pub struct PageError {
    pub title: String,
    pub command: Option<String>,
}

pub struct Page {
    pub title: String,
    pub rows: Vec<Row>,
    pub sel: usize,
    pub offset: usize,
    pub loading: bool,
    pub loaded: bool,
    pub error: Option<PageError>,
    pub collection: Option<Collection>,
}

impl Page {
    fn new(title: String) -> Self {
        Self {
            title,
            rows: Vec::new(),
            sel: 0,
            offset: 0,
            loading: false,
            loaded: false,
            error: None,
            collection: None,
        }
    }

    pub fn selected(&self) -> Option<&Row> {
        self.rows.get(self.sel).filter(|r| r.selectable())
    }

    fn first_selectable(&self) -> usize {
        self.rows.iter().position(Row::selectable).unwrap_or(0)
    }

    fn fix_sel(&mut self) {
        if self.rows.is_empty() {
            self.sel = 0;
            return;
        }
        self.sel = self.sel.min(self.rows.len() - 1);
        if !self.rows[self.sel].selectable() {
            let after = self.rows[self.sel..].iter().position(Row::selectable).map(|i| self.sel + i);
            let before = self.rows[..self.sel].iter().rposition(Row::selectable);
            self.sel = after.or(before).unwrap_or(0);
        }
    }

    fn move_sel(&mut self, delta: isize) {
        if self.rows.is_empty() {
            return;
        }
        let step = delta.signum();
        let mut left = delta.unsigned_abs();
        let mut i = self.sel as isize;
        let mut best = self.sel;
        while left > 0 {
            i += step;
            if i < 0 || i >= self.rows.len() as isize {
                break;
            }
            if self.rows[i as usize].selectable() {
                best = i as usize;
                left -= 1;
            }
        }
        self.sel = best;
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PlayState {
    Idle,
    Loading,
    Playing,
    Paused,
}

/// The places across the top of the screen.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Home,
    Queue,
    Search,
    Source(Source),
    Settings,
}

impl Tab {
    pub fn of(key: &PageKey) -> Tab {
        match key {
            PageKey::Home => Tab::Home,
            PageKey::Queue => Tab::Queue,
            PageKey::Search => Tab::Search,
            PageKey::Settings => Tab::Settings,
            PageKey::ForYou(s)
            | PageKey::Liked(s)
            | PageKey::Playlists(s)
            | PageKey::Albums(s)
            | PageKey::Browse(s)
            | PageKey::Category(s, _)
            | PageKey::Collection(s, _)
            | PageKey::Artist(s, _) => Tab::Source(*s),
        }
    }
}

/// The lists under a source tab, in order.
/// A source's lists, in the order ← → walks them.
pub fn library_keys(src: Source) -> Vec<PageKey> {
    vec![PageKey::ForYou(src), PageKey::Liked(src), PageKey::Playlists(src), PageKey::Albums(src), PageKey::Browse(src)]
}

pub fn list_label(key: &PageKey) -> &'static str {
    match key {
        PageKey::ForYou(_) => "Made For You",
        PageKey::Playlists(_) => "Playlists",
        PageKey::Albums(_) => "Albums",
        PageKey::Browse(_) => "Browse",
        _ => "Liked songs",
    }
}

pub enum LyricsState {
    Loading,
    Found(Lyrics),
    /// The service has none for this song.
    None,
    Failed(String),
}

pub struct Status {
    pub kind: Kind,
    pub text: String,
    until: Instant,
}

pub struct Now {
    pub source: Option<Source>,
    pub state: PlayState,
    pos_ms: u64,
    pos_at: Instant,
    /// Spotify is running the track list (a playlist played as a whole, or
    /// playback started from the Spotify app).
    pub context: Option<String>,
    pub context_track: Option<Track>,
}

struct Listen {
    id: String,
    /// When it started playing, in seconds since 1970.
    at: u64,
    heard_ms: u64,
    last: Instant,
    pos: u64,
    told: bool,
    sent: bool,
}

impl Listen {
    /// Counts how long the song has played, called once per loop. Says when it has played two
    /// seconds, to show it in a notification and as playing now. Gives the time it started once
    /// it's a listen: half its length played, or four minutes, as ListenBrainz and Last.fm count.
    fn step(cur: &mut Option<Listen>, t: &Track, playing: bool, pos: u64, now: Instant) -> (bool, Option<u64>) {
        // Played again from the start, as repeat one does.
        let again = |l: &Listen| pos < 5_000 && pos + 10_000 < l.pos;
        if !cur.as_ref().is_some_and(|l| l.id == t.id && !again(l)) {
            *cur = Some(Listen { id: t.id.clone(), at: 0, heard_ms: 0, last: now, pos, told: false, sent: false });
        }
        let l = cur.as_mut().expect("set above");
        if playing {
            if l.heard_ms == 0 {
                l.at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            }
            // A long gap is the computer asleep, not listening.
            l.heard_ms += now.duration_since(l.last).min(Duration::from_secs(5)).as_millis() as u64;
        }
        l.last = now;
        l.pos = pos;
        let started = !l.told && l.heard_ms >= 2_000;
        l.told |= started;
        let enough = t.duration_ms.map_or(240_000, |d| (d / 2).min(240_000));
        let listened = !l.sent && t.duration_ms.is_none_or(|d| d >= 30_000) && l.heard_ms >= enough;
        l.sent |= listened;
        (started, listened.then_some(l.at))
    }
}

#[cfg(test)]
mod listen_tests {
    use super::*;

    #[test]
    fn a_listen_is_half_the_song_played_once_and_again_on_repeat() {
        let t = Track { id: "a".into(), duration_ms: Some(200_000), ..Default::default() };
        let mut cur = None;
        let start = Instant::now();
        let at = |s: u64| start + Duration::from_secs(s);
        let mut said = Vec::new();
        let mut play = |cur: &mut Option<Listen>, s: u64, pos: u64, playing: bool| {
            let (started, listened) = Listen::step(cur, &t, playing, pos * 1000, at(s));
            if started {
                said.push(format!("started {s}"));
            }
            if listened.is_some() {
                said.push(format!("listened {s}"));
            }
        };
        // Paused from 30 to 60 seconds, which doesn't count, then to the end.
        for s in 0..200 {
            play(&mut cur, s, s.min(30) + s.saturating_sub(60), !(30..60).contains(&s));
        }
        // Repeat one: the same song from the start is another listen.
        for s in 200..305 {
            play(&mut cur, s, s - 200, true);
        }
        assert_eq!(said, ["started 2", "listened 130", "started 202", "listened 300"]);
    }
}

pub struct SearchState {
    pub query: String,
    pub editing: bool,
    pub seq: u64,
    results: HashMap<Source, (Vec<Track>, Vec<Collection>)>,
    pending: usize,
}

pub enum AppMsg {
    Input(Event),
    Player(PlayerEvent),
    Media(MediaControlEvent),
    /// A page's rows, and its title when only the service knew it.
    Loaded(PageKey, Result<(Vec<Row>, Option<String>), PageError>),
    /// Where a song's artist or album is, asked for from its menu.
    Links(MenuItem, Result<SongLinks, String>),
    /// A radio from the song: songs like it, as its service picks them.
    Radio(Track, Result<Vec<Track>, String>),
    /// A command from `hum next` and the like, answered with the playing state as JSON.
    Control(String, tokio::sync::oneshot::Sender<String>),
    /// The playlists the song in the menu can be added to.
    OwnPlaylists(String, Result<Vec<(Collection, bool)>, String>),
    /// The song went into a playlist (true), was there already (false), or didn't.
    /// `made`: the playlist is new.
    AddedTo {
        song: String,
        list: Collection,
        made: bool,
        r: Result<bool, String>,
    },
    Search(u64, Source, Result<(Vec<Track>, Vec<Collection>), String>),
    Enqueue(String, Result<Vec<Track>, String>),
    /// A song or playlist taken out of a list on its service: the list, the row it was, the id,
    /// and what to say.
    Removed(PageKey, usize, String, Result<String, String>),
    Devices(Result<Vec<Device>, String>),
    /// Playback moved to the named device, or didn't.
    MovedTo(String, Result<(), String>),
    Art(String, Result<image::DynamicImage, String>),
    Job(Job, Result<String, String>),
    /// A Soloist API key copied while the setup screen watched the clipboard.
    KeyCopied(String),
    SpotifyName(String),
    /// The background connect to Spotify finished.
    SpotifyConnected(Result<Arc<Spotify>, String>),
    Lyrics(String, Result<Option<Lyrics>, String>),
    /// Whether the playing song is liked, as its service says.
    Liked(String, Result<bool, String>),
    /// A like (true) or unlike was sent for the song.
    LikeSent(String, bool, Result<(), String>),
    /// Spotify's mix shelves, for Home.
    HomeMixes(Result<Vec<(String, Vec<Collection>)>, String>),
    /// A Spotify sign-in is waiting on this code at spotify.com/pair.
    SpotifyCode(String),
    StartSoloist,
    StartMpv,
    /// The latest stable hum, when it is newer than this one.
    Newer(Option<String>),
    /// Whether the menu's album, playlist or artist is in the library, by the menu's id.
    InLibrary(String, Result<bool, String>),
    InLibrarySet(Row, bool, Result<(), String>),
    /// A list being copied: its title, songs looked for, of how many.
    Copying(String, usize, usize),
    Copied(String, Source, Result<(usize, usize), String>),
}

#[derive(Clone)]
enum Client {
    Yt(Arc<YouTube>),
    Sp(Arc<Spotify>),
}

impl Client {
    async fn lyrics(&self, id: &str) -> Result<Option<Lyrics>> {
        match self {
            Client::Yt(c) => c.lyrics(id).await,
            Client::Sp(c) => c.lyrics(id).await,
        }
    }
    async fn is_liked(&self, id: &str) -> Result<bool> {
        match self {
            Client::Yt(c) => c.is_liked(id).await,
            Client::Sp(c) => c.is_liked(id).await,
        }
    }
    async fn set_liked(&self, id: &str, like: bool) -> Result<()> {
        match self {
            Client::Yt(c) => c.set_liked(id, like).await,
            Client::Sp(c) => c.set_liked(id, like).await,
        }
    }
    async fn liked(&self) -> Result<Vec<Track>> {
        match self {
            Client::Yt(c) => c.liked_songs().await,
            Client::Sp(c) => c.liked_songs().await,
        }
    }
    async fn playlists(&self) -> Result<Vec<Collection>> {
        match self {
            Client::Yt(c) => c.playlists().await,
            Client::Sp(c) => c.playlists().await,
        }
    }
    async fn albums(&self) -> Result<Vec<Collection>> {
        match self {
            Client::Yt(c) => c.albums().await,
            Client::Sp(c) => c.albums().await,
        }
    }
    async fn tracks(&self, coll: &Collection) -> Result<Vec<Track>> {
        match self {
            Client::Yt(c) => c.collection_tracks(coll).await,
            Client::Sp(c) => c.collection_tracks(coll).await,
        }
    }
    async fn search(&self, q: &str) -> Result<(Vec<Track>, Vec<Collection>)> {
        match self {
            Client::Yt(c) => c.search(q).await,
            Client::Sp(c) => c.search(q).await,
        }
    }
    async fn artist(&self, id: &str) -> Result<ArtistPage> {
        match self {
            Client::Yt(c) => c.artist(id).await,
            Client::Sp(c) => c.artist(id).await,
        }
    }
    async fn radio(&self, id: &str) -> Result<Vec<Track>> {
        match self {
            Client::Yt(c) => c.radio(id).await,
            Client::Sp(c) => c.radio(id).await,
        }
    }
    async fn own_playlists(&self, id: &str) -> Result<Vec<(Collection, bool)>> {
        match self {
            Client::Yt(c) => c.own_playlists(id).await,
            Client::Sp(c) => c.own_playlists().await,
        }
    }
    /// False when the playlist holds the song already.
    async fn add_to_playlist(&self, list: &str, id: &str) -> Result<bool> {
        match self {
            Client::Yt(c) => c.add_to_playlist(list, id).await.map(|()| true),
            Client::Sp(c) => c.add_to_playlist(list, id).await,
        }
    }
    async fn remove_from_playlist(&self, list: &str, id: &str, nth: usize) -> Result<()> {
        match self {
            Client::Yt(c) => c.remove_from_playlist(list, id, nth).await,
            Client::Sp(c) => c.remove_from_playlist(list, id, nth).await,
        }
    }
    /// On Spotify, as in its apps, this takes the playlist out of the account's playlists.
    async fn delete_playlist(&self, list: &str) -> Result<()> {
        match self {
            Client::Yt(c) => c.delete_playlist(list).await,
            Client::Sp(c) => c.drop_playlist(list).await,
        }
    }
    async fn new_playlist(&self, name: &str, id: &str) -> Result<Collection> {
        match self {
            Client::Yt(c) => c.new_playlist(name, id).await,
            Client::Sp(c) => c.new_playlist(name, id).await,
        }
    }
    async fn browse(&self) -> Result<Vec<Row>> {
        match self {
            Client::Yt(c) => c.browse().await,
            Client::Sp(c) => c.browse().await,
        }
    }
    async fn category(&self, id: &str) -> Result<Vec<(String, Vec<Row>)>> {
        match self {
            Client::Yt(c) => c.category(id).await,
            Client::Sp(c) => c.category(id).await,
        }
    }
    async fn links(&self, id: &str) -> Result<SongLinks> {
        match self {
            Client::Yt(c) => c.links(id).await,
            Client::Sp(c) => c.links(id).await,
        }
    }
    async fn add_many(&self, list: &str, ids: &[String]) -> Result<()> {
        match self {
            Client::Yt(c) => c.add_many(list, ids).await,
            Client::Sp(c) => c.add_many(list, ids).await,
        }
    }
    /// Whether the album or playlist is in the library, or the artist followed.
    async fn in_library(&self, row: &Row) -> Result<bool> {
        match (self, row) {
            (Client::Yt(c), Row::Artist(a)) => c.follows(&a.id).await,
            (Client::Sp(c), Row::Artist(a)) => c.follows(&a.id).await,
            (Client::Sp(c), Row::Collection(x)) if x.kind == CollectionKind::Album => c.album_saved(&x.id).await,
            (_, Row::Collection(x)) => {
                let lists = match x.kind {
                    CollectionKind::Album => self.albums().await?,
                    CollectionKind::Playlist => self.playlists().await?,
                };
                Ok(lists.iter().any(|l| l.id == x.id))
            }
            _ => Ok(false),
        }
    }
    async fn set_in_library(&self, row: &Row, on: bool) -> Result<()> {
        match (self, row) {
            (Client::Yt(c), Row::Artist(a)) => c.set_following(&a.id, on).await,
            (Client::Sp(c), Row::Artist(a)) => c.set_following(&a.id, on).await,
            (Client::Yt(c), Row::Collection(x)) => c.set_saved(x, on).await,
            (Client::Sp(c), Row::Collection(x)) => c.set_saved(x, on).await,
            _ => anyhow::bail!("Only albums, playlists and artists go in the library"),
        }
    }
}

/// `hum __library_test <source>`: flips Portishead and Dummy in the library and back, and copies
/// Dummy from the other service as a playlist, then takes that playlist away. Prints names and
/// states only.
pub async fn library_test(cfg: &Config, source: Source) -> Result<()> {
    use anyhow::Context;
    let yt = || Ok::<_, anyhow::Error>(Client::Yt(Arc::new(YouTube::new(&cfg.cookies_path())?)));
    let sp = || async { Ok::<_, anyhow::Error>(Client::Sp(Arc::new(Spotify::connect().await?))) };
    let (client, other) = match source {
        Source::YouTube => (yt()?, sp().await?),
        Source::Spotify => (sp().await?, yt()?),
    };
    let (tracks, _) = client.search("Portishead Glory Box").await?;
    let t = tracks.iter().find(|t| t.artist.contains("Portishead")).context("no Glory Box")?;
    let links = client.links(&t.id).await?;
    for row in [links.artist.map(Row::Artist), links.album.clone().map(Row::Collection)].into_iter().flatten() {
        let name = match &row {
            Row::Artist(a) => a.name.clone(),
            Row::Collection(c) => c.title.clone(),
            _ => continue,
        };
        // The services take a few seconds to show a change.
        let was = client.in_library(&row).await?;
        client.set_in_library(&row, !was).await?;
        tokio::time::sleep(Duration::from_secs(6)).await;
        let flipped = client.in_library(&row).await?;
        client.set_in_library(&row, was).await?;
        tokio::time::sleep(Duration::from_secs(6)).await;
        let back = client.in_library(&row).await?;
        println!("{name}: was {was}, flipped {flipped}, back {back}");
    }
    // The album, copied the other way: from `other` into this service.
    let (_, albums) = other.search("Portishead Dummy").await?;
    let album = albums.iter().find(|c| c.kind == CollectionKind::Album).context("no Dummy album")?.clone();
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let (made, n, total) = copy_list(other, client.clone(), &album, &tx).await?;
    println!("copied {}: {n} of {total}", album.title);
    let songs = client.tracks(&made).await?;
    println!("the copy holds {} songs", songs.len());
    client.delete_playlist(&made.id).await?;
    println!("copy taken away");
    Ok(())
}

/// Takes out of `from` the songs and albums `keep` found too.
fn drop_found_in(from: &mut (Vec<Track>, Vec<Collection>), keep: &(Vec<Track>, Vec<Collection>)) {
    from.0.retain(|t| crate::matching::best(t, &keep.0).is_none());
    from.1.retain(|c| !keep.1.iter().any(|k| crate::matching::same_album(c, k)));
}

/// Copies a list's songs to a new playlist on the other service, as far as they're found
/// there. Returns how many were found, of how many.
async fn copy_list(
    from: Client,
    to: Client,
    c: &Collection,
    tx: &UnboundedSender<AppMsg>,
) -> Result<(Collection, usize, usize)> {
    use futures::StreamExt;
    let tracks = from.tracks(c).await?;
    let total = tracks.len();
    // A few searches at a time, in order, so the copy keeps the list's order.
    let mut found = futures::stream::iter(tracks.into_iter().map(|t| {
        let to = to.clone();
        async move {
            let (songs, _) = to.search(&crate::matching::query(&t)).await.ok()?;
            crate::matching::best(&t, &songs).map(|m| m.id.clone())
        }
    }))
    .buffered(4)
    .enumerate();
    let mut ids: Vec<String> = Vec::new();
    while let Some((i, id)) = found.next().await {
        let _ = tx.send(AppMsg::Copying(c.title.clone(), i + 1, total));
        if let Some(id) = id.filter(|id| !ids.contains(id)) {
            ids.push(id);
        }
    }
    let Some((first, rest)) = ids.split_first() else {
        anyhow::bail!("None of {}'s songs turned up", c.title);
    };
    let list = to.new_playlist(&c.title, first).await?;
    if !rest.is_empty() {
        to.add_many(&list.id, rest).await?;
    }
    Ok((list, ids.len(), total))
}

/// What `m` offers for a song.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MenuItem {
    Artist,
    Album,
    Radio,
    Playlist,
    Link,
    /// An album or playlist into the library, or out.
    Save,
    Follow,
    /// A list's songs to a new playlist on the other service.
    CopyTo(Source),
}

impl MenuItem {
    pub fn label(self) -> &'static str {
        match self {
            MenuItem::Artist => "Go to the artist",
            MenuItem::Album => "Go to the album",
            MenuItem::Radio => "Start radio",
            MenuItem::Playlist => "Add to a playlist",
            MenuItem::Link => "Copy the link",
            MenuItem::Save => "Save to your library",
            MenuItem::Follow => "Follow",
            MenuItem::CopyTo(Source::Spotify) => "Copy to Spotify",
            MenuItem::CopyTo(Source::YouTube) => "Copy to YouTube Music",
        }
    }
}

/// The song menu: a song and what can be done with it.
pub struct SongMenu {
    pub track: Track,
    pub items: Vec<MenuItem>,
    pub sel: usize,
    /// After "Add to a playlist": the playlists to choose from.
    pub picker: Option<ListPicker>,
    /// The album, playlist or artist the menu is about, when it isn't a song.
    pub thing: Option<Row>,
    /// Whether that is in the library already; None until the service says.
    pub saved: Option<bool>,
}

/// Finding in the list on screen: what's typed, and where the selection was before.
pub struct Find {
    pub query: String,
    pub key: PageKey,
    pub was: usize,
}

/// The words a row can be found by, lowercase.
fn findable(row: &Row) -> Option<String> {
    let s = match row {
        Row::Track(t) => format!("{} {} {}", t.title, t.artist, t.album),
        Row::Collection(c) | Row::PlayContext(c) => format!("{} {}", c.title, c.subtitle),
        Row::Artist(a) => a.name.clone(),
        Row::Category(c) => c.title.clone(),
        Row::Header(_) | Row::Note(_) => return None,
    };
    Some(s.to_lowercase())
}

/// The playlists a song can go into. Row 0 makes a new one; row i + 1 is `lists[i]`.
/// What a click lands on. The screen records these as it draws.
#[derive(Clone, Debug, PartialEq)]
pub enum Hit {
    Tab(Tab),
    /// One of a service's lists: Liked songs, Playlists and so on.
    List(PageKey),
    /// A row of the list on screen.
    Row(usize),
    /// A row in Settings, by its place in `settings::items()`.
    Setting(usize),
    /// The progress bar, from its first column, this wide.
    Seek {
        x: u16,
        w: u16,
    },
    PlayPause,
    Volume,
    /// A menu, picker or help over the screen: clicks outside it close it.
    Overlay,
    /// A row in that menu or picker.
    Choice(usize),
}

/// `c`: the account's Spotify Connect devices, to move playback to one.
pub struct DevicePicker {
    /// None while they load.
    pub list: Option<Vec<Device>>,
    pub sel: usize,
}

pub struct ListPicker {
    /// Each with whether it holds the song already. None while they load.
    pub lists: Option<Vec<(Collection, bool)>>,
    pub sel: usize,
    /// The new playlist's name, while it is typed.
    pub naming: Option<String>,
}

impl SongMenu {
    fn new(track: Track) -> Option<Self> {
        let mut items = Vec::new();
        if !track.artist.is_empty() {
            items.push(MenuItem::Artist);
        }
        if !track.album.is_empty() {
            items.push(MenuItem::Album);
        }
        items.push(MenuItem::Radio);
        items.push(MenuItem::Playlist);
        items.push(MenuItem::Link);
        Some(Self { track, items, sel: 0, picker: None, thing: None, saved: None })
    }

    /// The menu for an album, a playlist or an artist. `other` is the other service, when it's
    /// connected, for copying a list there.
    fn of(row: Row, other: Option<Source>) -> Option<Self> {
        let (source, title, mut items) = match &row {
            Row::Collection(c) => {
                // Your own playlists are in the library already; d deletes them.
                let mut items = if c.mine { vec![] } else { vec![MenuItem::Save] };
                items.extend(other.map(MenuItem::CopyTo));
                (c.source, c.title.clone(), items)
            }
            Row::Artist(a) => (a.source, a.name.clone(), vec![MenuItem::Follow]),
            _ => return None,
        };
        items.push(MenuItem::Link);
        let id = format!("menu:{}", row.link().unwrap_or_default());
        let track = Track { source, title, id, ..Default::default() };
        Some(Self { track, items, sel: 0, picker: None, thing: Some(row), saved: None })
    }

    pub fn label(&self, item: MenuItem) -> &'static str {
        match (item, self.saved) {
            (MenuItem::Save, Some(true)) => "Remove from your library",
            (MenuItem::Follow, Some(true)) => "Stop following",
            _ => item.label(),
        }
    }

    /// What the item leads to, to show beside it.
    pub fn detail(&self, item: MenuItem) -> &str {
        match item {
            MenuItem::Artist => &self.track.artist,
            MenuItem::Album => &self.track.album,
            MenuItem::Radio => "songs like this one",
            MenuItem::Playlist => self.track.source.name(),
            MenuItem::Save | MenuItem::Follow if self.saved.is_none() => "",
            MenuItem::Save | MenuItem::Follow => self.track.source.name(),
            MenuItem::CopyTo(_) => "as a new playlist",
            MenuItem::Link => match self.track.source {
                Source::YouTube => "music.youtube.com",
                Source::Spotify => "open.spotify.com",
            },
        }
    }
}

pub struct App {
    pub cfg: Config,
    pub theme: Theme,
    pub(crate) tx: UnboundedSender<AppMsg>,
    pub(crate) http: reqwest::Client,
    started: Instant,

    pub(crate) yt: Option<Arc<YouTube>>,
    pub(crate) sp: Option<Arc<Spotify>>,
    pub(crate) sp_connecting: bool,
    /// Spotify's own up-next while it runs a list.
    pub(crate) sp_upcoming: Vec<Track>,
    pub(crate) yt_err: Option<PageError>,
    pub(crate) sp_err: Option<PageError>,
    pub(crate) mpv: Option<Mpv>,
    pub(crate) soloist: Option<Soloist>,
    pub(crate) soloist_err: Option<String>,

    pub queue: Queue,
    pub now: Now,
    pub volume: u8,
    pub dead: HashSet<String>,
    fails_in_row: u32,

    pub pages: HashMap<PageKey, Page>,
    pub stack: Vec<PageKey>,
    pub tabs: Vec<Tab>,
    /// The lists last played from, newest first. Home shows them.
    pub recent: Vec<Collection>,
    /// Spotify's mix shelves for Home, once fetched.
    home_mixes: Option<Vec<(String, Vec<Collection>)>>,
    home_loading: bool,
    /// The list each source tab last showed.
    last_list: HashMap<Source, PageKey>,
    /// Where you were inside each place (an open playlist, say), so leaving
    /// with ← → and coming back puts you back there.
    trails: HashMap<PageKey, Vec<PageKey>>,
    /// When each scrolling spot last changed what it shows. See `shown_for`.
    clocks: [(u64, Instant); 3],
    /// The underline under the current tab.
    /// The full-screen now playing view.
    pub full: bool,
    /// The playing song's lyrics, by track id, while now playing shows them.
    pub lyrics: Option<(String, LyricsState)>,
    /// Where the lyrics are on their way to the sung line, and the line fading out.
    pub lyric_motion: crate::ui::LyricMotion,
    pub bars: crate::bars::Bars,
    /// The playing song and whether its service has it liked, once known.
    pub liked: Option<(String, Option<bool>)>,
    pub search: SearchState,
    pub help: bool,
    /// The setup screen, over everything else while it's open.
    pub guide: Option<crate::guide::Guide>,
    /// The song menu, while it is open.
    pub menu: Option<SongMenu>,
    pub devices: Option<DevicePicker>,
    pub(crate) keys: crate::keys::Keys,
    /// Where things were drawn last frame, for the mouse. Topmost last.
    pub hits: std::cell::RefCell<Vec<(Rect, Hit)>>,
    pub find: Option<Find>,
    /// The row `d` was pressed on once, and when: a second press takes it out.
    removing: Option<(PageKey, usize, Instant)>,
    /// The song from last time, shown paused at this point while no player has it yet. Play
    /// loads it and seeks there.
    restored: Option<u64>,
    /// Where to seek once the player says the song is playing.
    seek_on_start: Option<u64>,
    /// When the session was last saved, and what it held then.
    saved: (Instant, u64),
    pub status: Option<Status>,
    /// Rows the list pane showed last frame, for paging keys.
    pub list_h: usize,

    pub picker: Option<Picker>,
    art_url: Option<String>,
    art_img: Option<image::DynamicImage>,
    art: Option<(Rect, Protocol)>,
    /// A colour taken from the cover, for the full-screen view.
    pub art_color: Option<Color>,
    /// Where the cover went last frame.
    pub art_rect: Option<Rect>,
    /// The part of the cover an overlay hid last frame.
    pub art_hidden: Option<Rect>,
    media: Option<Media>,
    pub(crate) discord: Option<crate::discord::Discord>,
    pub(crate) listenbrainz: Option<crate::listenbrainz::ListenBrainz>,
    /// The song being listened to, for ListenBrainz and notifications.
    listen: Option<Listen>,
    /// A newer stable hum, for Settings.
    pub(crate) newer: Option<String>,
    media_force: bool,
    pub quit: bool,

    pub settings: Settings,
    pub soloist_state: SoloistState,
    /// What the terminal said about its background at startup.
    pub auto_light: bool,
    pub(crate) ptx: Option<Events>,
}

/// Bigger covers than the list thumbnails YouTube Music hands out.
pub fn art_url(url: &str) -> String {
    if (url.contains("googleusercontent.com") || url.contains("ggpht.com"))
        && let Some(i) = url.rfind('=')
    {
        return format!("{}=w400-h400-l90-rj", &url[..i]);
    }
    url.to_string()
}

pub fn thousands(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub(crate) fn first_line(e: &anyhow::Error) -> String {
    let s = format!("{e:#}");
    s.lines().next().unwrap_or("").chars().take(200).collect()
}

impl App {
    pub fn new(
        cfg: Config,
        theme: Theme,
        auto_light: bool,
        picker: Option<Picker>,
        tx: UnboundedSender<AppMsg>,
    ) -> Self {
        let volume = cfg.volume.min(100);
        let keys = crate::keys::Keys::new(&cfg.keys);
        let mut app = App {
            cfg,
            theme,
            tx,
            http: reqwest::Client::new(),
            started: Instant::now(),
            yt: None,
            sp: None,
            sp_connecting: false,
            sp_upcoming: Vec::new(),
            yt_err: None,
            sp_err: None,
            mpv: None,
            soloist: None,
            soloist_err: None,
            queue: Queue::new(),
            now: Now {
                source: None,
                state: PlayState::Idle,
                pos_ms: 0,
                pos_at: Instant::now(),
                context: None,
                context_track: None,
            },
            volume,
            dead: HashSet::new(),
            fails_in_row: 0,
            pages: HashMap::new(),
            stack: Vec::new(),
            tabs: Vec::new(),
            recent: Vec::new(),
            home_mixes: None,
            home_loading: false,
            last_list: HashMap::new(),
            trails: HashMap::new(),
            clocks: [(0, Instant::now()); 3],
            full: false,
            lyrics: None,
            lyric_motion: Default::default(),
            bars: crate::bars::Bars::new(),
            liked: None,
            search: SearchState { query: String::new(), editing: false, seq: 0, results: HashMap::new(), pending: 0 },
            help: false,
            guide: None,
            menu: None,
            find: None,
            removing: None,
            hits: Default::default(),
            keys,
            devices: None,
            restored: None,
            seek_on_start: None,
            saved: (Instant::now(), 0),
            status: None,
            list_h: 10,
            picker,
            art_url: None,
            art_img: None,
            art: None,
            art_color: None,
            art_rect: None,
            art_hidden: None,
            media: None,
            discord: None,
            // Tests never send listens.
            listenbrainz: crate::listenbrainz::load_token()
                .filter(|_| !cfg!(test))
                .map(|t| crate::listenbrainz::ListenBrainz::start(reqwest::Client::new(), t)),
            listen: None,
            newer: None,
            media_force: false,
            quit: false,
            settings: Settings::default(),
            soloist_state: SoloistState::Off,
            auto_light,
            ptx: None,
        };
        app.build_tabs();
        app
    }

    /// Start players, media keys and the first page loads. Needs the tokio runtime.
    pub fn start(&mut self) {
        let (ptx, mut prx) = mpsc::unbounded_channel::<PlayerEvent>();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            while let Some(e) = prx.recv().await {
                if tx.send(AppMsg::Player(e)).is_err() {
                    break;
                }
            }
        });

        self.ptx = Some(ptx);
        self.connect_sources();
        self.check_updates();
        self.start_mpv();
        self.start_soloist();
        if let Some(p) = self.keys.problems.first().cloned() {
            self.say(Kind::Warn, p);
        }

        let (mtx, mut mrx) = mpsc::unbounded_channel::<MediaControlEvent>();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            while let Some(e) = mrx.recv().await {
                if tx.send(AppMsg::Media(e)).is_err() {
                    break;
                }
            }
        });
        self.media = Media::new(mtx);

        self.recent = crate::recent::load();
        if let Some(s) = crate::session::load() {
            self.restore(s);
        }
        self.open_root(PageKey::Home);
        if self.needs_setup() {
            self.open_guide();
        }
        for src in [Source::YouTube, Source::Spotify] {
            if self.client(src).is_some() {
                for key in library_keys(src) {
                    if !self.pages.get(&key).is_some_and(|p| p.loading || p.loaded) {
                        self.load(key);
                    }
                }
            }
        }
        if self.sp.is_some() && self.soloist_state == SoloistState::NotInstalled {
            self.say(Kind::Warn, "Spotify playback needs Soloist. Install it in Settings.");
        }
    }

    pub(crate) fn connect_sources(&mut self) {
        let fresh = Config::load().unwrap_or_default();
        self.cfg.youtube.cookies = fresh.youtube.cookies;

        self.yt = None;
        self.yt_err = None;
        if self.cfg.youtube.enabled {
            match YouTube::new(&self.cfg.cookies_path()) {
                Ok(y) if y.is_signed_in() => {
                    let yt = Arc::new(y);
                    // Google ends a session after about two hours unless a browser renews it, and
                    // mpv and yt-dlp play from the cookie file without hum noticing. So the
                    // sign-in renews every hour while hum runs. Stops when this client goes.
                    if !cfg!(test) && tokio::runtime::Handle::try_current().is_ok() {
                        let weak = Arc::downgrade(&yt);
                        tokio::spawn(async move {
                            loop {
                                tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
                                let Some(yt) = weak.upgrade() else { break };
                                yt.renew().await;
                            }
                        });
                    }
                    self.yt = Some(yt);
                }
                Ok(_) => {
                    self.yt_err = Some(PageError {
                        title: "Your YouTube cookies are signed out.".into(),
                        command: Some("hum login youtube".into()),
                    })
                }
                Err(_) => {
                    self.yt_err = Some(PageError {
                        title: "YouTube Music isn't connected yet.".into(),
                        command: Some("hum login youtube".into()),
                    })
                }
            }
        }
        self.sp_err = None;
        let signed_in = self.cfg.spotify.enabled && crate::spotify::session::signed_in();
        if !signed_in {
            self.sp = None;
        }
        if self.cfg.spotify.enabled && (self.sp.is_none() && !self.sp_connecting) {
            if signed_in {
                // Connecting takes a moment; Spotify pages show as loading
                // meanwhile and fill in when it's done.
                self.sp_connecting = true;
                let tx = self.tx.clone();
                tokio::spawn(async move {
                    let r = Spotify::connect().await.map(Arc::new).map_err(|e| first_line(&e));
                    let _ = tx.send(AppMsg::SpotifyConnected(r));
                });
            } else {
                self.sp_err = Some(PageError {
                    title: "Spotify isn't connected yet. Sign in under Settings.".into(),
                    command: Some("hum login spotify".into()),
                })
            }
        }
    }

    fn client(&self, src: Source) -> Option<Client> {
        match src {
            Source::YouTube => self.yt.clone().map(Client::Yt),
            Source::Spotify => self.sp.clone().map(Client::Sp),
        }
    }

    fn client_err(&self, src: Source) -> PageError {
        let e = match src {
            Source::YouTube => self.yt_err.clone(),
            Source::Spotify => self.sp_err.clone(),
        };
        e.unwrap_or(PageError { title: format!("{} is turned off in the config.", src.name()), command: None })
    }

    pub(crate) fn build_tabs(&mut self) {
        let mut tabs = vec![Tab::Home, Tab::Queue, Tab::Search];
        for (src, on) in [(Source::YouTube, self.cfg.youtube.enabled), (Source::Spotify, self.cfg.spotify.enabled)] {
            if on {
                tabs.push(Tab::Source(src));
            }
        }
        tabs.push(Tab::Settings);
        self.tabs = tabs;
    }

    /// How long `slot` has shown `what`, for scrolling text that doesn't fit.
    /// None when scrolling is off. Slots: 0 now playing, 1 the selected row,
    /// 2 the next song.
    pub fn shown_for(&mut self, slot: usize, what: &impl std::hash::Hash) -> Option<Duration> {
        use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
        let h = BuildHasherDefault::<DefaultHasher>::default().hash_one(what);
        let c = &mut self.clocks[slot];
        if c.0 != h {
            *c = (h, Instant::now());
        }
        self.cfg.scroll_text.then(|| c.1.elapsed())
    }

    pub fn tab(&self) -> Tab {
        Tab::of(self.root_key())
    }

    fn open_tab(&mut self, tab: Tab) {
        let key = match tab {
            Tab::Home => PageKey::Home,
            Tab::Queue => PageKey::Queue,
            Tab::Search => PageKey::Search,
            Tab::Settings => PageKey::Settings,
            Tab::Source(s) => self.last_list.get(&s).cloned().unwrap_or(PageKey::Liked(s)),
        };
        if key != *self.root_key() || self.stack.len() > 1 {
            self.open_root(key);
        }
        if tab == Tab::Search && self.search.seq == 0 {
            self.search.editing = true;
        }
    }

    fn step_tab(&mut self, delta: isize) {
        let n = self.tabs.len() as isize;
        let cur = self.tabs.iter().position(|t| *t == self.tab()).unwrap_or(0) as isize;
        self.open_tab(self.tabs[(cur + delta).rem_euclid(n) as usize]);
    }

    /// ← →: walk along the tabs, stepping through a source's lists
    /// (Liked songs, Playlists, Albums) on the way.
    fn step_place(&mut self, delta: isize) {
        if let Tab::Source(src) = self.tab() {
            let keys = library_keys(src);
            let cur = keys.iter().position(|k| k == self.root_key()).unwrap_or(0) as isize;
            let to = cur + delta;
            if (0..keys.len() as isize).contains(&to) {
                self.arrive(keys[to as usize].clone());
                return;
            }
        }
        let n = self.tabs.len() as isize;
        let cur = self.tabs.iter().position(|t| *t == self.tab()).unwrap_or(0) as isize;
        let to = cur + delta;
        if !(0..n).contains(&to) {
            return;
        }
        match self.tabs[to as usize] {
            // Coming from the right, land on the last list.
            Tab::Source(s) if delta < 0 => self.arrive(library_keys(s).pop().unwrap_or(PageKey::Liked(s))),
            Tab::Source(s) => self.arrive(library_keys(s).remove(0)),
            // Passing through Search mustn't grab the arrows for typing.
            Tab::Home => self.arrive(PageKey::Home),
            Tab::Queue => self.arrive(PageKey::Queue),
            Tab::Search => self.arrive(PageKey::Search),
            Tab::Settings => self.arrive(PageKey::Settings),
        }
    }

    /// ← and → land on a place itself, never inside a playlist or album left open there, so
    /// walking along never drops you into a submenu. The row you had opened stays chosen, so
    /// Enter goes straight back in. Tab and the number keys still return to where you were.
    fn arrive(&mut self, key: PageKey) {
        self.trails.remove(&key);
        self.open_root(key);
    }

    /// The cover at the size the layout wants, made once per size.
    pub fn art_at(&mut self, r: Rect) -> Option<&Protocol> {
        let fresh = self.art.as_ref().is_none_or(|(at, _)| at.width != r.width || at.height != r.height);
        if fresh {
            let (img, picker) = (self.art_img.as_ref()?, self.picker.as_ref()?);
            let size = ratatui::layout::Size::new(r.width, r.height);
            let p = picker.new_protocol(img.clone(), size, ratatui_image::Resize::Fit(None)).ok()?;
            self.art = Some((r, p));
        }
        self.art.as_ref().map(|(_, p)| p)
    }

    /// The cell that sends the cover to the terminal, if the part an overlay hid last frame
    /// shows again this frame.
    ///
    /// Sixel and iTerm2 covers live in their first cell and the rest are skipped, so once
    /// they're on screen ratatui never redraws the cells under them. When an overlay that hid
    /// part of the cover closes or shrinks, those cells keep the overlay until the cover is
    /// sent again.
    pub fn cover_to_resend(&self, area: Rect) -> Option<(Position, Cell)> {
        let hid = self.art_hidden?;
        if crate::ui::overlay_area(self, area).is_some_and(|o| o.intersection(hid) == hid) {
            return None;
        }
        let r = self.art_rect?;
        let (_, p) = self.art.as_ref().filter(|(at, _)| at.as_size() == r.as_size())?;
        let mut buf = Buffer::empty(r);
        ratatui::widgets::Widget::render(ratatui_image::Image::new(p), r, &mut buf);
        Some((r.as_position(), buf[r.as_position()].clone()))
    }

    /// Cell width / height, to keep covers square.
    pub fn cell_aspect(&self) -> f32 {
        match &self.picker {
            Some(p) => {
                let fs = p.font_size();
                fs.width.max(1) as f32 / fs.height.max(1) as f32
            }
            None => 0.5,
        }
    }

    // ------------------------------------------------------------ status --

    pub fn say(&mut self, kind: Kind, text: impl Into<String>) {
        let secs = match kind {
            Kind::Info | Kind::Ok => 4,
            Kind::Warn => 8,
            Kind::Error => 12,
        };
        self.status = Some(Status { kind, text: text.into(), until: Instant::now() + Duration::from_secs(secs) });
    }

    pub fn spinner(&self) -> char {
        const F: [char; 10] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
        F[(self.started.elapsed().as_millis() / 80) as usize % F.len()]
    }

    // ------------------------------------------------------------- pages --

    pub fn current_key(&self) -> &PageKey {
        self.stack.last().unwrap_or(&PageKey::Queue)
    }

    pub fn root_key(&self) -> &PageKey {
        self.stack.first().unwrap_or(&PageKey::Queue)
    }

    pub fn page(&self) -> Option<&Page> {
        self.pages.get(self.current_key())
    }

    fn page_mut(&mut self) -> Option<&mut Page> {
        let key = self.current_key().clone();
        self.pages.get_mut(&key)
    }

    fn title_for(key: &PageKey) -> String {
        match key {
            PageKey::Home => "Home".into(),
            PageKey::Queue => "Queue".into(),
            PageKey::Search => "Search".into(),
            PageKey::ForYou(s) => format!("{} · Made For You", s.name()),
            PageKey::Liked(s) => format!("{} · Liked songs", s.name()),
            PageKey::Playlists(s) => format!("{} · Playlists", s.name()),
            PageKey::Albums(s) => format!("{} · Albums", s.name()),
            PageKey::Browse(s) => format!("{} · Browse", s.name()),
            PageKey::Category(..) | PageKey::Collection(..) | PageKey::Artist(..) => String::new(),
            PageKey::Settings => "Settings".into(),
        }
    }

    /// For `hum __snapshot`: a page that is already loaded.
    pub(crate) fn demo_page(&mut self, key: PageKey, rows: Vec<Row>) {
        let mut p = Page::new(Self::title_for(&key));
        p.rows = rows;
        p.loaded = true;
        self.pages.insert(key, p);
    }

    pub(crate) fn demo_home(&mut self, recent: Vec<Collection>, mixes: Vec<(String, Vec<Collection>)>) {
        self.recent = recent;
        self.home_mixes = Some(mixes);
    }

    #[cfg(test)]
    pub(crate) fn demo_cover(&mut self, img: image::DynamicImage) {
        self.art_img = Some(img);
        self.art = None;
    }

    pub(crate) fn demo_open(&mut self, key: PageKey, sel: usize) {
        self.open_root(key.clone());
        if let Some(p) = self.pages.get_mut(&key) {
            p.sel = sel;
        }
    }

    fn ensure_page(&mut self, key: &PageKey) {
        if !self.pages.contains_key(key) {
            self.pages.insert(key.clone(), Page::new(Self::title_for(key)));
        }
    }

    pub(crate) fn open_root(&mut self, key: PageKey) {
        if let Some(src) = key.source() {
            self.last_list.insert(src, key.clone());
        }
        // Picking the place you're already in takes you to its top.
        if self.stack.first() == Some(&key) {
            self.trails.remove(&key);
        } else if self.stack.len() > 1 {
            self.trails.insert(self.stack[0].clone(), self.stack.clone());
        } else if let Some(root) = self.stack.first() {
            self.trails.remove(root);
        }
        if let Some(trail) = self.trails.remove(&key).filter(|t| t.iter().all(|k| self.pages.contains_key(k))) {
            self.stack = trail;
            return;
        }
        self.stack = vec![key.clone()];
        self.ensure_page(&key);
        match &key {
            PageKey::Queue => self.sync_queue_page(),
            PageKey::Home => self.load_home(),
            PageKey::Search => self.rebuild_search_rows(),
            PageKey::Settings => {
                self.pages.get_mut(&key).unwrap().loaded = true;
                self.settings_opened();
            }
            _ => {
                let p = &self.pages[&key];
                if !p.loaded && !p.loading {
                    self.load(key);
                }
            }
        }
    }

    /// Home: what you last played from, then Spotify's top mix shelves. The first part is local
    /// and shows at once; Spotify's part fills in when it arrives.
    fn load_home(&mut self) {
        self.ensure_page(&PageKey::Home);
        if self.home_mixes.is_none()
            && !self.home_loading
            && let Some(sp) = self.sp.clone()
        {
            self.home_loading = true;
            let tx = self.tx.clone();
            tokio::spawn(async move {
                let r = sp.made_for_you().await.map_err(|e| first_line(&e));
                let _ = tx.send(AppMsg::HomeMixes(r));
            });
        }
        self.rebuild_home();
    }

    fn rebuild_home(&mut self) {
        // Keep the cursor on the same list when rows move under it.
        let was = self.pages.get(&PageKey::Home).and_then(|p| match p.selected() {
            Some(Row::Collection(c)) => Some((c.source, c.id.clone())),
            _ => None,
        });
        let mut rows = Vec::new();
        if !self.recent.is_empty() {
            rows.push(Row::Header("Jump back in".into()));
            rows.extend(self.recent.iter().cloned().map(Row::Collection));
        }
        // The first two shelves hold the DJ, the Daily Mixes, Discover Weekly and Release Radar.
        for (title, lists) in self.home_mixes.iter().flatten().take(2) {
            if !rows.is_empty() {
                rows.push(Row::Note(String::new()));
            }
            rows.push(Row::Header(format!("Spotify · {title}")));
            rows.extend(lists.iter().cloned().map(Row::Collection));
        }
        let loading = self.home_loading || (self.sp_connecting && self.home_mixes.is_none());
        if rows.is_empty() && !loading {
            rows.push(Row::Note("Play a playlist, an album, a mix or the DJ, and it shows up here.".into()));
        }
        let Some(page) = self.pages.get_mut(&PageKey::Home) else { return };
        page.rows = rows;
        page.loading = loading && page.rows.is_empty();
        page.loaded = true;
        let found = was.and_then(|(src, id)| {
            page.rows.iter().position(|r| matches!(r, Row::Collection(c) if c.source == src && c.id == id))
        });
        match found {
            Some(i) => page.sel = i,
            None => page.sel = page.first_selectable(),
        }
    }

    /// Remember the list a song or a whole list was played from, for Home.
    fn played_from_page(&mut self) {
        if !matches!(self.current_key(), PageKey::Collection(..)) {
            return;
        }
        let Some(c) = self.page().and_then(|p| p.collection.clone()) else { return };
        crate::recent::add(&mut self.recent, c);
        if !cfg!(test) {
            crate::recent::save(&self.recent);
        }
        if self.pages.contains_key(&PageKey::Home) {
            self.rebuild_home();
        }
    }

    fn open_collection(&mut self, c: Collection) {
        let key = PageKey::Collection(c.source, c.id.clone());
        let page = self.pages.entry(key.clone()).or_insert_with(|| Page::new(c.title.clone()));
        page.collection = Some(c);
        let need = !page.loaded && !page.loading;
        self.stack.push(key.clone());
        if need {
            self.load(key);
        }
    }

    fn open_category(&mut self, c: Category) {
        let key = PageKey::Category(c.source, c.id.clone());
        let page = self.pages.entry(key.clone()).or_insert_with(|| Page::new(c.title.clone()));
        let need = !page.loaded && !page.loading;
        self.stack.push(key.clone());
        if need {
            self.load(key);
        }
    }

    fn open_artist(&mut self, a: Artist) {
        let key = PageKey::Artist(a.source, a.id.clone());
        let page = self.pages.entry(key.clone()).or_insert_with(|| Page::new(a.name.clone()));
        let need = !page.loaded && !page.loading;
        self.stack.push(key.clone());
        if need {
            self.load(key);
        }
    }

    /// Opens what a song menu chose, on top of the place you're in. Settings has no songs, so
    /// from there it opens over Home.
    fn go(&mut self, item: MenuItem, links: SongLinks) {
        let what = match item {
            MenuItem::Artist => "who made this song",
            _ => "which album this song is on",
        };
        if *self.root_key() == PageKey::Settings {
            self.open_root(PageKey::Home);
        }
        match (item, links.artist, links.album) {
            (MenuItem::Artist, Some(a), _) => self.open_artist(a),
            (MenuItem::Album, _, Some(c)) => self.open_collection(c),
            _ => {
                self.say(Kind::Warn, format!("The service didn't say {what}"));
                return;
            }
        }
        self.full = false;
    }

    /// The song `m` is about: the selected one in a list, or the playing one in now playing.
    fn menu_song(&self) -> Option<Track> {
        if self.full {
            return self.current_track().filter(|_| self.now.state != PlayState::Idle).cloned();
        }
        match self.page().and_then(|p| p.selected()) {
            Some(Row::Track(t)) => Some(t.clone()),
            _ => None,
        }
    }

    fn choose(&mut self) {
        if self.menu.as_ref().is_some_and(|m| m.picker.is_some()) {
            self.pick_playlist();
            return;
        }
        if self.menu.as_ref().is_some_and(|m| m.items.get(m.sel) == Some(&MenuItem::Playlist)) {
            self.open_picker();
            return;
        }
        let Some(m) = self.menu.take() else { return };
        let Some(&item) = m.items.get(m.sel) else { return };
        if let Some(row) = m.thing {
            match item {
                MenuItem::Save | MenuItem::Follow => self.set_in_library(row, !m.saved.unwrap_or(false)),
                MenuItem::CopyTo(to) => {
                    if let Row::Collection(c) = row {
                        self.copy_to(c, to);
                    }
                }
                _ => self.copy_link(&row),
            }
            return;
        }
        if item == MenuItem::Radio {
            self.fetch_radio(m.track);
            return;
        }
        if item == MenuItem::Link {
            self.copy_link(&Row::Track(m.track));
            return;
        }
        let links = SongLinks::of(&m.track);
        let known = match item {
            MenuItem::Artist => links.artist.is_some(),
            _ => links.album.is_some(),
        };
        if known {
            self.go(item, links);
            return;
        }
        let Some(client) = self.client(m.track.source) else {
            self.say(Kind::Warn, format!("{} isn't connected", m.track.source.name()));
            return;
        };
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let r = client.links(&m.track.id).await.map_err(|e| first_line(&e));
            let _ = tx.send(AppMsg::Links(item, r));
        });
    }

    /// `m` on an album, a playlist or an artist.
    fn open_thing_menu(&mut self) {
        let Some(row) = self.page().and_then(|p| p.selected()).cloned() else { return };
        let src = match &row {
            Row::Collection(c) => c.source,
            Row::Artist(a) => a.source,
            _ => return,
        };
        let other = [Source::YouTube, Source::Spotify]
            .into_iter()
            .find(|s| *s != src && self.client(*s).is_some())
            .filter(|_| matches!(row, Row::Collection(_)));
        let Some(m) = SongMenu::of(row.clone(), other) else { return };
        let id = m.track.id.clone();
        self.menu = Some(m);
        if let Some(client) = self.client(src)
            && self
                .menu
                .as_ref()
                .is_some_and(|m| m.items.iter().any(|i| matches!(i, MenuItem::Save | MenuItem::Follow)))
        {
            let tx = self.tx.clone();
            tokio::spawn(async move {
                let r = client.in_library(&row).await.map_err(|e| first_line(&e));
                let _ = tx.send(AppMsg::InLibrary(id, r));
            });
        }
    }

    fn set_in_library(&mut self, row: Row, on: bool) {
        let src = match &row {
            Row::Collection(c) => c.source,
            Row::Artist(a) => a.source,
            _ => return,
        };
        let Some(client) = self.client(src) else {
            self.say(Kind::Warn, format!("{} isn't connected", src.name()));
            return;
        };
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let r = client.set_in_library(&row, on).await.map_err(|e| first_line(&e));
            let _ = tx.send(AppMsg::InLibrarySet(row, on, r));
        });
    }

    fn on_library_set(&mut self, row: Row, on: bool, r: Result<(), String>) {
        if let Err(e) = r {
            self.say(Kind::Error, e);
            return;
        }
        let text = match (&row, on) {
            (Row::Artist(a), true) => format!("Following {}", a.name),
            (Row::Artist(a), false) => format!("Stopped following {}", a.name),
            (Row::Collection(c), true) => format!("Saved {} to your library", c.title),
            (Row::Collection(c), false) => format!("Took {} out of your library", c.title),
            _ => return,
        };
        self.say(Kind::Info, text);
        if let Row::Collection(c) = row {
            let key = match c.kind {
                CollectionKind::Album => PageKey::Albums(c.source),
                CollectionKind::Playlist => PageKey::Playlists(c.source),
            };
            if self.pages.contains_key(&key) {
                self.load(key);
            }
        }
    }

    fn copy_to(&mut self, c: Collection, to: Source) {
        let (Some(from), Some(dest)) = (self.client(c.source), self.client(to)) else {
            self.say(Kind::Warn, format!("{} isn't connected", to.name()));
            return;
        };
        self.say(Kind::Info, format!("Copying {} to {}", c.title, to.name()));
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let r = copy_list(from, dest, &c, &tx).await.map(|(_, n, total)| (n, total)).map_err(|e| first_line(&e));
            let _ = tx.send(AppMsg::Copied(c.title, to, r));
        });
    }

    fn fetch_radio(&mut self, seed: Track) {
        let Some(client) = self.client(seed.source) else {
            self.say(Kind::Warn, format!("{} isn't connected", seed.source.name()));
            return;
        };
        self.say(Kind::Info, format!("Starting radio from {}…", seed.title));
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let r = client.radio(&seed.id).await.map_err(|e| first_line(&e));
            let _ = tx.send(AppMsg::Radio(seed, r));
        });
    }

    /// The radio becomes the queue, the song it came from first. A song already playing keeps
    /// playing; any other starts.
    fn start_radio(&mut self, seed: Track, mut tracks: Vec<Track>) {
        tracks.retain(|t| t.id != seed.id);
        if tracks.is_empty() {
            self.say(Kind::Warn, format!("{} has no radio for this song", seed.source.name()));
            return;
        }
        let n = tracks.len();
        let playing = self.now.context.is_none()
            && self.now.state != PlayState::Idle
            && self.queue.current().is_some_and(|t| t.id == seed.id);
        tracks.insert(0, seed.clone());
        self.queue.replace(tracks, 0);
        if playing {
            self.sync_queue_page();
        } else {
            self.fails_in_row = 0;
            self.play_current();
        }
        self.say(Kind::Ok, format!("Radio from {}: {} songs", seed.title, thousands(n)));
    }

    fn open_picker(&mut self) {
        let Some(m) = &self.menu else { return };
        let (src, id) = (m.track.source, m.track.id.clone());
        let Some(client) = self.client(src) else {
            self.menu = None;
            self.say(Kind::Warn, format!("{} isn't connected", src.name()));
            return;
        };
        if let Some(m) = &mut self.menu {
            m.picker = Some(ListPicker { lists: None, sel: 0, naming: None });
        }
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let r = client.own_playlists(&id).await.map_err(|e| first_line(&e));
            let _ = tx.send(AppMsg::OwnPlaylists(id, r));
        });
    }

    /// Enter in the picker: name a new playlist, make it, or add to the chosen one.
    fn pick_playlist(&mut self) {
        let Some(m) = &mut self.menu else { return };
        let Some(p) = &mut m.picker else { return };
        let track = m.track.clone();
        let task = match (&p.naming, p.sel) {
            (Some(name), _) => {
                let name = name.trim().to_string();
                if name.is_empty() {
                    return;
                }
                let list = Collection {
                    source: track.source,
                    kind: CollectionKind::Playlist,
                    id: String::new(),
                    title: name,
                    subtitle: String::new(),
                    artist: None,
                    art: None,
                    spotify_uri: None,
                    mine: true,
                };
                (list, true)
            }
            (None, 0) => {
                if p.lists.is_some() {
                    p.naming = Some(String::new());
                }
                return;
            }
            (None, i) => match p.lists.as_ref().and_then(|l| l.get(i - 1)) {
                Some((list, true)) => {
                    let text = format!("{} is in {} already", track.title, list.title);
                    self.menu = None;
                    self.say(Kind::Info, text);
                    return;
                }
                Some((list, false)) => (list.clone(), false),
                None => return,
            },
        };
        self.menu = None;
        let Some(client) = self.client(track.source) else { return };
        let (list, made) = task;
        self.say(Kind::Info, format!("Adding {} to {}…", track.title, list.title));
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let (list, r) = if made {
                match client.new_playlist(&list.title, &track.id).await {
                    Ok(l) => (l, Ok(true)),
                    Err(e) => (list, Err(first_line(&e))),
                }
            } else {
                let r = client.add_to_playlist(&list.id, &track.id).await.map_err(|e| first_line(&e));
                (list, r)
            };
            let _ = tx.send(AppMsg::AddedTo { song: track.title, list, made, r });
        });
    }

    fn on_added(&mut self, song: String, list: Collection, made: bool, r: Result<bool, String>) {
        match r {
            Ok(true) => {
                let key = PageKey::Collection(list.source, list.id.clone());
                if self.stack.contains(&key) {
                    self.load(key);
                } else {
                    self.pages.remove(&key);
                }
                let lists = PageKey::Playlists(list.source);
                if made && self.pages.contains_key(&lists) {
                    self.load(lists);
                }
                let what = if made { "the new playlist " } else { "" };
                self.say(Kind::Ok, format!("Added {song} to {what}{}", list.title));
            }
            Ok(false) => self.say(Kind::Info, format!("{song} is in {} already", list.title)),
            Err(e) => self.say(Kind::Error, e),
        }
    }

    fn picker_key(&mut self, k: KeyEvent) {
        let Some(p) = self.menu.as_mut().and_then(|m| m.picker.as_mut()) else { return };
        if let Some(name) = &mut p.naming {
            match k.code {
                KeyCode::Enter => self.pick_playlist(),
                KeyCode::Esc => p.naming = None,
                KeyCode::Backspace => {
                    name.pop();
                }
                KeyCode::Char(c) if !k.modifiers.contains(KeyModifiers::CONTROL) => name.push(c),
                _ => {}
            }
            return;
        }
        let rows = p.lists.as_ref().map_or(1, |l| l.len() + 1);
        match k.code {
            KeyCode::Char('j') | KeyCode::Down => p.sel = (p.sel + 1).min(rows - 1),
            KeyCode::Char('k') | KeyCode::Up => p.sel = p.sel.saturating_sub(1),
            KeyCode::Char('g') | KeyCode::Home => p.sel = 0,
            KeyCode::Char('G') | KeyCode::End => p.sel = rows - 1,
            KeyCode::Enter => self.pick_playlist(),
            KeyCode::Esc => {
                if let Some(m) = &mut self.menu {
                    m.picker = None;
                }
            }
            KeyCode::Char('q') => self.quit = true,
            _ => {}
        }
    }

    fn menu_key(&mut self, k: KeyEvent) {
        if self.menu.as_ref().is_some_and(|m| m.picker.is_some()) {
            self.picker_key(k);
            return;
        }
        let Some(m) = &mut self.menu else { return };
        match k.code {
            KeyCode::Char('j') | KeyCode::Down => m.sel = (m.sel + 1).min(m.items.len() - 1),
            KeyCode::Char('k') | KeyCode::Up => m.sel = m.sel.saturating_sub(1),
            KeyCode::Enter => self.choose(),
            KeyCode::Esc | KeyCode::Char('m') => self.menu = None,
            KeyCode::Char('q') => self.quit = true,
            _ => {}
        }
    }

    fn load(&mut self, key: PageKey) {
        self.ensure_page(&key);
        let Some(src) = key.source() else { return };
        let client = self.client(src);
        let err = self.client_err(src);
        let connecting = src == Source::Spotify && self.sp_connecting;
        let page = self.pages.get_mut(&key).unwrap();
        let Some(client) = client else {
            if connecting {
                page.loading = true;
                page.error = None;
                return;
            }
            page.error = Some(err);
            page.loading = false;
            page.loaded = true;
            page.rows.clear();
            return;
        };
        page.loading = true;
        page.error = None;
        let coll = page.collection.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let r = fetch(&key, client, coll).await;
            let _ = tx.send(AppMsg::Loaded(key, r));
        });
    }

    fn on_loaded(&mut self, key: PageKey, r: Result<(Vec<Row>, Option<String>), PageError>) {
        let Some(page) = self.pages.get_mut(&key) else { return };
        page.loading = false;
        page.loaded = true;
        match r {
            Ok((rows, title)) => {
                if let Some(t) = title.filter(|t| !t.is_empty()) {
                    page.title = t;
                }
                page.error = None;
                page.rows = rows;
                page.fix_sel();
                if page.sel == 0 {
                    page.sel = page.first_selectable();
                }
            }
            Err(e) => {
                page.error = Some(e);
                page.rows.clear();
            }
        }
    }

    /// Forget a service's pages and load its library again.
    pub(crate) fn refresh_source(&mut self, src: Source) {
        self.pages.retain(|k, _| k.source() != Some(src));
        if self.stack.iter().any(|k| k.source() == Some(src)) {
            let root = self.root_key().clone();
            self.stack.truncate(1);
            self.ensure_page(&root);
        }
        if self.client(src).is_some() || (src == Source::Spotify && self.sp_connecting) {
            for key in library_keys(src) {
                self.load(key);
            }
        }
    }

    /// Looks up the YouTube Music songs that can come next, so they start without a wait.
    fn look_ahead(&self) {
        let Some(m) = &self.mpv else { return };
        if !matches!(self.now.state, PlayState::Playing | PlayState::Loading) || self.now.context.is_some() {
            return;
        }
        for t in self.queue.coming() {
            if t.source == Source::YouTube && !self.dead.contains(&t.id) {
                m.look_ahead(&t.id);
            }
        }
    }

    pub fn sync_queue_page(&mut self) {
        self.look_ahead();
        self.ensure_page(&PageKey::Queue);
        let rows: Vec<Row> = match &self.now.context {
            // Spotify runs the list: show what it plays, read-only.
            Some(ctx) => {
                let _ = ctx;
                let mut rows = vec![Row::Header("Now playing".into())];
                rows.extend(self.now.context_track.iter().cloned().map(Row::Track));
                if !self.sp_upcoming.is_empty() {
                    rows.push(Row::Note(String::new()));
                    rows.push(Row::Header("Up next".into()));
                    rows.extend(self.sp_upcoming.iter().cloned().map(Row::Track));
                }
                rows
            }
            None => self.queue.tracks.iter().cloned().map(Row::Track).collect(),
        };
        let page = self.pages.get_mut(&PageKey::Queue).unwrap();
        page.rows = rows;
        page.loaded = true;
        page.fix_sel();
    }

    // ------------------------------------------------------------ search --

    fn run_search(&mut self) {
        let q = self.search.query.trim().to_string();
        self.search.editing = false;
        if q.is_empty() {
            return;
        }
        self.search.seq += 1;
        self.search.results.clear();
        self.search.pending = 0;
        let seq = self.search.seq;
        for src in [Source::YouTube, Source::Spotify] {
            if let Some(client) = self.client(src) {
                self.search.pending += 1;
                let tx = self.tx.clone();
                let q = q.clone();
                tokio::spawn(async move {
                    let r = client.search(&q).await.map_err(|e| first_line(&e));
                    let _ = tx.send(AppMsg::Search(seq, src, r));
                });
            }
        }
        if self.search.pending == 0 {
            self.say(Kind::Warn, "Nothing to search yet. Run `hum login youtube` or `hum login spotify`.");
        }
        self.ensure_page(&PageKey::Search);
        let page = self.pages.get_mut(&PageKey::Search).unwrap();
        page.loading = self.search.pending > 0;
        page.sel = 0;
        page.offset = 0;
        self.rebuild_search_rows();
    }

    fn on_search(&mut self, seq: u64, src: Source, r: Result<(Vec<Track>, Vec<Collection>), String>) {
        if seq != self.search.seq {
            return;
        }
        self.search.pending = self.search.pending.saturating_sub(1);
        match r {
            Ok(res) => {
                self.search.results.insert(src, res);
            }
            Err(e) => self.say(Kind::Error, format!("{} search failed: {e}", src.name())),
        }
        if let Some(p) = self.pages.get_mut(&PageKey::Search) {
            p.loading = self.search.pending > 0;
        }
        self.rebuild_search_rows();
    }

    pub(crate) fn rebuild_search_rows(&mut self) {
        self.ensure_page(&PageKey::Search);
        let empty = (Vec::new(), Vec::new());
        let mut yt = self.search.results.get(&Source::YouTube).unwrap_or(&empty).clone();
        let mut sp = self.search.results.get(&Source::Spotify).unwrap_or(&empty).clone();
        // What both services found shows once, from the one Settings prefers.
        match self.cfg.search_prefer.as_str() {
            "spotify" => drop_found_in(&mut yt, &sp),
            "youtube" => drop_found_in(&mut sp, &yt),
            _ => {}
        }
        let tracks = interleave(&yt.0, &sp.0);
        let albums = interleave(&yt.1, &sp.1);
        let mut rows = Vec::new();
        if !tracks.is_empty() {
            rows.push(Row::Header("SONGS".into()));
            rows.extend(tracks.into_iter().map(Row::Track));
        }
        if !albums.is_empty() {
            if !rows.is_empty() {
                rows.push(Row::Note(String::new()));
            }
            rows.push(Row::Header("ALBUMS".into()));
            rows.extend(albums.into_iter().map(Row::Collection));
        }
        let done = self.search.pending == 0 && self.search.seq > 0;
        if rows.is_empty() && done && !self.search.results.is_empty() {
            rows.push(Row::Note(format!("Nothing found for “{}”.", self.search.query.trim())));
        }
        let page = self.pages.get_mut(&PageKey::Search).unwrap();
        page.rows = rows;
        page.loaded = true;
        page.fix_sel();
    }

    // ---------------------------------------------------------- playback --

    pub fn current_track(&self) -> Option<&Track> {
        if self.now.context.is_some() { self.now.context_track.as_ref() } else { self.queue.current() }
    }

    /// Whether the playing song is liked, when that's known.
    pub fn is_liked(&self) -> bool {
        let id = self.current_track().map(|t| t.id.as_str());
        self.liked.as_ref().is_some_and(|(l, known)| Some(l.as_str()) == id && *known == Some(true))
    }

    fn fetch_liked(&mut self, t: &Track) {
        self.liked = Some((t.id.clone(), None));
        let Some(client) = self.client(t.source) else { return };
        let (id, tx) = (t.id.clone(), self.tx.clone());
        tokio::spawn(async move {
            let r = client.is_liked(&id).await.map_err(|e| first_line(&e));
            let _ = tx.send(AppMsg::Liked(id, r));
        });
    }

    /// Like the playing song on its service, or take the like back. Shown at once, undone if
    /// the service says no.
    fn toggle_like(&mut self) {
        let Some(t) = self.current_track().filter(|_| self.now.state != PlayState::Idle).cloned() else {
            self.say(Kind::Info, "Nothing playing to like.");
            return;
        };
        let Some(client) = self.client(t.source) else {
            self.say(Kind::Warn, format!("Sign in to {} to like songs.", t.source.name()));
            return;
        };
        let like = !self.is_liked();
        self.liked = Some((t.id.clone(), Some(like)));
        let (id, tx) = (t.id.clone(), self.tx.clone());
        tokio::spawn(async move {
            let r = client.set_liked(&id, like).await.map_err(|e| first_line(&e));
            let _ = tx.send(AppMsg::LikeSent(id, like, r));
        });
    }

    fn fetch_lyrics(&mut self, t: &Track) {
        let Some(client) = self.client(t.source) else {
            self.lyrics = Some((t.id.clone(), LyricsState::None));
            return;
        };
        self.lyrics = Some((t.id.clone(), LyricsState::Loading));
        let (id, tx) = (t.id.clone(), self.tx.clone());
        let lrclib = self.cfg.lrclib.then(|| (self.http.clone(), t.clone()));
        tokio::spawn(async move {
            let mut r = client.lyrics(&id).await.map_err(|e| first_line(&e));
            // Without timing from the service, LRCLIB may have it.
            let timed = matches!(&r, Ok(Some(l)) if l.synced);
            if let Some((http, t)) = lrclib.filter(|_| !timed)
                && let Ok(Some(found)) = crate::lrclib::timed(&http, &t).await
            {
                r = Ok(Some(found));
            }
            let _ = tx.send(AppMsg::Lyrics(id, r));
        });
    }

    pub fn position(&self) -> u64 {
        let pos = if self.now.state == PlayState::Playing {
            self.now.pos_ms + self.now.pos_at.elapsed().as_millis() as u64
        } else {
            self.now.pos_ms
        };
        match self.current_track().and_then(|t| t.duration_ms) {
            Some(d) => pos.min(d),
            None => pos,
        }
    }

    pub(crate) fn set_pos(&mut self, ms: u64) {
        self.now.pos_ms = ms;
        self.now.pos_at = Instant::now();
    }

    /// Silence whichever engine isn't `keep`.
    fn quiet_others(&mut self, keep: Option<Source>) {
        if keep != Some(Source::YouTube)
            && let Some(m) = &self.mpv
        {
            m.stop();
        }
        if keep != Some(Source::Spotify)
            && self.now.source == Some(Source::Spotify)
            && let Some(s) = &self.soloist
        {
            s.pause();
        }
    }

    fn leave_context(&mut self) {
        if self.now.context.take().is_some() {
            self.now.context_track = None;
            self.sp_upcoming.clear();
            self.sync_queue_page();
            if let Some(s) = &self.soloist {
                s.shuffle(false);
                s.repeat(Repeat::Off);
            }
        }
    }

    /// Asks, in the background, whether a newer hum is out.
    pub(crate) fn check_updates(&self) {
        if !self.cfg.check_updates || cfg!(test) {
            return;
        }
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let newer = crate::update::newer().await;
            let _ = tx.send(AppMsg::Newer(newer));
        });
    }

    /// Carries out a command from outside and says what's playing after it.
    pub(crate) fn on_control(&mut self, cmd: &str) -> serde_json::Value {
        match cmd {
            "play" if self.now.state != PlayState::Playing => self.toggle(),
            "pause" => self.pause(),
            "toggle" => self.toggle(),
            "next" => self.next(),
            "prev" => self.prev(),
            "play" | "status" => {}
            _ => return serde_json::json!({ "error": format!("hum doesn't know the command {cmd:?}") }),
        }
        self.state_json()
    }

    /// What's playing, for `hum status`.
    pub(crate) fn state_json(&self) -> serde_json::Value {
        let state = match self.now.state {
            PlayState::Idle => "stopped",
            PlayState::Loading => "loading",
            PlayState::Playing => "playing",
            PlayState::Paused => "paused",
        };
        let mut v = serde_json::json!({ "state": state });
        if let Some(t) = self.current_track().filter(|_| self.now.state != PlayState::Idle) {
            v["title"] = t.title.clone().into();
            v["artist"] = t.artist.clone().into();
            v["album"] = t.album.clone().into();
            v["source"] = t.source.name().into();
            v["id"] = t.id.clone().into();
            v["position_ms"] = self.position().into();
            if let Some(d) = t.duration_ms {
                v["duration_ms"] = d.into();
            }
        }
        v
    }

    /// Last time's queue, its song paused where it was.
    pub(crate) fn restore(&mut self, s: crate::session::Session) {
        let (shuffle, repeat) = (s.shuffle.unwrap_or(s.queue.shuffle), s.repeat.unwrap_or(s.queue.repeat));
        if let Some(m) = &mut self.media {
            m.set_shuffle(shuffle);
        }
        let Some(t) = s.queue.current().cloned() else {
            self.queue.shuffle = shuffle;
            self.queue.repeat = repeat;
            return;
        };
        self.queue = s.queue;
        self.queue.shuffle = shuffle;
        self.queue.repeat = repeat;
        self.now.source = Some(t.source);
        self.now.state = PlayState::Paused;
        self.set_pos(s.pos_ms);
        self.restored = Some(s.pos_ms);
        self.sync_queue_page();
    }

    /// Saves where you are, every 15 seconds at most and only when it changed, or now.
    pub(crate) fn save_session(&mut self, now: bool) {
        if cfg!(test) || (!now && self.saved.0.elapsed() < Duration::from_secs(15)) {
            return;
        }
        // While Spotify runs a list, its song is what to come back to.
        let single;
        let queue = match &self.now.context_track {
            Some(t) if self.now.context.is_some() => {
                let mut q = Queue::new();
                q.replace(vec![t.clone()], 0);
                single = q;
                &single
            }
            _ => &self.queue,
        };
        let pos = if self.now.state == PlayState::Idle { 0 } else { self.position() };
        let mut h = std::collections::hash_map::DefaultHasher::new();
        let (shuffle, repeat) = (self.queue.shuffle, self.queue.repeat);
        std::hash::Hash::hash(
            &(queue.tracks.len(), queue.current, queue.current().map(|t| &t.id), pos / 1000, shuffle, repeat as u8),
            &mut h,
        );
        let sig = std::hash::Hasher::finish(&h);
        self.saved.0 = Instant::now();
        if sig != self.saved.1 {
            self.saved.1 = sig;
            crate::session::save(queue, pos, shuffle, repeat);
        }
    }

    fn play_current(&mut self) {
        self.restored = None;
        self.seek_on_start = None;
        self.leave_context();
        let Some(t) = self.queue.current().cloned() else {
            self.stop();
            return;
        };
        self.quiet_others(Some(t.source));
        self.set_pos(0);
        self.now.source = Some(t.source);
        self.now.state = PlayState::Loading;
        match t.source {
            Source::YouTube => match &self.mpv {
                Some(m) => m.play(&t.id),
                None => {
                    self.now.state = PlayState::Idle;
                    let why = if self.cfg.youtube.enabled {
                        format!("YouTube Music playback needs mpv. {}.", crate::platform::install_hint("mpv"))
                    } else {
                        "YouTube Music is turned off. Turn it on in Settings to play this.".into()
                    };
                    self.say(Kind::Error, why);
                }
            },
            Source::Spotify => match &self.soloist {
                Some(s) => s.play_track(&t),
                None => {
                    self.now.state = PlayState::Idle;
                    let why = self.soloist_err.clone().unwrap_or_else(|| "Soloist isn't running.".into());
                    self.say(Kind::Error, why);
                }
            },
        }
        self.sync_queue_page();
    }

    fn play_context(&mut self, c: &Collection) {
        let Some(uri) = c.spotify_uri.clone().filter(|_| self.soloist.is_some()) else {
            let why = self.soloist_err.clone().unwrap_or_else(|| "Soloist isn't running.".into());
            self.say(Kind::Error, why);
            return;
        };
        self.quiet_others(Some(Source::Spotify));
        let s = self.soloist.as_ref().unwrap();
        s.shuffle(self.queue.shuffle);
        s.repeat(self.queue.repeat);
        s.play_context(&uri);
        self.now.context = Some(c.title.clone());
        self.now.context_track = None;
        self.now.source = Some(Source::Spotify);
        self.now.state = PlayState::Loading;
        self.set_pos(0);
        self.played_from_page();
    }

    pub(crate) fn stop(&mut self) {
        self.restored = None;
        self.quiet_others(None);
        self.now.state = PlayState::Idle;
        self.now.source = None;
        self.set_pos(0);
    }

    fn toggle(&mut self) {
        match self.now.state {
            PlayState::Playing => self.pause(),
            PlayState::Paused => self.resume(),
            PlayState::Loading => {}
            PlayState::Idle => {
                if self.queue.current().is_none() && !self.queue.tracks.is_empty() {
                    self.queue.jump(0);
                }
                if self.queue.current().is_some() {
                    self.play_current();
                }
            }
        }
    }

    fn pause(&mut self) {
        if self.now.state != PlayState::Playing {
            return;
        }
        let pos = self.position();
        match self.now.source {
            Some(Source::YouTube) => self.mpv.as_ref().map(|m| m.pause(true)),
            Some(Source::Spotify) => self.soloist.as_ref().map(|s| s.pause()),
            None => None,
        };
        self.now.state = PlayState::Paused;
        self.set_pos(pos);
    }

    fn resume(&mut self) {
        if self.now.state != PlayState::Paused {
            return;
        }
        if let Some(pos) = self.restored.take() {
            self.play_current();
            self.seek_on_start = Some(pos).filter(|p| *p > 0);
            return;
        }
        match self.now.source {
            Some(Source::YouTube) => self.mpv.as_ref().map(|m| m.pause(false)),
            Some(Source::Spotify) => self.soloist.as_ref().map(|s| s.resume()),
            None => None,
        };
        self.now.state = PlayState::Playing;
        self.now.pos_at = Instant::now();
    }

    fn next(&mut self) {
        if self.now.context.is_some() {
            if let Some(s) = &self.soloist {
                s.next();
            }
            return;
        }
        if self.queue.advance(false).is_some() {
            self.play_current();
        } else {
            self.say(Kind::Info, "That was the last song in the queue.");
            self.stop();
        }
    }

    fn prev(&mut self) {
        if self.now.context.is_some() {
            if let Some(s) = &self.soloist {
                s.prev();
            }
            return;
        }
        if self.position() > 3000 || self.queue.current == Some(0) && self.queue.repeat == Repeat::Off {
            self.seek_to(0);
        } else if self.queue.back().is_some() {
            self.play_current();
        }
    }

    fn seek_to(&mut self, ms: u64) {
        if matches!(self.now.state, PlayState::Idle | PlayState::Loading) {
            return;
        }
        let ms = match self.current_track().and_then(|t| t.duration_ms) {
            Some(d) => ms.min(d.saturating_sub(1000)),
            None => ms,
        };
        if self.restored.is_some() {
            // No player has the song yet: move where play will start.
            self.restored = Some(ms);
            self.set_pos(ms);
            return;
        }
        match self.now.source {
            Some(Source::YouTube) => self.mpv.as_ref().map(|m| m.seek(ms)),
            Some(Source::Spotify) => self.soloist.as_ref().map(|s| s.seek(ms)),
            None => None,
        };
        self.set_pos(ms);
        self.media_force = true;
    }

    fn seek_by(&mut self, delta: i64) {
        let to = (self.position() as i64 + delta).max(0) as u64;
        self.seek_to(to);
    }

    fn set_volume(&mut self, v: i32) {
        self.volume = v.clamp(0, 100) as u8;
        if let Some(m) = &self.mpv {
            m.volume(self.volume);
        }
        if let Some(s) = &self.soloist {
            s.volume(self.volume);
        }
    }

    fn toggle_shuffle(&mut self) {
        self.queue.toggle_shuffle();
        if self.now.context.is_some()
            && let Some(s) = &self.soloist
        {
            s.shuffle(self.queue.shuffle);
        }
        if let Some(m) = &mut self.media {
            m.set_shuffle(self.queue.shuffle);
        }
        self.sync_queue_page();
        if let Some(c) = self.queue.current
            && let Some(p) = self.pages.get_mut(&PageKey::Queue)
        {
            p.sel = c;
        }
    }

    fn cycle_repeat(&mut self) {
        self.queue.repeat = self.queue.repeat.next();
        if self.now.context.is_some()
            && let Some(s) = &self.soloist
        {
            s.repeat(self.queue.repeat);
        }
    }

    fn on_player(&mut self, e: PlayerEvent) {
        let mine = |s: Source, now: &Now| now.source == Some(s);
        match e {
            PlayerEvent::Loading(s) if mine(s, &self.now) => {
                self.now.state = PlayState::Loading;
            }
            PlayerEvent::Playing(s, pos) if mine(s, &self.now) => {
                self.restored = None;
                self.now.state = PlayState::Playing;
                self.set_pos(pos);
                self.fails_in_row = 0;
                if let Some(at) = self.seek_on_start.take() {
                    self.seek_to(at);
                }
            }
            PlayerEvent::Paused(s, pos) if mine(s, &self.now) => {
                // A restored song isn't in the player yet, whatever the player says.
                if self.now.state != PlayState::Loading && self.restored.is_none() {
                    self.now.state = PlayState::Paused;
                    self.set_pos(pos);
                }
            }
            PlayerEvent::Position(s, pos) if mine(s, &self.now) => {
                if self.now.state != PlayState::Loading && self.restored.is_none() {
                    self.set_pos(pos);
                }
            }
            PlayerEvent::Ended(s) if mine(s, &self.now) && self.now.context.is_none() => {
                if self.queue.advance(true).is_some() {
                    self.play_current();
                } else {
                    self.stop();
                }
            }
            PlayerEvent::Failed(s, why) if mine(s, &self.now) => {
                let title = self.current_track().map(|t| t.title.clone()).unwrap_or_default();
                if let Some(t) = self.queue.current() {
                    self.dead.insert(t.id.clone());
                }
                self.fails_in_row += 1;
                let hint = if s == Source::YouTube && self.fails_in_row >= 2 {
                    format!(" If this keeps happening, {}.", crate::platform::upgrade_hint("yt-dlp"))
                } else {
                    String::new()
                };
                self.say(Kind::Error, format!("Couldn't play {title}: {why}.{hint}"));
                if self.now.context.is_none() && self.fails_in_row < 4 && self.queue.advance(false).is_some() {
                    self.play_current();
                } else {
                    self.stop();
                }
            }
            PlayerEvent::SpotifyUpcoming(up) => {
                self.sp_upcoming = up;
                if self.now.context.is_some() {
                    self.sync_queue_page();
                }
            }
            PlayerEvent::SpotifyTrack(t) => {
                self.restored = None;
                if self.now.context.is_none() {
                    // Started from the Spotify app.
                    if self.now.source == Some(Source::YouTube)
                        && let Some(m) = &self.mpv
                    {
                        m.stop();
                    }
                    self.now.context = Some("Spotify".into());
                    self.now.source = Some(Source::Spotify);
                }
                self.now.context_track = Some(t);
                self.sync_queue_page();
                self.set_pos(0);
            }
            PlayerEvent::Soloist(state) => self.soloist_state = state,
            PlayerEvent::SpotifyReady => {
                self.soloist_state = SoloistState::Ready;
                if self.sp.is_some() {
                    let d = self.cfg.spotify.device_name.clone();
                    self.say(Kind::Ok, format!("Spotify is ready as {d}"));
                }
            }
            PlayerEvent::Notice(kind, text) => {
                if kind == Kind::Error && text.to_lowercase().contains("soloist") {
                    self.soloist_err = Some(text.clone());
                }
                self.say(kind, text)
            }
            _ => {}
        }
    }

    fn on_media(&mut self, e: MediaControlEvent) {
        match e {
            MediaControlEvent::Play => {
                if self.now.state == PlayState::Idle {
                    self.toggle()
                } else {
                    self.resume()
                }
            }
            MediaControlEvent::Pause | MediaControlEvent::Stop => self.pause(),
            MediaControlEvent::Toggle => self.toggle(),
            MediaControlEvent::Next => self.next(),
            MediaControlEvent::Previous => self.prev(),
            MediaControlEvent::Seek(dir) => self.seek_by(if dir == SeekDirection::Forward { 10_000 } else { -10_000 }),
            MediaControlEvent::SeekBy(dir, d) => {
                let ms = d.as_millis() as i64;
                self.seek_by(if dir == SeekDirection::Forward { ms } else { -ms })
            }
            MediaControlEvent::SetPosition(p) => self.seek_to(p.0.as_millis() as u64),
            MediaControlEvent::SetShuffle(on) => {
                if on != self.queue.shuffle {
                    self.toggle_shuffle()
                }
            }
            MediaControlEvent::Quit => self.quit = true,
            _ => {}
        }
    }

    /// Keep the system's Now Playing, Discord and the album art in step. Called once per loop.
    pub fn sync(&mut self) {
        if self.status.as_ref().is_some_and(|s| Instant::now() > s.until) {
            self.status = None;
        }
        self.guide_tick();
        self.save_session(false);
        let track = self.current_track().cloned();
        let playing = self.now.state == PlayState::Playing;
        let pos = self.position();
        if let Some(note) = self.bars.keep(self.cfg.bars && !cfg!(test), playing) {
            self.say(Kind::Warn, note);
        }
        let force = std::mem::take(&mut self.media_force);
        if let Some(m) = &mut self.media {
            let shown = track.as_ref().filter(|_| self.now.state != PlayState::Idle);
            m.update(shown, playing, pos, force);
        }
        if self.cfg.discord && self.discord.is_none() {
            self.discord = crate::discord::Discord::start();
        }
        if let Some(d) = &self.discord {
            if self.cfg.discord {
                d.update(track.as_ref().filter(|_| self.now.state != PlayState::Idle), playing, pos);
            } else {
                d.clear();
            }
        }

        self.follow_listen(track.as_ref().filter(|_| self.now.state != PlayState::Idle), playing, pos);

        if let Some(t) = track.as_ref().filter(|_| self.now.state != PlayState::Idle)
            && self.liked.as_ref().is_none_or(|(id, _)| *id != t.id)
        {
            self.fetch_liked(t);
        }

        // Lyrics are fetched once now playing shows them, for the song that's on.
        if self.cfg.lyrics
            && self.full
            && let Some(t) = track.as_ref().filter(|_| self.now.state != PlayState::Idle)
            && self.lyrics.as_ref().is_none_or(|(id, _)| *id != t.id)
        {
            self.fetch_lyrics(t);
        }

        let want = track.as_ref().and_then(|t| t.art.as_deref()).map(art_url);
        if want != self.art_url {
            self.art_url = want.clone();
            self.art = None;
            self.art_img = None;
            self.art_color = None;
            if let (Some(url), Some(_)) = (want, &self.picker) {
                let http = self.http.clone();
                let tx = self.tx.clone();
                tokio::spawn(async move {
                    let r = fetch_art(&http, &url).await.map_err(|e| first_line(&e));
                    let _ = tx.send(AppMsg::Art(url, r));
                });
            }
        }
    }

    fn follow_listen(&mut self, t: Option<&Track>, playing: bool, pos: u64) {
        let Some(t) = t else {
            self.listen = None;
            return;
        };
        let (started, listened) = Listen::step(&mut self.listen, t, playing, pos, Instant::now());
        if started {
            if self.cfg.notify && !cfg!(test) {
                crate::platform::notify(&t.title, &t.artist);
            }
            if let Some(lb) = &self.listenbrainz {
                lb.playing_now(t);
            }
        }
        if let (Some(at), Some(lb)) = (listened, &self.listenbrainz) {
            lb.listened(t, at);
        }
    }

    // ------------------------------------------------------------ events --

    pub fn handle(&mut self, msg: AppMsg) {
        match msg {
            AppMsg::Input(Event::Key(k)) if k.kind != KeyEventKind::Release => self.on_key(k),
            AppMsg::Input(Event::Mouse(m)) => self.on_mouse(m),
            AppMsg::Input(Event::Paste(s)) if self.settings.edit.is_some() => self.settings_paste(&s),
            AppMsg::Input(Event::Paste(s))
                if self.menu.as_ref().and_then(|m| m.picker.as_ref()).is_some_and(|p| p.naming.is_some()) =>
            {
                if let Some(name) = self.menu.as_mut().and_then(|m| m.picker.as_mut()).and_then(|p| p.naming.as_mut()) {
                    name.push_str(s.lines().next().unwrap_or(""));
                }
            }
            AppMsg::Input(Event::Paste(s)) if self.search.editing => {
                self.search.query.push_str(s.lines().next().unwrap_or(""));
            }
            AppMsg::Input(_) => {}
            AppMsg::Player(e) => self.on_player(e),
            AppMsg::Media(e) => self.on_media(e),
            AppMsg::Loaded(key, r) => self.on_loaded(key, r),
            AppMsg::OwnPlaylists(id, r) => {
                let Some(m) = self.menu.as_mut().filter(|m| m.track.id == id) else { return };
                match (r, &mut m.picker) {
                    (Ok(lists), Some(p)) => p.lists = Some(lists),
                    (Err(e), Some(_)) => {
                        self.menu = None;
                        self.say(Kind::Error, e);
                    }
                    _ => {}
                }
            }
            AppMsg::Control(cmd, reply) => {
                let answer = self.on_control(&cmd);
                let _ = reply.send(answer.to_string());
            }
            AppMsg::AddedTo { song, list, made, r } => self.on_added(song, list, made, r),
            AppMsg::InLibrary(id, r) => {
                if let Some(m) = self.menu.as_mut().filter(|m| m.track.id == id) {
                    // Unknown reads as not saved; choosing then saves, which is harmless.
                    m.saved = Some(r.unwrap_or(false));
                }
            }
            AppMsg::InLibrarySet(row, on, r) => self.on_library_set(row, on, r),
            AppMsg::Copying(title, i, n) => self.say(Kind::Info, format!("Copying {title}: {i} of {n} songs")),
            AppMsg::Copied(title, to, r) => match r {
                Ok((n, total)) => {
                    let text = if n == total {
                        format!("Copied {title} to {}, all {n} songs", to.name())
                    } else {
                        format!("Copied {title} to {}: {n} of {total} songs; the rest weren't found", to.name())
                    };
                    self.say(Kind::Info, text);
                    if self.pages.contains_key(&PageKey::Playlists(to)) {
                        self.load(PageKey::Playlists(to));
                    }
                }
                Err(e) => self.say(Kind::Error, e),
            },
            AppMsg::Radio(seed, r) => match r {
                Ok(tracks) => self.start_radio(seed, tracks),
                Err(e) => self.say(Kind::Error, e),
            },
            AppMsg::Links(item, r) => match r {
                Ok(links) => self.go(item, links),
                Err(e) => self.say(Kind::Error, e),
            },
            AppMsg::Search(seq, src, r) => self.on_search(seq, src, r),
            AppMsg::Removed(key, at, id, r) => match r {
                Ok(said) => {
                    let id_of = |r: &Row| match r {
                        Row::Track(t) => Some(t.id.clone()),
                        Row::Collection(c) => Some(c.id.clone()),
                        _ => None,
                    };
                    if let Some(p) = self.pages.get_mut(&key) {
                        let i = Some(at)
                            .filter(|&i| p.rows.get(i).and_then(id_of).as_deref() == Some(id.as_str()))
                            .or_else(|| p.rows.iter().position(|r| id_of(r).as_deref() == Some(id.as_str())));
                        if let Some(i) = i {
                            p.rows.remove(i);
                            p.sel = p.sel.min(p.rows.len().saturating_sub(1));
                        }
                    }
                    self.say(Kind::Ok, said);
                }
                Err(e) => self.say(Kind::Error, e),
            },
            AppMsg::Devices(r) => match r {
                Ok(list) => {
                    if let Some(d) = &mut self.devices {
                        d.list = Some(list);
                    }
                }
                Err(e) => {
                    self.devices = None;
                    self.say(Kind::Error, e);
                }
            },
            AppMsg::MovedTo(name, r) => match r {
                Ok(()) => self.say(Kind::Ok, format!("Playing on {name}")),
                Err(e) => self.say(Kind::Error, e),
            },
            AppMsg::Enqueue(title, r) => match r {
                Ok(tracks) if !tracks.is_empty() => {
                    let n = tracks.len();
                    for t in tracks {
                        self.queue.add(t);
                    }
                    self.sync_queue_page();
                    self.say(Kind::Ok, format!("Added {} songs from {title} to the queue", thousands(n)));
                }
                Ok(_) => self.say(Kind::Warn, format!("{title} has no songs hum can play")),
                Err(e) => self.say(Kind::Error, e),
            },
            AppMsg::Job(job, r) => self.on_job(job, r),
            AppMsg::KeyCopied(key) => self.key_copied(key),
            AppMsg::SpotifyName(n) => self.settings.spotify_name = Some(n),
            AppMsg::SpotifyCode(code) => self.settings.spotify_code = Some(code),
            AppMsg::SpotifyConnected(r) => {
                self.sp_connecting = false;
                match r {
                    Ok(sp) => self.sp = Some(sp),
                    Err(e) => self.sp_err = Some(PageError { title: e, command: Some("hum login spotify".into()) }),
                }
                self.refresh_source(Source::Spotify);
                if self.pages.contains_key(&PageKey::Home) {
                    self.load_home();
                }
            }
            AppMsg::Liked(id, r) => {
                if let Some((cur, known @ None)) = &mut self.liked
                    && *cur == id
                {
                    *known = r.ok();
                }
            }
            AppMsg::LikeSent(id, like, r) => {
                let source = if id.starts_with("spotify:") { Source::Spotify } else { Source::YouTube };
                match r {
                    Ok(()) if like => self.say(Kind::Ok, format!("Liked on {}", source.name())),
                    Ok(()) => self.say(Kind::Ok, format!("No longer liked on {}", source.name())),
                    Err(e) => {
                        if let Some((cur, known)) = &mut self.liked
                            && *cur == id
                        {
                            *known = Some(!like);
                        }
                        self.say(Kind::Error, format!("{} didn't take the like: {e}", source.name()));
                    }
                }
            }
            AppMsg::Lyrics(id, r) => {
                if self.lyrics.as_ref().is_some_and(|(want, _)| *want == id) {
                    let state = match r {
                        Ok(Some(l)) => LyricsState::Found(l),
                        Ok(None) => LyricsState::None,
                        Err(e) => LyricsState::Failed(e),
                    };
                    self.lyrics = Some((id, state));
                }
            }
            AppMsg::HomeMixes(r) => {
                self.home_mixes = Some(r.unwrap_or_default());
                self.home_loading = false;
                self.rebuild_home();
            }
            AppMsg::StartSoloist => self.start_soloist(),
            AppMsg::StartMpv => self.start_mpv(),
            AppMsg::Newer(v) => self.newer = v,
            AppMsg::Art(url, r) => {
                if Some(&url) == self.art_url.as_ref()
                    && let Ok(img) = r
                {
                    self.art_color = Some(cover_color(&img, self.theme.light));
                    self.art_img = Some(img);
                    self.art = None;
                }
            }
        }
    }

    pub(crate) fn on_key(&mut self, k: KeyEvent) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && k.code == KeyCode::Char('c') {
            self.quit = true;
            return;
        }
        // Words being typed take every key as it is.
        let typing = self.find.is_some()
            || self.search.editing
            || self.settings.edit.is_some()
            || self.menu.as_ref().and_then(|m| m.picker.as_ref()).is_some_and(|p| p.naming.is_some());
        let k = if typing {
            k
        } else {
            match self.keys.translate(k) {
                Some(k) => k,
                None => return,
            }
        };
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        if self.menu.is_some() {
            self.menu_key(k);
            return;
        }
        if self.devices.is_some() {
            self.devices_key(k);
            return;
        }
        if self.find.is_some() {
            self.find_key(k, ctrl);
            return;
        }
        if self.help {
            match k.code {
                KeyCode::Char('q') => self.quit = true,
                KeyCode::Char('?') | KeyCode::Esc | KeyCode::Enter => self.help = false,
                _ => {}
            }
            return;
        }
        if self.guide.is_some() {
            if self.settings.edit.is_some() {
                self.settings_edit_key(k);
            } else {
                self.guide_key(k);
            }
            return;
        }
        if self.full {
            match k.code {
                KeyCode::Esc | KeyCode::Char('v') => self.full = false,
                KeyCode::Char('l') => self.toggle_lyrics(),
                KeyCode::Char('b') => self.toggle_bars(),
                KeyCode::Char('f') => self.toggle_like(),
                _ => {}
            }
            if matches!(
                k.code,
                KeyCode::Esc | KeyCode::Char('v') | KeyCode::Char('l') | KeyCode::Char('b') | KeyCode::Char('f')
            ) {
                return;
            }
        }
        if self.settings.edit.is_some() {
            self.settings_edit_key(k);
            return;
        }
        if self.search.editing {
            match k.code {
                KeyCode::Enter => self.run_search(),
                KeyCode::Esc => {
                    self.search.editing = false;
                    if self.search.query.is_empty() && self.search.seq == 0 {
                        self.back();
                    }
                }
                KeyCode::Backspace if ctrl => self.search.query.clear(),
                KeyCode::Char('u') | KeyCode::Char('w') if ctrl => self.search.query.clear(),
                KeyCode::Backspace => {
                    self.search.query.pop();
                }
                KeyCode::Char(c) if !ctrl => self.search.query.push(c),
                KeyCode::Down => self.search.editing = false,
                KeyCode::Tab | KeyCode::BackTab => {
                    self.search.editing = false;
                    self.step_tab(if k.code == KeyCode::Tab { 1 } else { -1 });
                }
                _ => {}
            }
            return;
        }

        match k.code {
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Char('?') => self.help = true,
            KeyCode::Char(' ') => self.toggle(),
            KeyCode::Char('n') => self.next(),
            KeyCode::Char('p') => self.prev(),
            KeyCode::Char(',') => self.seek_by(-5000),
            KeyCode::Char('.') => self.seek_by(5000),
            KeyCode::Char('-') | KeyCode::Char('_') => self.set_volume(self.volume as i32 - 5),
            KeyCode::Char('=') | KeyCode::Char('+') => self.set_volume(self.volume as i32 + 5),
            KeyCode::Char('s') => {
                self.toggle_shuffle();
                self.say(Kind::Info, if self.queue.shuffle { "Shuffle on" } else { "Shuffle off" });
            }
            KeyCode::Char('r') => {
                self.cycle_repeat();
                let text = match self.queue.repeat {
                    Repeat::Off => "Repeat off",
                    Repeat::All => "Repeating the queue",
                    Repeat::One => "Repeating this song",
                };
                self.say(Kind::Info, text);
            }
            KeyCode::Char('/') => {
                if self.root_key() != &PageKey::Search || self.stack.len() > 1 {
                    self.open_root(PageKey::Search);
                }
                self.full = false;
                self.search.editing = true;
                self.search.query.clear();
            }
            KeyCode::Char('R') => self.reload(),
            KeyCode::Char('f') if ctrl && !self.full => self.open_find(),
            KeyCode::Char('f') => self.toggle_like(),
            KeyCode::Char('b') => {
                self.toggle_bars();
                self.say(Kind::Info, if self.cfg.bars { "Bars on" } else { "Bars off" });
            }
            KeyCode::Char('v') => self.full = true,
            KeyCode::Char('c') => self.open_devices(),
            KeyCode::Char('y') => {
                let row = match self.menu_song() {
                    Some(t) => Some(Row::Track(t)),
                    None if !self.full => self.page().and_then(|p| p.selected()).cloned(),
                    None => None,
                };
                if let Some(row) = row {
                    self.copy_link(&row);
                }
            }
            KeyCode::Char('m') => match self.menu_song() {
                Some(t) => self.menu = SongMenu::new(t),
                None if self.full => self.say(Kind::Info, "Nothing is playing"),
                None => self.open_thing_menu(),
            },
            _ if self.full => {}
            KeyCode::Tab => self.step_tab(1),
            KeyCode::BackTab => self.step_tab(-1),
            KeyCode::Char(c @ '1'..='9') => {
                if let Some(t) = self.tabs.get(c as usize - '1' as usize).copied() {
                    self.open_tab(t);
                }
            }
            _ => self.list_key(k),
        }
    }

    pub(crate) fn on_mouse(&mut self, m: MouseEvent) {
        if !self.cfg.mouse || self.settings.edit.is_some() || self.guide.is_some() {
            return;
        }
        let here = ratatui::layout::Position::new(m.column, m.row);
        let hit = self.hits.borrow().iter().rev().find(|(r, _)| r.contains(here)).cloned();
        let naming = self.menu.as_ref().and_then(|m| m.picker.as_ref()).is_some_and(|p| p.naming.is_some());
        let press = |code| KeyEvent::from(code);
        match m.kind {
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                let up = m.kind == MouseEventKind::ScrollUp;
                let step = press(if up { KeyCode::Up } else { KeyCode::Down });
                if self.help || naming {
                } else if self.menu.is_some() {
                    self.menu_key(step);
                } else if self.devices.is_some() {
                    self.devices_key(step);
                } else if matches!(hit, Some((_, Hit::Volume))) {
                    self.set_volume(self.volume as i32 + if up { 5 } else { -5 });
                } else if self.full {
                } else if self.current_key() == &PageKey::Settings {
                    self.settings_key(step);
                } else {
                    self.with_page(|p| p.move_sel(if up { -1 } else { 1 }));
                }
            }
            MouseEventKind::Down(MouseButton::Left) => self.click(hit.map(|(_, h)| h), m.column),
            _ => {}
        }
    }

    fn click(&mut self, hit: Option<Hit>, col: u16) {
        if self.help {
            self.help = false;
            return;
        }
        if self.menu.is_some() || self.devices.is_some() {
            match hit {
                // Rows are only drawn, and so only hit, while they show.
                Some(Hit::Choice(i)) => {
                    let enter = KeyEvent::from(KeyCode::Enter);
                    if let Some(m) = &mut self.menu {
                        match &mut m.picker {
                            Some(p) => p.sel = i,
                            None => m.sel = i,
                        }
                        self.menu_key(enter);
                    } else if let Some(p) = &mut self.devices {
                        p.sel = i;
                        self.devices_key(enter);
                    }
                }
                Some(Hit::Overlay) => {}
                _ => {
                    self.menu = None;
                    self.devices = None;
                }
            }
            return;
        }
        // A click elsewhere ends finding or typing a search, keeping what's chosen.
        self.find = None;
        self.search.editing = false;
        match hit {
            Some(Hit::Tab(tab)) => self.open_tab(tab),
            Some(Hit::List(key)) => self.arrive(key),
            Some(Hit::Row(i)) => {
                let Some(p) = self.page_mut() else { return };
                if !p.rows.get(i).is_some_and(Row::selectable) {
                    return;
                }
                if p.sel == i {
                    self.activate();
                } else {
                    p.sel = i;
                }
            }
            Some(Hit::Setting(i)) => {
                if self.settings.sel == i {
                    self.settings_key(KeyEvent::from(KeyCode::Enter));
                } else {
                    self.settings.sel = i;
                }
            }
            Some(Hit::Seek { x, w }) => {
                let Some(d) = self.current_track().and_then(|t| t.duration_ms) else { return };
                let at = (col.saturating_sub(x) as f64 + 0.5) / w.max(1) as f64;
                self.seek_to((d as f64 * at.clamp(0.0, 1.0)) as u64);
            }
            Some(Hit::PlayPause) => self.toggle(),
            _ => {}
        }
    }

    fn list_key(&mut self, k: KeyEvent) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let half = (self.list_h / 2).max(1) as isize;
        let is_queue = self.current_key() == &PageKey::Queue;
        if self.current_key() == &PageKey::Settings && self.settings_key(k) {
            return;
        }
        let shift = k.modifiers.contains(KeyModifiers::SHIFT);
        match k.code {
            KeyCode::Up if shift && is_queue => self.shift_selected(true),
            KeyCode::Down if shift && is_queue => self.shift_selected(false),
            KeyCode::Char('j') | KeyCode::Down => self.with_page(|p| p.move_sel(1)),
            KeyCode::Char('k') | KeyCode::Up => {
                let at_top = self.page().is_none_or(|p| p.sel <= p.first_selectable());
                if at_top && self.current_key() == &PageKey::Search {
                    self.search.editing = true;
                } else {
                    self.with_page(|p| p.move_sel(-1))
                }
            }
            KeyCode::Char('d') if ctrl => self.with_page(|p| p.move_sel(half)),
            KeyCode::Char('u') if ctrl => self.with_page(|p| p.move_sel(-half)),
            KeyCode::PageDown => self.with_page(|p| p.move_sel(half * 2)),
            KeyCode::PageUp => self.with_page(|p| p.move_sel(-half * 2)),
            KeyCode::Char('g') | KeyCode::Home => self.with_page(|p| {
                p.sel = p.first_selectable();
            }),
            KeyCode::Char('G') | KeyCode::End => self.with_page(|p| {
                p.sel = p.rows.iter().rposition(Row::selectable).unwrap_or(0);
            }),
            // ← → only ever move between places, at any depth, so they can
            // never get stuck. Enter goes in, esc comes back out.
            KeyCode::Char('l') | KeyCode::Right => self.step_place(1),
            KeyCode::Char('h') | KeyCode::Left => self.step_place(-1),
            KeyCode::Enter => self.activate(),
            KeyCode::Esc | KeyCode::Backspace => self.back(),
            KeyCode::Char('a') => self.add_selected(),
            KeyCode::Char('d') | KeyCode::Delete if is_queue => self.remove_selected(),
            KeyCode::Char('d') | KeyCode::Delete => self.remove_from_list(),
            KeyCode::Char('K') if is_queue => self.shift_selected(true),
            KeyCode::Char('J') if is_queue => self.shift_selected(false),
            _ => {}
        }
    }

    fn open_find(&mut self) {
        let key = self.current_key().clone();
        if matches!(key, PageKey::Settings) {
            return;
        }
        let Some(p) = self.pages.get(&key).filter(|p| !p.rows.is_empty()) else { return };
        self.find = Some(Find { query: String::new(), key, was: p.sel });
    }

    fn find_key(&mut self, k: KeyEvent, ctrl: bool) {
        let Some(f) = self.find.as_mut() else { return };
        match k.code {
            KeyCode::Esc => {
                let (key, was) = (f.key.clone(), f.was);
                self.find = None;
                if let Some(p) = self.pages.get_mut(&key) {
                    p.sel = was.min(p.rows.len().saturating_sub(1));
                }
            }
            KeyCode::Enter => self.find = None,
            KeyCode::Char('f') | KeyCode::Char('n') if ctrl => self.find_step(1),
            KeyCode::Char('p') if ctrl => self.find_step(-1),
            KeyCode::Down => self.find_step(1),
            KeyCode::Up => self.find_step(-1),
            KeyCode::Char('u') | KeyCode::Char('w') if ctrl => {
                f.query.clear();
                self.find_from_start();
            }
            KeyCode::Backspace => {
                f.query.pop();
                self.find_from_start();
            }
            KeyCode::Char(c) if !ctrl => {
                f.query.push(c);
                self.find_from_start();
            }
            _ => {}
        }
    }

    /// The rows matching what's typed, in order. Every word has to match.
    pub fn find_matches(&self) -> Vec<usize> {
        let Some(f) = &self.find else { return Vec::new() };
        let words: Vec<String> = f.query.to_lowercase().split_whitespace().map(str::to_string).collect();
        if words.is_empty() {
            return Vec::new();
        }
        let Some(p) = self.pages.get(&f.key) else { return Vec::new() };
        p.rows
            .iter()
            .enumerate()
            .filter(|(_, r)| findable(r).is_some_and(|s| words.iter().all(|w| s.contains(w.as_str()))))
            .map(|(i, _)| i)
            .collect()
    }

    /// The first match at or after where the find started, going round to the top.
    fn find_from_start(&mut self) {
        let Some(f) = &self.find else { return };
        let (key, was) = (f.key.clone(), f.was);
        let m = self.find_matches();
        let to = m.iter().find(|&&i| i >= was).or(m.first()).copied().unwrap_or(was);
        if let Some(p) = self.pages.get_mut(&key) {
            p.sel = to;
        }
    }

    fn find_step(&mut self, dir: i32) {
        let Some(f) = &self.find else { return };
        let key = f.key.clone();
        let m = self.find_matches();
        let Some(p) = self.pages.get_mut(&key) else { return };
        let to = if dir > 0 {
            m.iter().find(|&&i| i > p.sel).or(m.first())
        } else {
            m.iter().rev().find(|&&i| i < p.sel).or(m.last())
        };
        if let Some(&i) = to {
            p.sel = i;
        }
    }

    fn with_page(&mut self, f: impl FnOnce(&mut Page)) {
        if let Some(p) = self.page_mut() {
            f(p);
        }
    }

    fn back(&mut self) {
        if self.stack.len() > 1 {
            self.stack.pop();
        }
    }

    fn reload(&mut self) {
        let key = self.current_key().clone();
        let page_failed = self.page().is_some_and(|p| p.error.is_some());
        if page_failed || self.yt_err.is_some() || self.sp_err.is_some() {
            self.connect_sources();
        }
        match key {
            PageKey::Queue => {}
            PageKey::Home => {
                self.home_mixes = None;
                self.load_home();
            }
            PageKey::Settings => self.settings_refresh(),
            PageKey::Search => self.run_search(),
            _ => {
                if let Some(src) = key.source() {
                    // Fill the sidebar counts too if this source just connected.
                    for k in library_keys(src) {
                        if k != key && self.pages.get(&k).is_none_or(|p| p.error.is_some()) {
                            self.load(k);
                        }
                    }
                }
                self.load(key);
            }
        }
    }

    fn activate(&mut self) {
        let key = self.current_key().clone();
        if key == PageKey::Search && self.pages.get(&key).is_none_or(|p| p.selected().is_none()) {
            self.search.editing = true;
            return;
        }
        let Some(page) = self.pages.get(&key) else { return };
        let Some(row) = page.selected().cloned() else { return };
        match row {
            Row::Track(t) => {
                // While Spotify runs a list, picking from its up-next plays
                // from there in hum's own queue (the branch below).
                if key == PageKey::Queue && self.now.context.is_none() {
                    self.queue.jump(page.sel);
                    self.play_current();
                    return;
                }
                // Queue the run of songs this one sits in (search keeps songs
                // and albums in separate runs).
                let sel = page.sel;
                let start = page.rows[..sel].iter().rposition(|r| !matches!(r, Row::Track(_))).map_or(0, |i| i + 1);
                let end = page.rows[sel..]
                    .iter()
                    .position(|r| !matches!(r, Row::Track(_)))
                    .map_or(page.rows.len(), |i| sel + i);
                let tracks: Vec<Track> = page.rows[start..end]
                    .iter()
                    .filter_map(|r| if let Row::Track(t) = r { Some(t.clone()) } else { None })
                    .collect();
                let _ = t;
                self.queue.replace(tracks, sel - start);
                self.fails_in_row = 0;
                self.play_current();
                self.played_from_page();
            }
            Row::Collection(c) => self.open_collection(c),
            Row::Artist(a) => self.open_artist(a),
            Row::Category(c) => self.open_category(c),
            Row::PlayContext(c) => self.play_context(&c),
            _ => {}
        }
    }

    fn add_selected(&mut self) {
        let Some(row) = self.page().and_then(|p| p.selected().cloned()) else { return };
        match row {
            Row::Track(t) => {
                let title = t.title.clone();
                self.queue.add(t);
                self.sync_queue_page();
                self.say(Kind::Ok, format!("Added {title} to the queue"));
            }
            Row::Collection(c) => {
                if c.spotify_uri.is_some() {
                    self.say(Kind::Info, "Spotify only plays this playlist as a whole, so it can't join the queue.");
                    return;
                }
                let Some(client) = self.client(c.source) else { return };
                self.say(Kind::Info, format!("Adding {}…", c.title));
                let tx = self.tx.clone();
                tokio::spawn(async move {
                    let r = client.tracks(&c).await.map_err(|e| first_line(&e));
                    let _ = tx.send(AppMsg::Enqueue(c.title.clone(), r));
                });
            }
            Row::PlayContext(c) => {
                let tracks: Vec<Track> = self
                    .page()
                    .map(|p| {
                        p.rows
                            .iter()
                            .filter_map(|r| if let Row::Track(t) = r { Some(t.clone()) } else { None })
                            .collect()
                    })
                    .unwrap_or_default();
                if tracks.is_empty() {
                    self.say(Kind::Info, "Spotify only plays this as a whole, so it can't join the queue.");
                } else {
                    let _ = self.tx.send(AppMsg::Enqueue(c.title.clone(), Ok(tracks)));
                }
            }
            _ => {}
        }
    }

    fn copy_link(&mut self, row: &Row) {
        let Some(link) = row.link() else { return };
        let name = match row {
            Row::Track(t) => t.title.clone(),
            Row::Collection(c) | Row::PlayContext(c) => c.title.clone(),
            Row::Artist(a) => a.name.clone(),
            Row::Category(c) => c.title.clone(),
            _ => String::new(),
        };
        // The test build mustn't touch the clipboard.
        let copied = if cfg!(test) { Ok(()) } else { crate::platform::copy(&link) };
        match copied {
            Ok(()) => self.say(Kind::Ok, format!("Copied the link to {name}")),
            Err(e) => self.say(Kind::Error, format!("Couldn't copy the link: {}", first_line(&e))),
        }
    }

    fn open_devices(&mut self) {
        let Some(sp) = self.sp.clone() else {
            self.say(Kind::Info, "Sign in to Spotify to play on your other devices.");
            return;
        };
        self.devices = Some(DevicePicker { list: None, sel: 0 });
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let _ = tx.send(AppMsg::Devices(sp.devices().await.map_err(|e| first_line(&e))));
        });
    }

    fn devices_key(&mut self, k: KeyEvent) {
        let Some(p) = &mut self.devices else { return };
        let n = p.list.as_ref().map_or(0, Vec::len);
        match k.code {
            KeyCode::Char('j') | KeyCode::Down => p.sel = (p.sel + 1).min(n.saturating_sub(1)),
            KeyCode::Char('k') | KeyCode::Up => p.sel = p.sel.saturating_sub(1),
            KeyCode::Enter => {
                let chosen = p.list.as_ref().and_then(|l| l.get(p.sel).cloned());
                let from = p.list.as_ref().and_then(|l| l.iter().find(|d| d.playing)).map(|d| d.id.clone());
                self.devices = None;
                if let Some(d) = chosen {
                    self.play_on(d, from);
                }
            }
            KeyCode::Esc | KeyCode::Char('c') => self.devices = None,
            KeyCode::Char('q') => self.quit = true,
            _ => {}
        }
    }

    /// This hum is Soloist, which takes over by itself; any other device is asked through Spotify.
    fn play_on(&mut self, d: Device, from: Option<String>) {
        let here = d.name == self.cfg.spotify.device_name;
        if here && let Some(s) = &self.soloist {
            if let Some(m) = &self.mpv {
                m.stop();
            }
            s.activate();
            self.say(Kind::Ok, "Playing here");
            return;
        }
        if d.playing {
            self.say(Kind::Info, format!("{} is playing already", d.name));
            return;
        }
        let Some(sp) = self.sp.clone() else { return };
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let r = sp.play_on(&d.id, from.as_deref()).await.map_err(|e| first_line(&e));
            let _ = tx.send(AppMsg::MovedTo(d.name, r));
        });
    }

    fn shift_selected(&mut self, up: bool) {
        if self.now.context.is_some() {
            self.say(Kind::Info, "Spotify is running this list, so its order can't change here.");
            return;
        }
        let Some(sel) = self.pages.get(&PageKey::Queue).map(|p| p.sel) else { return };
        if let Some(to) = self.queue.shift(sel, up) {
            self.sync_queue_page();
            self.with_page(|p| p.sel = to);
        }
    }

    /// `d` outside the queue: unlike a liked song, take a song out of your own playlist, or
    /// delete your own playlist. Each changes the account, so it takes a second press.
    fn remove_from_list(&mut self) {
        let key = self.current_key().clone();
        let Some(page) = self.pages.get(&key) else { return };
        let sel = page.sel;
        let Some(row) = page.selected().cloned() else { return };
        let list = page.collection.clone().filter(|c| c.mine && c.kind == CollectionKind::Playlist);
        enum Takes {
            Unlike(Track),
            OutOf(Collection, Track, usize),
            Delete(Collection),
        }
        let what = match (&key, row) {
            (PageKey::Liked(_), Row::Track(t)) => Takes::Unlike(t),
            (PageKey::Playlists(_), Row::Collection(c)) if c.mine && c.kind == CollectionKind::Playlist => {
                Takes::Delete(c)
            }
            (_, Row::Track(t)) if list.is_some() => {
                // Which appearance of the song this is, for a playlist that holds it twice.
                let nth = page.rows[..sel].iter().filter(|r| matches!(r, Row::Track(o) if o.id == t.id)).count();
                Takes::OutOf(list.unwrap(), t, nth)
            }
            _ => {
                let d = crate::keys::shown("d");
                self.say(
                    Kind::Info,
                    format!("{d} takes songs out of the queue, your liked songs and your own playlists."),
                );
                return;
            }
        };
        let again = self.removing.take().is_some_and(|(k, s, at)| k == key && s == sel && at.elapsed().as_secs() < 5);
        if !again {
            self.removing = Some((key, sel, Instant::now()));
            let d = crate::keys::shown("d");
            let ask = match &what {
                Takes::Unlike(t) => format!("Press {d} again to unlike {}.", t.title),
                Takes::OutOf(c, t, _) => format!("Press {d} again to take {} out of {}.", t.title, c.title),
                Takes::Delete(c) if c.source == Source::Spotify => {
                    format!("Press {d} again to delete {} from your Spotify library.", c.title)
                }
                Takes::Delete(c) => format!("Press {d} again to delete {} from YouTube Music.", c.title),
            };
            self.say(Kind::Warn, ask);
            return;
        }
        let src = match &what {
            Takes::Unlike(t) | Takes::OutOf(_, t, _) => t.source,
            Takes::Delete(c) => c.source,
        };
        let Some(client) = self.client(src) else { return };
        let tx = self.tx.clone();
        if let Takes::Unlike(t) = &what
            && self.liked.as_ref().is_some_and(|(id, _)| *id == t.id)
        {
            self.liked = Some((t.id.clone(), Some(false)));
        }
        tokio::spawn(async move {
            let (id, r) = match what {
                Takes::Unlike(t) => {
                    let r = client.set_liked(&t.id, false).await.map(|()| format!("Unliked {}", t.title));
                    (t.id, r)
                }
                Takes::OutOf(c, t, nth) => {
                    let r = client.remove_from_playlist(&c.id, &t.id, nth).await;
                    (t.id, r.map(|()| format!("Took {} out of {}", t.title, c.title)))
                }
                Takes::Delete(c) => {
                    let r = client.delete_playlist(&c.id).await.map(|()| format!("Deleted {}", c.title));
                    (c.id, r)
                }
            };
            let _ = tx.send(AppMsg::Removed(key, sel, id, r.map_err(|e| first_line(&e))));
        });
    }

    fn remove_selected(&mut self) {
        if self.now.context.is_some() {
            self.say(Kind::Info, "Spotify is running this list, so its songs can't be removed here.");
            return;
        }
        let Some(sel) = self.pages.get(&PageKey::Queue).map(|p| p.sel) else { return };
        let was_current = self.queue.current == Some(sel);
        if let Some(t) = self.queue.remove(sel) {
            if was_current && self.now.context.is_none() {
                // Keep the next song lined up where the removed one was.
                if sel < self.queue.tracks.len() {
                    self.queue.jump(sel);
                    if self.now.state != PlayState::Idle {
                        self.play_current();
                    }
                } else {
                    self.stop();
                }
            }
            self.sync_queue_page();
            self.say(Kind::Ok, format!("Removed {} from the queue", t.title));
        }
    }
}

fn interleave<T: Clone>(a: &[T], b: &[T]) -> Vec<T> {
    let mut out = Vec::with_capacity(a.len() + b.len());
    for i in 0..a.len().max(b.len()) {
        if let Some(x) = a.get(i) {
            out.push(x.clone());
        }
        if let Some(x) = b.get(i) {
            out.push(x.clone());
        }
    }
    out
}

fn context_rows(c: Collection, why: &str) -> Vec<Row> {
    vec![Row::Note(why.to_string()), Row::Note(String::new()), Row::PlayContext(c)]
}

async fn fetch(
    key: &PageKey,
    client: Client,
    coll: Option<Collection>,
) -> Result<(Vec<Row>, Option<String>), PageError> {
    if let PageKey::Artist(_, id) = key {
        let a = client.artist(id).await.map_err(|e| PageError { title: first_line(&e), command: None })?;
        let name = a.name.clone();
        return Ok((artist_rows(a), Some(name)));
    }
    if let PageKey::Category(_, id) = key {
        let shelves = client.category(id).await.map_err(|e| PageError { title: first_line(&e), command: None })?;
        let mut rows = Vec::new();
        for (title, shelf) in shelves {
            if !rows.is_empty() {
                rows.push(Row::Note(String::new()));
            }
            rows.push(Row::Header(title));
            rows.extend(shelf);
        }
        if rows.is_empty() {
            rows.push(Row::Note("The service has nothing here right now.".into()));
        }
        return Ok((rows, None));
    }
    fetch_rows(key, client, coll).await.map(|rows| (rows, None))
}

/// An artist's songs, then each of the service's shelves under its own heading.
pub(crate) fn artist_rows(a: ArtistPage) -> Vec<Row> {
    let mut rows = Vec::new();
    if !a.songs.is_empty() {
        rows.push(Row::Header("Songs".into()));
        rows.extend(a.songs.into_iter().map(Row::Track));
    }
    if let Some(all) = a.all_songs {
        rows.push(Row::Collection(all));
    }
    for (title, shelf) in a.shelves {
        if !rows.is_empty() {
            rows.push(Row::Note(String::new()));
        }
        rows.push(Row::Header(title));
        rows.extend(shelf);
    }
    if rows.is_empty() {
        rows.push(Row::Note("The service has nothing here for this artist.".into()));
    }
    rows
}

async fn fetch_rows(key: &PageKey, client: Client, coll: Option<Collection>) -> Result<Vec<Row>, PageError> {
    let fail = |e: anyhow::Error| PageError { title: first_line(&e), command: None };
    let tracks_or_note = |t: Vec<Track>, note: &str| {
        if t.is_empty() { vec![Row::Note(note.into())] } else { t.into_iter().map(Row::Track).collect() }
    };
    let colls_or_note = |c: Vec<Collection>, note: &str| {
        if c.is_empty() { vec![Row::Note(note.into())] } else { c.into_iter().map(Row::Collection).collect() }
    };
    match key {
        PageKey::ForYou(src) => {
            let shelves = match &client {
                Client::Sp(sp) => sp.made_for_you().await.map_err(fail)?,
                Client::Yt(yt) => yt.made_for_you().await.map_err(fail)?,
            };
            let mut rows = Vec::new();
            for (title, lists) in shelves {
                if !rows.is_empty() {
                    rows.push(Row::Note(String::new()));
                }
                rows.push(Row::Header(title));
                rows.extend(lists.into_iter().map(Row::Collection));
            }
            let none = format!("{} has nothing made for you yet.", src.name());
            Ok(if rows.is_empty() { vec![Row::Note(none)] } else { rows })
        }
        PageKey::Liked(_) => Ok(tracks_or_note(client.liked().await.map_err(fail)?, "No liked songs yet.")),
        PageKey::Playlists(_) => Ok(colls_or_note(client.playlists().await.map_err(fail)?, "No playlists yet.")),
        PageKey::Albums(_) => Ok(colls_or_note(client.albums().await.map_err(fail)?, "No saved albums yet.")),
        PageKey::Browse(_) => client.browse().await.map_err(fail),
        PageKey::Collection(..) => {
            let Some(c) = coll else { return Ok(Vec::new()) };
            if c.spotify_uri.as_deref() == Some(crate::spotify::DJ) {
                return Ok(context_rows(c, "The DJ picks songs as it goes, with Spotify running the show."));
            }
            if c.spotify_uri.is_some() {
                return Ok(context_rows(c, "This plays as a whole, with Spotify running the track list."));
            }
            let tracks = client.tracks(&c).await.map_err(fail)?;
            if c.source == Source::Spotify && !tracks.is_empty() {
                // Spotify running the whole list brings its transitions
                // (crossfade, Automix) and autoplay when the list ends.
                let kind = match c.kind {
                    CollectionKind::Album => "album",
                    CollectionKind::Playlist => "playlist",
                };
                let mut whole = c.clone();
                whole.spotify_uri = Some(format!("spotify:{kind}:{}", c.id));
                let mut rows = vec![Row::PlayContext(whole), Row::Note(String::new())];
                rows.extend(tracks.into_iter().map(Row::Track));
                return Ok(rows);
            }
            Ok(tracks_or_note(tracks, "This is empty."))
        }
        PageKey::Home
        | PageKey::Queue
        | PageKey::Search
        | PageKey::Settings
        | PageKey::Artist(..)
        | PageKey::Category(..) => Ok(Vec::new()),
    }
}

/// The cover, cropped square. Sized per layout later, in `App::art_at`.
async fn fetch_art(http: &reqwest::Client, url: &str) -> Result<image::DynamicImage> {
    let bytes = http.get(url).send().await?.error_for_status()?.bytes().await?;
    let img = tokio::task::spawn_blocking(move || -> Result<image::DynamicImage> {
        let img = image::load_from_memory(&bytes)?;
        let side = img.width().min(img.height());
        let x = (img.width() - side) / 2;
        let y = (img.height() - side) / 2;
        let sq = img.crop_imm(x, y, side, side);
        Ok(if side > 800 { sq.resize_exact(800, 800, image::imageops::FilterType::Lanczos3) } else { sq })
    })
    .await??;
    Ok(img)
}

/// The most colourful tone of a cover, made readable on the background.
pub fn cover_color(img: &image::DynamicImage, light: bool) -> Color {
    let small = img.thumbnail(32, 32).to_rgb8();
    let (mut r, mut g, mut b, mut wsum) = (0f32, 0f32, 0f32, 0f32);
    for p in small.pixels() {
        let [pr, pg, pb] = p.0.map(|c| c as f32 / 255.0);
        let max = pr.max(pg).max(pb);
        let min = pr.min(pg).min(pb);
        let sat = if max > 0.0 { (max - min) / max } else { 0.0 };
        let w = sat * sat * max + 0.0001;
        r += pr * w;
        g += pg * w;
        b += pb * w;
        wsum += w;
    }
    let (r, g, b) = (r / wsum, g / wsum, b / wsum);
    // Keep the hue, then set saturation and lightness so it reads on the background.
    let (h, sat, l) = rgb_to_hsl(r, g, b);
    let l = if light { l.clamp(0.30, 0.42) } else { l.clamp(0.62, 0.72) };
    let sat = if sat < 0.12 { sat } else { sat.max(0.55) };
    let (r, g, b) = hsl_to_rgb(h, sat, l);
    Color::Rgb((r * 255.0).round() as u8, (g * 255.0).round() as u8, (b * 255.0).round() as u8)
}

fn rgb_to_hsl(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    if max - min < 1e-6 {
        return (0.0, 0.0, l);
    }
    let d = max - min;
    let s = if l > 0.5 { d / (2.0 - max - min) } else { d / (max + min) };
    let h = if max == r {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h / 6.0, s, l)
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (f32, f32, f32) {
    if s == 0.0 {
        return (l, l, l);
    }
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    let f = |mut t: f32| {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    (f(h + 1.0 / 3.0), f(h), f(h - 1.0 / 3.0))
}

/// Run the TUI until the user quits. Takes over the terminal.
pub async fn run(
    cfg: Config,
    theme: Theme,
    auto_light: bool,
    picker: Option<Picker>,
    mut terminal: ratatui::DefaultTerminal,
    tx: UnboundedSender<AppMsg>,
    mut rx: mpsc::UnboundedReceiver<AppMsg>,
) -> Result<()> {
    let _ = config::data_dir();
    let control = crate::platform::ControlListener::bind().await.ok();
    let owns_control = control.is_some();
    let mut app = App::new(cfg, theme, auto_light, picker, tx.clone());
    app.start();
    if let Some(l) = control {
        crate::control::serve(l, tx);
    }
    loop {
        app.sync();
        if let Some((at, cell)) = app.cover_to_resend(terminal.get_frame().area()) {
            use ratatui::backend::Backend;
            terminal.backend_mut().draw(std::iter::once((at.x, at.y, &cell)))?;
        }
        terminal.draw(|f| crate::ui::draw(f, &mut app))?;
        // Scrolling text sets the pace while it moves, so each cell's step lands on a frame.
        let frame = crate::ui::take_next_step().map_or(std::time::Duration::from_millis(100), |d| {
            d.clamp(std::time::Duration::from_millis(4), std::time::Duration::from_millis(100))
        });
        tokio::select! {
            m = rx.recv() => match m {
                Some(m) => app.handle(m),
                None => break,
            },
            _ = tokio::time::sleep(frame) => {}
        }
        while let Ok(m) = rx.try_recv() {
            app.handle(m);
        }
        if app.quit {
            break;
        }
    }
    app.save_session(true);
    if owns_control {
        crate::platform::release_control();
    }
    if app.volume != app.cfg.volume {
        let _ = config::save(&["volume"], app.volume as i64);
    }
    Ok(())
}
