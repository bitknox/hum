//! Everything that differs between macOS, Linux and Windows. The rest of hum
//! calls these and stays the same on all three.

use anyhow::Result;
use std::path::{Path, PathBuf};
use std::time::Duration;

// ------------------------------------------------------------ main loop --

/// Give the main thread to the system and never return. On macOS this runs
/// AppKit's event loop, which media keys and Now Playing need. Elsewhere the
/// thread just waits.
pub fn run_main_loop() -> ! {
    #[cfg(target_os = "macos")]
    macos::run_event_loop();
    #[cfg(not(target_os = "macos"))]
    loop {
        std::thread::park();
    }
}

#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
mod macos {
    use objc::runtime::{BOOL, Object};
    use objc::{class, msg_send, sel, sel_impl};

    #[link(name = "AppKit", kind = "framework")]
    unsafe extern "C" {}

    /// Run AppKit's event loop. hum stays out of the Dock and the app switcher.
    pub fn run_event_loop() -> ! {
        // SAFETY: standard NSApplication setup on the main thread.
        unsafe {
            let app: *mut Object = msg_send![class!(NSApplication), sharedApplication];
            let _: BOOL = msg_send![app, setActivationPolicy: 1isize];
            let _: () = msg_send![app, run];
        }
        loop {
            std::thread::park();
        }
    }
}

// -------------------------------------------------------------- folders --

/// Where config.toml lives: `~/.config/hum` on macOS and Linux (or
/// `$XDG_CONFIG_HOME/hum`), `%APPDATA%\hum` on Windows.
pub fn config_dir() -> PathBuf {
    #[cfg(windows)]
    if let Some(d) = dirs::config_dir() {
        return d.join("hum");
    }
    xdg("XDG_CONFIG_HOME", ".config").join("hum")
}

/// Sign-ins, cookies, Soloist and logs: `~/.local/share/hum` on macOS and
/// Linux (or `$XDG_DATA_HOME/hum`), `%LOCALAPPDATA%\hum` on Windows.
pub fn data_dir() -> PathBuf {
    #[cfg(windows)]
    if let Some(d) = dirs::data_local_dir() {
        return d.join("hum");
    }
    xdg("XDG_DATA_HOME", ".local/share").join("hum")
}

fn xdg(var: &str, fallback: &str) -> PathBuf {
    std::env::var_os(var)
        .map(PathBuf::from)
        .unwrap_or_else(|| dirs::home_dir().unwrap_or_else(|| PathBuf::from(".")).join(fallback))
}

/// Make a folder readable by the current user only. Windows folders under the
/// user's profile already are.
pub fn make_private_dir(dir: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    #[cfg(not(unix))]
    let _ = dir;
}

/// Open a new file only the current user can read.
pub fn create_private(path: &Path) -> std::io::Result<std::fs::File> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(path)
}

/// Mark a downloaded program as runnable.
pub fn make_executable(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

// ------------------------------------------------------------ processes --

/// Ask a process to stop. Safe to call from the panic hook.
pub fn terminate(pid: u32) {
    #[cfg(unix)]
    // SAFETY: a plain signal; a pid that's gone makes it fail harmlessly.
    unsafe {
        libc::kill(pid as i32, libc::SIGTERM);
    }
    #[cfg(windows)]
    let _ = quiet(std::process::Command::new("taskkill").args(["/PID", &pid.to_string(), "/T", "/F"])).status();
}

/// The program name of a running process, or None when it isn't running.
pub fn process_name(pid: u32) -> Option<String> {
    #[cfg(unix)]
    {
        let out =
            quiet(std::process::Command::new("ps").args(["-p", &pid.to_string(), "-o", "comm="])).output().ok()?;
        let name = String::from_utf8_lossy(&out.stdout).trim().to_string();
        (!name.is_empty()).then_some(name)
    }
    #[cfg(windows)]
    {
        // One CSV line: "soloist.exe","1234",…
        let filter = format!("PID eq {pid}");
        let out =
            quiet(std::process::Command::new("tasklist").args(["/FI", &filter, "/FO", "CSV", "/NH"])).output().ok()?;
        let text = String::from_utf8_lossy(&out.stdout);
        let name = text.lines().next()?.split(',').next()?.trim_matches('"').to_string();
        (name.contains('.')).then_some(name)
    }
}

/// Stop a process and wait up to two seconds for it to go.
pub fn terminate_and_wait(pid: u32) {
    terminate(pid);
    for _ in 0..20 {
        std::thread::sleep(Duration::from_millis(100));
        if process_name(pid).is_none() {
            return;
        }
    }
}

fn quiet(c: &mut std::process::Command) -> &mut std::process::Command {
    c.stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null())
}

// ------------------------------------------------------------- terminal --

/// Read a line from the terminal without showing it.
pub fn read_secret(prompt: &str) -> Result<String> {
    use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
    use ratatui::crossterm::terminal;
    use std::io::{BufRead, IsTerminal, Write};

    print!("{prompt}");
    std::io::stdout().flush()?;
    if !std::io::stdin().is_terminal() {
        let mut line = String::new();
        std::io::stdin().lock().read_line(&mut line)?;
        return Ok(line.trim().to_string());
    }

    terminal::enable_raw_mode()?;
    let mut s = String::new();
    let r = loop {
        match event::read() {
            Ok(Event::Key(k)) if k.kind != KeyEventKind::Release => match k.code {
                KeyCode::Enter => break Ok(()),
                KeyCode::Backspace => {
                    s.pop();
                }
                KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                    break Err(anyhow::anyhow!("cancelled"));
                }
                KeyCode::Char(c) => s.push(c),
                _ => {}
            },
            Ok(Event::Paste(p)) => s.push_str(&p),
            Ok(_) => {}
            Err(e) => break Err(e.into()),
        }
    };
    let _ = terminal::disable_raw_mode();
    println!();
    r.map(|()| s.trim().to_string())
}

/// Bytes the terminal sends back within `wait`, read straight from stdin.
/// Used for the background colour query. Windows terminals answer through
/// the console's key events instead, so there this gives nothing and hum
/// falls back to its dark theme unless the config says otherwise.
pub fn read_terminal_reply(wait: Duration, done: impl Fn(&[u8]) -> bool) -> Vec<u8> {
    #[cfg(unix)]
    {
        let mut buf = Vec::new();
        let deadline = std::time::Instant::now() + wait;
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                break;
            }
            let mut pfd = libc::pollfd { fd: 0, events: libc::POLLIN, revents: 0 };
            // SAFETY: one valid pollfd on stdin.
            if unsafe { libc::poll(&mut pfd, 1, left.as_millis() as i32) } <= 0 {
                break;
            }
            let mut chunk = [0u8; 64];
            // SAFETY: reading into a local buffer of the given length.
            let n = unsafe { libc::read(0, chunk.as_mut_ptr().cast(), chunk.len()) };
            if n <= 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n as usize]);
            if done(&buf) {
                break;
            }
        }
        buf
    }
    #[cfg(not(unix))]
    {
        let _ = (wait, done);
        Vec::new()
    }
}

// ----------------------------------------------------------------- mpv --

pub type IpcReader = Box<dyn tokio::io::AsyncRead + Send + Unpin>;
pub type IpcWriter = Box<dyn tokio::io::AsyncWrite + Send + Unpin>;

/// Where mpv listens for commands: a socket file in the temp folder, or a
/// named pipe on Windows.
pub fn mpv_ipc_path() -> PathBuf {
    let name = format!("hum-mpv-{}", std::process::id());
    #[cfg(windows)]
    return PathBuf::from(format!(r"\\.\pipe\{name}"));
    #[cfg(not(windows))]
    std::env::temp_dir().join(format!("{name}.sock"))
}

/// Connect once to a local IPC endpoint: a Unix socket, or a named pipe on
/// Windows. mpv and Discord both listen on one.
pub async fn ipc_connect(path: &Path) -> std::io::Result<(IpcReader, IpcWriter)> {
    #[cfg(unix)]
    let stream = tokio::net::UnixStream::connect(path).await?;
    #[cfg(windows)]
    let stream = tokio::net::windows::named_pipe::ClientOptions::new().open(path)?;
    let (r, w) = tokio::io::split(stream);
    Ok((Box::new(r), Box::new(w)))
}

/// Where the Discord app may be listening, most likely first: discord-ipc-0
/// to 9 in the runtime or temp folder (and the Flatpak and Snap folders
/// inside it on Linux), or named pipes on Windows.
pub fn discord_ipc_paths() -> Vec<PathBuf> {
    #[cfg(windows)]
    return (0..10).map(|i| PathBuf::from(format!(r"\\.\pipe\discord-ipc-{i}"))).collect();
    #[cfg(not(windows))]
    {
        let base = ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"]
            .iter()
            .find_map(std::env::var_os)
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/tmp"));
        let dirs = [base.clone(), base.join("app/com.discordapp.Discord"), base.join("snap.discord")];
        dirs.iter().flat_map(|d| (0..10).map(move |i| d.join(format!("discord-ipc-{i}")))).collect()
    }
}

// --------------------------------------------------------------- sound --

/// Listens to what the computer plays while it lives; dropping it stops listening.
pub struct Listening {
    #[cfg(any(target_os = "macos", windows))]
    stop: Option<std::sync::mpsc::Sender<()>>,
    #[cfg(all(unix, not(target_os = "macos")))]
    child: std::process::Child,
}

impl Drop for Listening {
    fn drop(&mut self) {
        #[cfg(any(target_os = "macos", windows))]
        drop(self.stop.take());
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

/// Hear the system's sound output as mono samples, handed to `feed` with the sample rate.
/// macOS taps the output with Core Audio (it asks once to allow audio recording), Windows uses
/// WASAPI loopback and Linux reads the default monitor source with parec.
#[cfg(any(target_os = "macos", windows))]
pub fn listen(mut feed: impl FnMut(&[f32], u32) + Send + 'static) -> Result<Listening> {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    let (stop, stopped) = std::sync::mpsc::channel::<()>();
    let (ready, started) = std::sync::mpsc::channel::<Result<(), String>>();
    // The stream isn't Send on every platform, so it lives and dies on its own thread.
    std::thread::spawn(move || {
        let run = || -> Result<cpal::Stream, String> {
            let dev = cpal::default_host().default_output_device().ok_or("no sound output")?;
            let cfg = dev.default_output_config().map_err(|e| e.to_string())?;
            let (rate, ch) = (cfg.sample_rate(), cfg.channels().max(1) as usize);
            let mut mono = Vec::new();
            let stream = dev
                .build_input_stream::<f32, _, _>(
                    cfg.config(),
                    move |d: &[f32], _| {
                        mono.clear();
                        mono.extend(d.chunks(ch).map(|f| f.iter().sum::<f32>() / ch as f32));
                        feed(&mono, rate);
                    },
                    |_| {},
                    None,
                )
                .map_err(|e| e.to_string())?;
            stream.play().map_err(|e| e.to_string())?;
            Ok(stream)
        };
        match run() {
            Ok(stream) => {
                let _ = ready.send(Ok(()));
                // Wait for the Listening to drop; recv fails then.
                let _ = stopped.recv();
                drop(stream);
            }
            Err(e) => {
                let _ = ready.send(Err(e));
            }
        }
    });
    match started.recv() {
        Ok(Ok(())) => Ok(Listening { stop: Some(stop) }),
        Ok(Err(e)) => anyhow::bail!("couldn't listen to the sound output: {e}"),
        Err(_) => anyhow::bail!("couldn't listen to the sound output"),
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
pub fn listen(mut feed: impl FnMut(&[f32], u32) + Send + 'static) -> Result<Listening> {
    use std::io::Read;
    const RATE: u32 = 44100;
    let mut child = std::process::Command::new("parec")
        .args(["--device=@DEFAULT_MONITOR@", "--format=float32le", "--channels=1", "--latency-msec=20"])
        .arg(format!("--rate={RATE}"))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|_| anyhow::anyhow!("the bars need parec. {}", install_hint("parec")))?;
    let mut out = child.stdout.take().ok_or_else(|| anyhow::anyhow!("no output from parec"))?;
    std::thread::spawn(move || {
        let mut bytes = [0u8; 4096];
        // A read can end partway through a sample; the rest comes with the next one.
        let mut pending: Vec<u8> = Vec::with_capacity(4100);
        let mut samples = Vec::with_capacity(1024);
        while let Ok(n) = out.read(&mut bytes) {
            if n == 0 {
                break;
            }
            pending.extend_from_slice(&bytes[..n]);
            let whole = pending.len() - pending.len() % 4;
            samples.clear();
            samples.extend(pending[..whole].chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])));
            pending.drain(..whole);
            feed(&samples, RATE);
        }
    });
    Ok(Listening { child })
}

// ------------------------------------------------------- sign-in window --

/// Flags that keep a Chrome profile's cookies away from the system keychain, so a headless start
/// of the same profile can read what the window saved without asking for keychain access.
pub fn chromium_store_args() -> &'static [&'static str] {
    #[cfg(target_os = "macos")]
    return &["--use-mock-keychain"];
    #[cfg(all(unix, not(target_os = "macos")))]
    return &["--password-store=basic"];
    #[cfg(windows)]
    return &[];
}

/// Chrome-family browsers that can open hum's sign-in window, best first. Only ones installed.
pub fn chromium_browsers() -> Vec<PathBuf> {
    let mut c: Vec<PathBuf> = Vec::new();
    #[cfg(target_os = "macos")]
    for app in ["Google Chrome", "Microsoft Edge", "Brave Browser", "Chromium", "Vivaldi", "Arc"] {
        let bin = format!("{app}.app/Contents/MacOS/{app}");
        c.push(Path::new("/Applications").join(&bin));
        if let Some(home) = dirs::home_dir() {
            c.push(home.join("Applications").join(&bin));
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    for name in [
        "google-chrome",
        "google-chrome-stable",
        "chromium",
        "chromium-browser",
        "microsoft-edge",
        "brave-browser",
        "vivaldi",
    ] {
        if let Some(dirs) = std::env::var_os("PATH") {
            c.extend(std::env::split_paths(&dirs).map(|d| d.join(name)));
        }
    }
    #[cfg(windows)]
    for root in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
        if let Some(r) = std::env::var_os(root) {
            let r = PathBuf::from(r);
            c.push(r.join(r"Google\Chrome\Application\chrome.exe"));
            c.push(r.join(r"Microsoft\Edge\Application\msedge.exe"));
            c.push(r.join(r"BraveSoftware\Brave-Browser\Application\brave.exe"));
        }
    }
    let mut seen = std::collections::HashSet::new();
    c.into_iter().filter(|p| p.is_file() && seen.insert(p.clone())).collect()
}

// -------------------------------------------------------------- install --

/// How to install one of hum's helpers (mpv, yt-dlp, deno) here.
pub fn install_hint(tool: &str) -> String {
    if cfg!(target_os = "macos") {
        format!("Install it with `brew install {tool}`")
    } else if cfg!(windows) {
        format!("Install {tool} with Scoop or winget and make sure it's on your PATH")
    } else {
        format!("Install {tool} with your package manager")
    }
}

/// How to update one of hum's helpers here.
pub fn upgrade_hint(tool: &str) -> String {
    if cfg!(target_os = "macos") { format!("run `brew upgrade {tool}`") } else { format!("update {tool}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_process_has_a_name_and_a_made_up_one_does_not() {
        assert!(process_name(std::process::id()).is_some());
        assert!(process_name(u32::MAX - 7).is_none());
    }

    #[test]
    fn folders_end_in_hum() {
        assert!(config_dir().ends_with("hum"));
        assert!(data_dir().ends_with("hum"));
    }
}
