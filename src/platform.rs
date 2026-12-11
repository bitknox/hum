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

/// The window the system's media controls attach to. Windows ties them to a window, and hum
/// lives in a terminal it doesn't own, so it makes a hidden one on a thread that answers its
/// messages. None elsewhere, and when Windows refuses.
pub fn media_window() -> Option<*mut std::ffi::c_void> {
    #[cfg(windows)]
    return windows::hidden_window();
    #[cfg(not(windows))]
    None
}

#[cfg(windows)]
mod windows {
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, MSG, RegisterClassW, TranslateMessage,
        WNDCLASSW,
    };

    unsafe extern "system" fn answer(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        // SAFETY: the default handling for every message.
        unsafe { DefWindowProcW(hwnd, msg, w, l) }
    }

    /// A window that is never shown, with a thread that runs its message loop for as long as
    /// hum runs. The handle crosses threads as an integer.
    pub fn hidden_window() -> Option<*mut std::ffi::c_void> {
        let (tx, rx) = std::sync::mpsc::channel::<isize>();
        std::thread::spawn(move || {
            let class: Vec<u16> = "hum-media\0".encode_utf16().collect();
            // SAFETY: a plain window class and a window with no style, so it never shows. The
            // class name outlives the window because this thread never returns while it lives.
            let hwnd = unsafe {
                let instance = GetModuleHandleW(std::ptr::null());
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(answer),
                    hInstance: instance,
                    lpszClassName: class.as_ptr(),
                    // SAFETY: every other field may be zero.
                    ..std::mem::zeroed()
                };
                RegisterClassW(&wc);
                CreateWindowExW(
                    0,
                    class.as_ptr(),
                    class.as_ptr(),
                    0,
                    0,
                    0,
                    0,
                    0,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    instance,
                    std::ptr::null(),
                )
            };
            let _ = tx.send(hwnd as isize);
            if hwnd.is_null() {
                return;
            }
            // SAFETY: the usual message loop on the thread that made the window.
            unsafe {
                let mut msg: MSG = std::mem::zeroed();
                while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        });
        let hwnd = rx.recv().ok()?;
        (hwnd != 0).then_some(hwnd as *mut std::ffi::c_void)
    }

    /// Wait for the terminal's answer on the console's input. Windows Terminal answers a
    /// query as typed keys, which arrive as text once virtual terminal input is on.
    pub fn read_reply(wait: std::time::Duration, done: impl Fn(&[u8]) -> bool) -> Vec<u8> {
        use windows_sys::Win32::Foundation::{INVALID_HANDLE_VALUE, WAIT_OBJECT_0};
        use windows_sys::Win32::System::Console::{
            ENABLE_VIRTUAL_TERMINAL_INPUT, GetConsoleMode, GetStdHandle, INPUT_RECORD, KEY_EVENT, ReadConsoleInputW,
            STD_INPUT_HANDLE, SetConsoleMode,
        };
        use windows_sys::Win32::System::Threading::WaitForSingleObject;

        let mut buf = Vec::new();
        // SAFETY: console calls on this process's own input handle, restored before returning.
        unsafe {
            let input = GetStdHandle(STD_INPUT_HANDLE);
            if input.is_null() || input == INVALID_HANDLE_VALUE {
                return buf;
            }
            let mut mode = 0;
            if GetConsoleMode(input, &mut mode) == 0 {
                return buf;
            }
            SetConsoleMode(input, mode | ENABLE_VIRTUAL_TERMINAL_INPUT);
            let deadline = std::time::Instant::now() + wait;
            let mut units = Vec::new();
            loop {
                let left = deadline.saturating_duration_since(std::time::Instant::now());
                if left.is_zero() || WaitForSingleObject(input, left.as_millis() as u32) != WAIT_OBJECT_0 {
                    break;
                }
                let mut records: [INPUT_RECORD; 64] = std::mem::zeroed();
                let mut read = 0;
                if ReadConsoleInputW(input, records.as_mut_ptr(), records.len() as u32, &mut read) == 0 {
                    break;
                }
                for r in &records[..read as usize] {
                    if r.EventType == KEY_EVENT as u16 {
                        let key = r.Event.KeyEvent;
                        let unit = key.uChar.UnicodeChar;
                        if key.bKeyDown != 0 && unit != 0 {
                            units.push(unit);
                        }
                    }
                }
                buf = String::from_utf16_lossy(&units).into_bytes();
                if done(&buf) {
                    break;
                }
            }
            SetConsoleMode(input, mode);
        }
        buf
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

// -------------------------------------------------------- notifications --

/// Shows a notification with the system's own tool, and doesn't wait for it. The words go as
/// arguments or the environment, never into the script.
pub fn notify(title: &str, body: &str) {
    #[cfg(target_os = "macos")]
    let mut c = {
        let mut c = std::process::Command::new("osascript");
        c.args(["-e", "on run argv", "-e", "display notification (item 2 of argv) with title (item 1 of argv)"])
            .args(["-e", "end run", title, body]);
        c
    };
    #[cfg(windows)]
    let mut c = {
        const TOAST: &str = "$ErrorActionPreference='Stop';\
            [void][Windows.UI.Notifications.ToastNotificationManager,Windows.UI.Notifications,ContentType=WindowsRuntime];\
            $x=[Windows.UI.Notifications.ToastNotificationManager]::GetTemplateContent([Windows.UI.Notifications.ToastTemplateType]::ToastText02);\
            $t=$x.GetElementsByTagName('text');\
            [void]$t.Item(0).AppendChild($x.CreateTextNode($env:HUM_TITLE));\
            [void]$t.Item(1).AppendChild($x.CreateTextNode($env:HUM_BODY));\
            $app='{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\\WindowsPowerShell\\v1.0\\powershell.exe';\
            [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier($app).Show([Windows.UI.Notifications.ToastNotification]::new($x))";
        let mut c = std::process::Command::new("powershell");
        c.args(["-NoProfile", "-NonInteractive", "-Command", TOAST]).env("HUM_TITLE", title).env("HUM_BODY", body);
        c
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut c = {
        let mut c = std::process::Command::new("notify-send");
        c.args(["-a", "hum", "--", title, body]);
        c
    };
    quiet(&mut c).stdout(std::process::Stdio::null());
    std::thread::spawn(move || {
        let _ = c.status();
    });
}

// ------------------------------------------------------------ clipboard --

/// Puts text on the clipboard with the system's own tool. Without one (a Linux box with no
/// clipboard tool, or over SSH), the terminal is asked to do it, which most terminals do.
pub fn copy(text: &str) -> Result<()> {
    use std::io::Write;
    #[cfg(target_os = "macos")]
    let tools: &[&[&str]] = &[&["pbcopy"]];
    #[cfg(windows)]
    let tools: &[&[&str]] = &[&["clip"]];
    #[cfg(all(unix, not(target_os = "macos")))]
    let tools: &[&[&str]] = if std::env::var_os("SSH_CONNECTION").is_some() {
        &[]
    } else if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        &[&["wl-copy"]]
    } else {
        &[&["xclip", "-selection", "clipboard"], &["xsel", "--clipboard", "--input"]]
    };
    for tool in tools {
        let child = quiet(std::process::Command::new(tool[0]).args(&tool[1..]))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn();
        let Ok(mut child) = child else { continue };
        if let Some(mut input) = child.stdin.take() {
            let _ = input.write_all(text.as_bytes());
        }
        if child.wait().is_ok_and(|s| s.success()) {
            return Ok(());
        }
    }
    use base64::Engine;
    let code = base64::engine::general_purpose::STANDARD.encode(text);
    let mut out = std::io::stdout();
    write!(out, "\x1b]52;c;{code}\x07")?;
    out.flush()?;
    Ok(())
}

/// The text on the clipboard, read with the system's own means. None without a clipboard (over
/// SSH, or a Linux box with no clipboard tool) or when it holds no text.
pub fn paste() -> Option<String> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
        use windows_sys::Win32::System::Memory::{GlobalLock, GlobalUnlock};
        const CF_UNICODETEXT: u32 = 13;
        // SAFETY: the clipboard is opened and closed here, and the text is copied out while the
        // memory is locked.
        unsafe {
            if OpenClipboard(std::ptr::null_mut()) == 0 {
                return None;
            }
            let handle = GetClipboardData(CF_UNICODETEXT);
            let mut text = None;
            if !handle.is_null() {
                let p = GlobalLock(handle) as *const u16;
                if !p.is_null() {
                    let mut n = 0;
                    while *p.add(n) != 0 {
                        n += 1;
                    }
                    text = Some(String::from_utf16_lossy(std::slice::from_raw_parts(p, n)));
                    GlobalUnlock(handle);
                }
            }
            CloseClipboard();
            text
        }
    }
    #[cfg(not(windows))]
    {
        #[cfg(target_os = "macos")]
        let tools: &[&[&str]] = &[&["pbpaste"]];
        #[cfg(all(unix, not(target_os = "macos")))]
        let tools: &[&[&str]] = if std::env::var_os("SSH_CONNECTION").is_some() {
            &[]
        } else if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            &[&["wl-paste", "--no-newline"]]
        } else {
            &[&["xclip", "-selection", "clipboard", "-o"], &["xsel", "--clipboard", "--output"]]
        };
        tools.iter().find_map(|tool| {
            let out = quiet(std::process::Command::new(tool[0]).args(&tool[1..])).output().ok()?;
            out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
        })
    }
}

// ------------------------------------------------------------- terminal --

/// Read a line from the terminal without showing it.
pub fn read_secret(prompt: &str) -> Result<String> {
    read_secret_or(prompt, || None)
}

/// Read a line from the terminal without showing it, or take what `found` comes up with first.
/// `found` is asked about twice a second while nothing is typed.
pub fn read_secret_or(prompt: &str, mut found: impl FnMut() -> Option<String>) -> Result<String> {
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
        match event::poll(Duration::from_millis(500)) {
            Ok(false) if s.is_empty() => {
                if let Some(text) = found() {
                    s = text;
                    break Ok(());
                }
                continue;
            }
            Ok(false) => continue,
            Ok(true) => {}
            Err(e) => break Err(e.into()),
        }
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
    #[cfg(windows)]
    return windows::read_reply(wait, done);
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

/// Where a running hum takes commands from `hum next` and the like: a socket in hum's data
/// folder, which only its user can open, or a named pipe on Windows.
pub fn control_path() -> PathBuf {
    #[cfg(windows)]
    return PathBuf::from(format!(r"\\.\pipe\hum-control-{}", std::env::var("USERNAME").unwrap_or_default()));
    #[cfg(not(windows))]
    data_dir().join("hum.sock")
}

/// The commands endpoint, held by one hum at a time.
pub struct ControlListener {
    #[cfg(unix)]
    l: tokio::net::UnixListener,
    #[cfg(windows)]
    next: tokio::net::windows::named_pipe::NamedPipeServer,
}

impl ControlListener {
    /// Takes the endpoint. Fails when another hum holds it.
    pub async fn bind() -> std::io::Result<Self> {
        let path = control_path();
        #[cfg(unix)]
        {
            if ipc_connect(&path).await.is_ok() {
                return Err(std::io::Error::new(std::io::ErrorKind::AddrInUse, "another hum is running"));
            }
            // Left by a hum that didn't close cleanly.
            let _ = std::fs::remove_file(&path);
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
                make_private_dir(dir);
            }
            let l = tokio::net::UnixListener::bind(&path)?;
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
            Ok(Self { l })
        }
        #[cfg(windows)]
        {
            let next = tokio::net::windows::named_pipe::ServerOptions::new()
                .first_pipe_instance(true)
                .reject_remote_clients(true)
                .create(&path)?;
            Ok(Self { next })
        }
    }

    /// The next command's connection.
    pub async fn accept(&mut self) -> std::io::Result<(IpcReader, IpcWriter)> {
        #[cfg(unix)]
        {
            let (stream, _) = self.l.accept().await?;
            let (r, w) = tokio::io::split(stream);
            Ok((Box::new(r), Box::new(w)))
        }
        #[cfg(windows)]
        {
            // A pipe instance serves one client; the next waits in a fresh one.
            self.next.connect().await?;
            let fresh = tokio::net::windows::named_pipe::ServerOptions::new()
                .reject_remote_clients(true)
                .create(control_path())?;
            let stream = std::mem::replace(&mut self.next, fresh);
            let (r, w) = tokio::io::split(stream);
            Ok((Box::new(r), Box::new(w)))
        }
    }
}

/// Lets the next hum take the commands endpoint, once this one is done with it.
pub fn release_control() {
    #[cfg(unix)]
    let _ = std::fs::remove_file(control_path());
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
            let (whole, _) = pending.as_chunks::<4>();
            let used = whole.len() * 4;
            samples.clear();
            samples.extend(whole.iter().map(|b| f32::from_le_bytes(*b)));
            pending.drain(..used);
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
