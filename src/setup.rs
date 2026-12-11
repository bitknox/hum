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
        .args(other_js_runtime().map(|r| ["--js-runtimes", r]).into_iter().flatten())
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
    spotify_sign_in().await?;
    if !cfg.soloist_path().exists() {
        println!("  hum installs Soloist, Spotify's player, the first time it starts.");
    }
    Ok(())
}

async fn spotify_sign_in() -> Result<()> {
    let pending = spotify::session::begin().await?;
    println!("Approve hum in your browser: {}", pending.url());
    println!("If it asks for a code, enter {}", pending.code());
    let _ = open::that(pending.url());
    let sp = Spotify::from_session(pending.finish().await?);
    let name = sp.display_name().await?;
    println!("✓ Signed in to Spotify as {name}.");
    Ok(())
}

// --------------------------------------------------------------- setup --

/// Ask a yes-or-no question; enter takes the default.
fn yes(question: &str, default: bool) -> bool {
    use std::io::BufRead;
    print!("{question} {} ", if default { "[Y/n]" } else { "[y/N]" });
    let _ = std::io::stdout().flush();
    let mut answer = String::new();
    if std::io::stdin().lock().read_line(&mut answer).is_err() {
        return default;
    }
    match answer.trim() {
        "" => default,
        a => a.to_lowercase().starts_with('y'),
    }
}

/// `hum setup`: everything from nothing to playing, in order. A step that's done says so and
/// moves on, so running it again carries on where it stopped.
pub async fn guided() -> Result<()> {
    init_config()?;
    let cfg = Config::load()?;
    println!("Set up hum\n");
    let yt = yes("Use YouTube Music?", cfg.youtube.enabled);
    let sp = yes("Use Spotify? Playing it needs Premium.", cfg.spotify.enabled);
    if !yt && !sp {
        bail!("hum plays YouTube Music, Spotify or both. Pick at least one.");
    }
    config::save(&["youtube", "enabled"], yt)?;
    config::save(&["spotify", "enabled"], sp)?;

    let mut left = Vec::new();
    if yt {
        println!("\nYouTube Music");
        if let Err(e) = youtube_steps().await {
            line(Some(false), format!("{e:#}"));
            left.push("YouTube Music");
        }
    }
    if sp {
        println!("\nSpotify");
        if let Err(e) = spotify_steps().await {
            line(Some(false), format!("{e:#}"));
            left.push("Spotify");
        }
    }
    println!();
    if left.is_empty() {
        println!("✓ All set. Start hum with `hum`.");
    } else {
        println!("{} isn't set up yet. `hum setup` carries on.", left.join(" and "));
    }
    Ok(())
}

async fn youtube_steps() -> Result<()> {
    let missing = missing_programs();
    if missing.is_empty() {
        line(Some(true), format!("{} are installed.", found_programs()));
    } else {
        match install_plan(&missing) {
            Some(plan) => {
                let verb = if missing.len() == 1 { "is" } else { "are" };
                if !yes(&format!("{} {verb} missing. Install with `{}`?", and_list(&missing), plan.shown), true) {
                    bail!("YouTube Music can't play without {}.", and_list(&missing));
                }
                run_install_here(&plan)?;
                let still = missing_programs();
                if !still.is_empty() {
                    bail!("{} isn't on the PATH yet. Open a new terminal and run `hum setup` again.", and_list(&still));
                }
                line(Some(true), format!("Installed {}.", and_list(&missing)));
            }
            None => {
                for p in &missing {
                    line(
                        Some(false),
                        format!("{} isn't installed. {}.", program_name(p), crate::platform::install_hint(p)),
                    );
                }
                bail!("install {}, then run `hum setup` again.", and_list(&missing));
            }
        }
    }
    let cfg = Config::load()?;
    let signed_in = YouTube::new(&cfg.cookies_path()).is_ok_and(|y| y.is_signed_in());
    if signed_in && !yes("Signed in already. Sign in again?", false) {
        line(Some(true), "Signed in to YouTube Music.");
        return Ok(());
    }
    login_youtube(cfg.youtube.browser.filter(|b| b != "window")).await
}

async fn spotify_steps() -> Result<()> {
    if spotify::session::signed_in() {
        line(Some(true), "Signed in to Spotify.");
    } else {
        spotify_sign_in().await?;
    }
    let cfg = Config::load()?;
    let bin = cfg.soloist_path();
    if bin.exists() {
        line(Some(true), "Soloist, Spotify's player, is installed.");
    } else {
        if cfg.spotify.soloist.is_none() && soloist_url().is_none() {
            bail!("Spotify doesn't make Soloist, its player, for this computer, so Spotify songs can't play here.");
        }
        println!("Downloading Soloist, Spotify's player.");
        let version = install_soloist(&bin).await?;
        line(Some(true), format!("Installed Soloist {version}").trim());
    }

    let fresh_key = !config::soloist_has_key();
    if fresh_key {
        println!("Opening {KEY_PAGE}: sign in, press Generate, copy the key.");
        let _ = open::that(KEY_PAGE);
        let mut watch = KeyWatch::start();
        let mut copied = false;
        let key = tokio::task::block_in_place(|| {
            crate::platform::read_secret_or("Soloist API key (copied or pasted, hidden): ", || {
                let k = watch.check();
                copied |= k.is_some();
                k
            })
        })?;
        if key.is_empty() {
            bail!("no key entered");
        }
        set_soloist_key(&bin, &key)?;
        drop(key);
        line(Some(true), if copied { "Saved the copied key." } else { "Saved the key." });
    } else {
        line(Some(true), "Soloist has its API key.");
    }

    if !fresh_key && !yes("Pair Soloist again?", false) {
        return Ok(());
    }
    if crate::control::send("status").await.is_ok() {
        bail!("hum is running, and pairing needs its player. Quit hum, then run `hum setup` again.");
    }
    tokio::task::block_in_place(|| pair_soloist(&cfg))?;
    line(Some(true), "Soloist is paired. Spotify songs play in hum.");
    Ok(())
}

// ------------------------------------------------------------ programs --

/// What YouTube Music needs: mpv plays, yt-dlp finds the audio, and yt-dlp runs YouTube's
/// scripts with a JavaScript runtime. Deno stands for any of them.
pub const PROGRAMS: [&str; 3] = ["mpv", "yt-dlp", "deno"];

/// The JavaScript runtimes yt-dlp can use, the way it ranks them. It uses only Deno unless told.
const JS_RUNTIMES: [&str; 3] = ["deno", "node", "bun"];

/// The runtime yt-dlp runs YouTube's scripts with, if one is installed.
pub fn js_runtime() -> Option<&'static str> {
    JS_RUNTIMES.into_iter().find(|r| on_path(r))
}

/// The runtime yt-dlp has to be told about: Node or Bun when there's no Deno.
fn other_js_runtime() -> Option<&'static str> {
    js_runtime().filter(|r| *r != "deno")
}

/// The yt-dlp option, as `key=value`, that lets it use Node or Bun.
pub fn js_runtime_option() -> Option<String> {
    other_js_runtime().map(|r| format!("js-runtimes={r}"))
}

/// How a program is called in words.
pub fn program_name(p: &str) -> &str {
    match p {
        "deno" => "Deno",
        "node" => "Node",
        "bun" => "Bun",
        _ => p,
    }
}

/// "mpv, yt-dlp and Node": what's installed for YouTube Music.
pub fn found_programs() -> String {
    and_list(&["mpv", "yt-dlp", js_runtime().unwrap_or("deno")])
}

/// Whether a program is on the PATH, without starting it.
pub fn on_path(name: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else { return false };
    let exts: &[&str] = if cfg!(windows) { &[".exe", ".cmd", ".bat"] } else { &[""] };
    std::env::split_paths(&path).any(|dir| exts.iter().any(|e| dir.join(format!("{name}{e}")).is_file()))
}

pub fn missing_programs() -> Vec<&'static str> {
    PROGRAMS.into_iter().filter(|p| if *p == "deno" { js_runtime().is_none() } else { !on_path(p) }).collect()
}

/// "mpv, yt-dlp and Deno".
pub fn and_list(items: &[&str]) -> String {
    let names: Vec<&str> = items.iter().map(|p| program_name(p)).collect();
    match names.as_slice() {
        [] => String::new(),
        [one] => one.to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// A package manager's command that installs the missing programs.
pub struct Install {
    /// The package manager, in words.
    pub with: &'static str,
    /// The command as someone would type it.
    pub shown: String,
    /// What runs.
    pub argv: Vec<String>,
    /// It asks for a password, so it needs a terminal of its own.
    pub sudo: bool,
}

/// How to install the missing programs here, if a package manager hum knows has them all.
pub fn install_plan(missing: &[&str]) -> Option<Install> {
    if missing.is_empty() {
        return None;
    }
    let names = missing.join(" ");
    if cfg!(windows) {
        if !on_path("scoop") {
            return None;
        }
        // mpv is in Scoop's extras bucket. Adding a bucket that's there already only complains.
        let shown = if missing.contains(&"mpv") {
            format!("scoop bucket add extras; scoop install {names}")
        } else {
            format!("scoop install {names}")
        };
        let script = shown.replace("scoop bucket add extras;", "scoop bucket add extras *> $null;");
        let argv = ["powershell", "-NoProfile", "-Command", &script].map(String::from).to_vec();
        return Some(Install { with: "Scoop", shown, argv, sudo: false });
    }
    if on_path("brew") {
        let argv = ["brew", "install"].into_iter().chain(missing.iter().copied()).map(String::from).collect();
        return Some(Install { with: "Homebrew", shown: format!("brew install {names}"), argv, sudo: false });
    }
    if on_path("pacman") {
        let shown = format!("sudo pacman -S --needed {names}");
        let argv = shown.split(' ').map(String::from).collect();
        return Some(Install { with: "pacman", shown, argv, sudo: true });
    }
    None
}

/// Run an install with the terminal, so a password prompt works. For `hum setup`.
fn run_install_here(plan: &Install) -> Result<()> {
    let status = Command::new(&plan.argv[0]).args(&plan.argv[1..]).status()?;
    if !status.success() {
        bail!("{} stopped ({status})", plan.shown);
    }
    Ok(())
}

/// What went wrong, from an install's output: the paragraph that starts with "Error:", as one
/// line, or else the last line.
fn install_error(err: &str) -> String {
    let lines: Vec<&str> = err.lines().map(str::trim).collect();
    let words: Vec<&str> = match lines.iter().position(|l| l.starts_with("Error:")) {
        Some(i) => lines[i..].iter().take_while(|l| !l.is_empty()).copied().collect(),
        None => lines.iter().rev().find(|l| !l.is_empty()).into_iter().copied().collect(),
    };
    let why = words.join(" ");
    let why = why.strip_prefix("Error:").unwrap_or(&why).trim();
    if why.is_empty() { "no reason given".into() } else { why.to_string() }
}

/// Run an install in the background with its output caught. For the setup screen, which only
/// runs installs that don't ask for a password. Returns its last line when it fails.
pub async fn run_install(plan: &Install) -> Result<()> {
    let out = tokio::process::Command::new(&plan.argv[0])
        .args(&plan.argv[1..])
        .stdin(Stdio::null())
        .output()
        .await
        .with_context(|| format!("couldn't start {}", plan.with))?;
    if !out.status.success() {
        bail!("{} didn't finish: {}", plan.with, install_error(&String::from_utf8_lossy(&out.stderr)));
    }
    Ok(())
}

// ------------------------------------------------------------- Soloist --

/// Where Spotify makes Soloist API keys.
pub const KEY_PAGE: &str = "https://developer.spotify.com/dashboard/soloist";

/// Watches the clipboard for a Soloist API key. Spotify doesn't say what a key looks like, so
/// only text copied after the watch starts counts, and only when it's one word of a key's length.
pub struct KeyWatch {
    before: Option<String>,
}

impl KeyWatch {
    pub fn start() -> Self {
        KeyWatch { before: crate::platform::paste() }
    }

    /// A key copied since the watch started, if there is one now.
    pub fn check(&mut self) -> Option<String> {
        let now = crate::platform::paste()?;
        if self.before.as_deref() == Some(now.as_str()) {
            return None;
        }
        self.before = Some(now.clone());
        looks_like_key(&now).then(|| now.trim().to_string())
    }
}

fn looks_like_key(text: &str) -> bool {
    let t = text.trim();
    (16..=512).contains(&t.len())
        && t.chars().all(|c| c.is_ascii_graphic())
        && !t.contains("://")
        && !t.chars().all(|c| c.is_ascii_digit())
}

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
    println!("  Quit hum first if it's running.");
    pair_soloist(&cfg)?;
    println!("✓ Soloist is paired. Start hum and Spotify songs play here.");
    Ok(())
}

/// Start Soloist to pair, say what to do once it waits, and return when it's paired. Soloist's
/// own log stays out of sight.
pub fn pair_soloist(cfg: &Config) -> Result<()> {
    use std::io::{BufRead, BufReader, Read};
    let dir = config::soloist_data_dir();
    let cache = config::soloist_cache_dir();
    std::fs::create_dir_all(&dir)?;
    std::fs::create_dir_all(&cache)?;
    let device = &cfg.spotify.device_name;
    let mut child = Command::new(cfg.soloist_path())
        .arg("-n")
        .arg(device)
        .arg("-D")
        .arg(&dir)
        .arg("-C")
        .arg(&cache)
        .arg("-p")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("couldn't start Soloist")?;
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    let pipes: [Option<Box<dyn Read + Send>>; 2] = [
        child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>),
        child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>),
    ];
    for pipe in pipes.into_iter().flatten() {
        let tx = tx.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(pipe).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
    }
    drop(tx);
    let mut told = false;
    let mut last_err = None;
    for line in rx {
        let lower = line.to_lowercase();
        if lower.contains("waiting for login") && !told {
            told = true;
            println!("  Open Spotify on your phone or computer, open the devices menu and pick \"{device}\".");
        } else if lower.contains("login failed") {
            println!("  Spotify turned that down. Pick \"{device}\" again.");
        } else if lower.contains("another session is running") {
            last_err = Some("another Soloist is using hum's folder. Quit hum and try again.".to_string());
        } else if let Some(e) = line.strip_prefix("Error: ") {
            last_err = Some(e.trim().to_string());
        }
    }
    let status = child.wait()?;
    if !status.success() {
        bail!("pairing didn't finish: {}", last_err.unwrap_or_else(|| status.to_string()));
    }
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
    println!("hum      {}", crate::update::version());
    println!("Config   {}\n", config::config_path().display());
    if cfg.check_updates
        && let Some(v) = crate::update::newer().await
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
        match js_runtime() {
            Some(r) => line(Some(true), format!("yt-dlp uses {}", program_name(r))),
            None => line(
                Some(false),
                format!("No Deno, Node or Bun for yt-dlp. {}.", crate::platform::install_hint("deno")),
            ),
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
            if config::soloist_has_key() {
                line(Some(true), format!("Soloist data in {}", dir.display()));
            } else {
                line(None, "Soloist has no API key yet. Run `hum login soloist`.");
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
    fn only_one_word_of_a_keys_length_counts_as_a_key() {
        assert!(looks_like_key("  9f2c1e0a7b4d4c3e8a5b6c7d8e9f0a1b\n"));
        assert!(!looks_like_key("https://developer.spotify.com/dashboard/soloist"));
        assert!(!looks_like_key("Generate a key and copy it"));
        assert!(!looks_like_key("short"));
        assert!(!looks_like_key("12345678901234567890"));
    }

    #[test]
    fn an_install_error_is_its_whole_sentence() {
        let brew = "==> Fetching deno\nError: Your Homebrew's prefix is in the Homebrew temporary directory, which\nHomebrew uses to store downloads.\n\nSee the docs.\n";
        assert_eq!(
            install_error(brew),
            "Your Homebrew's prefix is in the Homebrew temporary directory, which Homebrew uses to store downloads."
        );
        assert_eq!(install_error("one\ntwo failed\n\n"), "two failed");
        assert_eq!(install_error(""), "no reason given");
    }

    #[test]
    fn programs_read_as_a_list() {
        assert_eq!(and_list(&PROGRAMS), "mpv, yt-dlp and Deno");
        assert_eq!(and_list(&["mpv", "deno"]), "mpv and Deno");
        assert_eq!(and_list(&["deno"]), "Deno");
        assert!(install_plan(&[]).is_none());
    }

    #[test]
    fn the_sign_in_line_says_who_and_what() {
        assert_eq!(
            signed_in_line(Some("Ada"), 0, 3),
            "Signed in to YouTube Music as Ada. 3 playlists, no liked songs yet."
        );
        assert_eq!(signed_in_line(None, 1200, 1), "Signed in to YouTube Music. 1 playlist, 1,200 liked songs.");
    }
}
