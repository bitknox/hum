//! hum: a small terminal player for YouTube Music and Spotify.

mod app;
mod config;
mod media;
mod model;
mod motion;
mod player;
mod queue;
mod settings;
mod setup;
mod snapshot;
mod spotify;
mod theme;
mod ui;
mod youtube;

use anyhow::{Result, bail};
use std::future::Future;

const USAGE: &str = "hum: play your YouTube Music and Spotify libraries

Usage:
  hum                                  start the player
  hum login youtube --browser <name>   copy your YouTube Music sign-in from a browser
  hum login spotify                    sign in to Spotify with a code
  hum soloist download                 fetch Soloist, which plays Spotify songs
  hum login soloist                    give Soloist its API key and pair it
  hum doctor                           check that everything is set up

Config: ~/.config/hum/config.toml";

fn block<F: Future<Output = Result<()>>>(f: F) -> Result<()> {
    tokio::runtime::Builder::new_multi_thread().enable_all().build()?.block_on(f)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args.as_slice() {
        [] => run_tui(),
        ["__snapshot", dir] => snapshot::run(std::path::Path::new(dir)),
        // The README's screens: real songs with their real covers.
        ["__snapshot", "--real", dir] => snapshot::run_real(std::path::Path::new(dir)),
        ["__yt", dir] => block(async {
            // Counts plus raw first pages, to debug what YouTube Music sends.
            let cfg = config::Config::load()?;
            let yt = youtube::YouTube::new(&cfg.cookies_path())?;
            println!("signed in: {}", yt.is_signed_in());
            for id in ["VLLM", "FEmusic_liked_playlists", "FEmusic_liked_albums"] {
                let v = yt.raw_browse(id).await?;
                std::fs::write(
                    std::path::Path::new(dir).join(format!("{id}.json")),
                    serde_json::to_string_pretty(&v)?,
                )?;
            }
            println!("liked {}", yt.liked_songs().await?.len());
            println!("playlists {}", yt.playlists().await?.len());
            println!("albums {}", yt.albums().await?.len());
            Ok(())
        }),
        ["login", "youtube", rest @ ..] => {
            let browser = match rest {
                ["--browser", b] | ["-b", b] => Some(b.to_string()),
                [b] if !b.starts_with('-') => Some(b.to_string()),
                _ => None,
            };
            block(setup::login_youtube(browser))
        }
        ["login", "spotify"] => block(setup::login_spotify()),
        ["login", "soloist"] => setup::login_soloist(),
        ["soloist", "download"] => block(setup::soloist_download()),
        ["doctor"] => block(setup::doctor()),
        ["-h" | "--help" | "help"] => {
            println!("{USAGE}");
            Ok(())
        }
        ["-V" | "--version"] => {
            println!("hum {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        _ => {
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    };
    if let Err(e) = result {
        eprintln!("hum: {e:#}");
        std::process::exit(1);
    }
}

fn run_tui() -> Result<()> {
    use std::io::IsTerminal;
    if !std::io::stdout().is_terminal() || !std::io::stdin().is_terminal() {
        bail!("hum needs a terminal");
    }
    setup::init_config()?;
    let cfg = config::Config::load()?;

    // The player runs on its own thread; the main thread belongs to macOS so
    // media keys and Now Playing work.
    std::thread::spawn(move || {
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| tui(cfg)));
        ratatui::restore();
        player::kill_children();
        let code = match r {
            Ok(Ok(())) => 0,
            Ok(Err(e)) => {
                eprintln!("hum: {e:#}");
                1
            }
            Err(_) => 101,
        };
        std::process::exit(code);
    });
    macos::run_event_loop()
}

fn tui(cfg: config::Config) -> Result<()> {
    let terminal = ratatui::init();
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        player::kill_children();
        prev(info);
    }));

    // Both queries read the terminal's answers from stdin, so they run
    // before the key reader starts.
    let auto_light = theme::background_is_light().unwrap_or(false);
    let light = match cfg.theme.as_str() {
        "light" => true,
        "dark" => false,
        _ => auto_light,
    };
    let picker = ratatui_image::picker::Picker::from_query_stdio().ok();
    let theme = theme::Theme::new(light, &cfg.colors);

    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let keys = tx.clone();
    std::thread::spawn(move || {
        while let Ok(ev) = ratatui::crossterm::event::read() {
            if keys.send(app::AppMsg::Input(ev)).is_err() {
                break;
            }
        }
    });

    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    let r = rt.block_on(app::run(cfg, theme, auto_light, picker, terminal, tx, rx));
    rt.shutdown_timeout(std::time::Duration::from_millis(200));
    r
}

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
