//! YouTube Music playback: one idle mpv process driven over its JSON IPC
//! socket. mpv hands the watch URL to yt-dlp with your cookies, which is
//! what unlocks Premium's 256k AAC stream.

use super::{Events, Kind, PlayerEvent, register_child, unregister_child};
use crate::config::{self, Config};
use crate::model::Source;
use crate::youtube::watch_url;
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::sync::mpsc;

enum Cmd {
    Load(String),
    Pause(bool),
    Seek(f64),
    Volume(u8),
    Format(String),
    Stop,
}

pub struct Mpv {
    tx: mpsc::UnboundedSender<Cmd>,
}

impl Mpv {
    pub fn spawn(cfg: &Config, events: Events) -> Result<Self> {
        let sock = std::env::temp_dir().join(format!("hum-mpv-{}.sock", std::process::id()));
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
        if let Some(extra) = &cfg.youtube.ytdl_options {
            for pair in extra.split(',').map(str::trim).filter(|p| !p.is_empty()) {
                cmd.arg(format!("--ytdl-raw-options-append={pair}"));
            }
        }
        cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);

        let child = cmd.spawn().context("couldn't start mpv. Install it with `brew install mpv`")?;
        let pid = child.id();
        register_child(pid);

        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            if let Err(e) = run(child, sock, rx, events.clone()).await {
                let _ = events.send(PlayerEvent::Notice(Kind::Error, format!("mpv stopped: {e:#}")));
            }
            unregister_child(pid);
        });
        Ok(Self { tx })
    }

    pub fn play(&self, video_id: &str) {
        let _ = self.tx.send(Cmd::Load(watch_url(video_id)));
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
        let _ = self.tx.send(Cmd::Stop);
    }
    pub fn set_format(&self, f: &str) {
        let _ = self.tx.send(Cmd::Format(f.to_string()));
    }
}

async fn send(w: &mut tokio::net::unix::OwnedWriteHalf, v: Value) -> Result<()> {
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
) -> Result<()> {
    let mut tries = 0;
    let stream = loop {
        match UnixStream::connect(&sock).await {
            Ok(s) => break s,
            Err(_) if tries < 50 => {
                tries += 1;
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
            Err(e) => return Err(e).context("mpv's IPC socket never appeared"),
        }
    };
    let _ = std::fs::remove_file(&sock);
    let (r, mut w) = stream.into_split();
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

    loop {
        tokio::select! {
            cmd = rx.recv() => {
                let Some(cmd) = cmd else { break };
                match cmd {
                    Cmd::Load(url) => {
                        active = true;
                        started = false;
                        pos = 0;
                        send(&mut w, json!({ "command": ["loadfile", url, "replace"] })).await?;
                        send(&mut w, json!({ "command": ["set_property", "pause", false] })).await?;
                    }
                    Cmd::Pause(p) => send(&mut w, json!({ "command": ["set_property", "pause", p] })).await?,
                    Cmd::Seek(s) => send(&mut w, json!({ "command": ["seek", s, "absolute"] })).await?,
                    Cmd::Volume(v) => send(&mut w, json!({ "command": ["set_property", "volume", v] })).await?,
                    Cmd::Format(f) => send(&mut w, json!({ "command": ["set_property", "ytdl-format", f] })).await?,
                    Cmd::Stop => {
                        active = false;
                        entry = None;
                        send(&mut w, json!({ "command": ["stop"] })).await?;
                    }
                }
            }
            line = lines.next_line() => {
                let Some(line) = line? else { bail!("mpv closed its socket") };
                let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
                match v["event"].as_str() {
                    Some("start-file") => {
                        entry = v["playlist_entry_id"].as_i64();
                        if active {
                            let _ = ev.send(PlayerEvent::Loading(yt));
                        }
                    }
                    Some("playback-restart") if active => {
                        started = true;
                        let _ = ev.send(if paused { PlayerEvent::Paused(yt, pos) } else { PlayerEvent::Playing(yt, pos) });
                    }
                    Some("end-file") if active && v["playlist_entry_id"].as_i64() == entry => {
                        match v["reason"].as_str() {
                            Some("eof") => {
                                active = false;
                                let _ = ev.send(PlayerEvent::Ended(yt));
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
