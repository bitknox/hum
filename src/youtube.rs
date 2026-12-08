//! YouTube Music library and search through the InnerTube API, authenticated
//! with your browser cookies (the same approach ytmusicapi takes).
//!
//! Instead of following exact JSON paths, which Google reshuffles regularly,
//! responses are walked for the two renderers that carry rows:
//! `musicResponsiveListItemRenderer` (song rows) and `musicTwoRowItemRenderer`
//! (playlist and album tiles).

use crate::model::{Collection, CollectionKind, Source, Track, parse_duration};
use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use sha1::{Digest, Sha1};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

const ORIGIN: &str = "https://music.youtube.com";
const API: &str = "https://music.youtube.com/youtubei/v1";
const CLIENT_VERSION: &str = "1.20261201.01.00";
const UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36";

// Search filters, from ytmusicapi.
const SEARCH_SONGS: &str = "EgWKAQIIAWoMEA4QChADEAQQCRAF";
const SEARCH_ALBUMS: &str = "EgWKAQIYAWoMEA4QChADEAQQCRAF";

pub struct YouTube {
    http: reqwest::Client,
    cookie_header: String,
    sapisid: Option<String>,
}

impl YouTube {
    pub fn new(cookies_file: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(cookies_file)
            .with_context(|| format!("no YouTube cookies at {} (run `hum login youtube`)", cookies_file.display()))?;
        let cookies = parse_netscape_cookies(&text);
        if cookies.is_empty() {
            bail!("no youtube.com cookies in {}", cookies_file.display());
        }
        let sapisid = cookies
            .iter()
            .find(|(k, _)| k == "SAPISID")
            .or_else(|| cookies.iter().find(|(k, _)| k == "__Secure-3PAPISID"))
            .map(|(_, v)| v.clone());
        // Without the first-party session cookies YouTube Music answers as if
        // signed out (empty library, no error), so they count as signed out.
        let has = |n: &str| cookies.iter().any(|(k, _)| k == n);
        let sapisid = sapisid.filter(|_| has("SAPISID") && (has("SID") || has("__Secure-1PSID")));
        let cookie_header = cookies.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("; ");
        Ok(Self { http: reqwest::Client::new(), cookie_header, sapisid })
    }

    pub fn is_signed_in(&self) -> bool {
        self.sapisid.is_some()
    }

    async fn post(&self, endpoint: &str, mut body: Value, query: &[(&str, &str)]) -> Result<Value> {
        body["context"] = json!({
            "client": { "clientName": "WEB_REMIX", "clientVersion": CLIENT_VERSION, "hl": "en" },
            "user": {}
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
            .header("Cookie", &self.cookie_header)
            .json(&body);
        if let Some(sapisid) = &self.sapisid {
            req = req.header("Authorization", sapisid_hash(sapisid));
        }
        let resp = req.send().await?;
        let status = resp.status();
        if !status.is_success() {
            let text = resp.text().await.unwrap_or_default();
            if status.as_u16() == 401 || status.as_u16() == 403 {
                bail!("YouTube Music rejected the cookies ({status}). Run `hum login youtube` again.");
            }
            bail!("YouTube Music {endpoint}: {status} {}", text.chars().take(200).collect::<String>());
        }
        Ok(resp.json().await?)
    }

    /// Browse a page and follow its continuations, collecting everything.
    async fn browse_all(&self, browse_id: &str, max_pages: usize) -> Result<Vec<Value>> {
        let mut pages = vec![self.post("browse", json!({ "browseId": browse_id }), &[]).await?];
        let mut seen = std::collections::HashSet::new();
        for _ in 1..max_pages {
            let Some(cont) = find_continuation(pages.last().unwrap()) else { break };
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

    /// One raw browse response, for `hum __yt`.
    pub async fn raw_browse(&self, browse_id: &str) -> Result<Value> {
        self.post("browse", json!({ "browseId": browse_id }), &[]).await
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
    let mut duration = None;
    let mut loose_text = Vec::new();
    for col in cols.iter().skip(1) {
        for run in runs(col) {
            let text = run.get("text").and_then(Value::as_str).unwrap_or("");
            if is_separator(text) {
                continue;
            }
            match run.pointer("/navigationEndpoint/browseEndpoint/browseId").and_then(Value::as_str) {
                Some(id) if id.starts_with("MPRE") => album = text.to_string(),
                Some(id) if id.starts_with("UC") || id.starts_with("FEmusic_library_privately") => {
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
    })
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
    })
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
