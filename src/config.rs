//! ~/.config/hum/config.toml plus the files hum keeps in ~/.local/share/hum.

use anyhow::{Context, Result};
use serde::Deserialize;
use std::path::PathBuf;

#[derive(Debug, Deserialize)]
#[serde(default)]
pub struct Config {
    pub youtube: YouTubeConfig,
    pub spotify: SpotifyConfig,
    /// 0-100
    pub volume: u8,
    /// "auto" asks the terminal for its background colour; "dark" or "light" skips that.
    pub theme: String,
    /// Scroll titles that don't fit, instead of cutting them short.
    pub scroll_text: bool,
    /// Show the song's lyrics next to the cover in now playing.
    pub lyrics: bool,
    /// Lyrics glide to the next line and the sung line fades out, instead of both jumping.
    pub lyrics_motion: bool,
    /// Bars under the cover that move with the sound.
    pub bars: bool,
    /// Show what's playing in your Discord status while the Discord app runs.
    pub discord: bool,
    /// Ask GitHub once a day whether a newer hum is out, and say so in Settings.
    pub check_updates: bool,
    /// Override a colour role with an ANSI slot (0-255) or "#rrggbb":
    /// accent, live, secondary, chrome, youtube, spotify, ok, warn, error.
    pub colors: std::collections::HashMap<String, toml::Value>,
    /// Action name to key, such as `next = "ctrl+n"`. See `keys::ACTIONS`.
    pub keys: std::collections::HashMap<String, String>,
    /// Click and scroll. Holding shift (option on macOS) still selects text.
    pub mouse: bool,
    pub notify: bool,
    /// A song or album found on both services in a search: "both" shows each, "spotify" or
    /// "youtube" shows only that service's.
    pub search_prefer: String,
    pub lrclib: bool,
}

#[derive(Debug, Deserialize)]
#[serde(default)]
pub struct YouTubeConfig {
    pub enabled: bool,
    /// Netscape cookies file. Defaults to ~/.local/share/hum/youtube-cookies.txt,
    /// which `hum login youtube` writes.
    pub cookies: Option<PathBuf>,
    /// yt-dlp format for playback. 141 is the 256k AAC stream Premium unlocks.
    pub format: String,
    /// Extra yt-dlp options passed through mpv, e.g. "remote-components=ejs:github".
    pub ytdl_options: Option<String>,
    /// The browser hum copies your YouTube sign-in from.
    pub browser: Option<String>,
    /// Turn loud songs down to the level Spotify plays at, so a mixed queue stays at one volume.
    pub even_volume: bool,
    /// Which of the account's channels to use, by handle ("@name"). Unset, the one the browser
    /// last picked.
    pub channel: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(default)]
pub struct SpotifyConfig {
    pub enabled: bool,
    /// Path to the Soloist binary. Defaults to the one `hum soloist download` fetches.
    pub soloist: Option<PathBuf>,
    /// Name the Soloist device shows in Spotify's device picker.
    pub device_name: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            youtube: Default::default(),
            spotify: Default::default(),
            volume: 70,
            theme: "auto".into(),
            scroll_text: true,
            lyrics: true,
            lyrics_motion: true,
            bars: true,
            discord: true,
            check_updates: true,
            colors: Default::default(),
            keys: Default::default(),
            mouse: true,
            notify: false,
            search_prefer: "both".into(),
            lrclib: true,
        }
    }
}

impl Default for YouTubeConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            cookies: None,
            format: "141/bestaudio".into(),
            ytdl_options: None,
            browser: None,
            even_volume: true,
            channel: None,
        }
    }
}

impl Default for SpotifyConfig {
    fn default() -> Self {
        Self { enabled: true, soloist: None, device_name: "hum".into() }
    }
}

fn home() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("."))
}

pub fn config_dir() -> PathBuf {
    // Tests change settings too: each gets a folder of its own, never the real config.
    if cfg!(test) {
        let thread: String =
            format!("{:?}", std::thread::current().id()).chars().filter(|c| c.is_ascii_digit()).collect();
        return std::env::temp_dir().join(format!("hum-test-{}-{thread}", std::process::id()));
    }
    crate::platform::config_dir()
}

pub fn data_dir() -> PathBuf {
    crate::platform::data_dir()
}

pub fn config_path() -> PathBuf {
    config_dir().join("config.toml")
}

impl Config {
    pub fn load() -> Result<Self> {
        let path = config_path();
        if !path.exists() {
            return Ok(Config::default());
        }
        let text = std::fs::read_to_string(&path)?;
        toml::from_str(&text).with_context(|| format!("reading {}", path.display()))
    }

    pub fn cookies_path(&self) -> PathBuf {
        self.youtube.cookies.clone().unwrap_or_else(|| data_dir().join("youtube-cookies.txt"))
    }

    pub fn soloist_path(&self) -> PathBuf {
        let name = format!("soloist{}", std::env::consts::EXE_SUFFIX);
        self.spotify.soloist.clone().unwrap_or_else(|| data_dir().join("soloist-bin").join(name))
    }
}

pub fn soloist_data_dir() -> PathBuf {
    data_dir().join("soloist")
}

/// Whether Soloist has its API key: `soloist setup-api-key` leaves `credentials/api_key` in its
/// data folder. Only the file's existence counts; hum never reads it.
pub fn soloist_has_key() -> bool {
    soloist_data_dir().join("credentials").join("api_key").exists()
}

pub fn soloist_cache_dir() -> PathBuf {
    dirs::cache_dir().unwrap_or_else(|| home().join(".cache")).join("hum").join("soloist")
}

/// Set one value in config.toml, keeping the rest of the file (comments
/// included) as it is. `path` is the table path, e.g. ["spotify", "device_name"].
pub fn save(path: &[&str], value: impl Into<toml_edit::Value>) -> Result<()> {
    let file = config_path();
    let text = std::fs::read_to_string(&file).unwrap_or_else(|_| EXAMPLE_CONFIG.to_string());
    let mut doc: toml_edit::DocumentMut = text.parse().with_context(|| format!("reading {}", file.display()))?;
    let (last, tables) = path.split_last().context("empty config path")?;
    let mut table = doc.as_table_mut();
    for name in tables {
        table = table
            .entry(name)
            .or_insert_with(toml_edit::table)
            .as_table_mut()
            .with_context(|| format!("[{name}] in the config isn't a table"))?;
    }
    let mut value: toml_edit::Value = value.into();
    match table.get_mut(last).and_then(|i| i.as_value_mut()) {
        Some(old) => {
            // Keep the comment after the old value.
            *value.decor_mut() = old.decor().clone();
            *old = value;
        }
        None => {
            table.insert(last, toml_edit::Item::Value(value));
        }
    }
    write_private(&file, doc.to_string().as_bytes())
}

/// Write a file only the current user can read.
pub fn write_private(path: &std::path::Path, contents: &[u8]) -> Result<()> {
    use std::io::Write;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    let mut f = crate::platform::create_private(&tmp)?;
    f.write_all(contents)?;
    drop(f);
    std::fs::rename(&tmp, path)?;
    Ok(())
}

pub const EXAMPLE_CONFIG: &str = r##"# hum configuration

volume = 70
theme = "auto"                    # auto, dark or light
scroll_text = true                # scroll titles that don't fit
lyrics = true                     # lyrics next to the cover in now playing (v, then l)
lyrics_motion = true              # lyrics glide to the next line instead of jumping
bars = true                       # bars under the cover that move with the sound (b)
discord = true                    # show what's playing in your Discord status
check_updates = true              # say in Settings when a newer hum is out
mouse = true                      # click and scroll; shift-drag still selects text
notify = false                    # a system notification as each song starts
search_prefer = "both"            # a song on both services: "both", or only "spotify" or "youtube"
lrclib = true                     # ask lrclib.net when a song's service has no timed lyrics

# [colors]                        # ANSI slot (0-255) or "#rrggbb" per role
# accent = 4
# live = 6

# [keys]                          # an action's key: a letter, "ctrl+x", "alt+x", "space", "f5"
# next = "ctrl+n"                 # the README lists every action
# like = "L"

[youtube]
enabled = true
# format = "141/bestaudio"        # 141 = 256k AAC, Premium only
# even_volume = true              # turn loud songs down to Spotify's level
# channel = "@name"               # which of the account's channels; unset, the browser's pick
# ytdl_options = ""               # extra yt-dlp options, comma separated key=value

[spotify]
enabled = true
# Sign in with `hum login spotify` or in Settings.
device_name = "hum"
# soloist = "/path/to/soloist"    # defaults to the one `hum soloist download` fetches
"##;

#[cfg(test)]
mod tests {
    #[test]
    fn save_keeps_comments_and_adds_missing_keys() {
        let dir = super::config_dir();
        assert!(dir.starts_with(std::env::temp_dir()));
        let _ = std::fs::remove_dir_all(&dir);
        super::save(&["spotify", "device_name"], "abc123").unwrap();
        super::save(&["theme"], "dark").unwrap();
        super::save(&["youtube", "browser"], "zen").unwrap();
        let text = std::fs::read_to_string(super::config_path()).unwrap();
        assert!(text.contains("device_name = \"abc123\""));
        assert!(text.contains("theme = \"dark\"                    # auto, dark or light"));
        assert!(text.contains("browser = \"zen\""));
        assert!(text.contains("# Sign in with `hum login spotify`"));
        let cfg: super::Config = toml::from_str(&text).unwrap();
        assert_eq!(cfg.spotify.device_name, "abc123");
        assert_eq!(cfg.youtube.browser.as_deref(), Some("zen"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
