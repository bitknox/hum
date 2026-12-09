//! Spotify playback through Soloist, Spotify's own Connect player binary,
//! driven over its local WebSocket API.
//!
//! hum plays one Spotify song at a time from its own queue. Soloist has no
//! "song ended" event, so the end is inferred: the position reaching the
//! song's length, Spotify moving on to a song hum didn't ask for, or playback
//! stopping. Playlists you don't own play as a whole, with Spotify running
//! the track list ("context" playback).

use super::{Events, Kind, PlayerEvent, SoloistState, register_child, unregister_child};
use crate::config::{self, Config};
use crate::model::{Source, Track};
use crate::queue::Repeat;
use anyhow::{Context, Result, bail};
use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::io::Write;
use std::process::Stdio;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

enum Cmd {
    PlayTrack(Track),
    PlayContext(String),
    Resume,
    Pause,
    Seek(u64),
    Volume(u8),
    Next,
    Prev,
    Shuffle(bool),
    Repeat(Repeat),
    /// Become the account's playing device, taking over what plays elsewhere.
    Activate,
}

pub struct Soloist {
    tx: mpsc::UnboundedSender<Cmd>,
}

impl Soloist {
    pub fn spawn(cfg: &Config, events: Events) -> Result<Self> {
        let bin = cfg.soloist_path();
        if !bin.exists() {
            bail!("Soloist isn't installed. Run `hum soloist download`");
        }
        let dir = config::soloist_data_dir();
        let cache = config::soloist_cache_dir();
        std::fs::create_dir_all(&dir)?;
        std::fs::create_dir_all(&cache)?;
        stop_stale(&dir);

        let mut child = tokio::process::Command::new(&bin)
            .arg("-n")
            .arg(&cfg.spotify.device_name)
            .arg("-D")
            .arg(&dir)
            .arg("-C")
            .arg(&cache)
            .args(["-z", "512", "-w", "127.0.0.1:0", "-v"])
            .arg("-i")
            .arg(cfg.volume.min(100).to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .with_context(|| format!("couldn't start {}", bin.display()))?;
        let pid = child.id();
        register_child(pid);

        let (line_tx, line_rx) = mpsc::unbounded_channel::<String>();
        if let Some(out) = child.stdout.take() {
            let tx = line_tx.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(out).lines();
                while let Ok(Some(l)) = lines.next_line().await {
                    let _ = tx.send(l);
                }
            });
        }
        if let Some(err) = child.stderr.take() {
            let tx = line_tx;
            tokio::spawn(async move {
                let mut lines = BufReader::new(err).lines();
                while let Ok(Some(l)) = lines.next_line().await {
                    let _ = tx.send(l);
                }
            });
        }

        let (tx, rx) = mpsc::unbounded_channel();
        let device = cfg.spotify.device_name.clone();
        tokio::spawn(async move {
            let mut s = Session::new(events.clone(), device);
            if let Err(e) = s.run(child, line_rx, rx).await {
                let _ = events.send(PlayerEvent::Notice(Kind::Error, format!("{e:#}")));
                let _ = events.send(PlayerEvent::Soloist(SoloistState::Failed(format!("{e:#}"))));
            }
            unregister_child(pid);
        });
        Ok(Self { tx })
    }

    pub fn play_track(&self, t: &Track) {
        let _ = self.tx.send(Cmd::PlayTrack(t.clone()));
    }
    pub fn play_context(&self, uri: &str) {
        let _ = self.tx.send(Cmd::PlayContext(uri.to_string()));
    }
    pub fn resume(&self) {
        let _ = self.tx.send(Cmd::Resume);
    }
    pub fn pause(&self) {
        let _ = self.tx.send(Cmd::Pause);
    }
    pub fn seek(&self, ms: u64) {
        let _ = self.tx.send(Cmd::Seek(ms));
    }
    pub fn volume(&self, v: u8) {
        let _ = self.tx.send(Cmd::Volume(v));
    }
    pub fn next(&self) {
        let _ = self.tx.send(Cmd::Next);
    }
    pub fn prev(&self) {
        let _ = self.tx.send(Cmd::Prev);
    }
    pub fn shuffle(&self, on: bool) {
        let _ = self.tx.send(Cmd::Shuffle(on));
    }
    pub fn repeat(&self, r: Repeat) {
        let _ = self.tx.send(Cmd::Repeat(r));
    }
    pub fn activate(&self) {
        let _ = self.tx.send(Cmd::Activate);
    }
}

/// A Soloist left behind by a crash holds hum's data folder; stop it.
fn stop_stale(dir: &std::path::Path) {
    let Ok(text) = std::fs::read_to_string(dir.join("soloist.pid")) else { return };
    let Ok(pid) = text.trim().parse::<u32>() else { return };
    if crate::platform::process_name(pid).is_some_and(|n| n.contains("soloist")) {
        crate::platform::terminate_and_wait(pid);
    }
}

/// What hum asked Soloist to play.
struct Expect {
    uri: String,
    duration_ms: Option<u64>,
    context: bool,
}

struct Session {
    ev: Events,
    device: String,
    out: Option<mpsc::UnboundedSender<String>>,
    pending: Vec<String>,
    log: Option<std::fs::File>,
    logged_in: bool,
    expect: Option<Expect>,
    started: bool,
    ended_sent: bool,
    playing: bool,
    pos_ms: u64,
    pos_at: Instant,
    last_uri: Option<String>,
}

fn cmd(name: &str) -> Value {
    json!({ "type": "command", "command": name })
}

/// First value under `key` anywhere in `v`. Soloist's event shapes are only
/// partly documented, so fields are looked up by name, not by path.
fn find<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    match v {
        Value::Object(m) => m.get(key).or_else(|| m.values().find_map(|x| find(x, key))),
        Value::Array(a) => a.iter().find_map(|x| find(x, key)),
        _ => None,
    }
}

fn track_from_item(item: &Value) -> Option<Track> {
    let uri = item["uri"].as_str().filter(|u| !u.is_empty())?.to_string();
    let d = &item["decorations"];
    let name_of = |e: &Value| e["decorations"]["identity"]["name"].as_str().or(e["name"].as_str()).map(String::from);
    let title = d["identity"]["name"].as_str().or(item["name"].as_str()).unwrap_or("").to_string();
    // Soloist: decorations.creators[].entity; Web API style: artists[].name.
    let creators = d["creators"].as_array().or(item["creators"].as_array());
    let artist = match creators {
        Some(c) => c.iter().filter_map(|x| name_of(&x["entity"]).or_else(|| name_of(x))).collect::<Vec<_>>().join(", "),
        None => match &item["artists"] {
            Value::Array(a) => a.iter().filter_map(|x| x["name"].as_str()).collect::<Vec<_>>().join(", "),
            _ => String::new(),
        },
    };
    let album = name_of(&d["parent"]["entity"])
        .or_else(|| name_of(&item["parent"]["entity"]))
        .or_else(|| item["album"]["name"].as_str().map(String::from))
        .unwrap_or_default();
    let covers = d["visual_identity"]["cover"].as_array();
    let art = covers
        .and_then(|c| {
            ["large", "xlarge", "default"]
                .iter()
                .find_map(|size| c.iter().find(|x| x["size"].as_str() == Some(size)))
                .or(c.last())
        })
        .and_then(|x| x["url"].as_str())
        .or(item["album"]["images"][0]["url"].as_str())
        .map(String::from);
    // Only look inside this item, never in sibling data like the queue.
    let duration_ms = find(item, "duration_ms").and_then(Value::as_u64);
    Some(Track { source: Source::Spotify, id: uri, title, artist, album, duration_ms, art, ..Default::default() })
}

impl Session {
    fn new(ev: Events, device: String) -> Self {
        let log = std::fs::File::create(config::data_dir().join("soloist.log")).ok();
        Self {
            ev,
            device,
            out: None,
            pending: Vec::new(),
            log,
            logged_in: false,
            expect: None,
            started: false,
            ended_sent: false,
            playing: false,
            pos_ms: 0,
            pos_at: Instant::now(),
            last_uri: None,
        }
    }

    fn log(&mut self, prefix: &str, line: &str) {
        if let Some(f) = &mut self.log {
            let line: String = line.chars().take(6000).collect();
            let _ = writeln!(f, "{prefix} {line}");
        }
    }

    fn state(&self, s: SoloistState) {
        let _ = self.ev.send(PlayerEvent::Soloist(s));
    }

    fn notice(&self, kind: Kind, text: impl Into<String>) {
        let _ = self.ev.send(PlayerEvent::Notice(kind, text.into()));
    }

    /// Soloist turns down commands until it has signed in to Spotify, so they wait until then.
    fn send(&mut self, v: Value) {
        let text = v.to_string();
        match &self.out {
            Some(out) if self.logged_in => {
                let _ = out.send(text);
            }
            _ => self.pending.push(text),
        }
    }

    fn flush(&mut self) {
        if let Some(out) = &self.out {
            for text in std::mem::take(&mut self.pending) {
                let _ = out.send(text);
            }
        }
    }

    fn position(&self) -> u64 {
        if self.playing { self.pos_ms + self.pos_at.elapsed().as_millis() as u64 } else { self.pos_ms }
    }

    async fn run(
        &mut self,
        mut child: tokio::process::Child,
        mut lines: mpsc::UnboundedReceiver<String>,
        mut cmds: mpsc::UnboundedReceiver<Cmd>,
    ) -> Result<()> {
        let (ws_in_tx, mut ws_in) = mpsc::unbounded_channel::<String>();
        let mut tick = tokio::time::interval(Duration::from_millis(250));
        loop {
            tokio::select! {
                line = lines.recv() => {
                    let Some(line) = line else { continue };
                    // Soloist colours its log lines; the codes would break parsing.
                    let line = strip_ansi(&line);
                    self.log("·", &line);
                    if let Some(port) = self.handle_line(&line) {
                        self.connect(port, ws_in_tx.clone()).await;
                    }
                }
                msg = ws_in.recv() => {
                    if let Some(text) = msg {
                        self.log("<", &text);
                        if let Ok(v) = serde_json::from_str::<Value>(&text) {
                            self.handle_event(&v);
                        }
                    }
                }
                c = cmds.recv() => {
                    let Some(c) = c else { break };
                    self.handle_cmd(c);
                }
                _ = tick.tick() => self.check_end(),
                status = child.wait() => {
                    let code = status.ok().and_then(|s| s.code());
                    if code == Some(10) {
                        bail!("This Soloist build has expired");
                    }
                    bail!(
                        "Soloist stopped (exit {}). See {}",
                        code.map(|c| c.to_string()).unwrap_or("signal".into()),
                        config::data_dir().join("soloist.log").display()
                    );
                }
            }
        }
        Ok(())
    }

    /// Returns the WebSocket port once Soloist announces it.
    fn handle_line(&mut self, line: &str) -> Option<u16> {
        let lower = line.to_lowercase();
        if lower.contains("websocket server listening on") {
            let after = line.rsplit(':').next()?;
            let digits: String = after.trim().chars().take_while(char::is_ascii_digit).collect();
            return digits.parse().ok();
        }
        if lower.contains("waiting for login") {
            let d = self.device.clone();
            self.notice(Kind::Warn, format!("Soloist is waiting to pair. In Spotify, open devices and pick {d}."));
            self.state(SoloistState::NeedsPairing);
        } else if lower.contains("login failed") {
            self.notice(Kind::Error, "Spotify login failed for Soloist. Pick hum in Spotify's devices again.");
            self.state(SoloistState::NeedsPairing);
        } else if lower.contains("another session is running") {
            self.notice(
                Kind::Error,
                "Another Soloist is using hum's folder. Quit it, then restart the player in Settings.",
            );
            self.state(SoloistState::Failed("Another Soloist is running".into()));
        } else if lower.contains("client expired") {
            self.notice(Kind::Error, "This Soloist build has expired. Update it in Settings.");
            self.state(SoloistState::Failed("This Soloist build has expired".into()));
        } else if lower.contains("api key")
            && ["missing", "no api key", "invalid", "required", "not set"].iter().any(|w| lower.contains(w))
        {
            self.notice(Kind::Error, "Soloist has no API key. Add it in Settings.");
            self.state(SoloistState::NeedsKey);
        }
        None
    }

    async fn connect(&mut self, port: u16, inbound: mpsc::UnboundedSender<String>) {
        let url = format!("ws://127.0.0.1:{port}");
        let ws = match tokio_tungstenite::connect_async(url.as_str()).await {
            Ok((ws, _)) => ws,
            Err(e) => {
                self.notice(Kind::Error, format!("Couldn't reach Soloist: {e}"));
                return;
            }
        };
        let (mut sink, mut stream) = ws.split();
        let (out_tx, mut out_rx) = mpsc::unbounded_channel::<String>();
        tokio::spawn(async move {
            while let Some(text) = out_rx.recv().await {
                if sink.send(Message::Text(text.into())).await.is_err() {
                    break;
                }
            }
        });
        tokio::spawn(async move {
            while let Some(Ok(msg)) = stream.next().await {
                if let Message::Text(t) = msg
                    && inbound.send(t.to_string()).is_err()
                {
                    break;
                }
            }
        });
        // The one question Soloist answers before it has signed in. The rest waits for that.
        let _ = out_tx.send(cmd("get_auth_state").to_string());
        self.out = Some(out_tx);
        self.logged_in = false;
        self.pending.insert(0, cmd("get_state").to_string());
    }

    fn handle_cmd(&mut self, c: Cmd) {
        let v = match c {
            Cmd::PlayTrack(t) => {
                self.expect = Some(Expect { uri: t.id.clone(), duration_ms: t.duration_ms, context: false });
                self.started = false;
                self.ended_sent = false;
                self.pos_ms = 0;
                self.pos_at = Instant::now();
                let _ = self.ev.send(PlayerEvent::Loading(Source::Spotify));
                json!({ "type": "command", "command": "play", "uri": t.id })
            }
            Cmd::PlayContext(uri) => {
                self.expect = Some(Expect { uri: uri.clone(), duration_ms: None, context: true });
                self.started = false;
                self.ended_sent = false;
                self.last_uri = None;
                let _ = self.ev.send(PlayerEvent::Loading(Source::Spotify));
                json!({ "type": "command", "command": "play", "uri": uri })
            }
            Cmd::Resume => cmd("play"),
            Cmd::Pause => cmd("pause"),
            Cmd::Seek(ms) => {
                self.pos_ms = ms;
                self.pos_at = Instant::now();
                self.ended_sent = false;
                json!({ "type": "command", "command": "seek", "position_ms": ms })
            }
            Cmd::Volume(v) => json!({ "type": "command", "command": "set_volume", "volume": v.min(100) }),
            Cmd::Next => cmd("skip_next"),
            Cmd::Activate => cmd("activate"),
            Cmd::Prev => cmd("skip_prev"),
            Cmd::Shuffle(on) => json!({ "type": "command", "command": "set_shuffle", "enabled": on }),
            Cmd::Repeat(r) => {
                let (ctx, track) = match r {
                    Repeat::Off => (false, false),
                    Repeat::All => (true, false),
                    Repeat::One => (false, true),
                };
                self.send(json!({ "type": "command", "command": "set_repeat_context", "enabled": ctx }));
                json!({ "type": "command", "command": "set_repeat_track", "enabled": track })
            }
        };
        if !self.logged_in && self.pending.is_empty() {
            self.notice(Kind::Info, "Spotify is still starting; this plays once it's ready.");
        }
        self.send(v);
    }

    fn handle_event(&mut self, v: &Value) {
        let kind = v["type"].as_str().or(v["event"].as_str()).unwrap_or("");

        if kind == "error" {
            let msg = v["message"].as_str().unwrap_or("unknown error").to_string();
            if self.expect.is_some() && !self.started {
                self.expect = None;
                let _ = self.ev.send(PlayerEvent::Failed(Source::Spotify, msg));
            } else {
                self.notice(Kind::Error, format!("Spotify: {msg}"));
            }
            return;
        }

        if let Some(li) = v["logged_in"].as_bool() {
            if li && !self.logged_in {
                self.logged_in = true;
                self.flush();
                let _ = self.ev.send(PlayerEvent::SpotifyReady);
            } else if !li && self.logged_in && kind.contains("auth") {
                // Signed out after being signed in. While starting, Soloist says it isn't signed in
                // yet; a Soloist that was never paired says "waiting for login" instead.
                self.logged_in = false;
                self.state(SoloistState::NeedsPairing);
                let d = self.device.clone();
                self.notice(Kind::Warn, format!("Soloist is waiting to pair. In Spotify, open devices and pick {d}."));
            }
        }

        if kind == "queue_changed" {
            let up =
                v["upcoming"].as_array().into_iter().flatten().filter_map(|e| track_from_item(&e["item"])).collect();
            let _ = self.ev.send(PlayerEvent::SpotifyUpcoming(up));
            return;
        }

        // Only these carry the current song and its state. Others, like
        // queue_changed, list other songs and must not be read as "now".
        if !matches!(kind, "playback_state" | "track_changed" | "playback_changed" | "position_sync") {
            return;
        }
        if let Some(p) = v["position"]["position_ms"].as_u64() {
            self.pos_ms = p;
            self.pos_at = Instant::now();
        }
        if let Some(status) = v["status"].as_str() {
            self.on_status(&status.to_lowercase());
        }
        if v["item"].is_object() {
            self.on_item(&v["item"]);
        }
        if self.started && v["position"].is_object() && !self.ended_sent {
            let _ = self.ev.send(PlayerEvent::Position(Source::Spotify, self.pos_ms));
        }
    }

    fn on_status(&mut self, s: &str) {
        let was = self.playing;
        let stopped = s.contains("stop") || s.contains("idle") || s.contains("ended");
        self.playing = s.contains("play") && !s.contains("pause") && !stopped;
        if was != self.playing {
            self.pos_at = Instant::now();
        }
        let Some(exp) = &self.expect else { return };
        if !self.started || self.ended_sent {
            return;
        }
        if stopped && !exp.context {
            self.ended_sent = true;
            let _ = self.ev.send(PlayerEvent::Ended(Source::Spotify));
        } else if self.playing {
            let _ = self.ev.send(PlayerEvent::Playing(Source::Spotify, self.position()));
        } else if s.contains("pause") {
            let _ = self.ev.send(PlayerEvent::Paused(Source::Spotify, self.pos_ms));
        }
    }

    fn on_item(&mut self, item: &Value) {
        let Some(track) = track_from_item(item) else { return };
        let uri = track.id.clone();
        match &self.expect {
            Some(exp) if exp.context => {
                self.started = true;
                if self.last_uri.as_deref() != Some(&uri) {
                    self.last_uri = Some(uri);
                    let _ = self.ev.send(PlayerEvent::SpotifyTrack(track));
                    let _ = self.ev.send(if self.playing {
                        PlayerEvent::Playing(Source::Spotify, self.position())
                    } else {
                        PlayerEvent::Paused(Source::Spotify, self.pos_ms)
                    });
                }
            }
            Some(exp) => {
                if uri == exp.uri {
                    if !self.started {
                        self.started = true;
                        if let (None, Some(d)) = (exp.duration_ms, track.duration_ms) {
                            self.expect.as_mut().unwrap().duration_ms = Some(d);
                        }
                        let _ = self.ev.send(PlayerEvent::Playing(Source::Spotify, self.position()));
                    }
                } else if self.started && !self.ended_sent {
                    // Spotify moved on to something of its own: our song is over.
                    self.ended_sent = true;
                    let _ = self.ev.send(PlayerEvent::Ended(Source::Spotify));
                }
            }
            None => {
                // Someone played to hum from the Spotify app.
                if self.playing && self.last_uri.as_deref() != Some(&uri) {
                    self.last_uri = Some(uri.clone());
                    self.expect = Some(Expect { uri, duration_ms: None, context: true });
                    self.started = true;
                    let _ = self.ev.send(PlayerEvent::SpotifyTrack(track));
                    let _ = self.ev.send(PlayerEvent::Playing(Source::Spotify, self.position()));
                }
            }
        }
    }

    fn check_end(&mut self) {
        let Some(exp) = &self.expect else { return };
        if exp.context || !self.started || self.ended_sent || !self.playing {
            return;
        }
        if let Some(d) = exp.duration_ms
            && self.position() + 300 >= d
        {
            self.ended_sent = true;
            let _ = self.ev.send(PlayerEvent::Ended(Source::Spotify));
        }
    }
}

/// Remove terminal colour codes (ESC [ ... letter).
fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for c in chars.by_ref() {
                    if c.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A session with no Soloist and no log file, and what it sends and reports.
    fn session() -> (Session, mpsc::UnboundedReceiver<PlayerEvent>, mpsc::UnboundedReceiver<String>) {
        let (ev, events) = mpsc::unbounded_channel();
        let (out, sent) = mpsc::unbounded_channel();
        let s = Session {
            ev,
            device: "hum".into(),
            out: Some(out),
            pending: Vec::new(),
            log: None,
            logged_in: false,
            expect: None,
            started: false,
            ended_sent: false,
            playing: false,
            pos_ms: 0,
            pos_at: Instant::now(),
            last_uri: None,
        };
        (s, events, sent)
    }

    fn alarms(events: &mut mpsc::UnboundedReceiver<PlayerEvent>) -> usize {
        std::iter::from_fn(|| events.try_recv().ok())
            .filter(|e| {
                matches!(
                    e,
                    PlayerEvent::Notice(Kind::Warn | Kind::Error, _) | PlayerEvent::Soloist(SoloistState::NeedsPairing)
                )
            })
            .count()
    }

    #[test]
    fn commands_wait_until_soloist_has_signed_in() {
        let (mut s, mut events, mut sent) = session();
        s.handle_cmd(Cmd::Volume(40));
        s.handle_event(&json!({ "type": "auth_state", "logged_in": false }));
        assert!(sent.try_recv().is_err());
        assert_eq!(alarms(&mut events), 0, "starting up is not a sign-out");

        s.handle_event(&json!({ "type": "auth_state", "logged_in": true }));
        assert!(sent.try_recv().unwrap().contains("set_volume"));
        s.handle_cmd(Cmd::Pause);
        assert!(sent.try_recv().unwrap().contains("pause"));
    }

    #[test]
    fn signing_out_after_signing_in_asks_to_pair_again() {
        let (mut s, mut events, _sent) = session();
        s.handle_event(&json!({ "type": "auth_state", "logged_in": true }));
        s.handle_event(&json!({ "type": "auth_state", "logged_in": false }));
        assert_eq!(alarms(&mut events), 2);
    }

    #[test]
    fn reads_port_from_coloured_line() {
        let raw = "\x1b[2m· 22:17:12.100 I [f:1035 ] api: websocket server listening on 127.0.0.1:60651\x1b[0m";
        let line = strip_ansi(raw);
        assert!(line.ends_with("127.0.0.1:60651"));
        let after = line.rsplit(':').next().unwrap();
        let digits: String = after.trim().chars().take_while(char::is_ascii_digit).collect();
        assert_eq!(digits.parse::<u16>().unwrap(), 60651);
    }
}
