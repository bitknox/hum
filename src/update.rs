//! Whether a newer hum is out, and the command that gets it for the way this one was installed.
//!
//! hum asks GitHub for the latest release at most once a day and keeps the answer in its data
//! folder. It never updates itself and never interrupts: the answer shows in Settings and in
//! `hum doctor`, and `check_updates = false` turns the asking off.

use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Set for the release workflow's builds. Others are built from source, where Cargo.toml's
/// version is only the next release's base, so they go by their commit instead.
const RELEASE: bool = option_env!("HUM_RELEASE").is_some();
const COMMIT: Option<&str> = option_env!("HUM_COMMIT");
const RELEASES: &str = "https://api.github.com/repos/bitknox/hum/releases/latest";
const DAY: u64 = 24 * 60 * 60;

#[derive(Serialize, Deserialize)]
struct Checked {
    at: u64,
    latest: String,
}

fn path() -> std::path::PathBuf {
    crate::config::data_dir().join("update.json")
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// This hum's version, or its commit when it was built from source.
pub fn version() -> String {
    match COMMIT {
        Some(c) if !RELEASE => format!("{c}, built from source"),
        _ => VERSION.to_string(),
    }
}

/// The newer stable release, if there is one. A build from source asks GitHub whether that
/// release holds commits its own commit doesn't.
pub async fn newer() -> Option<String> {
    let latest = latest().await?;
    match COMMIT {
        Some(c) if !RELEASE => behind(c, &latest).await.then_some(latest),
        _ => newer_than_this(&latest),
    }
}

async fn behind(commit: &str, latest: &str) -> bool {
    #[derive(Deserialize)]
    struct Compare {
        ahead_by: u64,
    }
    let url = format!("https://api.github.com/repos/bitknox/hum/compare/{commit}...v{latest}");
    let Some(client) = client() else { return false };
    let r = async { client.get(url).send().await.ok()?.error_for_status().ok()?.json::<Compare>().await.ok() };
    r.await.is_some_and(|c| c.ahead_by > 0)
}

fn client() -> Option<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent(concat!("hum/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(10))
        .build()
        .ok()
}

/// MAJOR.MINOR.PATCH as numbers that compare, or None for anything else.
fn parse(v: &str) -> Option<(u64, u64, u64)> {
    let mut it = v.trim().trim_start_matches('v').split('.').map(|p| p.parse().ok());
    let v = (it.next()??, it.next()??, it.next()??);
    it.next().is_none().then_some(v)
}

/// `latest` when it is newer than this hum. A beta ahead of the stable release gets nothing.
pub fn newer_than_this(latest: &str) -> Option<String> {
    (parse(latest)? > parse(VERSION)?).then(|| latest.trim_start_matches('v').to_string())
}

/// The latest stable version, from the saved answer if it is less than a day old.
pub async fn latest() -> Option<String> {
    let saved: Option<Checked> = std::fs::read(path()).ok().and_then(|b| serde_json::from_slice(&b).ok());
    if let Some(c) = &saved
        && now().saturating_sub(c.at) < DAY
    {
        return Some(c.latest.clone());
    }
    match ask().await {
        Some(latest) => {
            let c = Checked { at: now(), latest: latest.clone() };
            if let Ok(b) = serde_json::to_vec(&c) {
                let _ = std::fs::create_dir_all(crate::config::data_dir());
                let _ = std::fs::write(path(), b);
            }
            Some(latest)
        }
        // Offline: what was known, however old.
        None => saved.map(|c| c.latest),
    }
}

async fn ask() -> Option<String> {
    #[derive(Deserialize)]
    struct Release {
        tag_name: String,
    }
    let client = client()?;
    let r: Release = client.get(RELEASES).send().await.ok()?.error_for_status().ok()?.json().await.ok()?;
    parse(&r.tag_name).map(|_| r.tag_name.trim_start_matches('v').to_string())
}

/// The command that updates hum, judged from where this binary lives.
pub fn command() -> &'static str {
    let exe = std::env::current_exe().ok().and_then(|p| p.canonicalize().ok());
    command_for(exe.as_deref().unwrap_or(Path::new("")))
}

fn command_for(exe: &Path) -> &'static str {
    let p = exe.to_string_lossy().replace('\\', "/").to_lowercase();
    if p.contains("/cellar/") || p.contains("/homebrew/") || p.contains("/linuxbrew/") {
        "brew upgrade hum"
    } else if p.contains("/scoop/") {
        "scoop update hum"
    } else if p.contains("/.cargo/bin/") {
        "cargo install --git https://github.com/bitknox/hum --force"
    } else {
        "curl -fsSL https://humtui.dev/install.sh | sh"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_newer_stable_counts() {
        let (a, b, c) = parse(VERSION).unwrap();
        assert_eq!(newer_than_this(&format!("v{a}.{b}.{}", c + 1)), Some(format!("{a}.{b}.{}", c + 1)));
        assert_eq!(newer_than_this(&format!("{}.0.0", a + 1)), Some(format!("{}.0.0", a + 1)));
        assert_eq!(newer_than_this(VERSION), None);
        assert_eq!(newer_than_this("0.0.1"), None);
        assert_eq!(newer_than_this("v9.0.0-rc.1"), None);
        assert_eq!(newer_than_this("nightly"), None);
    }

    #[test]
    fn the_command_follows_where_hum_was_installed() {
        assert_eq!(command_for(Path::new("/opt/homebrew/Cellar/hum/0.2.0/bin/hum")), "brew upgrade hum");
        assert_eq!(command_for(Path::new("/home/linuxbrew/.linuxbrew/Cellar/hum/0.2.0/bin/hum")), "brew upgrade hum");
        assert_eq!(command_for(Path::new(r"C:\Users\a\scoop\apps\hum\current\hum.exe")), "scoop update hum");
        assert!(command_for(Path::new("/Users/a/.cargo/bin/hum")).starts_with("cargo install"));
        assert!(command_for(Path::new("/Users/a/.local/bin/hum")).contains("install.sh"));
    }
}
