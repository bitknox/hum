//! The Settings page: accounts, the player, and hum's few options. Every
//! change is written to config.toml straight away. Sign-ins and downloads run
//! in the background while the page shows their progress.

use crate::app::{App, AppMsg, PageKey, PlayState, first_line};
use crate::config;
use crate::model::Source;
use crate::player::mpv::Mpv;
use crate::player::soloist::Soloist;
use crate::player::{Kind, SoloistState};
use crate::spotify::{self, Spotify};
use crate::theme::Theme;
use anyhow::anyhow;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::collections::HashSet;
use std::future::Future;
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Item {
    UseYouTube,
    YouTubeAccount,
    Browser,
    Audio,
    UseSpotify,
    SpotifyAccount,
    Player,
    ApiKey,
    DeviceName,
    Theme,
    ScrollText,
    Lyrics,
    LyricsMotion,
    Bars,
    Discord,
    Version,
    CheckUpdates,
    EvenVolume,
    Mouse,
    Notify,
    SearchPrefer,
    TimedLyrics,
    ListenBrainz,
    Setup,
}

pub enum Line {
    Header(&'static str, Option<Source>),
    Item(Item),
    Gap,
}

pub const LINES: &[Line] = &[
    Line::Header("YOUTUBE MUSIC", Some(Source::YouTube)),
    Line::Item(Item::UseYouTube),
    Line::Item(Item::YouTubeAccount),
    Line::Item(Item::Browser),
    Line::Item(Item::Audio),
    Line::Item(Item::EvenVolume),
    Line::Gap,
    Line::Header("SPOTIFY", Some(Source::Spotify)),
    Line::Item(Item::UseSpotify),
    Line::Item(Item::SpotifyAccount),
    Line::Item(Item::Player),
    Line::Item(Item::ApiKey),
    Line::Item(Item::DeviceName),
    Line::Gap,
    Line::Header("LOOK", None),
    Line::Item(Item::Theme),
    Line::Item(Item::ScrollText),
    Line::Item(Item::Lyrics),
    Line::Item(Item::LyricsMotion),
    Line::Item(Item::TimedLyrics),
    Line::Item(Item::Bars),
    Line::Gap,
    Line::Header("SHARING", None),
    Line::Item(Item::Discord),
    Line::Item(Item::ListenBrainz),
    Line::Gap,
    Line::Header("HUM", None),
    Line::Item(Item::Setup),
    Line::Item(Item::Version),
    Line::Item(Item::CheckUpdates),
    Line::Item(Item::Mouse),
    Line::Item(Item::SearchPrefer),
    Line::Item(Item::Notify),
];

pub fn items() -> Vec<Item> {
    LINES.iter().filter_map(|l| if let Line::Item(i) = l { Some(*i) } else { None }).collect()
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Job {
    YouTubeLogin,
    SpotifyLogin,
    SoloistInstall,
    SoloistKey,
    ListenBrainz,
    Programs,
}

/// yt-dlp browser names and how hum shows them.
pub const BROWSERS: &[(&str, &str)] = &[
    ("window", "A sign-in window"),
    ("chrome", "Chrome"),
    ("firefox", "Firefox"),
    ("safari", "Safari"),
    ("brave", "Brave"),
    ("edge", "Edge"),
    ("zen", "Zen"),
    ("chromium", "Chromium"),
    ("vivaldi", "Vivaldi"),
    ("opera", "Opera"),
];

const PREMIUM_FORMAT: &str = "141/bestaudio";
const BEST_FORMAT: &str = "bestaudio";

#[derive(Default)]
pub struct Settings {
    /// Index into `items()`.
    pub sel: usize,
    pub offset: usize,
    /// The field being typed into, with what's typed so far.
    pub edit: Option<(Item, String)>,
    pub jobs: HashSet<Job>,
    pub spotify_name: Option<String>,
    /// The pairing code of a Spotify sign-in in progress.
    pub spotify_code: Option<String>,
    /// Who ListenBrainz says the token belongs to, once checked.
    pub listenbrainz_name: Option<String>,
    name_asked: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Plain,
    Dim,
    Ok,
    Warn,
    Error,
    Busy,
}

pub struct View {
    pub label: &'static str,
    pub value: String,
    pub tone: Tone,
    /// Enter or space steps through the values.
    pub choice: bool,
    /// What enter does, for the hint.
    pub action: Option<&'static str>,
    pub secret: bool,
}

fn view(label: &'static str, value: impl Into<String>, tone: Tone) -> View {
    View { label, value: value.into(), tone, choice: false, action: None, secret: false }
}

fn source_of(item: Item) -> Option<Source> {
    match item {
        Item::YouTubeAccount | Item::Browser | Item::Audio | Item::EvenVolume => Some(Source::YouTube),
        Item::SpotifyAccount | Item::Player | Item::ApiKey | Item::DeviceName => Some(Source::Spotify),
        _ => None,
    }
}

impl App {
    fn browser(&self) -> (usize, &'static str, &'static str) {
        let name = self.cfg.youtube.browser.as_deref().unwrap_or("window");
        let i = BROWSERS.iter().position(|(k, _)| *k == name).unwrap_or(0);
        (i, BROWSERS[i].0, BROWSERS[i].1)
    }

    fn source_on(&self, s: Source) -> bool {
        match s {
            Source::YouTube => self.cfg.youtube.enabled,
            Source::Spotify => self.cfg.spotify.enabled,
        }
    }

    pub fn setting_view(&self, item: Item) -> View {
        let busy = |j: Job| self.settings.jobs.contains(&j);
        let on_off = |label, on: bool| View {
            choice: true,
            action: Some("switch"),
            ..view(label, if on { "On" } else { "Off" }, if on { Tone::Plain } else { Tone::Dim })
        };
        let mut v = match item {
            Item::UseYouTube => on_off("Use YouTube Music", self.cfg.youtube.enabled),
            Item::UseSpotify => on_off("Use Spotify", self.cfg.spotify.enabled),
            Item::YouTubeAccount => {
                let (_, key, browser) = self.browser();
                let mut v = if busy(Job::YouTubeLogin) && key == "window" {
                    view("Account", "Waiting for the sign-in", Tone::Busy)
                } else if busy(Job::YouTubeLogin) {
                    view("Account", format!("Reading your sign-in from {browser}"), Tone::Busy)
                } else if self.yt.is_some() {
                    let liked = self
                        .pages
                        .get(&PageKey::Liked(Source::YouTube))
                        .filter(|p| p.loaded && p.error.is_none())
                        .map(|p| p.rows.iter().filter(|r| matches!(r, crate::model::Row::Track(_))).count());
                    match liked {
                        Some(n) => {
                            view("Account", format!("Signed in · {} liked songs", crate::app::thousands(n)), Tone::Ok)
                        }
                        None => view("Account", "Signed in", Tone::Ok),
                    }
                } else if self.yt_err.as_ref().is_some_and(|e| e.title.contains("signed out")) {
                    view("Account", "Signed out", Tone::Error)
                } else {
                    view("Account", "Not signed in", Tone::Error)
                };
                v.action = match () {
                    _ if busy(Job::YouTubeLogin) => None,
                    _ if self.yt.is_some() => Some("sign in again"),
                    _ => Some("sign in"),
                };
                v
            }
            Item::Browser => View { choice: true, ..view("Sign in from", self.browser().2, Tone::Plain) },
            Item::Audio => {
                let f = self.cfg.youtube.format.as_str();
                let label = match f {
                    PREMIUM_FORMAT => "256k AAC (Premium)".to_string(),
                    BEST_FORMAT => "Best available".to_string(),
                    other => other.to_string(),
                };
                View { choice: true, ..view("Audio quality", label, Tone::Plain) }
            }
            Item::SpotifyAccount => {
                let mut v = if busy(Job::SpotifyLogin) {
                    match &self.settings.spotify_code {
                        Some(c) => view("Account", format!("Approve in your browser · code {c}"), Tone::Busy),
                        None => view("Account", "Asking Spotify for a code", Tone::Busy),
                    }
                } else if self.sp_connecting {
                    view("Account", "Connecting", Tone::Busy)
                } else if self.sp.is_some() {
                    match &self.settings.spotify_name {
                        Some(n) => view("Account", format!("Signed in as {n}"), Tone::Ok),
                        None => view("Account", "Signed in", Tone::Ok),
                    }
                } else {
                    view("Account", "Not signed in", Tone::Error)
                };
                v.action = match () {
                    _ if busy(Job::SpotifyLogin) => None,
                    _ if self.sp.is_some() => Some("sign in again"),
                    _ => Some("sign in"),
                };
                v
            }
            Item::Player => {
                let d = &self.cfg.spotify.device_name;
                let mut v = if busy(Job::SoloistInstall) {
                    view("Player", "Downloading Soloist", Tone::Busy)
                } else {
                    match &self.soloist_state {
                        SoloistState::Off => view("Player", "Off", Tone::Dim),
                        SoloistState::NotInstalled => view("Player", "Soloist isn't installed", Tone::Error),
                        SoloistState::Starting => view("Player", "Starting Soloist", Tone::Busy),
                        SoloistState::NeedsKey => view("Player", "Soloist needs its API key", Tone::Error),
                        SoloistState::NeedsPairing => {
                            view("Player", format!("In Spotify, open devices and pick {d}"), Tone::Warn)
                        }
                        SoloistState::Ready => view("Player", format!("Ready as {d}"), Tone::Ok),
                        SoloistState::Failed(m) => view("Player", m.clone(), Tone::Error),
                    }
                };
                v.action = Some(match &self.soloist_state {
                    SoloistState::NotInstalled => "install",
                    SoloistState::Failed(m) if m.contains("expired") => "update",
                    _ => "restart",
                });
                v
            }
            Item::ApiKey => {
                let mut v = if busy(Job::SoloistKey) {
                    view("Soloist API key", "Saving", Tone::Busy)
                } else {
                    match self.soloist_state {
                        SoloistState::NotInstalled => view("Soloist API key", "Install the player first", Tone::Dim),
                        SoloistState::NeedsKey => view("Soloist API key", "Not set", Tone::Error),
                        _ => view("Soloist API key", "Hidden. Enter a new one to replace it", Tone::Dim),
                    }
                };
                v.action = Some(if config::soloist_has_key() { "replace" } else { "add" });
                v.secret = true;
                v
            }
            Item::DeviceName => {
                View { action: Some("edit"), ..view("Device name", self.cfg.spotify.device_name.clone(), Tone::Plain) }
            }
            Item::Theme => {
                let label = match self.cfg.theme.as_str() {
                    "dark" => "Dark".to_string(),
                    "light" => "Light".to_string(),
                    _ => format!("Auto ({})", if self.auto_light { "light" } else { "dark" }),
                };
                View { choice: true, ..view("Theme", label, Tone::Plain) }
            }
            Item::ScrollText => {
                let label = if self.cfg.scroll_text { "On" } else { "Off" };
                View { choice: true, ..view("Scroll long titles", label.to_string(), Tone::Plain) }
            }
            Item::Lyrics => {
                let label = if self.cfg.lyrics { "On" } else { "Off" };
                View { choice: true, ..view("Lyrics in now playing", label.to_string(), Tone::Plain) }
            }
            Item::LyricsMotion => {
                let label = if self.cfg.lyrics_motion { "On" } else { "Off" };
                View { choice: true, ..view("Lyrics glide", label.to_string(), Tone::Plain) }
            }
            Item::TimedLyrics => {
                let label = if self.cfg.lrclib { "On" } else { "Off" };
                View { choice: true, ..view("Timed lyrics from LRCLIB", label.to_string(), Tone::Plain) }
            }
            Item::SearchPrefer => {
                let label = match self.cfg.search_prefer.as_str() {
                    "spotify" => "Spotify's",
                    "youtube" => "YouTube Music's",
                    _ => "Show both",
                };
                View { choice: true, ..view("Found on both in search", label.to_string(), Tone::Plain) }
            }
            Item::Notify => {
                let label = if self.cfg.notify { "On" } else { "Off" };
                View { choice: true, ..view("Notify on a new song", label.to_string(), Tone::Plain) }
            }
            Item::Mouse => {
                let label = if self.cfg.mouse { "On" } else { "Off" };
                View { choice: true, ..view("Mouse", label.to_string(), Tone::Plain) }
            }
            Item::Bars => {
                let label = if self.cfg.bars { "On" } else { "Off" };
                View { choice: true, ..view("Bars under the cover", label.to_string(), Tone::Plain) }
            }
            Item::Discord => {
                use crate::discord::{CLIENT_ID, Link};
                let (label, tone) = match (self.cfg.discord, self.discord.as_ref().map(|d| d.link())) {
                    _ if CLIENT_ID.is_empty() => ("Not available in this build", Tone::Dim),
                    (false, _) => ("Off", Tone::Plain),
                    (true, Some(Link::Connected)) => ("On", Tone::Ok),
                    (true, _) => ("On · waiting for the Discord app", Tone::Plain),
                };
                View { choice: !CLIENT_ID.is_empty(), ..view("Discord status", label, tone) }
            }
            Item::ListenBrainz => {
                let mut v = match (&self.listenbrainz, &self.settings.listenbrainz_name) {
                    _ if busy(Job::ListenBrainz) => view("ListenBrainz", "Checking the token", Tone::Busy),
                    (None, _) => view("ListenBrainz", "Off", Tone::Plain),
                    (Some(lb), _) if lb.rejected() => {
                        view("ListenBrainz", "Token turned down. Enter a new one", Tone::Error)
                    }
                    (Some(_), Some(name)) => view("ListenBrainz", format!("Sending your listens as {name}"), Tone::Ok),
                    (Some(_), None) => view("ListenBrainz", "Sending your listens", Tone::Ok),
                };
                v.action = Some("enter token");
                v.secret = true;
                v
            }
            Item::Version => match &self.newer {
                Some(v) => View {
                    action: Some("how to update"),
                    ..view("Version", format!("{} · {v} is out", crate::update::version()), Tone::Warn)
                },
                None => view("Version", crate::update::version(), Tone::Plain),
            },
            Item::CheckUpdates => on_off("Look for new versions", self.cfg.check_updates),
            Item::Setup => {
                let mut v = if self.setup_done() {
                    view("Setup", "Done", Tone::Ok)
                } else {
                    view("Setup", "Steps left", Tone::Warn)
                };
                v.action = Some("open");
                v
            }
            Item::EvenVolume => on_off("Even out loudness", self.cfg.youtube.even_volume),
        };
        if source_of(item).is_some_and(|s| !self.source_on(s)) {
            v.tone = Tone::Dim;
            v.action = None;
            v.choice = false;
        }
        v
    }

    pub(crate) fn toggle_lyrics(&mut self) {
        self.cfg.lyrics = !self.cfg.lyrics;
        self.persist(&["lyrics"], self.cfg.lyrics);
    }

    pub(crate) fn toggle_bars(&mut self) {
        self.cfg.bars = !self.cfg.bars;
        self.persist(&["bars"], self.cfg.bars);
    }

    fn persist(&mut self, path: &[&str], value: impl Into<toml_edit::Value>) {
        if let Err(e) = config::save(path, value) {
            self.say(Kind::Error, format!("Couldn't save the config: {}", first_line(&e)));
        }
    }

    pub(crate) fn settings_opened(&mut self) {
        if self.settings.name_asked || self.settings.spotify_name.is_some() {
            return;
        }
        if let Some(sp) = self.sp.clone() {
            self.settings.name_asked = true;
            let tx = self.tx.clone();
            tokio::spawn(async move {
                if let Ok(n) = sp.display_name().await {
                    let _ = tx.send(AppMsg::SpotifyName(n));
                }
            });
        }
    }

    pub(crate) fn settings_refresh(&mut self) {
        self.settings.name_asked = false;
        self.settings.spotify_name = None;
        self.connect_sources();
        self.settings_opened();
    }

    /// Whether ← → change this row rather than move between tabs. Not on the rows that turn a
    /// service on or off: the first of them is where Settings opens, and ← there leaves it.
    pub(crate) fn arrows_change(&self, item: Item) -> bool {
        !matches!(item, Item::UseYouTube | Item::UseSpotify) && self.setting_view(item).choice
    }

    /// Keys on the Settings page. Returns false for keys it leaves alone.
    pub(crate) fn settings_key(&mut self, k: KeyEvent) -> bool {
        let all = items();
        let item = all[self.settings.sel.min(all.len() - 1)];
        let view = self.setting_view(item);
        let choice = view.choice;
        let arrows = self.arrows_change(item);
        match k.code {
            KeyCode::Char('j') | KeyCode::Down => self.settings.sel = (self.settings.sel + 1).min(all.len() - 1),
            KeyCode::Char('k') | KeyCode::Up => self.settings.sel = self.settings.sel.saturating_sub(1),
            KeyCode::Char('g') | KeyCode::Home => self.settings.sel = 0,
            KeyCode::Char('G') | KeyCode::End => self.settings.sel = all.len() - 1,
            // ← → step through a value's choices; an on/off one goes On with → and Off with ←.
            KeyCode::Right | KeyCode::Left if arrows => {
                let dir = if k.code == KeyCode::Right { 1 } else { -1 };
                let on_off = matches!(view.value.as_str(), "On" | "Off");
                if !(on_off && (view.value == "On") == (dir > 0)) {
                    self.cycle(item, dir);
                }
            }
            KeyCode::Enter => self.activate_setting(item),
            KeyCode::Char(' ') if choice => self.cycle(item, 1),
            _ => return false,
        }
        true
    }

    pub(crate) fn settings_edit_key(&mut self, k: KeyEvent) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let Some((item, buf)) = &mut self.settings.edit else { return };
        let item = *item;
        match k.code {
            KeyCode::Esc => self.settings.edit = None,
            KeyCode::Enter => {
                let text = std::mem::take(buf);
                self.settings.edit = None;
                self.save_edit(item, text);
            }
            KeyCode::Char('u') if ctrl => buf.clear(),
            KeyCode::Backspace => {
                buf.pop();
            }
            KeyCode::Char(c) if !ctrl => buf.push(c),
            _ => {}
        }
    }

    pub(crate) fn settings_paste(&mut self, s: &str) {
        if let Some((_, buf)) = &mut self.settings.edit {
            buf.push_str(s.lines().next().unwrap_or("").trim());
        }
    }

    pub(crate) fn activate_setting(&mut self, item: Item) {
        if source_of(item).is_some_and(|s| !self.source_on(s)) {
            let name = source_of(item).map(Source::name).unwrap_or_default();
            self.say(Kind::Info, format!("Turn on {name} first."));
            return;
        }
        match item {
            Item::UseYouTube
            | Item::UseSpotify
            | Item::Browser
            | Item::Audio
            | Item::Theme
            | Item::ScrollText
            | Item::Lyrics
            | Item::LyricsMotion
            | Item::Bars
            | Item::CheckUpdates
            | Item::EvenVolume
            | Item::Mouse
            | Item::Notify
            | Item::SearchPrefer
            | Item::TimedLyrics
            | Item::Discord => self.cycle(item, 1),
            // Says what to run; hum doesn't replace itself.
            Item::Version => {
                if self.newer.is_some() {
                    self.say(Kind::Info, format!("Run {} to update, then start hum again.", crate::update::command()));
                }
            }
            Item::YouTubeAccount => {
                let (_, key, name) = self.browser();
                if key == "window" {
                    self.say(Kind::Info, "Sign in to YouTube Music in the window that opened.");
                } else {
                    self.say(
                        Kind::Info,
                        format!("Reading your sign-in from {name}. macOS may ask for keychain access."),
                    );
                }
                self.run_job(Job::YouTubeLogin, async move { crate::setup::youtube_cookies(Some(key)).await });
            }
            Item::Setup => self.open_guide(),
            Item::DeviceName => {
                let cur = self.cfg.spotify.device_name.clone();
                self.settings.edit = Some((Item::DeviceName, cur));
            }
            Item::ListenBrainz => {
                self.settings.edit = Some((Item::ListenBrainz, String::new()));
                let stop = if self.listenbrainz.is_some() { " Enter nothing to stop sending." } else { "" };
                self.say(
                    Kind::Info,
                    format!("Paste your token from listenbrainz.org/settings and press enter. It isn't shown.{stop}"),
                );
            }
            Item::ApiKey => {
                if self.soloist_state == SoloistState::NotInstalled {
                    self.say(Kind::Info, "Install the player first.");
                    return;
                }
                self.settings.edit = Some((Item::ApiKey, String::new()));
                self.say(Kind::Info, "Paste the key and press enter. It isn't shown and goes straight to Soloist.");
            }
            Item::SpotifyAccount => {
                self.settings.spotify_code = None;
                let tx = self.tx.clone();
                self.run_job(Job::SpotifyLogin, async move {
                    let pending = spotify::session::begin().await?;
                    let _ = tx.send(AppMsg::SpotifyCode(pending.code().to_string()));
                    let _ = open::that(pending.url());
                    let session = tokio::time::timeout(Duration::from_secs(600), pending.finish())
                        .await
                        .map_err(|_| anyhow!("the sign-in code ran out; try again"))??;
                    Spotify::from_session(session).display_name().await
                });
            }
            Item::Player => match &self.soloist_state {
                SoloistState::NotInstalled => self.install_soloist(),
                SoloistState::Failed(m) if m.contains("expired") => self.install_soloist(),
                _ => self.restart_soloist(),
            },
        }
    }

    fn install_soloist(&mut self) {
        let dest = self.cfg.soloist_path();
        self.run_job(Job::SoloistInstall, async move { crate::setup::install_soloist(&dest).await });
    }

    pub(crate) fn cycle(&mut self, item: Item, dir: i32) {
        match item {
            Item::UseYouTube => self.set_source_enabled(Source::YouTube, !self.cfg.youtube.enabled),
            Item::UseSpotify => self.set_source_enabled(Source::Spotify, !self.cfg.spotify.enabled),
            Item::Browser => {
                let (i, _, _) = self.browser();
                let n = BROWSERS.len() as i32;
                let j = ((i as i32 + dir).rem_euclid(n)) as usize;
                self.cfg.youtube.browser = Some(BROWSERS[j].0.to_string());
                self.persist(&["youtube", "browser"], BROWSERS[j].0);
            }
            Item::Audio => {
                let next = if self.cfg.youtube.format == PREMIUM_FORMAT { BEST_FORMAT } else { PREMIUM_FORMAT };
                self.cfg.youtube.format = next.to_string();
                self.persist(&["youtube", "format"], next);
                if let Some(m) = &self.mpv {
                    m.set_format(next);
                }
                self.say(Kind::Info, "Applies from the next song.");
            }
            Item::SearchPrefer => {
                const ORDER: [&str; 3] = ["both", "spotify", "youtube"];
                let i = ORDER.iter().position(|t| *t == self.cfg.search_prefer).unwrap_or(0) as i32;
                let next = ORDER[((i + dir).rem_euclid(3)) as usize];
                self.cfg.search_prefer = next.to_string();
                self.persist(&["search_prefer"], next);
                if self.pages.contains_key(&PageKey::Search) {
                    self.rebuild_search_rows();
                }
            }
            Item::Theme => {
                const ORDER: [&str; 3] = ["auto", "dark", "light"];
                let i = ORDER.iter().position(|t| *t == self.cfg.theme).unwrap_or(0) as i32;
                let next = ORDER[((i + dir).rem_euclid(3)) as usize];
                self.cfg.theme = next.to_string();
                self.persist(&["theme"], next);
                let light = match next {
                    "light" => true,
                    "dark" => false,
                    _ => self.auto_light,
                };
                self.theme = Theme::new(light, &self.cfg.colors);
            }
            Item::ScrollText => {
                self.cfg.scroll_text = !self.cfg.scroll_text;
                self.persist(&["scroll_text"], self.cfg.scroll_text);
            }
            Item::Lyrics => self.toggle_lyrics(),
            Item::LyricsMotion => {
                self.cfg.lyrics_motion = !self.cfg.lyrics_motion;
                self.persist(&["lyrics_motion"], self.cfg.lyrics_motion);
            }
            Item::Bars => self.toggle_bars(),
            Item::TimedLyrics => {
                self.cfg.lrclib = !self.cfg.lrclib;
                self.persist(&["lrclib"], self.cfg.lrclib);
            }
            Item::Notify => {
                self.cfg.notify = !self.cfg.notify;
                self.persist(&["notify"], self.cfg.notify);
            }
            Item::Mouse => {
                self.cfg.mouse = !self.cfg.mouse;
                self.persist(&["mouse"], self.cfg.mouse);
                crate::ui::mouse(self.cfg.mouse);
            }
            Item::Discord if !crate::discord::CLIENT_ID.is_empty() => {
                self.cfg.discord = !self.cfg.discord;
                self.persist(&["discord"], self.cfg.discord);
            }
            Item::EvenVolume => {
                self.cfg.youtube.even_volume = !self.cfg.youtube.even_volume;
                self.persist(&["youtube", "even_volume"], self.cfg.youtube.even_volume);
                if let Some(m) = &self.mpv {
                    m.set_even(self.cfg.youtube.even_volume);
                }
            }
            Item::CheckUpdates => {
                self.cfg.check_updates = !self.cfg.check_updates;
                self.persist(&["check_updates"], self.cfg.check_updates);
                if self.cfg.check_updates {
                    self.check_updates();
                } else {
                    self.newer = None;
                }
            }
            _ => {}
        }
    }

    fn set_source_enabled(&mut self, src: Source, on: bool) {
        match src {
            Source::YouTube => {
                self.cfg.youtube.enabled = on;
                self.persist(&["youtube", "enabled"], on);
            }
            Source::Spotify => {
                self.cfg.spotify.enabled = on;
                self.persist(&["spotify", "enabled"], on);
            }
        }
        if on {
            self.connect_sources();
            match src {
                Source::YouTube => self.start_mpv(),
                Source::Spotify => self.start_soloist(),
            }
            self.refresh_source(src);
        } else {
            if self.now.source == Some(src) {
                self.stop();
            }
            match src {
                Source::YouTube => self.mpv = None,
                Source::Spotify => {
                    self.soloist = None;
                    self.soloist_state = SoloistState::Off;
                }
            }
            self.pages.retain(|k, _| k.source() != Some(src));
            self.connect_sources();
        }
        self.build_tabs();
    }

    pub(crate) fn save_edit(&mut self, item: Item, text: String) {
        let text = text.trim().to_string();
        match item {
            Item::DeviceName if !text.is_empty() => {
                self.cfg.spotify.device_name = text.clone();
                self.persist(&["spotify", "device_name"], text.as_str());
                self.restart_soloist();
            }
            Item::ApiKey if !text.is_empty() => {
                let bin = self.cfg.soloist_path();
                self.run_job(Job::SoloistKey, async move {
                    tokio::task::spawn_blocking(move || crate::setup::set_soloist_key(&bin, &text)).await??;
                    Ok(String::new())
                });
            }
            Item::ListenBrainz if text.is_empty() => {
                if self.listenbrainz.take().is_some() {
                    self.settings.listenbrainz_name = None;
                    match crate::listenbrainz::save_token(None) {
                        Ok(()) => self.say(Kind::Ok, "Stopped sending listens to ListenBrainz"),
                        Err(e) => self.say(Kind::Error, first_line(&e)),
                    }
                }
            }
            Item::ListenBrainz => {
                let http = self.http.clone();
                self.run_job(Job::ListenBrainz, async move {
                    let name = crate::listenbrainz::check(&http, &text).await?;
                    crate::listenbrainz::save_token(Some(&text))?;
                    Ok(name)
                });
            }
            _ => {}
        }
    }

    pub(crate) fn run_job<F>(&mut self, job: Job, fut: F)
    where
        F: Future<Output = anyhow::Result<String>> + Send + 'static,
    {
        if !self.settings.jobs.insert(job) {
            return;
        }
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let r = fut.await.map_err(|e| first_line(&e));
            let _ = tx.send(AppMsg::Job(job, r));
        });
    }

    pub(crate) fn on_job(&mut self, job: Job, r: Result<String, String>) {
        self.settings.jobs.remove(&job);
        match (job, r) {
            (Job::YouTubeLogin, Ok(line)) => {
                self.say(Kind::Ok, line.trim_end_matches('.').to_string());
                self.connect_sources();
                self.refresh_source(Source::YouTube);
                self.restart_mpv();
            }
            (Job::SpotifyLogin, Ok(name)) => {
                self.settings.spotify_code = None;
                self.say(Kind::Ok, format!("Signed in to Spotify as {name}"));
                // Possibly another account: drop the old session.
                self.sp = None;
                self.connect_sources();
                self.settings.spotify_name = Some(name);
                self.refresh_source(Source::Spotify);
            }
            (Job::SoloistInstall, Ok(v)) => {
                self.say(Kind::Ok, format!("Installed Soloist {v}").trim().to_string());
                self.restart_soloist();
            }
            (Job::SoloistKey, Ok(_)) => {
                self.say(Kind::Ok, "Saved the API key");
                self.restart_soloist();
            }
            (Job::Programs, Ok(list)) => {
                self.say(Kind::Ok, format!("Installed {list}"));
                if let Some(g) = &mut self.guide {
                    g.missing = crate::setup::missing_programs();
                }
                self.start_mpv();
            }
            (Job::ListenBrainz, Ok(name)) => {
                self.say(Kind::Ok, format!("Sending your listens to ListenBrainz as {name}"));
                self.settings.listenbrainz_name = Some(name);
                self.listenbrainz = crate::listenbrainz::load_token()
                    .map(|t| crate::listenbrainz::ListenBrainz::start(self.http.clone(), t));
            }
            (Job::SpotifyLogin, Err(e)) => {
                self.settings.spotify_code = None;
                self.say(Kind::Error, format!("Spotify sign-in didn't finish: {e}"))
            }
            (_, Err(e)) => self.say(Kind::Error, e),
        }
    }

    pub(crate) fn start_mpv(&mut self) {
        let Some(ptx) = self.ptx.clone() else { return };
        if !self.cfg.youtube.enabled || self.mpv.is_some() {
            return;
        }
        match Mpv::spawn(&self.cfg, ptx) {
            Ok(m) => self.mpv = Some(m),
            Err(e) => self.say(Kind::Error, first_line(&e)),
        }
    }

    pub(crate) fn start_soloist(&mut self) {
        let Some(ptx) = self.ptx.clone() else { return };
        if !self.cfg.spotify.enabled {
            self.soloist_state = SoloistState::Off;
            return;
        }
        if self.soloist.is_some() || self.settings.jobs.contains(&Job::SoloistInstall) {
            return;
        }
        // Keep Soloist current without being asked: builds stop after 90 days.
        let bin = self.cfg.soloist_path();
        let managed = self.cfg.spotify.soloist.is_none();
        let stale = bin.exists() && crate::setup::soloist_days_left(&bin).is_some_and(|d| d < 7);
        if managed && crate::setup::soloist_url().is_some() && (!bin.exists() || stale) {
            self.soloist_state = SoloistState::Starting;
            self.say(
                Kind::Info,
                if stale { "Updating Soloist, Spotify's player…" } else { "Installing Soloist, Spotify's player…" },
            );
            self.run_job(Job::SoloistInstall, async move { crate::setup::install_soloist(&bin).await });
            return;
        }
        // Without its key Soloist only stops again. Settings and `hum login soloist` add one.
        if !config::soloist_has_key() {
            self.soloist_state = SoloistState::NeedsKey;
            self.soloist_err = Some("Spotify playback needs Soloist's API key. Add it in Settings.".into());
            return;
        }
        match Soloist::spawn(&self.cfg, ptx) {
            Ok(s) => {
                self.soloist = Some(s);
                self.soloist_state = SoloistState::Starting;
                self.soloist_err = None;
            }
            Err(e) => {
                if self.cfg.soloist_path().exists() {
                    self.soloist_state = SoloistState::Failed(first_line(&e));
                    self.soloist_err = Some(first_line(&e));
                } else {
                    self.soloist_state = SoloistState::NotInstalled;
                    self.soloist_err = Some("Spotify playback needs Soloist. Install it in Settings.".into());
                }
            }
        }
    }

    /// Stop Soloist and start it again a moment later, once the old one is gone.
    pub(crate) fn restart_soloist(&mut self) {
        if !self.cfg.spotify.enabled {
            return;
        }
        if self.now.source == Some(Source::Spotify) {
            self.stop();
        }
        self.soloist = None;
        self.soloist_state = SoloistState::Starting;
        let tx = self.tx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(700)).await;
            let _ = tx.send(AppMsg::StartSoloist);
        });
    }

    /// mpv reads the cookie file when it starts, so a new sign-in needs a new mpv.
    fn restart_mpv(&mut self) {
        let busy = self.now.source == Some(Source::YouTube) && self.now.state != PlayState::Idle;
        if busy || !self.cfg.youtube.enabled {
            return;
        }
        self.mpv = None;
        let tx = self.tx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            let _ = tx.send(AppMsg::StartMpv);
        });
    }
}
