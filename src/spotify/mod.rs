//! Spotify's library, search and Made For You, through Spotify's internal API
//! on a librespot session (see session.rs). Playback goes through Soloist
//! (player/soloist.rs); this module never plays anything.
//!
//! The internal API is what Spotify's own apps use, so it lists everything:
//! Spotify-made playlists included, which the public Web API hides from
//! personal apps. It is undocumented: the Pathfinder query hashes below are
//! retired every few months, and hum then needs an update.

pub mod session;

use crate::model::{
    Artist, ArtistPage, Category, Collection, CollectionKind, LyricLine, Lyrics, Row, SongLinks, Source, Track,
};
use anyhow::{Context, Result, anyhow, bail};
use librespot_core::{Session, SpotifyUri};
use librespot_metadata::{Album, Metadata};
use librespot_protocol::extended_metadata::{BatchedEntityRequest, EntityRequest, ExtensionQuery};
use librespot_protocol::extension_kind::ExtensionKind;
use librespot_protocol::playlist4_external::{
    Add, Delta, Item, ItemAttributes, ListChanges, Op, Rem, SelectedListContent, op,
};
use protobuf::{EnumOrUnknown, Message};
use serde_json::{Value, json};
use std::collections::HashMap;
use tokio::sync::Mutex;

/// Pathfinder persisted queries, newest first. A retired hash answers 412.
const BROWSE_PAGE: &[&str] = &[
    "f5c4e6d668f5716464a231c1cc8b22c1cbf6ad68b09929fd7de813a30581298b",
    "6725ed9af4252225fb94a93debf333e019889f1e2ee732642a3285d0f342ed2d",
];
/// Every category, as Search shows them before anything is typed.
const BROWSE_ALL: &[&str] = &["dbd8b55e09a58afc52eab438bc228ba28fd72ac2f2148c6c26354980e4579001"];
const SEARCH_DESKTOP: &[&str] = &[
    "eef7cc54888d91bdd6802623477873caa3948ae173a0c34fd86827b267e94c03",
    "fcad5a3e0d5af727fb76966f06971c19cfa2275e6ff7671196753e008611873c",
    "3c9d3f60dac5dea3876b6db3f534192b1c1d90032c4233c1bbaba526db41eb31",
    "4801118d4a100f756e833d33984436a3899cff359c532f8fd3aaf174b60b3b49",
];
const MADE_FOR_YOU_PAGE: &str = "spotify:page:0JQ5DAt0tbjZptfcdMSKl3";
const NEW_RELEASES_PAGE: &str = "spotify:page:0JQ5DAqbMKFz6FAsUtgAab";
const CHARTS_PAGE: &str = "spotify:page:0JQ5DAudkNjCgYMM0TZXDw";

/// Spotify's AI DJ: listed on Made For You, playable as a whole.
pub const DJ: &str = "spotify:playlist:37i9dQZF1EYkqdzj48dyYq";

const META_BATCH: usize = 100;

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub id: String,
    pub name: String,
    /// What Spotify calls it: COMPUTER, SMARTPHONE, SPEAKER, TV and so on.
    pub kind: String,
    pub playing: bool,
}

fn devices_from(cluster: &Value) -> Vec<Device> {
    let active = cluster["active_device_id"].as_str().unwrap_or("");
    let mut all: Vec<Device> = cluster["devices"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(id, d)| Device {
            id: id.clone(),
            name: d["name"].as_str().unwrap_or(id).to_string(),
            kind: d["device_type"].as_str().unwrap_or("").to_string(),
            playing: id == active,
        })
        .collect();
    all.sort_by(|a, b| b.playing.cmp(&a.playing).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    all
}

pub struct Spotify {
    session: Mutex<Session>,
}

impl Spotify {
    /// Connects with the stored sign-in.
    pub async fn connect() -> Result<Self> {
        Ok(Self::from_session(session::connect().await?))
    }

    pub fn from_session(s: Session) -> Self {
        Self { session: Mutex::new(s) }
    }

    /// The live session, reconnected if Spotify dropped it.
    async fn s(&self) -> Result<Session> {
        let mut s = self.session.lock().await;
        if s.is_invalid() {
            *s = session::connect().await?;
        }
        Ok(s.clone())
    }

    pub async fn display_name(&self) -> Result<String> {
        let s = self.s().await?;
        let user = s.username();
        let name = s
            .spclient()
            .get_user_profile(&user, Some(0), Some(0))
            .await
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .and_then(|v| v["name"].as_str().map(String::from));
        Ok(name.unwrap_or(user))
    }

    pub async fn liked_songs(&self) -> Result<Vec<Track>> {
        let uris = self.collection("spotify:track:").await?;
        let meta = self.tracks(&uris).await?;
        Ok(uris.iter().filter_map(|u| meta.get(u).cloned()).collect())
    }

    pub async fn albums(&self) -> Result<Vec<Collection>> {
        let uris = self.collection("spotify:album:").await?;
        let meta = self.meta::<Album>(ExtensionKind::ALBUM_V4, &uris).await?;
        Ok(uris.iter().filter_map(|u| meta.get(u)).map(album_row).collect())
    }

    /// Saved items of one kind, newest first. Liked songs and saved albums
    /// share the "collection" set.
    async fn collection(&self, prefix: &str) -> Result<Vec<String>> {
        let s = self.s().await?;
        let (mut token, mut items) = (String::new(), Vec::new());
        // A runaway page token mustn't loop forever.
        for _ in 0..200 {
            let page = s.spclient().get_collection_page("collection", &token, 300).await.map_err(err)?;
            items.extend(page.items.into_iter().filter(|i| !i.is_removed));
            if page.next_page_token.is_empty() {
                break;
            }
            token = page.next_page_token;
        }
        items.sort_by_key(|i| std::cmp::Reverse(i.added_at));
        Ok(items.into_iter().map(|i| i.uri).filter(|u| u.starts_with(prefix)).collect())
    }

    pub async fn playlists(&self) -> Result<Vec<Collection>> {
        let s = self.s().await?;
        let bytes = s.spclient().get_rootlist(0, Some(100_000)).await.map_err(err)?;
        let list = SelectedListContent::parse_from_bytes(&bytes)?;
        let me = s.username();
        let mut out = Vec::new();
        for (i, item) in list.contents.items.iter().enumerate() {
            let uri = item.uri();
            let Some(id) = uri.strip_prefix("spotify:playlist:") else { continue };
            let Some(m) = list.contents.meta_items.get(i) else { continue };
            if m.status_code() >= 400 {
                continue;
            }
            let a = &m.attributes;
            let owner = m.owner_username();
            let mut subtitle =
                if owner == me || owner.is_empty() { "Yours".to_string() } else { format!("by {owner}") };
            if m.has_length() {
                subtitle.push_str(&format!(" • {} songs", m.length()));
            }
            out.push(Collection {
                source: Source::Spotify,
                kind: CollectionKind::Playlist,
                id: id.to_string(),
                title: a.name().to_string(),
                subtitle,
                artist: None,
                art: playlist_cover(a),
                spotify_uri: None,
                mine: owner == me || owner.is_empty() || a.collaborative(),
            });
        }
        Ok(out)
    }

    /// Made For You, as Spotify's own apps show it: titled shelves of playlists.
    pub async fn made_for_you(&self) -> Result<Vec<(String, Vec<Collection>)>> {
        let vars = json!({
            "uri": MADE_FOR_YOU_PAGE,
            "pagePagination": { "offset": 0, "limit": 20 },
            "sectionPagination": { "offset": 0, "limit": 20 },
            "browseEndUserIntegration": "INTEGRATION_WEB_PLAYER",
            "includeEpisodeContentRatingsV2": false,
        });
        let page = self.pathfinder("browsePage", BROWSE_PAGE, vars).await?;
        let browse = &page["data"]["browse"];
        if browse["__typename"] != "BrowseSectionContainer" {
            bail!("Spotify didn't send Made For You ({}). hum may need an update.", browse["__typename"]);
        }
        let mut shelves = Vec::new();
        for sec in browse["sections"]["items"].as_array().into_iter().flatten() {
            let title = sec["data"]["title"]["transformedLabel"]
                .as_str()
                .or(sec["data"]["title"]["text"].as_str())
                .unwrap_or("")
                .to_string();
            let lists: Vec<Collection> = sec["sectionItems"]["items"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|it| &it["content"]["data"])
                .filter(|d| d["__typename"] == "Playlist")
                .filter_map(made_for_you_row)
                .collect();
            if !lists.is_empty() {
                shelves.push((title, lists));
            }
        }
        Ok(shelves)
    }

    /// Browse: Spotify's categories of music, as Search shows them before anything is typed.
    /// Podcasts and audiobooks are left out, and Made For You has its own list.
    pub async fn browse(&self) -> Result<Vec<Row>> {
        let v = self.raw_browse_all().await?;
        let start = &v["data"]["browseStart"];
        if start["__typename"] != "BrowseSectionContainer" {
            bail!("Spotify didn't send its categories ({}). hum may need an update.", start["__typename"]);
        }
        let mut all = start["sections"]["items"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|sec| sec["sectionItems"]["items"].as_array().into_iter().flatten())
            .filter_map(category_of)
            .filter(|c| {
                let talk = ["Podcast", "Audiobook"].iter().any(|w| c.title.contains(w));
                // Spotify's spoken-word categories have their own id prefix.
                !talk && c.id != MADE_FOR_YOU_PAGE && !c.id.starts_with("spotify:page:0JQ5IMC")
            })
            .collect::<Vec<_>>();
        // New releases and the charts first, as YouTube Music's Browse has them.
        all.sort_by_key(|c| [NEW_RELEASES_PAGE, CHARTS_PAGE].iter().position(|p| *p == c.id).unwrap_or(2));
        Ok(all.into_iter().map(Row::Category).collect())
    }

    /// A category's shelves of playlists, albums and smaller categories.
    pub async fn category(&self, uri: &str) -> Result<Vec<(String, Vec<Row>)>> {
        let page = self.raw_browse_page(uri).await?;
        let browse = &page["data"]["browse"];
        if browse["__typename"] != "BrowseSectionContainer" {
            bail!("Spotify didn't send this page ({}). hum may need an update.", browse["__typename"]);
        }
        let mut shelves = Vec::new();
        for sec in browse["sections"]["items"].as_array().into_iter().flatten() {
            let title = sec["data"]["title"]["transformedLabel"]
                .as_str()
                .or(sec["data"]["title"]["text"].as_str())
                .unwrap_or("")
                .to_string();
            let rows: Vec<Row> = sec["sectionItems"]["items"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|it| {
                    let d = &it["content"]["data"];
                    match d["__typename"].as_str()? {
                        "Playlist" => made_for_you_row(d).map(Row::Collection),
                        "Album" => browse_album(d).map(Row::Collection),
                        "BrowseSectionContainer" => category_of(it).map(Row::Category),
                        _ => None,
                    }
                })
                .collect();
            if !title.is_empty() && !rows.is_empty() {
                shelves.push((title, rows));
            }
        }
        Ok(shelves)
    }

    /// The browse start's raw answer.
    pub async fn raw_browse_all(&self) -> Result<Value> {
        let vars = json!({
            "pagePagination": { "offset": 0, "limit": 10 },
            "sectionPagination": { "offset": 0, "limit": 99 },
            "browseEndUserIntegration": "INTEGRATION_WEB_PLAYER",
        });
        self.pathfinder("browseAll", BROWSE_ALL, vars).await
    }

    /// A browse page's raw answer.
    pub async fn raw_browse_page(&self, uri: &str) -> Result<Value> {
        let vars = json!({
            "uri": uri,
            "pagePagination": { "offset": 0, "limit": 20 },
            "sectionPagination": { "offset": 0, "limit": 20 },
            "browseEndUserIntegration": "INTEGRATION_WEB_PLAYER",
            "includeEpisodeContentRatingsV2": false,
        });
        self.pathfinder("browsePage", BROWSE_PAGE, vars).await
    }

    pub async fn collection_tracks(&self, c: &Collection) -> Result<Vec<Track>> {
        let uris: Vec<String> = match c.kind {
            CollectionKind::Album => {
                let uri = format!("spotify:album:{}", c.id);
                let albums = self.meta::<Album>(ExtensionKind::ALBUM_V4, std::slice::from_ref(&uri)).await?;
                let album = albums.get(&uri).context("Spotify didn't send this album")?;
                album.tracks().map(|t| t.to_uri()).collect()
            }
            CollectionKind::Playlist => {
                let (_, uris) = self.playlist_items(&c.id).await?;
                uris.into_iter().filter(|u| u.starts_with("spotify:track:")).collect()
            }
        };
        let meta = self.tracks(&uris).await?;
        Ok(uris.iter().filter_map(|u| meta.get(u).cloned()).collect())
    }

    /// A playlist's revision and every item in it, in order.
    async fn playlist_items(&self, id: &str) -> Result<(Vec<u8>, Vec<String>)> {
        let s = self.s().await?;
        let at = |len: usize| {
            format!("/playlist/v2/playlist/{id}?decorate=revision,attributes,length,owner&from=0&length={len}")
        };
        let get = |path: String| {
            let s = s.clone();
            async move {
                let b = s.spclient().request(&http::Method::GET, &path, None, None).await.map_err(err)?;
                Ok::<_, anyhow::Error>(SelectedListContent::parse_from_bytes(&b)?)
            }
        };
        let total = get(at(1)).await?.length().max(1) as usize;
        let all = get(at(total)).await?;
        Ok((all.revision().to_vec(), all.contents.items.iter().map(|i| i.uri().to_string()).collect()))
    }

    /// The playlists a song can be added to: the account's own and the ones it edits with
    /// others. Whether each holds the song is found when adding.
    pub async fn own_playlists(&self) -> Result<Vec<(Collection, bool)>> {
        Ok(self.playlists().await?.into_iter().filter(|c| c.mine).map(|c| (c, false)).collect())
    }

    /// Adds the song to the end of a playlist. False when the playlist holds it already.
    pub async fn add_to_playlist(&self, id: &str, uri: &str) -> Result<bool> {
        let (revision, items) = self.playlist_items(id).await?;
        if items.iter().any(|u| u == uri) {
            return Ok(false);
        }
        let changes = self.changes(revision, vec![add_op(uri, &self.s().await?.username(), false)]);
        let list = librespot_core::SpotifyId::from_base62(id).map_err(err)?;
        // Sent once: a retry could add the song twice.
        self.s().await?.spclient().post_playlist_changes(&list, &changes).await.map_err(err)?;
        Ok(true)
    }

    /// Adds songs to the end of a playlist in one change.
    pub async fn add_many(&self, id: &str, uris: &[String]) -> Result<()> {
        let (revision, _) = self.playlist_items(id).await?;
        let me = self.s().await?.username();
        let ops = uris.iter().map(|u| add_op(u, &me, false)).collect();
        let list = librespot_core::SpotifyId::from_base62(id).map_err(err)?;
        let changes = self.changes(revision, ops);
        self.s().await?.spclient().post_playlist_changes(&list, &changes).await.map_err(err)?;
        Ok(())
    }

    /// Whether the account follows the artist.
    pub async fn follows(&self, id: &str) -> Result<bool> {
        let s = self.s().await?;
        let found =
            s.spclient().collection_contains("artist", &[&format!("spotify:artist:{id}")]).await.map_err(err)?;
        Ok(found.first().copied().unwrap_or(false))
    }

    pub async fn set_following(&self, id: &str, on: bool) -> Result<()> {
        self.write("artist", &format!("spotify:artist:{id}"), on).await
    }

    /// Whether the album is in the account's library.
    pub async fn album_saved(&self, id: &str) -> Result<bool> {
        let s = self.s().await?;
        let found =
            s.spclient().collection_contains("collection", &[&format!("spotify:album:{id}")]).await.map_err(err)?;
        Ok(found.first().copied().unwrap_or(false))
    }

    /// Saves an album or someone else's playlist to the library, or takes it out.
    pub async fn set_saved(&self, c: &Collection, on: bool) -> Result<()> {
        match c.kind {
            CollectionKind::Album => self.write("collection", &format!("spotify:album:{}", c.id), on).await,
            CollectionKind::Playlist if on => {
                let s = self.s().await?;
                let bytes = s.spclient().get_rootlist(0, Some(1)).await.map_err(err)?;
                let rootlist = SelectedListContent::parse_from_bytes(&bytes)?;
                let save =
                    self.changes(rootlist.revision().to_vec(), vec![save_op(&format!("spotify:playlist:{}", c.id))]);
                s.spclient().post_rootlist_changes(&save).await.map_err(err)?;
                Ok(())
            }
            CollectionKind::Playlist => self.drop_playlist(&c.id).await,
        }
    }

    /// Puts an item in one of the account's collections ("collection" for songs and albums,
    /// "artist" for followed artists), or takes it out.
    async fn write(&self, set: &str, uri: &str, on: bool) -> Result<()> {
        let s = self.s().await?;
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let item = librespot_protocol::collection2v2::CollectionItem {
            uri: uri.to_string(),
            added_at: now as i32,
            is_removed: !on,
            ..Default::default()
        };
        s.spclient().write_collection(set, vec![item]).await.map_err(err)
    }

    /// The account's Spotify Connect devices, the playing one first.
    pub async fn devices(&self) -> Result<Vec<Device>> {
        let s = self.s().await?;
        let mut headers = http::HeaderMap::new();
        headers.insert(http::header::ACCEPT, http::HeaderValue::from_static("application/json"));
        let b = s.spclient().request(&http::Method::GET, "/connect-state/v1/cluster", Some(headers), None).await;
        let v: Value = serde_json::from_slice(&b.map_err(err)?).context("Spotify's list of devices")?;
        Ok(devices_from(&v))
    }

    /// Moves what the account plays to a device, from whichever plays it now.
    pub async fn play_on(&self, to: &str, from: Option<&str>) -> Result<()> {
        let s = self.s().await?;
        s.spclient().transfer(from.unwrap_or(to), to, None).await.map_err(err)?;
        Ok(())
    }

    /// Takes the `nth` (from 0) appearance of a song out of a playlist.
    pub async fn remove_from_playlist(&self, id: &str, uri: &str, nth: usize) -> Result<()> {
        let (revision, items) = self.playlist_items(id).await?;
        let at = items
            .iter()
            .enumerate()
            .filter(|(_, u)| *u == uri)
            .nth(nth)
            .map(|(i, _)| i)
            .context("the song isn't in the playlist any more")?;
        let rem = Op {
            kind: Some(EnumOrUnknown::new(op::Kind::REM)),
            rem: protobuf::MessageField::some(Rem {
                from_index: Some(at as i32),
                length: Some(1),
                items: vec![Item { uri: Some(uri.to_string()), ..Default::default() }],
                ..Default::default()
            }),
            ..Default::default()
        };
        let list = librespot_core::SpotifyId::from_base62(id).map_err(err)?;
        let changes = self.changes(revision, vec![rem]);
        self.s().await?.spclient().post_playlist_changes(&list, &changes).await.map_err(err)?;
        Ok(())
    }

    /// A new playlist holding the song, at the top of the account's playlists.
    pub async fn new_playlist(&self, name: &str, uri: &str) -> Result<Collection> {
        let s = self.s().await?;
        // Spotify picks the playlist's id; the web player asks the same way.
        let body = json!({ "ops": [{
            "kind": op::Kind::UPDATE_LIST_ATTRIBUTES as i32,
            "updateListAttributes": { "newAttributes": { "values": { "name": name } } },
        }] });
        let mut headers = http::HeaderMap::new();
        headers.insert(http::header::CONTENT_TYPE, http::HeaderValue::from_static("application/json"));
        headers.insert(http::header::ACCEPT, http::HeaderValue::from_static("application/json"));
        let bytes = s
            .spclient()
            .request(&http::Method::POST, "/playlist/v2/playlist", Some(headers), Some(&serde_json::to_vec(&body)?))
            .await
            .map_err(err)?;
        let reply: Value = serde_json::from_slice(&bytes).context("Spotify's answer to making a playlist")?;
        let list = reply["uri"].as_str().context("Spotify made no playlist")?.to_string();
        let id = list.strip_prefix("spotify:playlist:").context("Spotify made something that isn't a playlist")?;
        self.add_to_playlist(id, uri).await?;
        let bytes = s.spclient().get_rootlist(0, Some(1)).await.map_err(err)?;
        let rootlist = SelectedListContent::parse_from_bytes(&bytes)?;
        let save = self.changes(rootlist.revision().to_vec(), vec![save_op(&list)]);
        s.spclient().post_rootlist_changes(&save).await.map_err(err)?;
        Ok(Collection {
            source: Source::Spotify,
            kind: CollectionKind::Playlist,
            id: id.to_string(),
            title: name.to_string(),
            subtitle: "Yours".into(),
            artist: None,
            art: None,
            spotify_uri: None,
            mine: true,
        })
    }

    /// Takes a playlist out of the account's playlists, as Remove from Your Library does.
    pub async fn drop_playlist(&self, id: &str) -> Result<()> {
        let s = self.s().await?;
        let bytes = s.spclient().get_rootlist(0, Some(100_000)).await.map_err(err)?;
        let list = SelectedListContent::parse_from_bytes(&bytes)?;
        let uri = format!("spotify:playlist:{id}");
        let Some(i) = list.contents.items.iter().position(|it| it.uri() == uri) else {
            bail!("{uri} isn't in the account's playlists");
        };
        let rem = Op {
            kind: Some(EnumOrUnknown::new(op::Kind::REM)),
            rem: protobuf::MessageField::some(Rem {
                from_index: Some(i as i32),
                length: Some(1),
                items: vec![Item { uri: Some(uri), ..Default::default() }],
                ..Default::default()
            }),
            ..Default::default()
        };
        let changes = self.changes(list.revision().to_vec(), vec![rem]);
        s.spclient().post_rootlist_changes(&changes).await.map_err(err)?;
        Ok(())
    }

    fn changes(&self, base: Vec<u8>, ops: Vec<Op>) -> ListChanges {
        ListChanges {
            base_revision: Some(base),
            deltas: vec![Delta { ops, ..Default::default() }],
            want_resulting_revisions: Some(true),
            ..Default::default()
        }
    }

    pub async fn search(&self, query: &str) -> Result<(Vec<Track>, Vec<Collection>)> {
        let vars = json!({
            "searchTerm": query, "offset": 0, "limit": 10, "numberOfTopResults": 5,
            "includeAudiobooks": false, "includeArtistHasConcertsField": false, "includePreReleases": false,
            "includeLocalConcertsField": false, "includeAuthors": false,
        });
        let res = self.pathfinder("searchDesktop", SEARCH_DESKTOP, vars).await?;
        let s = &res["data"]["searchV2"];
        let pick = |list: &Value, path: &[&str]| -> Vec<String> {
            list["items"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|it| path.iter().fold(it, |v, k| &v[*k])["uri"].as_str().map(String::from))
                .collect()
        };
        let track_uris = pick(&s["tracksV2"], &["item", "data"]);
        let album_uris = pick(&s["albumsV2"], &["data"]);
        let tracks = self.tracks(&track_uris).await?;
        let albums = self.meta::<Album>(ExtensionKind::ALBUM_V4, &album_uris).await?;
        Ok((
            track_uris.iter().filter_map(|u| tracks.get(u).cloned()).collect(),
            album_uris.iter().filter_map(|u| albums.get(u)).map(album_row).collect(),
        ))
    }

    /// An artist's page: top songs where the account is, then albums, singles and related artists.
    pub async fn artist(&self, id: &str) -> Result<ArtistPage> {
        let uri = format!("spotify:artist:{id}");
        let country = self.s().await?.country();
        let found =
            self.meta::<librespot_metadata::Artist>(ExtensionKind::ARTIST_V4, std::slice::from_ref(&uri)).await?;
        let a = found.get(&uri).context("Spotify didn't send this artist")?;
        let mut top = a.top_tracks.for_country(&country);
        if top.is_empty() {
            top = a.top_tracks.first().map(|t| t.tracks.clone()).unwrap_or_default();
        }
        let top: Vec<String> = top.iter().map(|u| u.to_uri()).collect();
        let tracks = self.tracks(&top).await?;
        // Each group is one release in its editions; the first is the one Spotify shows.
        let firsts = |g: &librespot_metadata::artist::AlbumGroups| -> Vec<String> {
            g.iter().filter_map(|e| e.first()).map(|u| u.to_uri()).collect()
        };
        let (albums, singles) = (firsts(&a.albums), firsts(&a.singles));
        let all: Vec<String> = albums.iter().chain(&singles).cloned().collect();
        let meta = self.meta::<Album>(ExtensionKind::ALBUM_V4, &all).await?;
        let rows = |uris: &[String]| -> Vec<Row> {
            uris.iter().filter_map(|u| meta.get(u)).map(|a| Row::Collection(album_row(a))).collect()
        };
        let related: Vec<Row> = a
            .related
            .iter()
            .map(|r| Row::Artist(Artist { source: Source::Spotify, id: r.id.to_id(), name: r.name.clone() }))
            .collect();
        let shelves = [("Albums", rows(&albums)), ("Singles and EPs", rows(&singles)), ("Fans also like", related)]
            .into_iter()
            .filter(|(_, r)| !r.is_empty())
            .map(|(t, r)| (t.to_string(), r))
            .collect();
        Ok(ArtistPage {
            name: a.name.clone(),
            songs: top.iter().filter_map(|u| tracks.get(u).cloned()).collect(),
            all_songs: None,
            shelves,
        })
    }

    /// Songs like this one: the radio playlist Spotify makes from a song.
    pub async fn radio(&self, uri: &str) -> Result<Vec<Track>> {
        let s = self.s().await?;
        let b = s.spclient().get_radio_for_track(&SpotifyUri::from_uri(uri).map_err(err)?).await.map_err(err)?;
        let v: Value = serde_json::from_slice(&b)?;
        let id = v["mediaItems"][0]["uri"]
            .as_str()
            .and_then(|u| u.strip_prefix("spotify:playlist:"))
            .context("Spotify has no radio for this song")?;
        let list = Collection {
            source: Source::Spotify,
            kind: CollectionKind::Playlist,
            id: id.to_string(),
            title: String::new(),
            subtitle: String::new(),
            artist: None,
            art: None,
            spotify_uri: None,
            mine: false,
        };
        self.collection_tracks(&list).await
    }

    /// Where the song's artist and album are, for a song whose list didn't say.
    pub async fn links(&self, uri: &str) -> Result<SongLinks> {
        let t = self.tracks(&[uri.to_string()]).await?;
        Ok(SongLinks::of(t.get(uri).context("Spotify didn't send this song")?))
    }

    async fn tracks(&self, uris: &[String]) -> Result<HashMap<String, Track>> {
        let meta = self.meta::<librespot_metadata::Track>(ExtensionKind::TRACK_V4, uris).await?;
        Ok(meta.iter().map(|(u, t)| (u.clone(), track_row(t))).collect())
    }

    /// Catalogue metadata for many items, a hundred per request.
    async fn meta<T: Metadata>(&self, kind: ExtensionKind, uris: &[String]) -> Result<HashMap<String, T>> {
        let s = self.s().await?;
        let mut out = HashMap::new();
        for batch in uris.chunks(META_BATCH) {
            let req = BatchedEntityRequest {
                entity_request: batch
                    .iter()
                    .map(|u| EntityRequest {
                        entity_uri: u.clone(),
                        query: vec![ExtensionQuery { extension_kind: EnumOrUnknown::new(kind), ..Default::default() }],
                        ..Default::default()
                    })
                    .collect(),
                ..Default::default()
            };
            let resp = s.spclient().get_extended_metadata(req).await.map_err(err)?;
            for arr in resp.extended_metadata {
                for d in arr.extension_data {
                    let (Some(any), Ok(uri)) = (d.extension_data.as_ref(), SpotifyUri::from_uri(&d.entity_uri)) else {
                        continue;
                    };
                    let Ok(msg) = T::Message::parse_from_bytes(&any.value) else { continue };
                    if let Ok(item) = T::parse(&msg, &uri) {
                        out.insert(d.entity_uri.clone(), item);
                    }
                }
            }
        }
        Ok(out)
    }

    /// A Pathfinder query, trying each known hash until one isn't retired.
    /// A track's lyrics, timed per line when Spotify has the timing. None when it has none.
    /// Whether the song is in Liked Songs.
    pub async fn is_liked(&self, uri: &str) -> Result<bool> {
        let s = self.s().await?;
        let found = s.spclient().collection_contains("collection", &[uri]).await.map_err(err)?;
        Ok(found.first().copied().unwrap_or(false))
    }

    /// Add the song to Liked Songs, or take it out, the way the heart in Spotify's apps does.
    pub async fn set_liked(&self, uri: &str, like: bool) -> Result<()> {
        self.write("collection", uri, like).await
    }

    pub async fn lyrics(&self, uri: &str) -> Result<Option<Lyrics>> {
        let s = self.s().await?;
        let id = uri.rsplit(':').next().unwrap_or(uri);
        let path = format!("/color-lyrics/v2/track/{id}?format=json&vocalRemoval=false&market=from_token");
        let mut headers = http::HeaderMap::new();
        headers.insert("app-platform", http::HeaderValue::from_static("WebPlayer"));
        headers.insert(http::header::ACCEPT, http::HeaderValue::from_static("application/json"));
        match s.spclient().request(&http::Method::GET, &path, Some(headers), None).await {
            Ok(b) => Ok(parse_lyrics(&serde_json::from_slice(&b)?)),
            Err(e) if e.kind == librespot_core::error::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(err(e)),
        }
    }

    async fn pathfinder(&self, op: &str, hashes: &[&str], vars: Value) -> Result<Value> {
        let s = self.s().await?;
        let mut last = None;
        for hash in hashes {
            match s.spclient().pathfinder_query(op, hash, vars.clone()).await {
                Ok(v) => return Ok(v),
                Err(e) if e.kind == librespot_core::error::ErrorKind::FailedPrecondition => last = Some(e),
                Err(e) => return Err(err(e)),
            }
        }
        Err(anyhow!(
            "Spotify retired the query hum uses for {op}{}. hum needs an update.",
            last.map(|e| format!(" ({e})")).unwrap_or_default()
        ))
    }
}

fn parse_lyrics(v: &Value) -> Option<Lyrics> {
    let l = v.get("lyrics")?;
    let synced = l["syncType"] == "LINE_SYNCED";
    let lines: Vec<LyricLine> = l["lines"]
        .as_array()?
        .iter()
        .map(|line| LyricLine {
            at_ms: synced.then(|| line["startTimeMs"].as_str().and_then(|t| t.parse().ok())).flatten(),
            // Spotify marks instrumental gaps with a note.
            text: line["words"].as_str().unwrap_or_default().replace('♪', "").trim().to_string(),
        })
        .collect();
    if lines.iter().all(|l| l.text.is_empty()) {
        return None;
    }
    let by = l["providerDisplayName"].as_str().filter(|p| !p.is_empty()).map(String::from);
    Some(Lyrics { lines, synced, by })
}

/// Adds one item, at the end or at the top.
fn add_op(uri: &str, me: &str, first: bool) -> Op {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    Op {
        kind: Some(EnumOrUnknown::new(op::Kind::ADD)),
        add: protobuf::MessageField::some(Add {
            items: vec![Item {
                uri: Some(uri.to_string()),
                attributes: protobuf::MessageField::some(ItemAttributes {
                    added_by: Some(me.to_string()),
                    timestamp: Some(now as i64),
                    ..Default::default()
                }),
                ..Default::default()
            }],
            add_last: Some(!first),
            add_first: Some(first),
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// Puts a playlist first in the account's playlists. Spotify refuses the item attributes a
/// song in a playlist carries here.
fn save_op(uri: &str) -> Op {
    Op {
        kind: Some(EnumOrUnknown::new(op::Kind::ADD)),
        add: protobuf::MessageField::some(Add {
            items: vec![Item { uri: Some(uri.to_string()), ..Default::default() }],
            add_first: Some(true),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn err(e: librespot_core::Error) -> anyhow::Error {
    anyhow!("Spotify: {e}")
}

fn cover_url(imgs: &librespot_metadata::image::Images) -> Option<String> {
    let i = imgs
        .iter()
        .filter(|i| (250..=640).contains(&i.width))
        .min_by_key(|i| i.width)
        .or_else(|| imgs.iter().max_by_key(|i| i.width))?;
    Some(format!("https://i.scdn.co/image/{}", i.id.to_base16()))
}

fn track_row(t: &librespot_metadata::Track) -> Track {
    Track {
        source: Source::Spotify,
        id: t.id.to_uri(),
        title: t.name.clone(),
        artist: t.artists.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", "),
        album: t.album.name.clone(),
        duration_ms: Some(t.duration.max(0) as u64),
        art: cover_url(&t.album.covers),
        artist_id: t.artists.first().map(|a| a.id.to_id()),
        album_id: Some(t.album.id.to_id()),
    }
}

fn album_row(a: &Album) -> Collection {
    let artist = a.artists.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", ");
    let year = a.date.as_utc().year();
    Collection {
        source: Source::Spotify,
        kind: CollectionKind::Album,
        id: a.id.to_id(),
        title: a.name.clone(),
        subtitle: if year > 1 { format!("{artist} • {year}") } else { artist.clone() },
        artist: Some(artist),
        art: cover_url(&a.covers),
        spotify_uri: None,
        mine: false,
    }
}

fn playlist_cover(a: &librespot_protocol::playlist4_external::ListAttributes) -> Option<String> {
    let rank = |n: &str| match n {
        "large" => 0,
        "default" => 1,
        "xlarge" => 2,
        _ => 3,
    };
    if let Some(p) = a.picture_size.iter().min_by_key(|p| rank(p.target_name())) {
        return Some(p.url().to_string());
    }
    let pic = a.picture();
    (!pic.is_empty())
        .then(|| format!("https://i.scdn.co/image/{}", pic.iter().map(|b| format!("{b:02x}")).collect::<String>()))
}

fn category_of(item: &Value) -> Option<Category> {
    let uri = item["uri"].as_str().filter(|u| u.starts_with("spotify:page:"))?;
    let card = &item["content"]["data"]["data"]["cardRepresentation"];
    let title = card["title"]["transformedLabel"].as_str()?;
    Some(Category { source: Source::Spotify, id: uri.to_string(), title: title.to_string() })
}

fn browse_album(d: &Value) -> Option<Collection> {
    let id = d["uri"].as_str()?.strip_prefix("spotify:album:")?;
    let artist = d["artists"]["items"][0]["profile"]["name"].as_str().map(String::from);
    Some(Collection {
        source: Source::Spotify,
        kind: CollectionKind::Album,
        id: id.to_string(),
        title: d["name"].as_str().unwrap_or("Untitled").to_string(),
        subtitle: artist.clone().unwrap_or_default(),
        artist,
        art: d["coverArt"]["sources"][0]["url"].as_str().map(String::from),
        spotify_uri: None,
        mine: false,
    })
}

fn made_for_you_row(d: &Value) -> Option<Collection> {
    let uri = d["uri"].as_str()?;
    let id = uri.strip_prefix("spotify:playlist:")?;
    Some(Collection {
        source: Source::Spotify,
        kind: CollectionKind::Playlist,
        id: id.to_string(),
        title: d["name"].as_str().unwrap_or("Untitled").to_string(),
        subtitle: plain_text(d["description"].as_str().unwrap_or("")),
        artist: None,
        art: d["images"]["items"][0]["sources"][0]["url"].as_str().map(String::from),
        // The DJ has no song list of its own; Soloist plays it as a whole.
        spotify_uri: (uri == DJ).then(|| uri.to_string()),
        mine: false,
    })
}

/// Descriptions link artists as `<a href=…>Name</a>` and escape a few characters.
fn plain_text(html: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#x27;", "'")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn devices_come_from_the_cluster_with_the_playing_one_first() {
        let v = json!({
            "active_device_id": "b",
            "devices": {
                "a": { "name": "Laptop", "device_type": "COMPUTER" },
                "b": { "name": "Phone", "device_type": "SMARTPHONE" },
                "c": { "name": "hum", "device_type": "SPEAKER" },
            },
        });
        let d = devices_from(&v);
        assert_eq!(d.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), ["Phone", "hum", "Laptop"]);
        assert!(d[0].playing && !d[1].playing);
        assert!(devices_from(&json!({})).is_empty());
    }

    #[test]
    fn descriptions_lose_links_and_escapes() {
        assert_eq!(super::plain_text("With <a href=\"spotify:artist:1\">Mili</a> &amp; Kerusu"), "With Mili & Kerusu");
    }

    #[test]
    fn timed_lyrics_keep_their_times() {
        let v = json!({ "lyrics": { "syncType": "LINE_SYNCED", "providerDisplayName": "Musixmatch", "lines": [
            { "startTimeMs": "1000", "words": "one" },
            { "startTimeMs": "4000", "words": "♪" },
            { "startTimeMs": "6000", "words": "two" }
        ] } });
        let l = parse_lyrics(&v).unwrap();
        assert!(l.synced);
        assert_eq!(l.lines[2].at_ms, Some(6000));
        assert_eq!(l.lines[1].text, "");
        assert_eq!(l.line_at(500), None);
        assert_eq!(l.line_at(5000), Some(1));
        assert_eq!(l.line_at(60_000), Some(2));
        assert_eq!(l.by.as_deref(), Some("Musixmatch"));
    }
}
