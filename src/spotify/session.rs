//! Spotify's own sign-in and a librespot session with no player, used for
//! Spotify's internal API. Playback stays on Soloist.
//!
//! The sign-in is Spotify's device login with the desktop app's client id: the
//! user approves a code at spotify.com/pair. librespot then keeps a reusable
//! credential in `<data>/spotify/credentials.json`, so later starts connect
//! without asking again.

use crate::config;
use anyhow::{Context, Result, anyhow, bail};
use librespot_core::authentication::Credentials;
use librespot_core::cache::Cache;
use librespot_core::config::SessionConfig;
use librespot_core::session::Session;
use librespot_oauth::{DeviceAuthClient, DeviceAuthClientBuilder, DeviceAuthorization};
use std::path::PathBuf;
use std::time::Duration;

/// Spotify's desktop app. Its sign-in reaches the internal API, which a
/// personal developer app can't (no Made For You since November 2024).
const CLIENT_ID: &str = "65b708073fc0480ea92a077233ca87bd";

const SCOPES: &[&str] = &[
    "streaming",
    "user-read-private",
    "user-read-playback-state",
    "user-modify-playback-state",
    "user-read-currently-playing",
    "user-library-read",
    "user-library-modify",
    "playlist-read-private",
    "playlist-read-collaborative",
    "user-read-recently-played",
    "user-top-read",
];

const CONNECT_TIMEOUT: Duration = Duration::from_secs(35);

fn dir() -> PathBuf {
    config::data_dir().join("spotify")
}

fn cache() -> Result<Cache> {
    let dir = dir();
    std::fs::create_dir_all(&dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    }
    Cache::new(Some(&dir), None, None, None).context("opening hum's Spotify sign-in")
}

/// Whether hum has a stored Spotify sign-in.
pub fn signed_in() -> bool {
    cache().ok().and_then(|c| c.credentials()).is_some()
}

/// Forget the stored sign-in.
pub fn sign_out() {
    let _ = std::fs::remove_file(dir().join("credentials.json"));
}

/// A sign-in waiting for the user to approve it in the browser.
pub struct Pending {
    client: DeviceAuthClient,
    auth: DeviceAuthorization,
}

impl Pending {
    /// The pairing page, with the code filled in when Spotify allows it.
    pub fn url(&self) -> &str {
        self.auth.url()
    }

    pub fn code(&self) -> &str {
        self.auth.user_code()
    }

    /// Waits until the user approves (or declines, or the code runs out), then
    /// connects once so librespot stores the reusable credential.
    pub async fn finish(self) -> Result<Session> {
        let token =
            self.client.poll_for_token_async(&self.auth).await.map_err(|e| anyhow!("Spotify sign-in failed: {e}"))?;
        connect_with(Credentials::with_access_token(token.access_token)).await
    }
}

/// Asks Spotify for a pairing code. Nothing listens on a port.
pub async fn begin() -> Result<Pending> {
    let client = DeviceAuthClientBuilder::new(CLIENT_ID, SCOPES.to_vec())
        .build()
        .map_err(|e| anyhow!("Spotify sign-in is unavailable: {e}"))?;
    let auth = client.request_device_code_async().await.map_err(|e| anyhow!("Spotify sign-in is unavailable: {e}"))?;
    Ok(Pending { client, auth })
}

/// Connects with the stored sign-in.
pub async fn connect() -> Result<Session> {
    let creds = cache()?.credentials().context("not signed in to Spotify")?;
    connect_with(creds).await
}

async fn connect_with(creds: Credentials) -> Result<Session> {
    let session = Session::new(SessionConfig::default(), Some(cache()?));
    match tokio::time::timeout(CONNECT_TIMEOUT, session.connect(creds, true)).await {
        Err(_) => bail!("Connecting to Spotify timed out. Check your network."),
        Ok(Err(e)) => bail!("Couldn't connect to Spotify: {e}"),
        Ok(Ok(())) => {}
    }
    // The account type arrives in a packet just after the login.
    for _ in 0..30 {
        if let Some(kind) = session.get_user_attribute("type") {
            if kind != "premium" {
                sign_out();
                bail!("hum needs Spotify Premium to play music.");
            }
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Ok(session)
}
