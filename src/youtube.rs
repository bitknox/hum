//! YouTube Music library and search through the InnerTube API, authenticated
//! with your browser cookies (the same approach ytmusicapi takes).
//!
//! Instead of following exact JSON paths, which Google reshuffles regularly,
//! responses are walked for the two renderers that carry rows:
//! `musicResponsiveListItemRenderer` (song rows) and `musicTwoRowItemRenderer`
//! (playlist and album tiles).

use crate::model::{
    Artist, ArtistPage, Category, Collection, CollectionKind, LyricLine, Lyrics, Row, SongLinks, Source, Track,
    parse_duration,
};
use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use sha1::{Digest, Sha1};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

const ORIGIN: &str = "https://music.youtube.com";
const API: &str = "https://music.youtube.com/youtubei/v1";
const CLIENT_VERSION: &str = "1.20261201.01.00";
pub(crate) const UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36";

// Search filters, from ytmusicapi.
const SEARCH_SONGS: &str = "EgWKAQIIAWoMEA4QChADEAQQCRAF";
const SEARCH_ALBUMS: &str = "EgWKAQIYAWoMEA4QChADEAQQCRAF";

pub struct YouTube {
    http: reqwest::Client,
    /// The youtube.com cookies, kept current as YouTube Music rotates them.
    cookies: std::sync::Mutex<Vec<(String, String)>>,
    cookies_file: std::path::PathBuf,
    sapisid: std::sync::Mutex<Option<String>>,
    /// The last renewal from the sign-in window's profile: when, and whether it worked.
    renewed: tokio::sync::Mutex<Option<(std::time::Instant, bool)>>,
    /// The brand-account channel requests are made as, once known. None is the account's own.
    channel: tokio::sync::OnceCell<Option<String>>,
}

/// One of the channels a Google account can use YouTube Music as.
#[derive(Debug, Clone, PartialEq)]
pub struct Channel {
    pub name: String,
    pub handle: String,
    /// Set for a brand-account channel; the account's own channel has none.
    pub page_id: Option<String>,
    /// The one the browser last picked.
    pub selected: bool,
}

/// YouTube Music turned the sign-in down. hum renews it once and asks again.
#[derive(Debug)]
struct Refused(String);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refused {}

/// The key hum signs requests with, once the cookies hold a whole session. Without the
/// first-party session cookies YouTube Music answers as if signed out (empty library, no error),
/// so they count as signed out.
fn session_key(cookies: &[(String, String)]) -> Option<String> {
    let has = |n: &str| cookies.iter().any(|(k, _)| k == n);
    cookies
        .iter()
        .find(|(k, _)| k == "SAPISID")
        .or_else(|| cookies.iter().find(|(k, _)| k == "__Secure-3PAPISID"))
        .map(|(_, v)| v.clone())
        .filter(|_| has("SAPISID") && (has("SID") || has("__Secure-1PSID")))
}

impl YouTube {
    pub fn new(cookies_file: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(cookies_file)
            .with_context(|| format!("no YouTube cookies at {} (run `hum login youtube`)", cookies_file.display()))?;
        let cookies = parse_netscape_cookies(&text);
        if cookies.is_empty() {
            bail!("no youtube.com cookies in {}", cookies_file.display());
        }
        let sapisid = session_key(&cookies);
        Ok(Self {
            http: reqwest::Client::new(),
            cookies: std::sync::Mutex::new(cookies),
            cookies_file: cookies_file.to_path_buf(),
            sapisid: std::sync::Mutex::new(sapisid),
            renewed: tokio::sync::Mutex::new(None),
            channel: tokio::sync::OnceCell::new(),
        })
    }

    /// Google ends a session after a few hours unless a browser renews it. When the sign-in came
    /// from hum's sign-in window, that window's profile renews it, headless (see signin.rs), and
    /// the fresh cookies go to memory and to the file mpv and yt-dlp read. At most one renewal a
    /// minute, however many requests ask at once. True when the cookies are fresh.
    pub async fn renew(&self) -> bool {
        let from_window = crate::config::Config::load()
            .map(|c| c.youtube.browser.as_deref().is_none_or(|b| b == "window"))
            .unwrap_or(false);
        if cfg!(test) || !from_window {
            return false;
        }
        let asked = std::time::Instant::now();
        let mut last = self.renewed.lock().await;
        if let Some((at, ok)) = *last
            && asked.duration_since(at) < std::time::Duration::from_secs(60)
        {
            return ok;
        }
        let ok = match crate::signin::refresh().await {
            Ok(text) => {
                let cookies = parse_netscape_cookies(&text);
                let key = session_key(&cookies);
                let ok = key.is_some() && crate::config::write_private(&self.cookies_file, text.as_bytes()).is_ok();
                if ok {
                    *self.cookies.lock().unwrap() = cookies;
                    *self.sapisid.lock().unwrap() = key;
                }
                ok
            }
            Err(_) => false,
        };
        *last = Some((std::time::Instant::now(), ok));
        ok
    }

    fn cookie_header(&self) -> String {
        let c = self.cookies.lock().unwrap();
        c.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("; ")
    }

    /// YouTube Music rotates the session cookies (`__Secure-1PSIDTS`, `SIDCC` and others) in its
    /// answers. Keeping the new values, in memory and in the file mpv also reads, keeps the
    /// sign-in alive; the old values soon stop working.
    fn keep_rotated(&self, headers: &reqwest::header::HeaderMap) {
        let fresh: Vec<(String, String)> = headers
            .get_all(reqwest::header::SET_COOKIE)
            .iter()
            .filter_map(|h| h.to_str().ok())
            .filter_map(|h| h.split(';').next()?.split_once('='))
            .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
            .collect();
        let mut changed = Vec::new();
        {
            let mut c = self.cookies.lock().unwrap();
            for (k, v) in fresh {
                if let Some(old) = c.iter_mut().find(|(n, _)| *n == k)
                    && old.1 != v
                    && !v.is_empty()
                {
                    old.1 = v.clone();
                    changed.push((k, v));
                }
            }
        }
        if changed.is_empty() {
            return;
        }
        if let Ok(text) = std::fs::read_to_string(&self.cookies_file) {
            let _ = crate::config::write_private(&self.cookies_file, update_cookie_file(&text, &changed).as_bytes());
        }
    }

    pub fn is_signed_in(&self) -> bool {
        self.sapisid.lock().unwrap().is_some()
    }

    async fn post(&self, endpoint: &str, body: Value, query: &[(&str, &str)]) -> Result<Value> {
        self.post_as(endpoint, body, query, true).await
    }

    /// `account`: the answer only means something signed in, so a signed-out answer is an error.
    /// A turned-down sign-in is renewed once and the request asked again.
    async fn post_as(&self, endpoint: &str, body: Value, query: &[(&str, &str)], account: bool) -> Result<Value> {
        match self.send(endpoint, body.clone(), query, account).await {
            Err(e) if e.is::<Refused>() && self.renew().await => self.send(endpoint, body, query, account).await,
            Err(e) if e.is::<Refused>() => Err(anyhow!("{e} Run `hum login youtube` again.")),
            r => r,
        }
    }

    /// The account's channels, from YouTube Music's Switch account menu.
    pub async fn channels(&self) -> Result<Vec<Channel>> {
        let text = self.raw_get("getAccountSwitcherEndpoint").await?;
        let v: Value = serde_json::from_str(text.trim_start_matches(")]}'"))?;
        Ok(parse_channels(&v))
    }

    /// The brand-account channel to ask as: the one the config names, or else the one the
    /// browser last picked. Asked once; a failure is asked again next time.
    async fn page_id(&self) -> Option<String> {
        if self.sapisid.lock().unwrap().is_none() || cfg!(test) {
            return None;
        }
        let pick = || async {
            let want = crate::config::Config::load().ok().and_then(|c| c.youtube.channel);
            let all = self.channels().await?;
            let chosen = match want {
                Some(h) => all.iter().find(|c| c.handle.eq_ignore_ascii_case(&h)),
                None => all.iter().find(|c| c.selected),
            };
            anyhow::Ok(chosen.and_then(|c| c.page_id.clone()))
        };
        self.channel.get_or_try_init(pick).await.ok().cloned().flatten()
    }

    async fn send(&self, endpoint: &str, mut body: Value, query: &[(&str, &str)], account: bool) -> Result<Value> {
        let user = match self.page_id().await {
            Some(id) => json!({ "onBehalfOfUser": id }),
            None => json!({}),
        };
        body["context"] = json!({
            "client": { "clientName": "WEB_REMIX", "clientVersion": CLIENT_VERSION, "hl": "en" },
            "user": user
        });
        let mut req = self
            .http
            .post(format!("{API}/{endpoint}"))
            .query(&[("prettyPrint", "false")])
            .query(query)
            .header("User-Agent", UA)
            .header("Origin", ORIGIN)
            .header("X-Origin", ORIGIN)
            .header("Referer", format!("{ORIGIN}/"))
            .header("X-Goog-AuthUser", "0")
            .header("Cookie", self.cookie_header())
            .json(&body);
        let key = self.sapisid.lock().unwrap().clone();
        if let Some(sapisid) = &key {
            req = req.header("Authorization", sapisid_hash(sapisid));
        }
        let resp = req.send().await?;
        self.keep_rotated(resp.headers());
        let status = resp.status();
        if !status.is_success() {
            let text = resp.text().await.unwrap_or_default();
            if status.as_u16() == 401 || status.as_u16() == 403 {
                return Err(Refused(format!("YouTube Music rejected the cookies ({status}).")).into());
            }
            bail!("YouTube Music {endpoint}: {status} {}", text.chars().take(200).collect::<String>());
        }
        let v: Value = resp.json().await?;
        // An expired sign-in gets no error: YouTube Music answers as if signed out, with an empty
        // library. Its tracking params still say so.
        if account && key.is_some() && answered_signed_out(&v) {
            return Err(Refused("YouTube Music no longer accepts the sign-in.".into()).into());
        }
        Ok(v)
    }

    /// Browse a page and follow its continuations, collecting everything.
    async fn browse_all(&self, browse_id: &str, max_pages: usize) -> Result<Vec<Value>> {
        self.browse_pages(browse_id, max_pages, find_continuation).await
    }

    /// A page made of sections, such as Home, with the sections that load as you scroll.
    async fn browse_sections(&self, browse_id: &str, max_pages: usize) -> Result<Vec<Value>> {
        self.browse_pages(browse_id, max_pages, next_sections).await
    }

    async fn browse_pages(
        &self,
        browse_id: &str,
        max_pages: usize,
        next: fn(&Value) -> Option<Continuation>,
    ) -> Result<Vec<Value>> {
        let mut pages = vec![self.post("browse", json!({ "browseId": browse_id }), &[]).await?];
        let mut seen = std::collections::HashSet::new();
        for _ in 1..max_pages {
            let Some(cont) = next(pages.last().unwrap()) else { break };
            if !seen.insert(cont.token().to_string()) {
                break;
            }
            let page = match &cont {
                Continuation::Command(t) => self.post("browse", json!({ "continuation": t }), &[]).await?,
                Continuation::Legacy(t) => {
                    self.post("browse", json!({}), &[("ctoken", t), ("continuation", t), ("type", "next")]).await?
                }
            };
            pages.push(page);
        }
        Ok(pages)
    }

    /// A song's lyrics, from the Lyrics tab of its watch page. None when it has none. They need no
    /// account, so they keep working when the sign-in has lapsed.
    pub async fn lyrics(&self, video_id: &str) -> Result<Option<Lyrics>> {
        let next = self.post_as("next", json!({ "videoId": video_id }), &[], false).await?;
        let mut tabs = Vec::new();
        walk(&next, "tabRenderer", &mut tabs);
        let Some(id) = tabs.iter().find_map(|t| {
            t.pointer("/endpoint/browseEndpoint/browseId").and_then(Value::as_str).filter(|id| id.starts_with("MPLYt"))
        }) else {
            return Ok(None);
        };
        let page = self.post_as("browse", json!({ "browseId": id }), &[], false).await?;
        Ok(parse_lyrics(&page))
    }

    /// The name of the signed-in account (or channel), as YouTube Music's account menu shows it.
    pub async fn account_name(&self) -> Result<Option<String>> {
        let v = self.post("account/account_menu", json!({}), &[]).await?;
        let mut found = Vec::new();
        walk(&v, "activeAccountHeaderRenderer", &mut found);
        let runs = found.first().and_then(|h| h.pointer("/accountName/runs")).and_then(Value::as_array);
        let name: String = runs.into_iter().flatten().filter_map(|r| r["text"].as_str()).collect();
        Ok(Some(name).filter(|n| !n.is_empty()))
    }

    /// Whether the signed-in account likes this song.
    pub async fn is_liked(&self, video_id: &str) -> Result<bool> {
        let next = self.post("next", json!({ "videoId": video_id }), &[]).await?;
        let mut found = Vec::new();
        walk(&next, "likeStatus", &mut found);
        Ok(found.iter().any(|s| s.as_str() == Some("LIKE")))
    }

    /// Like the song, or take the like back. YouTube Music learns from both.
    pub async fn set_liked(&self, video_id: &str, like: bool) -> Result<()> {
        let endpoint = if like { "like/like" } else { "like/removelike" };
        self.post(endpoint, json!({ "target": { "videoId": video_id } }), &[]).await?;
        Ok(())
    }

    /// An artist's page. Asked signed out: it is the same for everyone.
    pub async fn artist(&self, id: &str) -> Result<ArtistPage> {
        let v = self.post_as("browse", json!({ "browseId": id }), &[], false).await?;
        let page = parse_artist_page(&v);
        if page.name.is_empty() {
            bail!("YouTube Music didn't send this artist's page");
        }
        Ok(page)
    }

    /// The account's own playlists, the ones a song can be added to, each with whether it holds
    /// the song already. The same list YouTube Music's "Save to playlist" shows.
    pub async fn own_playlists(&self, video_id: &str) -> Result<Vec<(Collection, bool)>> {
        err_if_signed_out(self)?;
        let body = json!({ "videoIds": [video_id], "excludeWatchLater": true });
        let v = self.post("playlist/get_add_to_playlist", body, &[]).await?;
        Ok(parse_add_to_playlist(&v))
    }

    /// Adds the song to the end of one of the account's playlists.
    pub async fn add_to_playlist(&self, list_id: &str, video_id: &str) -> Result<()> {
        err_if_signed_out(self)?;
        let body = json!({
            "playlistId": list_id.strip_prefix("VL").unwrap_or(list_id),
            "actions": [{ "action": "ACTION_ADD_VIDEO", "addedVideoId": video_id }],
        });
        let v = self.post("browse/edit_playlist", body, &[]).await?;
        match v.get("status").and_then(Value::as_str) {
            Some("STATUS_SUCCEEDED") => Ok(()),
            _ => bail!("YouTube Music didn't add the song"),
        }
    }

    /// Adds songs to the end of one of the account's playlists, in one go.
    pub async fn add_many(&self, list_id: &str, video_ids: &[String]) -> Result<()> {
        err_if_signed_out(self)?;
        for chunk in video_ids.chunks(100) {
            let actions: Vec<Value> =
                chunk.iter().map(|id| json!({ "action": "ACTION_ADD_VIDEO", "addedVideoId": id })).collect();
            let body = json!({ "playlistId": list_id.strip_prefix("VL").unwrap_or(list_id), "actions": actions });
            let v = self.post("browse/edit_playlist", body, &[]).await?;
            if v.get("status").and_then(Value::as_str) != Some("STATUS_SUCCEEDED") {
                bail!("YouTube Music didn't add the songs");
            }
        }
        Ok(())
    }

    /// Whether the account subscribes to this artist.
    pub async fn follows(&self, channel: &str) -> Result<bool> {
        err_if_signed_out(self)?;
        let page = self.post("browse", json!({ "browseId": channel }), &[]).await?;
        Ok(follow_button(&page).is_some_and(|b| b["subscribed"].as_bool() == Some(true)))
    }

    /// Subscribes to the artist, or stops, sending what the page's own button sends.
    pub async fn set_following(&self, channel: &str, on: bool) -> Result<()> {
        err_if_signed_out(self)?;
        let page = self.post("browse", json!({ "browseId": channel }), &[]).await?;
        let button = follow_button(&page).context("YouTube Music shows no follow button for this artist")?;
        let mut found = Vec::new();
        walk(button, if on { "subscribeEndpoint" } else { "unsubscribeEndpoint" }, &mut found);
        let body = found.first().context("YouTube Music's follow button had nothing to send")?;
        let endpoint = if on { "subscription/subscribe" } else { "subscription/unsubscribe" };
        self.post(endpoint, (*body).clone(), &[]).await?;
        Ok(())
    }

    /// Saves an album or someone else's playlist to the library, or takes it out, as the
    /// library button on its page does.
    pub async fn set_saved(&self, c: &Collection, on: bool) -> Result<()> {
        err_if_signed_out(self)?;
        let id = match c.kind {
            CollectionKind::Album => self.album_playlist(&c.id).await?,
            CollectionKind::Playlist => c.id.strip_prefix("VL").unwrap_or(&c.id).to_string(),
        };
        let endpoint = if on { "like/like" } else { "like/removelike" };
        self.post(endpoint, json!({ "target": { "playlistId": id } }), &[]).await?;
        Ok(())
    }

    /// An album's playlist id (OLAK5uy_…), which its songs play from. The page links other
    /// versions too, so it's the one most of its links name.
    async fn album_playlist(&self, browse_id: &str) -> Result<String> {
        let v = self.post_as("browse", json!({ "browseId": browse_id }), &[], false).await?;
        let mut found = Vec::new();
        walk(&v, "playlistId", &mut found);
        let mut count: std::collections::HashMap<&str, usize> = Default::default();
        for id in found.iter().filter_map(|v| v.as_str()).filter(|id| id.starts_with("OLAK5uy_")) {
            *count.entry(id).or_default() += 1;
        }
        let id = count.into_iter().max_by_key(|(_, n)| *n).map(|(id, _)| id.to_string());
        id.context("YouTube Music didn't say which playlist this album plays from")
    }

    /// Browse: new releases and the charts, then the moods and genres.
    pub async fn browse(&self) -> Result<Vec<Row>> {
        let moods = self.post_as("browse", json!({ "browseId": "FEmusic_moods_and_genres" }), &[], false).await?;
        let place = |id: &str, title: &str| {
            Row::Category(Category { source: Source::YouTube, id: id.into(), title: title.into() })
        };
        let mut rows = vec![place("FEmusic_new_releases", "New releases"), place("FEmusic_charts", "Charts")];
        let rest = categories_of(&moods);
        if !rest.is_empty() {
            rows.push(Row::Note(String::new()));
        }
        rows.extend(rest);
        Ok(rows)
    }

    /// A Browse place's shelves.
    pub async fn category(&self, id: &str) -> Result<Vec<(String, Vec<Row>)>> {
        let body = match id.split_once('|') {
            Some((id, params)) => json!({ "browseId": id, "params": params }),
            None => json!({ "browseId": id }),
        };
        Ok(shelves_of(&self.post_as("browse", body, &[], false).await?))
    }

    /// Takes the `nth` (from 0) appearance of a song out of a playlist.
    pub async fn remove_from_playlist(&self, list_id: &str, video_id: &str, nth: usize) -> Result<()> {
        err_if_signed_out(self)?;
        let plain = list_id.strip_prefix("VL").unwrap_or(list_id);
        // A song is taken out by its place in the playlist, which only the playlist's page has.
        let pages = self.browse_all(&format!("VL{plain}"), 100).await?;
        let mut items = Vec::new();
        for p in &pages {
            walk(p, "playlistItemData", &mut items);
        }
        let set = items
            .iter()
            .filter(|d| d["videoId"] == video_id)
            .nth(nth)
            .and_then(|d| d["playlistSetVideoId"].as_str())
            .context("the song isn't in the playlist any more")?;
        let body = json!({
            "playlistId": plain,
            "actions": [{ "action": "ACTION_REMOVE_VIDEO", "setVideoId": set, "removedVideoId": video_id }],
        });
        let v = self.post("browse/edit_playlist", body, &[]).await?;
        match v.get("status").and_then(Value::as_str) {
            Some("STATUS_SUCCEEDED") => Ok(()),
            _ => bail!("YouTube Music didn't take the song out"),
        }
    }

    pub async fn delete_playlist(&self, list_id: &str) -> Result<()> {
        err_if_signed_out(self)?;
        let plain = list_id.strip_prefix("VL").unwrap_or(list_id);
        self.post("playlist/delete", json!({ "playlistId": plain }), &[]).await?;
        Ok(())
    }

    /// A new private playlist holding the song.
    pub async fn new_playlist(&self, name: &str, video_id: &str) -> Result<Collection> {
        err_if_signed_out(self)?;
        let body = json!({ "title": name, "description": "", "privacyStatus": "PRIVATE", "videoIds": [video_id] });
        let v = self.post("playlist/create", body, &[]).await?;
        let id = v.get("playlistId").and_then(Value::as_str).context("YouTube Music didn't make the playlist")?;
        Ok(own_playlist(&format!("VL{id}"), name))
    }

    /// Songs like this one: YouTube Music's radio from a song, made for the account when it is
    /// signed in.
    pub async fn radio(&self, video_id: &str) -> Result<Vec<Track>> {
        let body = json!({ "videoId": video_id, "playlistId": format!("RDAMVM{video_id}"), "isAudioOnly": true });
        let v = match self.post("next", body.clone(), &[]).await {
            Ok(v) => v,
            Err(_) => self.post_as("next", body, &[], false).await?,
        };
        let mut found = Vec::new();
        walk(&v, "playlistPanelVideoRenderer", &mut found);
        let mut seen = std::collections::HashSet::new();
        Ok(found.into_iter().filter_map(parse_panel_video).filter(|t| seen.insert(t.id.clone())).collect())
    }

    /// Where the song's artist and album are, for a song whose list didn't say.
    pub async fn links(&self, video_id: &str) -> Result<SongLinks> {
        let next = self.post_as("next", json!({ "videoId": video_id }), &[], false).await?;
        let mut found = Vec::new();
        walk(&next, "playlistPanelVideoRenderer", &mut found);
        let t = found
            .into_iter()
            .filter_map(parse_panel_video)
            .find(|t| t.id == video_id)
            .context("YouTube Music didn't say who made this song")?;
        Ok(SongLinks::of(&t))
    }

    /// One raw answer, asked signed in, for `hum __ytraw --signed-in`.
    /// A signed-in GET of a YouTube Music page, as text. For looking into answers by hand.
    pub async fn raw_get(&self, path: &str) -> Result<String> {
        let mut req = self
            .http
            .get(format!("{ORIGIN}/{path}"))
            .header("User-Agent", UA)
            .header("Referer", format!("{ORIGIN}/"))
            .header("Cookie", self.cookie_header());
        if let Some(sapisid) = self.sapisid.lock().unwrap().clone() {
            req = req.header("Authorization", sapisid_hash(&sapisid));
        }
        let resp = req.send().await?;
        self.keep_rotated(resp.headers());
        Ok(resp.error_for_status()?.text().await?)
    }

    pub async fn raw_signed_in(&self, endpoint: &str, body: Value) -> Result<Value> {
        self.post(endpoint, body, &[]).await
    }

    /// One raw answer, asked signed out, for `hum __ytraw`.
    pub async fn raw(&self, endpoint: &str, body: Value) -> Result<Value> {
        self.post_as(endpoint, body, &[], false).await
    }

    /// One raw browse response, for `hum __yt`.
    pub async fn raw_browse(&self, browse_id: &str) -> Result<Value> {
        self.post("browse", json!({ "browseId": browse_id }), &[]).await
    }

    /// The mixes YouTube Music makes for the account (Discover Mix, Replay Mix and the like),
    /// under the titles of the Home shelves they're on.
    pub async fn made_for_you(&self) -> Result<Vec<(String, Vec<Collection>)>> {
        err_if_signed_out(self)?;
        let pages = self.browse_sections("FEmusic_home", 8).await?;
        let mut shelves = Vec::new();
        for page in &pages {
            // A later page carries the first page's frame under "contents"; its shelves are here.
            let contents = page.get("continuationContents").or(page.get("contents")).unwrap_or(&Value::Null);
            shelves.extend(shelves_of(&json!({ "contents": contents })));
        }
        Ok(mixes_of(&shelves))
    }

    pub async fn liked_songs(&self) -> Result<Vec<Track>> {
        self.playlist_tracks("VLLM", None).await
    }

    pub async fn playlists(&self) -> Result<Vec<Collection>> {
        let pages = self.browse_all("FEmusic_liked_playlists", 10).await?;
        Ok(collect_collections(&pages).into_iter().filter(|c| c.kind == CollectionKind::Playlist).collect())
    }

    pub async fn albums(&self) -> Result<Vec<Collection>> {
        let pages = self.browse_all("FEmusic_liked_albums", 10).await?;
        Ok(collect_collections(&pages).into_iter().filter(|c| c.kind == CollectionKind::Album).collect())
    }

    pub async fn collection_tracks(&self, c: &Collection) -> Result<Vec<Track>> {
        self.playlist_tracks(&c.id, Some(c)).await
    }

    async fn playlist_tracks(&self, browse_id: &str, parent: Option<&Collection>) -> Result<Vec<Track>> {
        let pages = self.browse_all(browse_id, 60).await?;
        let mut tracks = collect_tracks(&pages);
        if let Some(p) = parent
            && p.kind == CollectionKind::Album
        {
            for t in &mut tracks {
                if t.album.is_empty() {
                    t.album = p.title.clone();
                }
                if t.album_id.is_none() {
                    t.album_id = Some(p.id.clone());
                }
                if t.artist.is_empty() {
                    t.artist = p.artist.clone().unwrap_or_default();
                }
                // Album rows carry no thumbnail; the album cover is right anyway.
                if t.art.is_none() {
                    t.art = p.art.clone();
                }
            }
        }
        let mut seen = std::collections::HashSet::new();
        tracks.retain(|t| seen.insert(t.id.clone()));
        Ok(tracks)
    }

    pub async fn search(&self, query: &str) -> Result<(Vec<Track>, Vec<Collection>)> {
        let (songs, albums) = tokio::join!(
            self.post("search", json!({ "query": query, "params": SEARCH_SONGS }), &[]),
            self.post("search", json!({ "query": query, "params": SEARCH_ALBUMS }), &[]),
        );
        let tracks = collect_tracks(&[songs?]);
        let albums = collect_collections(&[albums?]).into_iter().filter(|c| c.kind == CollectionKind::Album).collect();
        Ok((tracks, albums))
    }
}

fn parse_lyrics(page: &Value) -> Option<Lyrics> {
    let mut shelves = Vec::new();
    walk(page, "musicDescriptionShelfRenderer", &mut shelves);
    let shelf = shelves.first()?;
    let text = text_of(shelf.get("description")?);
    if text.trim().is_empty() {
        return None;
    }
    let by = shelf.get("footer").map(text_of).map(|f| f.trim_start_matches("Source:").trim().to_string());
    let lines = text.lines().map(|l| LyricLine { at_ms: None, text: l.trim().to_string() }).collect();
    Some(Lyrics { lines, synced: false, by: by.filter(|b| !b.is_empty()) })
}

fn answered_signed_out(v: &Value) -> bool {
    v.pointer("/responseContext/serviceTrackingParams")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|t| t.get("params").and_then(Value::as_array))
        .flatten()
        .any(|p| p["key"] == "logged_in" && p["value"] == "0")
}

pub fn watch_url(video_id: &str) -> String {
    format!("{ORIGIN}/watch?v={video_id}")
}

fn sapisid_hash(sapisid: &str) -> String {
    let ts = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let mut h = Sha1::new();
    h.update(format!("{ts} {sapisid} {ORIGIN}").as_bytes());
    let digest = h.finalize();
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("SAPISIDHASH {ts}_{hex}")
}

/// The cookie file with new values for `changed` cookies on youtube.com lines.
fn update_cookie_file(text: &str, changed: &[(String, String)]) -> String {
    let mut out: Vec<String> = Vec::new();
    for line in text.lines() {
        let bare = line.strip_prefix("#HttpOnly_").unwrap_or(line);
        let mut f: Vec<&str> = bare.split('\t').collect();
        let youtube = f.first().is_some_and(|d| d.trim_start_matches('.').ends_with("youtube.com"));
        let new = (f.len() >= 7 && youtube).then(|| changed.iter().find(|(k, _)| *k == f[5])).flatten();
        match new {
            Some((_, v)) if !bare.starts_with('#') => {
                f[6] = v;
                let prefix = if line.starts_with("#HttpOnly_") { "#HttpOnly_" } else { "" };
                out.push(format!("{prefix}{}", f.join("\t")));
            }
            _ => out.push(line.to_string()),
        }
    }
    out.join("\n") + "\n"
}

/// (name, value) pairs for youtube.com / google.com from a Netscape cookie jar.
pub fn parse_netscape_cookies(text: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        let line = line.strip_prefix("#HttpOnly_").unwrap_or(line);
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() < 7 {
            continue;
        }
        let domain = f[0].trim_start_matches('.');
        if domain != "youtube.com" && !domain.ends_with(".youtube.com") {
            continue;
        }
        let (name, value) = (f[5].to_string(), f[6].trim_end().to_string());
        // Short-lived page state; browsers pile these up until the header is too big.
        if name.starts_with("ST-") {
            continue;
        }
        // music.youtube.com and .youtube.com can both set a cookie; keep the first.
        if !out.iter().any(|(k, _)| *k == name) {
            out.push((name, value));
        }
    }
    out
}

// ---------------------------------------------------------------- parsing --

enum Continuation {
    Command(String),
    Legacy(String),
}

impl Continuation {
    fn token(&self) -> &str {
        match self {
            Continuation::Command(t) | Continuation::Legacy(t) => t,
        }
    }
}

fn find_continuation(v: &Value) -> Option<Continuation> {
    match v {
        Value::Object(map) => {
            for (k, child) in map {
                // Rows can hold menus with their own endpoints; skip them.
                if k == "musicResponsiveListItemRenderer" || k == "musicTwoRowItemRenderer" {
                    continue;
                }
                // The section list's own link leads to the next section, such as the songs
                // YouTube Music suggests under your playlist, not to more of this list.
                if k == "sectionListRenderer" {
                    let inner = child.as_object().into_iter().flatten().filter(|(k, _)| *k != "continuations");
                    if let Some(c) = inner.into_iter().find_map(|(_, v)| find_continuation(v)) {
                        return Some(c);
                    }
                    continue;
                }
                if k == "continuationCommand"
                    && let Some(t) = child.get("token").and_then(Value::as_str)
                {
                    return Some(Continuation::Command(t.to_string()));
                }
                if k == "nextContinuationData"
                    && let Some(t) = child.get("continuation").and_then(Value::as_str)
                {
                    return Some(Continuation::Legacy(t.to_string()));
                }
                if let Some(c) = find_continuation(child) {
                    return Some(c);
                }
            }
            None
        }
        Value::Array(a) => a.iter().find_map(find_continuation),
        _ => None,
    }
}

/// The link to a section list's next sections, which `find_continuation` leaves alone.
fn next_sections(v: &Value) -> Option<Continuation> {
    let mut lists = Vec::new();
    walk(v, "sectionListRenderer", &mut lists);
    walk(v, "sectionListContinuation", &mut lists);
    lists.into_iter().find_map(|l| {
        let c = l.pointer("/continuations/0")?;
        if let Some(t) = c.pointer("/nextContinuationData/continuation").and_then(Value::as_str) {
            return Some(Continuation::Legacy(t.to_string()));
        }
        c.pointer("/continuationCommand/token").and_then(Value::as_str).map(|t| Continuation::Command(t.to_string()))
    })
}

/// The follow button in an artist page's header. The page shows other artists' buttons too, and
/// the header's can follow a channel other than the page's id.
fn follow_button(page: &Value) -> Option<&Value> {
    let mut found = Vec::new();
    walk(page.get("header")?, "subscribeButtonRenderer", &mut found);
    found.first().copied()
}

fn parse_channels(v: &Value) -> Vec<Channel> {
    let mut items = Vec::new();
    walk(v, "accountItem", &mut items);
    items
        .into_iter()
        .map(|a| {
            let mut ids = Vec::new();
            walk(&a["serviceEndpoint"], "pageId", &mut ids);
            Channel {
                name: a.pointer("/accountName/simpleText").and_then(Value::as_str).unwrap_or_default().to_string(),
                handle: a.pointer("/channelHandle/simpleText").and_then(Value::as_str).unwrap_or_default().to_string(),
                page_id: ids.first().and_then(|i| i.as_str()).map(str::to_string),
                selected: a["isSelected"].as_bool().unwrap_or(false),
            }
        })
        .collect()
}

fn walk<'a>(v: &'a Value, key: &str, out: &mut Vec<&'a Value>) {
    match v {
        Value::Object(map) => {
            for (k, child) in map {
                if k == key {
                    out.push(child);
                } else {
                    walk(child, key, out);
                }
            }
        }
        Value::Array(a) => a.iter().for_each(|c| walk(c, key, out)),
        _ => {}
    }
}

fn runs(v: &Value) -> Vec<&Value> {
    v.get("runs").and_then(Value::as_array).map(|a| a.iter().collect()).unwrap_or_default()
}

fn text_of(v: &Value) -> String {
    if let Some(s) = v.get("simpleText").and_then(Value::as_str) {
        return s.to_string();
    }
    runs(v).iter().filter_map(|r| r.get("text").and_then(Value::as_str)).collect()
}

fn browse_id(v: &Value) -> Option<&str> {
    v.pointer("/navigationEndpoint/browseEndpoint/browseId").and_then(Value::as_str)
}

fn thumbnail(v: &Value) -> Option<String> {
    let mut found = Vec::new();
    walk(v, "thumbnails", &mut found);
    let url = found.first()?.as_array()?.last()?.get("url")?.as_str()?;
    Some(upscale_thumb(url))
}

/// googleusercontent thumbnails take their size in the URL; ask for a bigger one.
fn upscale_thumb(url: &str) -> String {
    if url.contains("googleusercontent.com")
        && let Some(i) = url.rfind("=w")
    {
        return format!("{}=w544-h544-l90-rj", &url[..i]);
    }
    url.to_string()
}

fn is_separator(s: &str) -> bool {
    let t = s.trim();
    t.is_empty() || t == "•" || t == "&" || t == "," || t == "·"
}

fn collect_tracks(pages: &[Value]) -> Vec<Track> {
    let mut items = Vec::new();
    for p in pages {
        walk(p, "musicResponsiveListItemRenderer", &mut items);
    }
    items.into_iter().filter_map(parse_track_row).collect()
}

fn parse_track_row(r: &Value) -> Option<Track> {
    // A row that navigates somewhere is an album/playlist/artist result, not a song.
    if browse_id(r).is_some() {
        return None;
    }
    let cols: Vec<&Value> = r
        .get("flexColumns")?
        .as_array()?
        .iter()
        .filter_map(|c| c.get("musicResponsiveListItemFlexColumnRenderer"))
        .map(|c| c.get("text").unwrap_or(&Value::Null))
        .collect();
    let title_runs = runs(cols.first()?);
    let title = title_runs.first()?.get("text")?.as_str()?.to_string();

    let video_id = r
        .pointer("/playlistItemData/videoId")
        .or_else(|| title_runs[0].pointer("/navigationEndpoint/watchEndpoint/videoId"))
        .or_else(|| {
            let mut v = Vec::new();
            walk(r.get("overlay").unwrap_or(&Value::Null), "watchEndpoint", &mut v);
            v.first().and_then(|w| w.get("videoId"))
        })?
        .as_str()?
        .to_string();

    let mut artists = Vec::new();
    let mut album = String::new();
    let (mut artist_id, mut album_id) = (None, None);
    let mut duration = None;
    let mut loose_text = Vec::new();
    for col in cols.iter().skip(1) {
        for run in runs(col) {
            let text = run.get("text").and_then(Value::as_str).unwrap_or("");
            if is_separator(text) {
                continue;
            }
            match run.pointer("/navigationEndpoint/browseEndpoint/browseId").and_then(Value::as_str) {
                Some(id) if id.starts_with("MPRE") => {
                    album = text.to_string();
                    album_id = Some(id.to_string());
                }
                Some(id) if id.starts_with("UC") || id.starts_with("FEmusic_library_privately") => {
                    if id.starts_with("UC") && artist_id.is_none() {
                        artist_id = Some(id.to_string());
                    }
                    artists.push(text.to_string())
                }
                _ => {
                    if let Some(d) = parse_duration(text) {
                        duration = Some(d);
                    } else if !matches!(text, "Song" | "Video" | "Episode" | "Single" | "EP") {
                        loose_text.push(text.to_string());
                    }
                }
            }
        }
    }
    if artists.is_empty() {
        // Unlinked artists ("Various Artists", uploads) show up as plain text.
        if let Some(t) = loose_text.into_iter().find(|t| !t.ends_with("plays") && !t.ends_with("views")) {
            artists.push(t);
        }
    }
    if duration.is_none()
        && let Some(fixed) = r.pointer("/fixedColumns/0/musicResponsiveListItemFixedColumnRenderer/text")
    {
        duration = parse_duration(&text_of(fixed));
    }
    Some(Track {
        source: Source::YouTube,
        id: video_id,
        title,
        artist: artists.join(", "),
        album,
        duration_ms: duration,
        art: thumbnail(r.get("thumbnail").unwrap_or(&Value::Null)),
        artist_id,
        album_id,
    })
}

fn own_playlist(id: &str, title: &str) -> Collection {
    Collection {
        source: Source::YouTube,
        kind: CollectionKind::Playlist,
        id: id.to_string(),
        title: title.to_string(),
        subtitle: "Yours".into(),
        artist: None,
        art: None,
        spotify_uri: None,
        mine: true,
    }
}

/// The playlists in "Save to playlist", by browse id (`VL…`), with whether each holds the song.
fn parse_add_to_playlist(v: &Value) -> Vec<(Collection, bool)> {
    let mut found = Vec::new();
    walk(v, "playlistAddToOptionRenderer", &mut found);
    found
        .into_iter()
        .filter_map(|r| {
            let id = r.get("playlistId")?.as_str()?;
            let title = text_of(r.get("title")?);
            let has = r.get("containsSelectedVideos").and_then(Value::as_str) == Some("ALL");
            Some((own_playlist(&format!("VL{id}"), &title), has))
        })
        .collect()
}

/// A song in a watch queue (`next`): a radio, or the song itself.
fn parse_panel_video(v: &Value) -> Option<Track> {
    let id = v.get("videoId")?.as_str()?.to_string();
    let title = text_of(v.get("title")?);
    let byline = runs(v.get("longBylineText").unwrap_or(&Value::Null));
    let (mut artists, mut album) = (Vec::new(), String::new());
    let (mut artist_id, mut album_id) = (None, None);
    for run in &byline {
        let text = run.get("text").and_then(Value::as_str).unwrap_or("");
        match run.pointer("/navigationEndpoint/browseEndpoint/browseId").and_then(Value::as_str) {
            Some(b) if b.starts_with("UC") => {
                artist_id.get_or_insert_with(|| b.to_string());
                artists.push(text.to_string());
            }
            Some(b) if b.starts_with("MPRE") => {
                album = text.to_string();
                album_id = Some(b.to_string());
            }
            _ => {}
        }
    }
    if artists.is_empty() {
        // Unlinked artists come as the first plain run.
        artists.extend(byline.first().and_then(|r| r.get("text")?.as_str()).map(String::from));
    }
    Some(Track {
        source: Source::YouTube,
        id,
        title,
        artist: artists.join(", "),
        album,
        duration_ms: parse_duration(&text_of(v.get("lengthText").unwrap_or(&Value::Null))),
        art: thumbnail(v.get("thumbnail").unwrap_or(&Value::Null)),
        artist_id,
        album_id,
    })
}

/// An artist's page: the songs shelf, then each carousel of albums, playlists or artists.
/// Carousels of videos are left out.
fn parse_artist_page(v: &Value) -> ArtistPage {
    // The header's one renderer (immersive, visual or plain) holds the name as its own title.
    let name = v
        .get("header")
        .and_then(Value::as_object)
        .and_then(|h| h.values().find_map(|r| r.get("title")))
        .map(text_of)
        .unwrap_or_default();
    let mut page = ArtistPage { name, ..Default::default() };
    let mut shelves = Vec::new();
    walk(v.get("contents").unwrap_or(&Value::Null), "musicShelfRenderer", &mut shelves);
    if let Some(shelf) = shelves.first() {
        page.songs = collect_tracks(std::slice::from_ref(*shelf));
        let all = shelf.pointer("/bottomEndpoint/browseEndpoint/browseId").and_then(Value::as_str);
        page.all_songs = all.filter(|id| id.starts_with("VL")).map(|id| Collection {
            source: Source::YouTube,
            kind: CollectionKind::Playlist,
            id: id.to_string(),
            title: format!("{}: all songs", page.name),
            subtitle: String::new(),
            artist: Some(page.name.clone()),
            art: None,
            spotify_uri: None,
            mine: false,
        });
    }
    page.shelves = shelves_of(v);
    page
}

/// A page's shelves of records, playlists and artists, each under its title.
fn shelves_of(v: &Value) -> Vec<(String, Vec<Row>)> {
    let contents = v.get("contents").unwrap_or(&Value::Null);
    let mut out = Vec::new();
    for (kind, header) in [
        ("musicCarouselShelfRenderer", "/header/musicCarouselShelfBasicHeaderRenderer/title"),
        ("gridRenderer", "/header/gridHeaderRenderer/title"),
    ] {
        let mut shelves = Vec::new();
        walk(contents, kind, &mut shelves);
        for c in shelves {
            let title = c.pointer(header).map(text_of).unwrap_or_default();
            let mut tiles = Vec::new();
            walk(c.get("contents").or(c.get("items")).unwrap_or(&Value::Null), "musicTwoRowItemRenderer", &mut tiles);
            let rows: Vec<Row> = tiles
                .into_iter()
                .filter_map(|t| match browse_id(t) {
                    Some(id) if id.starts_with("UC") => Some(Row::Artist(Artist {
                        source: Source::YouTube,
                        id: id.to_string(),
                        name: text_of(t.get("title")?),
                    })),
                    _ => parse_tile(t).map(Row::Collection),
                })
                .collect();
            if !title.is_empty() && !rows.is_empty() {
                out.push((title, rows));
            }
        }
    }
    out
}

/// Playlists made for the account alone: mixes start RDTMAK, and recaps RDRP, LRYR or LRSR. The
/// RDCLAK ones are YouTube Music's picks for everyone.
const OWN_MIXES: [&str; 4] = ["RDTMAK", "RDRP", "LRYR", "LRSR"];

/// The account's own mixes on Home's shelves, each once, under the first shelf it's on.
fn mixes_of(shelves: &[(String, Vec<Row>)]) -> Vec<(String, Vec<Collection>)> {
    let mut seen = std::collections::HashSet::new();
    shelves
        .iter()
        .filter_map(|(title, rows)| {
            let mixes: Vec<Collection> = rows
                .iter()
                .filter_map(|r| match r {
                    Row::Collection(c)
                        if OWN_MIXES.iter().any(|p| c.id.trim_start_matches("VL").starts_with(p))
                            && seen.insert(c.id.clone()) =>
                    {
                        Some(c.clone())
                    }
                    _ => None,
                })
                .collect();
            (!mixes.is_empty()).then(|| (title.clone(), mixes))
        })
        .collect()
}

/// Explore's moods and genres, each as a place to open.
fn categories_of(v: &Value) -> Vec<Row> {
    let mut grids = Vec::new();
    walk(v.get("contents").unwrap_or(&Value::Null), "gridRenderer", &mut grids);
    let mut rows = Vec::new();
    for g in grids {
        let title = g.pointer("/header/gridHeaderRenderer/title").map(text_of).unwrap_or_default();
        let mut buttons = Vec::new();
        walk(g.get("items").unwrap_or(&Value::Null), "musicNavigationButtonRenderer", &mut buttons);
        let found: Vec<Row> = buttons
            .into_iter()
            .filter_map(|b| {
                let at = b.pointer("/clickCommand/browseEndpoint")?;
                let id = at.get("browseId")?.as_str()?;
                let id = match at.get("params").and_then(Value::as_str) {
                    Some(p) => format!("{id}|{p}"),
                    None => id.to_string(),
                };
                Some(Row::Category(Category { source: Source::YouTube, id, title: text_of(b.get("buttonText")?) }))
            })
            .collect();
        if !found.is_empty() {
            if !title.is_empty() {
                rows.push(Row::Header(title));
            }
            rows.extend(found);
        }
    }
    rows
}

fn collect_collections(pages: &[Value]) -> Vec<Collection> {
    let mut out = Vec::new();
    for p in pages {
        let mut tiles = Vec::new();
        walk(p, "musicTwoRowItemRenderer", &mut tiles);
        out.extend(tiles.into_iter().filter_map(parse_tile));
        let mut rows = Vec::new();
        walk(p, "musicResponsiveListItemRenderer", &mut rows);
        out.extend(rows.into_iter().filter_map(parse_collection_row));
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|c| seen.insert(c.id.clone()));
    out
}

fn kind_for(browse_id: &str) -> Option<CollectionKind> {
    if browse_id.starts_with("MPRE") {
        Some(CollectionKind::Album)
    } else if browse_id.starts_with("VL") {
        Some(CollectionKind::Playlist)
    } else {
        None
    }
}

fn artists_from_runs(rs: &[&Value]) -> Option<String> {
    let names: Vec<&str> = rs
        .iter()
        .filter(|r| {
            r.pointer("/navigationEndpoint/browseEndpoint/browseId")
                .and_then(Value::as_str)
                .is_some_and(|id| id.starts_with("UC"))
        })
        .filter_map(|r| r.get("text").and_then(Value::as_str))
        .collect();
    (!names.is_empty()).then(|| names.join(", "))
}

fn parse_tile(t: &Value) -> Option<Collection> {
    let id = browse_id(t)?;
    let kind = kind_for(id)?;
    let title = text_of(t.get("title")?);
    let sub_runs = runs(t.get("subtitle").unwrap_or(&Value::Null));
    let subtitle = text_of(t.get("subtitle").unwrap_or(&Value::Null));
    Some(Collection {
        source: Source::YouTube,
        kind,
        id: id.to_string(),
        title,
        subtitle,
        artist: artists_from_runs(&sub_runs),
        art: thumbnail(t.get("thumbnailRenderer").unwrap_or(&Value::Null)),
        spotify_uri: None,
        mine: editable(t),
    })
}

/// The account's own playlists offer "Edit playlist" in their menu; others' don't.
fn editable(item: &Value) -> bool {
    let mut found = Vec::new();
    walk(item.get("menu").unwrap_or(&Value::Null), "playlistEditorEndpoint", &mut found);
    !found.is_empty()
}

fn parse_collection_row(r: &Value) -> Option<Collection> {
    let id = browse_id(r)?;
    let kind = kind_for(id)?;
    let cols: Vec<&Value> = r
        .get("flexColumns")?
        .as_array()?
        .iter()
        .filter_map(|c| c.pointer("/musicResponsiveListItemFlexColumnRenderer/text"))
        .collect();
    let title = text_of(cols.first()?);
    let sub_runs: Vec<&Value> = cols.iter().skip(1).flat_map(|c| runs(c)).collect();
    let subtitle = cols.iter().skip(1).map(|c| text_of(c)).collect::<Vec<_>>().join(" • ");
    Some(Collection {
        source: Source::YouTube,
        kind,
        id: id.to_string(),
        title,
        subtitle,
        artist: artists_from_runs(&sub_runs),
        art: thumbnail(r.get("thumbnail").unwrap_or(&Value::Null)),
        spotify_uri: None,
        mine: editable(r),
    })
}

pub fn err_if_signed_out(yt: &YouTube) -> Result<()> {
    if yt.is_signed_in() {
        Ok(())
    } else {
        Err(anyhow!(
            "hum's copy of your YouTube sign-in is incomplete. Sign in again in Settings, or run `hum login youtube`."
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channels_come_with_the_browsers_pick_and_brand_page_ids() {
        let v = json!({ "data": { "actions": [{ "getMultiPageMenuAction": { "menu": { "contents": [
            { "accountItem": {
                "accountName": { "simpleText": "Own" }, "channelHandle": { "simpleText": "@own" },
                "serviceEndpoint": { "selectActiveIdentityEndpoint": { "supportedTokens": [
                    { "accountStateToken": { "hasChannel": true } } ] } } } },
            { "accountItem": {
                "accountName": { "simpleText": "Brand" }, "channelHandle": { "simpleText": "@brand" },
                "isSelected": true,
                "serviceEndpoint": { "selectActiveIdentityEndpoint": { "supportedTokens": [
                    { "pageIdToken": { "pageId": "123" } } ] } } } }
        ] } } }] } });
        let all = parse_channels(&v);
        assert_eq!(all.len(), 2);
        assert_eq!((all[0].page_id.as_deref(), all[0].selected), (None, false));
        assert_eq!((all[1].handle.as_str(), all[1].page_id.as_deref(), all[1].selected), ("@brand", Some("123"), true));
    }

    #[test]
    fn made_for_you_keeps_only_the_accounts_own_mixes() {
        let list = |id: &str| {
            Row::Collection(Collection {
                source: Source::YouTube,
                kind: CollectionKind::Playlist,
                id: id.into(),
                title: id.into(),
                subtitle: String::new(),
                artist: None,
                art: None,
                spotify_uri: None,
                mine: false,
            })
        };
        let shelves = vec![
            ("New releases".to_string(), vec![list("VLRDTMAK5uy_new")]),
            (
                "Fresh finds".to_string(),
                vec![list("VLRDTMAK5uy_discover"), list("VLRDTMAK5uy_new"), list("VLLM"), list("VLRDCLAK5uy_jrock")],
            ),
            ("Listen together".to_string(), vec![list("VLRDCLAK5uy_station")]),
            ("Recaps".to_string(), vec![list("VLLRYR2026"), list("VLRDRPautumn")]),
        ];
        let mixes = mixes_of(&shelves);
        let ids = |i: usize| mixes[i].1.iter().map(|c| c.id.as_str()).collect::<Vec<_>>();
        assert_eq!(mixes.iter().map(|m| m.0.as_str()).collect::<Vec<_>>(), ["New releases", "Fresh finds", "Recaps"]);
        // A mix on two shelves shows once.
        assert_eq!(ids(1), ["VLRDTMAK5uy_discover"]);
        assert_eq!(ids(2), ["VLLRYR2026", "VLRDRPautumn"]);
    }

    #[test]
    fn home_goes_on_to_the_sections_that_load_as_you_scroll() {
        let first = json!({ "contents": { "singleColumnBrowseResultsRenderer": { "tabs": [{ "tabRenderer": {
            "content": { "sectionListRenderer": { "contents": [],
                "continuations": [{ "nextContinuationData": { "continuation": "two" } }] } } } }] } } });
        assert_eq!(next_sections(&first).map(|c| c.token().to_string()).as_deref(), Some("two"));
        // A list's own link to more of itself isn't the way to the next sections.
        assert!(find_continuation(&first).is_none());
        let later = json!({ "continuationContents": { "sectionListContinuation": { "contents": [],
            "continuations": [{ "nextContinuationData": { "continuation": "three" } }] } } });
        assert_eq!(next_sections(&later).map(|c| c.token().to_string()).as_deref(), Some("three"));
        assert!(next_sections(&json!({ "contents": {} })).is_none());
    }

    #[test]
    fn rotated_cookies_replace_the_old_ones_in_the_file() {
        let file = "# Netscape HTTP Cookie File\n.youtube.com\tTRUE\t/\tTRUE\t1\tSIDCC\told\n#HttpOnly_.youtube.com\tTRUE\t/\tTRUE\t1\t__Secure-1PSIDTS\told\n.youtube.com\tTRUE\t/\tTRUE\t1\tSID\tsame\n";
        let out = update_cookie_file(file, &[("SIDCC".into(), "new".into()), ("__Secure-1PSIDTS".into(), "ts".into())]);
        assert!(out.contains("\tSIDCC\tnew\n"));
        assert!(out.contains("#HttpOnly_.youtube.com\tTRUE\t/\tTRUE\t1\t__Secure-1PSIDTS\tts\n"));
        assert!(out.contains("\tSID\tsame\n"));
        assert_eq!(parse_netscape_cookies(&out).len(), 3);
    }

    #[test]
    fn a_signed_out_answer_is_noticed() {
        let out = json!({ "responseContext": { "serviceTrackingParams": [
            { "service": "GFEEDBACK", "params": [{ "key": "logged_in", "value": "0" }] }
        ] } });
        let ok = json!({ "responseContext": { "serviceTrackingParams": [
            { "service": "GFEEDBACK", "params": [{ "key": "logged_in", "value": "1" }] }
        ] } });
        assert!(answered_signed_out(&out));
        assert!(!answered_signed_out(&ok));
        assert!(!answered_signed_out(&json!({})));
    }

    #[test]
    fn lyrics_come_from_the_description_shelf() {
        let page = json!({ "contents": { "sectionListRenderer": { "contents": [{ "musicDescriptionShelfRenderer": {
            "description": { "runs": [{ "text": "one\ntwo\n\nthree" }] },
            "footer": { "runs": [{ "text": "Source: LyricFind" }] }
        } }] } } });
        let l = parse_lyrics(&page).unwrap();
        assert_eq!(l.lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(), ["one", "two", "", "three"]);
        assert!(!l.synced);
        assert_eq!(l.by.as_deref(), Some("LyricFind"));
        assert!(parse_lyrics(&json!({})).is_none());
    }

    #[test]
    fn a_playlist_ends_where_its_songs_do_not_at_the_suggestions() {
        let more = |t: &str| json!([{ "nextContinuationData": { "continuation": t } }]);
        // One page of songs, then the section list's link to the suggestions under it.
        let page = json!({ "contents": { "sectionListRenderer": {
            "contents": [{ "musicPlaylistShelfRenderer": { "contents": [] } }],
            "continuations": more("suggestions"),
        } } });
        assert!(find_continuation(&page).is_none());
        // A longer list links to more of its songs from inside the shelf.
        let page = json!({ "contents": { "sectionListRenderer": {
            "contents": [{ "musicPlaylistShelfRenderer": { "continuations": more("songs") } }],
            "continuations": more("suggestions"),
        } } });
        assert_eq!(find_continuation(&page).map(|c| c.token().to_string()), Some("songs".into()));
    }

    #[test]
    fn own_playlists_are_the_ones_you_can_edit_and_artists_follow_from_the_header() {
        let own = json!({ "menu": { "menuRenderer": { "items": [
            { "menuNavigationItemRenderer": { "navigationEndpoint": { "playlistEditorEndpoint": {} } } },
        ] } } });
        assert!(editable(&own));
        assert!(!editable(&json!({ "menu": { "menuRenderer": { "items": [] } } })));

        let button = |id: &str| json!({ "subscribeButtonRenderer": { "channelId": id } });
        let page = json!({
            "contents": [button("someone else")],
            "header": { "musicImmersiveHeaderRenderer": { "subscriptionButton": button("the artist") } },
        });
        assert_eq!(follow_button(&page).unwrap()["channelId"], "the artist");
    }
}
