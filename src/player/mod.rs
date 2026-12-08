//! Two engines behind one set of events: mpv plays YouTube Music, Soloist
//! plays Spotify. The app owns the queue and tells one of them what to play.

pub mod mpv;
pub mod soloist;

use crate::model::{Source, Track};
use std::sync::Mutex;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Info,
    Ok,
    Warn,
    Error,
}

#[derive(Debug)]
pub enum PlayerEvent {
    Loading(Source),
    Playing(Source, u64),
    Paused(Source, u64),
    Position(Source, u64),
    /// The song finished by itself.
    Ended(Source),
    Failed(Source, String),
    /// Spotify picked the song (a playlist playing as a whole, or someone
    /// playing to hum from the Spotify app).
    SpotifyTrack(Track),
    /// What Spotify plays next: the rest of the list, the queue, autoplay.
    SpotifyUpcoming(Vec<Track>),
    SpotifyReady,
    Soloist(SoloistState),
    Notice(Kind, String),
}

/// Where Spotify's player stands, for the Settings page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SoloistState {
    Off,
    NotInstalled,
    Starting,
    NeedsKey,
    NeedsPairing,
    Ready,
    Failed(String),
}

pub type Events = tokio::sync::mpsc::UnboundedSender<PlayerEvent>;

static CHILDREN: Mutex<Vec<u32>> = Mutex::new(Vec::new());

pub fn register_child(pid: Option<u32>) {
    if let (Some(pid), Ok(mut c)) = (pid, CHILDREN.lock()) {
        c.push(pid);
    }
}

pub fn unregister_child(pid: Option<u32>) {
    if let (Some(pid), Ok(mut c)) = (pid, CHILDREN.lock()) {
        c.retain(|p| *p != pid);
    }
}

/// Stop mpv and Soloist. Called on quit and from the panic hook, where
/// destructors don't run.
pub fn kill_children() {
    if let Ok(c) = CHILDREN.lock() {
        for &pid in c.iter() {
            // SAFETY: plain signal to a child we started.
            unsafe { libc::kill(pid as i32, libc::SIGTERM) };
        }
    }
}
