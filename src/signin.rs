//! YouTube Music sign-in in a window of its own. hum opens a Chrome-family browser on a profile
//! only hum uses and waits for you to sign in. Once the browser has saved the sign-in, hum closes
//! the window, starts the same profile headless and takes the youtube.com cookies over DevTools.
//!
//! The window itself has no DevTools connection: Google refuses to sign in to a browser that is
//! being driven ("This browser or app may not be secure"). hum only watches the profile's cookie
//! database for the sign-in, reading cookie names, never values.
//!
//! The profile matters too: cookies copied out of your everyday browser go stale as soon as that
//! browser rotates them, and YouTube Music then answers as if signed out. Nothing else uses this
//! profile's session, so it stays hum's.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

const SIGN_IN: &str =
    "https://accounts.google.com/ServiceLogin?service=youtube&passive=true&continue=https%3A%2F%2Fmusic.youtube.com%2F";
/// How long hum waits for you to finish signing in.
const PATIENCE: Duration = Duration::from_secs(600);

fn profile_dir() -> PathBuf {
    crate::config::data_dir().join("youtube-window")
}

fn browser() -> Result<PathBuf> {
    crate::platform::chromium_browsers().into_iter().next().ok_or_else(|| {
        anyhow!("the sign-in window needs Chrome, Edge, Brave or Chromium. Or copy the sign-in from another browser: hum login youtube --browser firefox")
    })
}

/// Open the window, wait for the sign-in and return the cookies as a Netscape cookie file.
pub async fn sign_in() -> Result<String> {
    let browser = browser()?;
    let profile = profile_dir();
    std::fs::create_dir_all(&profile)?;
    crate::platform::make_private_dir(&profile);

    let mut window = tokio::process::Command::new(&browser)
        .arg(format!("--user-data-dir={}", profile.display()))
        .args(crate::platform::chromium_store_args())
        .args(["--no-first-run", "--no-default-browser-check", "--disable-sync", "--window-size=560,760"])
        .arg(format!("--app={SIGN_IN}"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .with_context(|| format!("couldn't open {}", browser.display()))?;

    // The browser saves cookies to disk about every 30 seconds, and when it quits.
    let started = Instant::now();
    loop {
        if saved_sign_in(&profile) {
            break;
        }
        if let Ok(Some(_)) = window.try_wait() {
            if saved_sign_in(&profile) {
                break;
            }
            bail!("the sign-in window closed before you signed in");
        }
        if started.elapsed() > PATIENCE {
            bail!("the sign-in window waited ten minutes. Run `hum login youtube` again when you're ready.");
        }
        tokio::time::sleep(Duration::from_millis(1500)).await;
    }
    if let Some(pid) = window.id() {
        crate::platform::terminate(pid);
    }
    if tokio::time::timeout(Duration::from_secs(8), window.wait()).await.is_err() {
        let _ = window.kill().await;
    }

    let cookies = read_cookies(&browser, &profile, None).await?;
    if !signed_in(&cookies) {
        bail!("the sign-in window saved no YouTube Music sign-in. Run `hum login youtube` again.");
    }
    Ok(netscape(&cookies))
}

/// Google's session cookies only last a few hours unless a browser renews them. This starts the
/// sign-in profile headless with YouTube Music open, so the browser renews them as it would for
/// you, and returns the renewed cookies. No window, and no sign-in: the profile already has one.
pub async fn refresh() -> Result<String> {
    let browser = browser()?;
    let profile = profile_dir();
    if !saved_sign_in(&profile) {
        bail!("hum's sign-in window has no YouTube Music sign-in to renew");
    }
    let cookies = read_cookies(&browser, &profile, Some(RENEW)).await?;
    if !signed_in(&cookies) {
        bail!("Google signed the window out. Run `hum login youtube` again.");
    }
    Ok(netscape(&cookies))
}

/// The page the profile opens to renew its session, and how long it gets.
const RENEW: (&str, Duration) = ("https://music.youtube.com/", Duration::from_secs(12));

/// Whether the profile's cookie database holds a youtube.com sign-in yet. Names only.
fn saved_sign_in(profile: &Path) -> bool {
    let db = ["Default/Network/Cookies", "Default/Cookies"].iter().map(|p| profile.join(p)).find(|p| p.is_file());
    let Some(db) = db else { return false };
    let Ok(url) = url::Url::from_file_path(&db) else { return false };
    // immutable: read without taking a lock, since the browser holds the database open.
    let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_URI;
    let Ok(conn) = rusqlite::Connection::open_with_flags(format!("{url}?immutable=1"), flags) else {
        return false;
    };
    let count = |name: &str| -> i64 {
        conn.query_row(
            "SELECT count(*) FROM cookies WHERE (host_key = '.youtube.com' OR host_key LIKE '%.youtube.com') AND name = ?1",
            [name],
            |r| r.get(0),
        )
        .unwrap_or(0)
    };
    count("LOGIN_INFO") > 0 && count("SAPISID") > 0
}

/// Start the profile headless and ask it for every cookie. With `open`, that page loads first and
/// has the given time to run; without it no page opens.
async fn read_cookies(browser: &Path, profile: &Path, open: Option<(&str, Duration)>) -> Result<Vec<Value>> {
    let port_file = profile.join("DevToolsActivePort");
    let _ = std::fs::remove_file(&port_file);
    let mut child = tokio::process::Command::new(browser)
        .arg(format!("--user-data-dir={}", profile.display()))
        .args(crate::platform::chromium_store_args())
        // Port 0: the browser picks a free one and writes it to DevToolsActivePort.
        .args(["--headless=new", "--remote-debugging-port=0", "--remote-allow-origins=http://127.0.0.1"])
        .args(["--no-first-run", "--no-default-browser-check", "--disable-sync"])
        .arg(open.map_or("about:blank", |(page, _)| page))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .with_context(|| format!("couldn't start {}", browser.display()))?;

    let ws = devtools_url(&port_file).await?;
    if let Some((_, time)) = open {
        tokio::time::sleep(time).await;
    }
    let (mut sock, _) = tokio_tungstenite::connect_async(ws.as_str()).await.context("couldn't read the sign-in")?;
    sock.send(Message::text(json!({ "id": 1, "method": "Storage.getCookies" }).to_string())).await?;
    let reply = loop {
        match sock.next().await {
            Some(Ok(Message::Text(t))) => {
                let v: Value = serde_json::from_str(&t)?;
                if v["id"] == 1 {
                    break v;
                }
            }
            Some(Ok(_)) => {}
            _ => bail!("the browser closed before hum could read the sign-in"),
        }
    };
    let _ = sock.send(Message::text(json!({ "id": 2, "method": "Browser.close" }).to_string())).await;
    if tokio::time::timeout(Duration::from_secs(5), child.wait()).await.is_err() {
        let _ = child.kill().await;
    }
    Ok(reply.pointer("/result/cookies").and_then(Value::as_array).cloned().unwrap_or_default())
}

/// The browser writes its DevTools port and path to a file in the profile once it's up.
async fn devtools_url(port_file: &Path) -> Result<String> {
    let started = Instant::now();
    loop {
        if let Ok(text) = std::fs::read_to_string(port_file) {
            let mut lines = text.lines();
            if let (Some(port), Some(path)) = (lines.next(), lines.next()) {
                return Ok(format!("ws://127.0.0.1:{}{}", port.trim(), path.trim()));
            }
        }
        if started.elapsed() > Duration::from_secs(20) {
            bail!("the sign-in window didn't open");
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

fn is_youtube(c: &Value) -> bool {
    c["domain"].as_str().is_some_and(|d| {
        let d = d.trim_start_matches('.');
        d == "youtube.com" || d.ends_with(".youtube.com")
    })
}

/// Signed in once youtube.com has the session cookies hum signs requests with.
fn signed_in(cookies: &[Value]) -> bool {
    let has = |name: &str| cookies.iter().any(|c| is_youtube(c) && c["name"] == name);
    has("SAPISID") && (has("SID") || has("__Secure-1PSID")) && has("LOGIN_INFO")
}

/// The youtube.com cookies as a Netscape cookie file, the format the rest of hum and mpv read.
fn netscape(cookies: &[Value]) -> String {
    let mut out = String::from("# Netscape HTTP Cookie File\n");
    for c in cookies.iter().filter(|c| is_youtube(c)) {
        let name = c["name"].as_str().unwrap_or_default();
        // ST-… cookies are page state YouTube doesn't need back; they add up to a 413.
        if name.starts_with("ST-") {
            continue;
        }
        let domain = c["domain"].as_str().unwrap_or_default();
        let sub = if domain.starts_with('.') { "TRUE" } else { "FALSE" };
        let secure = if c["secure"].as_bool().unwrap_or(false) { "TRUE" } else { "FALSE" };
        let expires = c["expires"].as_f64().filter(|e| *e > 0.0).map_or(0, |e| e as i64);
        let prefix = if c["httpOnly"].as_bool().unwrap_or(false) { "#HttpOnly_" } else { "" };
        out.push_str(&format!(
            "{prefix}{domain}\t{sub}\t{}\t{secure}\t{expires}\t{name}\t{}\n",
            c["path"].as_str().unwrap_or("/"),
            c["value"].as_str().unwrap_or_default()
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_youtube_session_cookies_count() {
        let c = |domain: &str, name: &str| json!({ "domain": domain, "name": name, "value": "v", "path": "/", "secure": true, "expires": 2.0e9 });
        let google = [c(".google.com", "SAPISID"), c(".google.com", "SID"), c(".google.com", "LOGIN_INFO")];
        assert!(!signed_in(&google));
        let yt = [
            c(".youtube.com", "SAPISID"),
            c(".youtube.com", "SID"),
            c(".youtube.com", "LOGIN_INFO"),
            c(".youtube.com", "ST-abc"),
        ];
        assert!(signed_in(&yt));
        let file = netscape(&yt);
        assert!(file.contains(".youtube.com\tTRUE\t/\tTRUE\t2000000000\tSAPISID\tv"));
        assert!(!file.contains("ST-abc"));
        assert_eq!(crate::youtube::parse_netscape_cookies(&file).len(), 3);
    }
}
