//! The one-time commands: logins, fetching Soloist, and `hum doctor`.

use crate::config::{self, Config};
use crate::spotify::{self, Spotify};
use crate::youtube::{self, YouTube};
use anyhow::{Context, Result, anyhow, bail};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Soloist for this computer, straight from Spotify. None where Spotify makes
/// no build (Intel Macs, for one).
pub fn soloist_url() -> Option<&'static str> {
    Some(match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => "https://soloist-builds.spotifycdn.com/soloist_release_osx_arm64.tar.gz",
        ("linux", "x86_64") => "https://soloist-builds.spotifycdn.com/soloist_release_x86_64.tar.gz",
        ("linux", "aarch64") => "https://soloist-builds.spotifycdn.com/soloist_release_arm64.tar.gz",
        ("linux", "arm") => "https://soloist-builds.spotifycdn.com/soloist_release_arm32.tar.gz",
        ("windows", "x86_64") => "https://soloist-builds.spotifycdn.com/soloist_release_windows_x86_64.zip",
        _ => return None,
    })
}

/// Soloist builds stop working 90 days after they're built. Days left on the
/// build at `bin`, read from its `-V` line ("… build 1796752949 …").
pub fn soloist_days_left(bin: &Path) -> Option<i64> {
    let out = std::process::Command::new(bin).arg("-V").stderr(Stdio::null()).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let mut words = text.split_whitespace();
    words.find(|w| *w == "build")?;
    let built: i64 = words.next()?.parse().ok()?;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64;
    Some((built + 90 * 86_400 - now).div_euclid(86_400))
}
/// Any public video works; yt-dlp only needs a page to load so it writes the cookie jar.
/// yt-dlp needs a URL to run, and saves its cookie jar when it's done. A
/// request to YouTube would come back with cookie updates that sign the copy
/// out, so it gets one that can never resolve (.invalid is reserved).
const COOKIE_PROBE: &str = "https://hum-cookie-export.invalid/";

/// Write the example config the first time hum runs.
pub fn init_config() -> Result<()> {
    let path = config::config_path();
    if !path.exists() {
        std::fs::create_dir_all(config::config_dir())?;
        std::fs::write(&path, config::EXAMPLE_CONFIG)?;
        eprintln!("Wrote {}", path.display());
    }
    Ok(())
}

// ------------------------------------------------------------- YouTube --

/// Zen is Firefox underneath; yt-dlp takes it as `firefox:<profile dir>`.
fn zen_profile() -> Result<PathBuf> {
    let root = dirs::home_dir().unwrap_or_default().join("Library/Application Support/zen/Profiles");
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    for entry in std::fs::read_dir(&root).with_context(|| format!("no Zen profiles in {}", root.display()))? {
        let dir = entry?.path();
        let db = dir.join("cookies.sqlite");
        if let Ok(m) = db.metadata().and_then(|m| m.modified())
            && best.as_ref().is_none_or(|(t, _)| m > *t)
        {
            best = Some((m, dir));
        }
    }
    best.map(|(_, p)| p).ok_or_else(|| anyhow!("no Zen profile with cookies in {}", root.display()))
}

/// Copy the YouTube sign-in from `browser` into hum's cookie file and check
/// it works. Returns the number of liked songs. Prints nothing.
/// Sign in to YouTube Music and return a line saying who and what the sign-in sees. `from` is a
/// browser to copy the sign-in from; None or "window" opens hum's own sign-in window instead.
pub async fn youtube_cookies(from: Option<&str>) -> Result<String> {
    let from = from.filter(|b| *b != "window");
    let text = match from {
        None => crate::signin::sign_in().await?,
        Some(browser) => copy_from_browser(browser).await?,
    };
    let dest = Config::load()?.cookies_path();
    config::write_private(&dest, text.as_bytes())?;
    let yt = YouTube::new(&dest)?;
    youtube::err_if_signed_out(&yt)?;
    let liked = yt.liked_songs().await.context("YouTube Music didn't accept the sign-in")?.len();
    let playlists = yt.playlists().await.map(|p| p.len()).unwrap_or(0);
    let name = yt.account_name().await.ok().flatten();
    let _ = config::save(&["youtube", "browser"], from.unwrap_or("window").to_lowercase());
    Ok(signed_in_line(name.as_deref(), liked, playlists))
}

/// "Signed in to YouTube Music as Ada. 12 playlists, no liked songs yet."
fn signed_in_line(name: Option<&str>, liked: usize, playlists: usize) -> String {
    let count = |n: usize, one: &str, many: &str| match n {
        1 => format!("1 {one}"),
        n => format!("{} {many}", crate::app::thousands(n)),
    };
    let who = name.map(|n| format!(" as {n}")).unwrap_or_default();
    let liked = if liked == 0 { "no liked songs yet".to_string() } else { count(liked, "liked song", "liked songs") };
    format!("Signed in to YouTube Music{who}. {}, {liked}.", count(playlists, "playlist", "playlists"))
}

/// The youtube.com cookies from a browser you're already signed in with, via yt-dlp.
async fn copy_from_browser(browser: &str) -> Result<String> {
    let spec = if browser.eq_ignore_ascii_case("zen") {
        format!("firefox:{}", zen_profile()?.display())
    } else {
        browser.to_lowercase()
    };
    let tmp = config::data_dir().join("cookies-export.tmp");
    // Create it private first; yt-dlp keeps the mode when it rewrites the file.
    // yt-dlp also reads it first, and rejects a file without this header.
    config::write_private(&tmp, b"# Netscape HTTP Cookie File\n")?;

    let out = tokio::process::Command::new("yt-dlp")
        .args(["--cookies-from-browser", &spec, "--cookies"])
        .arg(&tmp)
        .args(["--skip-download", "--no-warnings", "-q", COOKIE_PROBE])
        .stdin(Stdio::null())
        .output()
        .await
        .with_context(|| format!("couldn't run yt-dlp. {}", crate::platform::install_hint("yt-dlp")))?;

    let text = std::fs::read_to_string(&tmp).unwrap_or_default();
    let _ = std::fs::remove_file(&tmp);
    let kept: Vec<&str> = text
        .lines()
        .filter(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            let youtube = f[0].ends_with("youtube.com");
            // ST-… cookies are page state YouTube doesn't need back; they add up to a 413.
            let page_state = f.get(5).is_some_and(|n| n.starts_with("ST-"));
            l.starts_with('#') || (youtube && !page_state)
        })
        .collect();
    if kept.iter().filter(|l| !l.starts_with('#')).count() == 0 {
        let err = String::from_utf8_lossy(&out.stderr);
        // The probe URL always fails; only other errors explain anything.
        let why = err
            .lines()
            .find(|l| l.contains("ERROR") && !l.contains("hum-cookie-export.invalid"))
            .unwrap_or("")
            .trim()
            .to_string();
        if why.is_empty() {
            bail!("found no YouTube sign-in in {browser}. Sign in to music.youtube.com there first.");
        }
        bail!("couldn't read {browser}'s cookies: {why}");
    }
    Ok(kept.join("\n") + "\n")
}

pub async fn login_youtube(browser: Option<String>) -> Result<()> {
    match &browser {
        None => println!(
            "Sign in to YouTube Music in the window that opened. It closes by itself within half a minute of you signing in."
        ),
        Some(b) => println!("Reading your YouTube sign-in from {b}. macOS may ask to allow keychain access."),
    }
    println!("✓ {}", youtube_cookies(browser.as_deref()).await?);
    println!("  Cookies are in {} (only you can read it).", Config::load()?.cookies_path().display());
    Ok(())
}

// ------------------------------------------------------------- Spotify --

pub async fn login_spotify() -> Result<()> {
    init_config()?;
    let cfg = Config::load()?;
    let pending = spotify::session::begin().await?;
    println!("Approve hum in your browser: {}", pending.url());
    println!("If it asks for a code, enter {}", pending.code());
    let _ = open::that(pending.url());
    let sp = Spotify::from_session(pending.finish().await?);
    let name = sp.display_name().await?;
    println!("✓ Signed in to Spotify as {name}.");
    if !cfg.soloist_path().exists() {
        println!("  hum installs Soloist, Spotify's player, the first time it starts.");
    }
    Ok(())
}

// ------------------------------------------------------------- Soloist --

/// Hand the API key to `soloist setup-api-key` on stdin. The key never
/// appears on a command line or in hum's own files.
pub fn set_soloist_key(bin: &Path, key: &str) -> Result<()> {
    let dir = config::soloist_data_dir();
    std::fs::create_dir_all(&dir)?;
    let mut child = Command::new(bin)
        .arg("setup-api-key")
        .arg("--data-dir")
        .arg(&dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("couldn't start {}", bin.display()))?;
    {
        let mut stdin = child.stdin.take().ok_or_else(|| anyhow!("no stdin for soloist"))?;
        stdin.write_all(key.trim().as_bytes())?;
        stdin.write_all(b"\n")?;
    }
    let out = child.wait_with_output()?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let why = err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("no reason given").trim().to_string();
        bail!("Soloist didn't accept the key: {why}");
    }
    Ok(())
}

pub fn login_soloist() -> Result<()> {
    let cfg = Config::load()?;
    let bin = cfg.soloist_path();
    if !bin.exists() {
        bail!("Soloist isn't installed. Run `hum soloist download` first.");
    }
    let dir = config::soloist_data_dir();
    let cache = config::soloist_cache_dir();
    std::fs::create_dir_all(&dir)?;
    std::fs::create_dir_all(&cache)?;

    let key = crate::platform::read_secret("Paste your Soloist API key (it won't show) and press enter: ")?;
    if key.is_empty() {
        bail!("no key entered");
    }
    set_soloist_key(&bin, &key)?;
    drop(key);
    println!("✓ Saved the key in {}", dir.display());

    println!(
        "\nNow pair it with your Spotify account: open Spotify on your phone or computer,\nopen the devices menu and pick \"{}\". Quit hum first if it's running.\n",
        cfg.spotify.device_name
    );
    let status = Command::new(&bin)
        .arg("-n")
        .arg(&cfg.spotify.device_name)
        .arg("-D")
        .arg(&dir)
        .arg("-C")
        .arg(&cache)
        .arg("-p")
        .status()?;
    if !status.success() {
        bail!("pairing didn't finish ({status})");
    }
    println!("✓ Soloist is paired. Start hum and Spotify songs play here.");
    Ok(())
}

pub async fn login_listenbrainz() -> Result<()> {
    let token = crate::platform::read_secret(
        "Paste your token from listenbrainz.org/settings (it won't show) and press enter: ",
    )?;
    if token.is_empty() {
        crate::listenbrainz::save_token(None)?;
        println!("No token entered. hum sends nothing to ListenBrainz.");
        return Ok(());
    }
    let name = crate::listenbrainz::check(&reqwest::Client::new(), &token).await?;
    crate::listenbrainz::save_token(Some(&token))?;
    println!("✓ hum sends your listens to ListenBrainz as {name}. Restart hum if it's running.");
    Ok(())
}

/// Download Soloist to `dest`. Returns its version. Prints nothing.
pub async fn install_soloist(dest: &Path) -> Result<String> {
    let work = config::data_dir().join("soloist-download");
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work)?;

    let url = soloist_url().ok_or_else(|| {
        anyhow!("Spotify doesn't make Soloist for this computer ({} {})", std::env::consts::OS, std::env::consts::ARCH)
    })?;
    let bytes = reqwest::get(url).await?.error_for_status()?.bytes().await?;
    let archive = work.join(if url.ends_with(".zip") { "soloist.zip" } else { "soloist.tar.gz" });
    std::fs::write(&archive, &bytes)?;
    let unpack = work.join("unpacked");
    std::fs::create_dir_all(&unpack)?;
    // macOS, Linux and Windows 10+ all ship a tar that reads their archive.
    let ok =
        tokio::process::Command::new("tar").arg("-xf").arg(&archive).arg("-C").arg(&unpack).status().await?.success();
    if !ok {
        bail!("couldn't unpack the Soloist archive");
    }
    let name = format!("soloist{}", std::env::consts::EXE_SUFFIX);
    let found = find_file(&unpack, &name).ok_or_else(|| anyhow!("no soloist binary in the archive"))?;
    if let Some(dir) = dest.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let _ = std::fs::remove_file(dest);
    std::fs::rename(&found, dest)?;
    crate::platform::make_executable(dest)?;
    let _ = std::fs::remove_dir_all(&work);

    let out = tokio::process::Command::new(dest).arg("-V").stderr(Stdio::null()).output().await;
    Ok(out.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default())
}

pub async fn soloist_download() -> Result<()> {
    let dest = Config::load()?.soloist_path();
    println!("Downloading Soloist from {}", soloist_url().unwrap_or("Spotify"));
    let version = install_soloist(&dest).await?;
    println!("✓ Installed {} {version}", dest.display());
    println!("  Next: `hum login soloist`.");
    Ok(())
}

fn find_file(dir: &Path, name: &str) -> Option<PathBuf> {
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let p = entry.path();
        if p.is_dir() {
            if let Some(f) = find_file(&p, name) {
                return Some(f);
            }
        } else if p.file_name().is_some_and(|n| n == name) {
            return Some(p);
        }
    }
    None
}

// -------------------------------------------------------------- doctor --

fn line(ok: Option<bool>, text: impl AsRef<str>) {
    let mark = match ok {
        Some(true) => "✓",
        Some(false) => "✗",
        None => "!",
    };
    println!("{mark} {}", text.as_ref());
}

fn version_of(cmd: &str, arg: &str) -> Option<String> {
    let out = Command::new(cmd).arg(arg).output().ok()?;
    let s = String::from_utf8_lossy(&out.stdout);
    s.lines().next().map(|l| l.trim().to_string())
}

pub async fn doctor() -> Result<()> {
    init_config()?;
    let cfg = Config::load()?;
    println!("hum      {}", crate::update::VERSION);
    println!("Config   {}\n", config::config_path().display());
    if cfg.check_updates
        && let Some(v) = crate::update::latest().await.and_then(|l| crate::update::newer_than_this(&l))
    {
        line(None, format!("hum {v} is out. Update with `{}`.", crate::update::command()));
        println!();
    }

    if cfg.youtube.enabled {
        println!("YouTube Music");
        match version_of("mpv", "--version") {
            Some(v) => line(Some(true), v),
            None => line(Some(false), format!("mpv not found. {}.", crate::platform::install_hint("mpv"))),
        }
        match version_of("yt-dlp", "--version") {
            Some(v) => line(Some(true), format!("yt-dlp {v}")),
            None => line(Some(false), format!("yt-dlp not found. {}.", crate::platform::install_hint("yt-dlp"))),
        }
        match YouTube::new(&cfg.cookies_path()) {
            Err(_) => line(Some(false), "Not signed in. Run `hum login youtube`."),
            Ok(yt) if !yt.is_signed_in() => line(Some(false), "Cookies are signed out. Run `hum login youtube`."),
            Ok(yt) => match yt.liked_songs().await {
                Ok(l) => line(Some(true), format!("Signed in. {} liked songs.", crate::app::thousands(l.len()))),
                Err(e) => line(Some(false), format!("Signed in, but the library didn't load: {e:#}")),
            },
        }
        println!();
    }

    if cfg.spotify.enabled {
        println!("Spotify");
        if !spotify::session::signed_in() {
            line(Some(false), "Not signed in. Run `hum login spotify`.");
        } else {
            match Spotify::connect().await {
                Err(e) => line(Some(false), format!("Sign-in didn't work: {e:#}. Run `hum login spotify`.")),
                Ok(sp) => match sp.display_name().await {
                    Ok(n) => line(Some(true), format!("Signed in as {n}.")),
                    Err(e) => line(Some(false), format!("Signed in, but Spotify didn't answer: {e:#}")),
                },
            }
        }
        let bin = cfg.soloist_path();
        if bin.exists() {
            let v = version_of(bin.to_str().unwrap_or("soloist"), "-V").unwrap_or_default();
            line(Some(true), format!("Soloist {v}"));
            let dir = config::soloist_data_dir();
            let has_files = std::fs::read_dir(&dir).map(|d| d.count() > 0).unwrap_or(false);
            if has_files {
                line(Some(true), format!("Soloist data in {}", dir.display()));
            } else {
                line(None, "Soloist has no key or pairing yet. Run `hum login soloist`.");
            }
        } else {
            line(Some(false), "Soloist isn't installed. Run `hum soloist download`.");
        }
        println!();
    }
    println!("Logs     {}", config::data_dir().display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sign_in_line_says_who_and_what() {
        assert_eq!(
            signed_in_line(Some("Ada"), 0, 3),
            "Signed in to YouTube Music as Ada. 3 playlists, no liked songs yet."
        );
        assert_eq!(signed_in_line(None, 1200, 1), "Signed in to YouTube Music. 1 playlist, 1,200 liked songs.");
    }
}
