//! YouTube Music playback: one idle mpv process driven over its JSON IPC
//! socket. mpv hands the watch URL to yt-dlp with your cookies, which is
//! what unlocks Premium's 256k AAC stream. The next song in the queue is
//! looked up ahead (`ahead.rs`), so it starts without that wait. Loud songs are turned down to
//! sit level with the rest (`loudness.rs`).

use super::ahead::{Ahead, Asking, Ready};
use super::loudness::Loudness;
use super::{Events, Kind, PlayerEvent, register_child, unregister_child};
use crate::config::{self, Config};
use crate::model::Source;
use crate::platform::{self, IpcWriter};
use crate::youtube::watch_url;
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

enum Cmd {
    Load(String),
    /// An address looked up ahead, and the watch URL to fall back on.
    LoadReady(Ready, String),
    Pause(bool),
    Seek(f64),
    Volume(u8),
    /// mpv's volume-gain in dB, to even out the song's loudness.
    Gain(f32),
    Format(String),
    Stop,
}

pub struct Mpv {
    tx: mpsc::UnboundedSender<Cmd>,
    ahead: Ahead,
    loudness: Loudness,
    /// Whether songs are evened out, and the one playing.
    even: Arc<AtomicBool>,
    playing: Arc<Mutex<Option<String>>>,
}

impl Mpv {
    pub fn spawn(cfg: &Config, events: Events) -> Result<Self> {
        let sock = platform::mpv_ipc_path();
        #[cfg(unix)]
        let _ = std::fs::remove_file(&sock);
        std::fs::create_dir_all(config::data_dir())?;

        let mut cmd = tokio::process::Command::new("mpv");
        cmd.args([
            "--idle=yes",
            "--no-video",
            "--no-terminal",
            "--no-config",
            "--input-media-keys=no",
            "--audio-display=no",
            "--force-window=no",
        ])
        .arg(format!("--input-ipc-server={}", sock.display()))
        .arg(format!("--ytdl-format={}", cfg.youtube.format))
        .arg(format!("--volume={}", cfg.volume.min(100)))
        .arg(format!("--log-file={}", config::data_dir().join("mpv.log").display()));
        let cookies = cfg.cookies_path();
        if cookies.exists() {
            // -append takes one key=value, so commas in the path can't split it.
            cmd.arg(format!("--ytdl-raw-options-append=cookies={}", cookies.display()));
        }
        let mut extra: Vec<String> = cfg
            .youtube
            .ytdl_options
            .iter()
            .flat_map(|e| e.split(','))
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(String::from)
            .collect();
        // yt-dlp uses only Deno by itself; Node or Bun does as well when that's what's here.
        if !extra.iter().any(|p| p.starts_with("js-runtimes")) {
            extra.extend(crate::setup::js_runtime_option());
        }
        for pair in &extra {
            cmd.arg(format!("--ytdl-raw-options-append={pair}"));
        }
        let ahead = Ahead::new(Asking {
            format: cfg.youtube.format.clone(),
            cookies: cookies.exists().then_some(cookies),
            extra,
        });
        cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);

        let child = cmd.spawn().with_context(|| format!("couldn't start mpv. {}", platform::install_hint("mpv")))?;
        let pid = child.id();
        register_child(pid);

        let (tx, rx) = mpsc::unbounded_channel();
        let forget = ahead.clone();
        tokio::spawn(async move {
            if let Err(e) = run(child, sock, rx, events.clone(), forget).await {
                let _ = events.send(PlayerEvent::Notice(Kind::Error, format!("mpv stopped: {e:#}")));
            }
            unregister_child(pid);
        });
        let even = Arc::new(AtomicBool::new(cfg.youtube.even_volume));
        Ok(Self { tx, ahead, loudness: Loudness::new(), even, playing: Arc::default() })
    }

    pub fn play(&self, video_id: &str) {
        let url = watch_url(video_id);
        *self.playing.lock().unwrap() = Some(video_id.to_string());
        let even = self.even.load(Ordering::Relaxed);
        let gain = self.loudness.gain(video_id).filter(|_| even);
        let _ = self.tx.send(Cmd::Gain(gain.unwrap_or(0.0)));
        if even && gain.is_none() {
            // Not looked up ahead: the song starts at once and evens out when the figure comes.
            self.even_out_later(video_id);
        }
        let _ = self.tx.send(match self.ahead.take(video_id) {
            Some(r) => Cmd::LoadReady(r, url),
            None => Cmd::Load(url),
        });
    }

    /// Looks a song up now, so it starts at once when its turn comes.
    pub fn look_ahead(&self, video_id: &str) {
        self.ahead.look_up(video_id, watch_url(video_id));
        if self.even.load(Ordering::Relaxed) {
            self.loudness.look_up(video_id, |_| {});
        }
    }

    fn even_out_later(&self, video_id: &str) {
        let (tx, even, playing, id) = (self.tx.clone(), self.even.clone(), self.playing.clone(), video_id.to_string());
        self.loudness.look_up(video_id, move |gain| {
            if even.load(Ordering::Relaxed) && playing.lock().unwrap().as_deref() == Some(id.as_str()) {
                let _ = tx.send(Cmd::Gain(gain));
            }
        });
    }

    /// Turns evening out on or off, for the song playing too.
    pub fn set_even(&self, on: bool) {
        self.even.store(on, Ordering::Relaxed);
        let playing = self.playing.lock().unwrap().clone();
        match (on, playing) {
            (true, Some(id)) => match self.loudness.gain(&id) {
                Some(g) => {
                    let _ = self.tx.send(Cmd::Gain(g));
                }
                None => self.even_out_later(&id),
            },
            _ => {
                let _ = self.tx.send(Cmd::Gain(0.0));
            }
        }
    }
    pub fn pause(&self, paused: bool) {
        let _ = self.tx.send(Cmd::Pause(paused));
    }
    pub fn seek(&self, ms: u64) {
        let _ = self.tx.send(Cmd::Seek(ms as f64 / 1000.0));
    }
    pub fn volume(&self, v: u8) {
        let _ = self.tx.send(Cmd::Volume(v));
    }
    pub fn stop(&self) {
        *self.playing.lock().unwrap() = None;
        let _ = self.tx.send(Cmd::Stop);
    }
    pub fn set_format(&self, f: &str) {
        self.ahead.set_format(f);
        let _ = self.tx.send(Cmd::Format(f.to_string()));
    }
}

/// Marks mpv's answer to loading an address looked up ahead.
const READY_LOAD: i64 = 77;

async fn send(w: &mut IpcWriter, v: Value) -> Result<()> {
    let mut line = serde_json::to_vec(&v)?;
    line.push(b'\n');
    w.write_all(&line).await?;
    Ok(())
}

async fn run(
    mut child: tokio::process::Child,
    sock: PathBuf,
    mut rx: mpsc::UnboundedReceiver<Cmd>,
    ev: Events,
    ahead: Ahead,
) -> Result<()> {
    let mut tries = 0;
    let stream = loop {
        match platform::ipc_connect(&sock).await {
            Ok(s) => break s,
            Err(_) if tries < 50 => {
                tries += 1;
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
            Err(e) => return Err(e).context("mpv's IPC socket never appeared"),
        }
    };
    #[cfg(unix)]
    let _ = std::fs::remove_file(&sock);
    let (r, mut w) = stream;
    let mut lines = BufReader::new(r).lines();
    send(&mut w, json!({ "command": ["observe_property", 1, "time-pos"] })).await?;
    send(&mut w, json!({ "command": ["observe_property", 2, "pause"] })).await?;

    let yt = Source::YouTube;
    // mpv numbers every file it starts; end-file events for older entries
    // (replaced by a newer load) are ignored.
    let mut entry: Option<i64> = None;
    let mut active = false;
    let mut started = false;
    let mut paused = false;
    let mut pos: u64 = 0;
    // A load of an address looked up ahead that YouTube doesn't answer on yet.
    let mut waiting: Option<(tokio::time::Instant, Value)> = None;
    // The watch URL to load instead if that address doesn't open.
    let mut fallback: Option<String> = None;

    loop {
        let until = waiting.as_ref().map(|(at, _)| *at);
        tokio::select! {
            _ = tokio::time::sleep_until(until.unwrap_or_else(tokio::time::Instant::now)), if until.is_some() => {
                if let Some((_, load)) = waiting.take() {
                    send(&mut w, load).await?;
                    send(&mut w, json!({ "command": ["set_property", "pause", false] })).await?;
                }
            }
            cmd = rx.recv() => {
                let Some(cmd) = cmd else { break };
                match cmd {
                    Cmd::Load(url) => {
                        active = true;
                        started = false;
                        pos = 0;
                        waiting = None;
                        fallback = None;
                        send(&mut w, json!({ "command": ["loadfile", url, "replace"] })).await?;
                        send(&mut w, json!({ "command": ["set_property", "pause", false] })).await?;
                    }
                    Cmd::LoadReady(r, url) => {
                        active = true;
                        started = false;
                        pos = 0;
                        fallback = Some(url);
                        // Named arguments, which mpv has read the same way since 0.32.
                        let load = json!({
                            "command": { "name": "loadfile", "url": r.url, "flags": "replace", "options": r.options() },
                            "request_id": READY_LOAD,
                        });
                        let wait = r.usable_at.duration_since(std::time::SystemTime::now()).unwrap_or_default();
                        if wait.is_zero() {
                            waiting = None;
                            send(&mut w, load).await?;
                            send(&mut w, json!({ "command": ["set_property", "pause", false] })).await?;
                        } else {
                            // The song before stops now, as asked; this one starts when it can.
                            send(&mut w, json!({ "command": ["stop"] })).await?;
                            waiting = Some((tokio::time::Instant::now() + wait + std::time::Duration::from_millis(200), load));
                        }
                    }
                    Cmd::Pause(p) => send(&mut w, json!({ "command": ["set_property", "pause", p] })).await?,
                    Cmd::Seek(s) => send(&mut w, json!({ "command": ["seek", s, "absolute"] })).await?,
                    Cmd::Volume(v) => send(&mut w, json!({ "command": ["set_property", "volume", v] })).await?,
                    // volume-gain is mpv 0.37 and later; an older mpv answers with an error, and plays on.
                    Cmd::Gain(g) => send(&mut w, json!({ "command": ["set_property", "volume-gain", g] })).await?,
                    Cmd::Format(f) => send(&mut w, json!({ "command": ["set_property", "ytdl-format", f] })).await?,
                    Cmd::Stop => {
                        active = false;
                        entry = None;
                        waiting = None;
                        fallback = None;
                        send(&mut w, json!({ "command": ["stop"] })).await?;
                    }
                }
            }
            line = lines.next_line() => {
                let Some(line) = line? else { bail!("mpv closed its socket") };
                let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
                // An mpv that won't take the address: load the song the usual way.
                if v["request_id"].as_i64() == Some(READY_LOAD) && v["error"].as_str() != Some("success") {
                    if let Some(url) = fallback.take() {
                        send(&mut w, json!({ "command": ["loadfile", url, "replace"] })).await?;
                        send(&mut w, json!({ "command": ["set_property", "pause", false] })).await?;
                    }
                    continue;
                }
                match v["event"].as_str() {
                    Some("start-file") => {
                        entry = v["playlist_entry_id"].as_i64();
                        if active {
                            let _ = ev.send(PlayerEvent::Loading(yt));
                        }
                    }
                    Some("playback-restart") if active => {
                        started = true;
                        fallback = None;
                        let _ = ev.send(if paused { PlayerEvent::Paused(yt, pos) } else { PlayerEvent::Playing(yt, pos) });
                    }
                    Some("end-file") if active && v["playlist_entry_id"].as_i64() == entry => {
                        match v["reason"].as_str() {
                            Some("eof") => {
                                active = false;
                                let _ = ev.send(PlayerEvent::Ended(yt));
                            }
                            Some("error") if fallback.is_some() => {
                                // The address looked up ahead didn't open; the usual way might.
                                let url = fallback.take().unwrap_or_default();
                                if let Some(id) = url.split("v=").nth(1) {
                                    ahead.forget(id);
                                }
                                send(&mut w, json!({ "command": ["loadfile", url, "replace"] })).await?;
                                send(&mut w, json!({ "command": ["set_property", "pause", false] })).await?;
                            }
                            Some("error") => {
                                active = false;
                                let why = v["file_error"].as_str().unwrap_or("unknown error");
                                let _ = ev.send(PlayerEvent::Failed(yt, why.to_string()));
                            }
                            _ => {}
                        }
                    }
                    Some("property-change") => match v["id"].as_i64() {
                        Some(1) => {
                            if let Some(t) = v["data"].as_f64() {
                                let ms = (t * 1000.0) as u64;
                                if ms.abs_diff(pos) >= 250 {
                                    pos = ms;
                                    if active && started {
                                        let _ = ev.send(PlayerEvent::Position(yt, ms));
                                    }
                                }
                            }
                        }
                        Some(2) => {
                            if let Some(p) = v["data"].as_bool() {
                                paused = p;
                                if active && started {
                                    let _ = ev.send(if p { PlayerEvent::Paused(yt, pos) } else { PlayerEvent::Playing(yt, pos) });
                                }
                            }
                        }
                        _ => {}
                    },
                    _ => {}
                }
            }
            status = child.wait() => {
                bail!("mpv exited ({})", status.map(|s| s.to_string()).unwrap_or_default());
            }
        }
    }
    Ok(())
}
