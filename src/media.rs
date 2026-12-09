//! Media keys and the system's Now Playing through souvlaki: macOS Now
//! Playing (the keys only arrive while the main thread runs AppKit's event
//! loop, see platform.rs), MPRIS on Linux, and on Windows the system media
//! controls, tied to a hidden window from platform.rs.

use crate::model::Track;
use souvlaki::{MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;

pub struct Media {
    controls: MediaControls,
    track_id: Option<String>,
    state: Option<(bool, u64)>,
}

impl Media {
    pub fn new(tx: UnboundedSender<MediaControlEvent>) -> Option<Self> {
        let hwnd = crate::platform::media_window();
        if cfg!(windows) && hwnd.is_none() {
            return None;
        }
        let mut controls = MediaControls::new(PlatformConfig { display_name: "hum", dbus_name: "hum", hwnd }).ok()?;
        controls
            .attach(move |e| {
                let _ = tx.send(e);
            })
            .ok()?;
        Some(Self { controls, track_id: None, state: None })
    }

    /// Tell the system what is playing. Cheap to call often: it only talks to the
    /// system when something changed.
    pub fn update(&mut self, track: Option<&Track>, playing: bool, pos_ms: u64, force: bool) {
        let id = track.map(|t| t.id.clone());
        if id != self.track_id {
            self.track_id = id;
            self.state = None;
            match track {
                Some(t) => {
                    let _ = self.controls.set_metadata(MediaMetadata {
                        title: Some(&t.title),
                        artist: Some(&t.artist),
                        album: Some(&t.album),
                        cover_url: t.art.as_deref(),
                        duration: t.duration_ms.map(Duration::from_millis),
                    });
                }
                None => {
                    let _ = self.controls.set_metadata(MediaMetadata::default());
                    let _ = self.controls.set_playback(MediaPlayback::Stopped);
                    return;
                }
            }
        }
        let changed = match self.state {
            Some((p, _)) => p != playing || force,
            None => true,
        };
        if changed && track.is_some() {
            self.state = Some((playing, pos_ms));
            let progress = Some(MediaPosition(Duration::from_millis(pos_ms)));
            let _ = self.controls.set_playback(if playing {
                MediaPlayback::Playing { progress }
            } else {
                MediaPlayback::Paused { progress }
            });
        }
    }

    pub fn set_shuffle(&mut self, on: bool) {
        #[cfg(target_os = "macos")]
        let _ = self.controls.set_shuffle(Some(on));
        #[cfg(not(target_os = "macos"))]
        let _ = on;
    }
}
