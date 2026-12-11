//! hum: a small terminal player for YouTube Music and Spotify.

mod app;
mod bars;
mod config;
mod control;
mod discord;
mod guide;
mod keys;
mod listenbrainz;
mod lrclib;
mod matching;
mod media;
mod model;
mod platform;
mod player;
mod queue;
mod recent;
mod session;
mod settings;
mod setup;
mod signin;
mod snapshot;
mod spotify;
mod theme;
mod ui;
mod update;
mod youtube;

use anyhow::{Result, bail};
use std::future::Future;

const USAGE: &str = "hum: play your YouTube Music and Spotify libraries

Usage:
  hum                                  start the player
  hum setup                            set up everything, one step at a time
  hum login youtube                    sign in to YouTube Music in a window hum opens
  hum login youtube --browser <name>   or copy the sign-in from a browser you use
  hum login spotify                    sign in to Spotify with a code
  hum soloist download                 fetch Soloist, which plays Spotify songs
  hum login soloist                    give Soloist its API key and pair it
  hum login listenbrainz               send what you play to ListenBrainz
  hum doctor                           check that everything is set up

Control the running hum:
  hum play | pause | toggle            play, pause, or whichever it isn't doing
  hum next | prev                      the next or previous song
  hum status [--json]                  what's playing
";

fn block<F: Future<Output = Result<()>>>(f: F) -> Result<()> {
    tokio::runtime::Builder::new_multi_thread().enable_all().build()?.block_on(f)
}

/// reqwest brings rustls with aws-lc-rs and librespot brings it with ring. With both compiled
/// in, rustls won't choose, and the first TLS connection that doesn't name a provider panics
/// (Spotify's sign-in hit this). Choose one for the whole process before anything connects.
fn install_tls_provider() {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
}

fn main() {
    install_tls_provider();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args.as_slice() {
        [] => run_tui(),
        ["__snapshot", dir] => snapshot::run(std::path::Path::new(dir)),
        // The README's screens: real songs with their real covers.
        ["__snapshot", "--real", dir] => snapshot::run_real(std::path::Path::new(dir)),
        // The website's resizable hum: the hero screen at every width, as JSON.
        ["__snapshot", "--widths", covers, out] => {
            snapshot::run_widths(std::path::Path::new(covers), std::path::Path::new(out))
        }
        ["__yt", dir] => block(async {
            // Counts plus raw first pages, to debug what YouTube Music sends.
            let cfg = config::Config::load()?;
            let yt = youtube::YouTube::new(&cfg.cookies_path())?;
            println!("signed in: {} as {:?}", yt.is_signed_in(), yt.account_name().await?);
            for id in ["VLLM", "FEmusic_liked_playlists", "FEmusic_liked_albums", "FEmusic_home"] {
                let v = yt.raw_browse(id).await?;
                std::fs::write(
                    std::path::Path::new(dir).join(format!("{id}.json")),
                    serde_json::to_string_pretty(&v)?,
                )?;
            }
            println!("liked {}", yt.liked_songs().await?.len());
            println!("playlists {}", yt.playlists().await?.len());
            println!("albums {}", yt.albums().await?.len());
            let mixes = yt.made_for_you().await?;
            println!("made for you {} in {} shelves", mixes.iter().map(|(_, l)| l.len()).sum::<usize>(), mixes.len());
            Ok(())
        }),
        ["__bars"] => {
            // Five seconds of live bars as text, to tune how they move.
            let mut bars = bars::Bars::new();
            const STEPS: [char; 9] = [' ', '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
            for i in 0..50 {
                let _ = bars.levels(24, true);
                if let Some(note) = bars.keep(true, true) {
                    println!("{note}");
                }
                let row: String = bars.levels(24, true).iter().map(|l| STEPS[(l * 8.0).round() as usize]).collect();
                if i % 2 == 1 {
                    println!("|{row}|");
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Ok(())
        }
        ["__ytraw", "--signed-in", endpoint, body, file] => block(async {
            // The same, signed in. The answer can name the account; it stays in the file.
            let cfg = config::Config::load()?;
            let yt = youtube::YouTube::new(&cfg.cookies_path())?;
            let v = yt.raw_signed_in(endpoint, serde_json::from_str(body)?).await?;
            std::fs::write(file, serde_json::to_string_pretty(&v)?)?;
            Ok(())
        }),
        ["__ytget", path, file] => block(async {
            // A signed-in page, to a file. The answer can name the account; it stays in the file.
            let cfg = config::Config::load()?;
            let text = youtube::YouTube::new(&cfg.cookies_path())?.raw_get(path).await?;
            std::fs::write(file, text)?;
            Ok(())
        }),
        ["__ytraw", endpoint, body, file] => block(async {
            // One raw YouTube Music answer, asked signed out, to a file. Prints nothing from it.
            let cfg = config::Config::load()?;
            let v = youtube::YouTube::new(&cfg.cookies_path())?.raw(endpoint, serde_json::from_str(body)?).await?;
            std::fs::write(file, serde_json::to_string_pretty(&v)?)?;
            Ok(())
        }),
        ["__radio", source, id] => block(async {
            // A radio from a song, as each service picks it. Reads only.
            let cfg = config::Config::load()?;
            let songs = match *source {
                "spotify" => {
                    let sp = spotify::Spotify::connect().await?;
                    // "first": the newest song in Liked Songs.
                    let id = if *id == "first" {
                        sp.liked_songs().await?.first().map(|t| t.id.clone()).unwrap_or_default()
                    } else {
                        id.to_string()
                    };
                    sp.radio(&id).await?
                }
                _ => youtube::YouTube::new(&cfg.cookies_path())?.radio(id).await?,
            };
            println!("{} songs", songs.len());
            for t in songs.iter().take(4) {
                println!("  {} | {} | {:?} | artist {:?}", t.title, t.artist, t.duration_ms, t.artist_id);
            }
            Ok(())
        }),
        ["__own", "spotify"] => block(async {
            // How many playlists a song could go into, and that the first one's songs read. Reads only.
            let sp = spotify::Spotify::connect().await?;
            let all = sp.playlists().await?;
            let own = sp.own_playlists().await?;
            println!("{} playlists, {} of them yours or shared with you", all.len(), own.len());
            if let Some((c, _)) = own.first() {
                println!("the first holds {} songs", sp.collection_tracks(c).await?.len());
            }
            Ok(())
        }),
        ["__browse", source, rest @ ..] => block(async {
            // Browse, or with an id one of its places, as names. Reads only.
            let cfg = config::Config::load()?;
            let print = |rows: &[model::Row]| {
                for r in rows {
                    match r {
                        model::Row::Header(h) => println!("# {h}"),
                        model::Row::Category(c) => println!("  {} [{}]", c.title, c.id),
                        model::Row::Collection(c) => println!("  {:?} {} | {}", c.kind, c.title, c.subtitle),
                        model::Row::Artist(a) => println!("  artist {}", a.name),
                        _ => {}
                    }
                }
            };
            let shelves = |shelves: Vec<(String, Vec<model::Row>)>| {
                for (title, rows) in shelves {
                    println!("# {title} ({})", rows.len());
                    print(&rows[..rows.len().min(3)]);
                }
            };
            match (*source, rest) {
                ("spotify", []) => print(&spotify::Spotify::connect().await?.browse().await?),
                ("spotify", [id]) => shelves(spotify::Spotify::connect().await?.category(id).await?),
                ("youtube", []) => print(&youtube::YouTube::new(&cfg.cookies_path())?.browse().await?),
                ("youtube", ["for-you"]) => {
                    for (title, lists) in youtube::YouTube::new(&cfg.cookies_path())?.made_for_you().await? {
                        println!("# {title}");
                        lists.iter().for_each(|c| println!("  {} | {}", c.title, c.subtitle));
                    }
                }
                ("youtube", [id]) => shelves(youtube::YouTube::new(&cfg.cookies_path())?.category(id).await?),
                _ => bail!("hum __browse spotify|youtube [id]"),
            }
            Ok(())
        }),
        ["__devices", rest @ ..] => block(async {
            // The account's Spotify Connect devices; with a name, moves playback there.
            let sp = spotify::Spotify::connect().await?;
            let all = sp.devices().await?;
            for d in &all {
                println!("{} | {} | playing {}", d.name, d.kind, d.playing);
            }
            if let [name] = rest {
                let Some(to) = all.iter().find(|d| d.name == *name) else { bail!("no such device") };
                let from = all.iter().find(|d| d.playing).map(|d| d.id.as_str());
                sp.play_on(&to.id, from).await?;
                println!("moved to {name}");
            }
            Ok(())
        }),
        ["__playlist_test", "spotify"] => block(async {
            // Writes: makes "hum test" with a liked song, adds a second, tries the first again,
            // reads it back, takes the first out, then takes the playlist out of the account's
            // playlists. Prints titles only.
            let sp = spotify::Spotify::connect().await?;
            let liked = sp.liked_songs().await?;
            let (a, b) = (&liked[0], &liked[1]);
            println!("songs: {} / {} (ids are uris: {})", a.title, b.title, a.id.starts_with("spotify:track:"));
            let list = sp.new_playlist("hum test", &a.id).await?;
            println!("made {}", list.id);
            let mine = sp.own_playlists().await?;
            println!("in own playlists: {}", mine.iter().any(|(c, _)| c.id == list.id));
            println!("add second: {}", sp.add_to_playlist(&list.id, &b.id).await?);
            println!("add first again: {}", sp.add_to_playlist(&list.id, &a.id).await?);
            let songs = sp.collection_tracks(&list).await?;
            println!("reads back: {:?}", songs.iter().map(|t| t.title.as_str()).collect::<Vec<_>>());
            sp.remove_from_playlist(&list.id, &a.id, 0).await?;
            let songs = sp.collection_tracks(&list).await?;
            println!("after taking the first out: {:?}", songs.iter().map(|t| t.title.as_str()).collect::<Vec<_>>());
            sp.drop_playlist(&list.id).await?;
            let after = sp.playlists().await?;
            println!("still listed after removing: {}", after.iter().any(|c| c.id == list.id));
            Ok(())
        }),
        // Renews the YouTube Music sign-in from hum's sign-in profile, headless, and saves it.
        ["__yt_refresh"] => block(async {
            let text = signin::refresh().await?;
            config::write_private(&config::Config::load()?.cookies_path(), text.as_bytes())?;
            println!("renewed");
            Ok(())
        }),
        ["__yt_count", id] => block(async {
            // Reads only: how many songs hum reads from a playlist or album.
            let cfg = config::Config::load()?;
            let yt = youtube::YouTube::new(&cfg.cookies_path())?;
            let kind =
                if id.starts_with("MPRE") { model::CollectionKind::Album } else { model::CollectionKind::Playlist };
            let c = model::Collection {
                source: model::Source::YouTube,
                kind,
                id: id.to_string(),
                title: String::new(),
                subtitle: String::new(),
                artist: None,
                art: None,
                spotify_uri: None,
                mine: false,
            };
            println!("{} songs", yt.collection_tracks(&c).await?.len());
            Ok(())
        }),
        ["__library_test", source] => block(async {
            let src = if *source == "spotify" { model::Source::Spotify } else { model::Source::YouTube };
            app::library_test(&config::Config::load()?, src).await
        }),
        ["__artist", source, id] => block(async {
            // An artist's page as each service sends it, and a song's links. Reads only.
            let cfg = config::Config::load()?;
            let (page, links) = match *source {
                "spotify" => {
                    let sp = spotify::Spotify::connect().await?;
                    // "first": whoever made the newest song in Liked Songs.
                    let id = if *id == "first" {
                        sp.liked_songs().await?.first().and_then(|t| t.artist_id.clone()).unwrap_or_default()
                    } else {
                        id.to_string()
                    };
                    let p = sp.artist(&id).await?;
                    let l = match p.songs.first() {
                        Some(t) => Some(sp.links(&t.id).await?),
                        None => None,
                    };
                    (p, l)
                }
                _ => {
                    let yt = youtube::YouTube::new(&cfg.cookies_path())?;
                    let p = yt.artist(id).await?;
                    if let Some(all) = &p.all_songs {
                        println!("all songs holds {}", yt.collection_tracks(all).await?.len());
                    }
                    let l = match p.songs.first() {
                        Some(t) => Some(yt.links(&t.id).await?),
                        None => None,
                    };
                    (p, l)
                }
            };
            println!("{}: {} songs, all songs {:?}", page.name, page.songs.len(), page.all_songs.map(|c| c.id));
            for t in page.songs.iter().take(3) {
                println!("  {} | {} | artist {:?} album {:?}", t.title, t.album, t.artist_id, t.album_id);
            }
            for (title, rows) in &page.shelves {
                println!("{title}: {}", rows.len());
            }
            if let Some(l) = links {
                println!("links: {:?} / {:?}", l.artist.map(|a| a.name), l.album.map(|c| (c.title, c.id)));
            }
            Ok(())
        }),
        ["__liked", source, id] => block(async {
            // Whether the service has the song liked. Reads only.
            let cfg = config::Config::load()?;
            let liked = match *source {
                "spotify" => {
                    let sp = spotify::Spotify::connect().await?;
                    // "first": the newest song in Liked Songs, which must answer true.
                    let id = if *id == "first" {
                        sp.liked_songs().await?.first().map(|t| t.id.clone()).unwrap_or_default()
                    } else {
                        id.to_string()
                    };
                    sp.is_liked(&id).await?
                }
                _ => youtube::YouTube::new(&cfg.cookies_path())?.is_liked(id).await?,
            };
            println!("liked: {liked}");
            Ok(())
        }),
        ["__lrclib", title, artist, album, secs] => block(async {
            let t = model::Track {
                title: title.to_string(),
                artist: artist.to_string(),
                album: album.to_string(),
                duration_ms: secs.parse::<u64>().ok().map(|s| s * 1000),
                ..Default::default()
            };
            match lrclib::timed(&reqwest::Client::new(), &t).await? {
                Some(l) => {
                    println!("{} timed lines, last at {:?} ms", l.lines.len(), l.lines.last().and_then(|l| l.at_ms))
                }
                None => println!("none"),
            }
            Ok(())
        }),
        ["__lyrics", source, id] => block(async {
            // What each service sends for a song's lyrics: line count, timing and the credit.
            let cfg = config::Config::load()?;
            let l = match *source {
                "spotify" => spotify::Spotify::connect().await?.lyrics(id).await?,
                _ => youtube::YouTube::new(&cfg.cookies_path())?.lyrics(id).await?,
            };
            match l {
                None => println!("no lyrics"),
                Some(l) => {
                    println!("{} lines, synced {}, by {:?}", l.lines.len(), l.synced, l.by);
                    for line in l.lines.iter().take(4) {
                        println!("{:?} {}", line.at_ms, line.text);
                    }
                }
            }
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
        ["login", "listenbrainz"] => block(setup::login_listenbrainz()),
        ["soloist", "download"] => block(setup::soloist_download()),
        ["setup"] => block(setup::guided()),
        ["doctor"] => block(setup::doctor()),
        [cmd] if control::COMMANDS.contains(cmd) => block(async {
            let v = control::send(cmd).await?;
            if *cmd == "status" {
                println!("{}", control::describe(&v));
            }
            Ok(())
        }),
        ["previous"] => block(async { control::send("prev").await.map(|_| ()) }),
        ["status", "--json"] => block(async {
            println!("{}", control::send("status").await?);
            Ok(())
        }),
        ["-h" | "--help" | "help"] => {
            println!("{USAGE}\nConfig: {}", config::config_path().display());
            Ok(())
        }
        ["-V" | "--version"] => {
            println!("hum {}", crate::update::version());
            Ok(())
        }
        _ => {
            eprintln!("{USAGE}\nConfig: {}", config::config_path().display());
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

    // The player runs on its own thread; the main thread belongs to the system
    // (on macOS, media keys and Now Playing need it).
    std::thread::spawn(move || {
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| tui(cfg)));
        ui::mouse(false);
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
    platform::run_main_loop()
}

fn tui(cfg: config::Config) -> Result<()> {
    let terminal = ratatui::init();
    ui::mouse(cfg.mouse);
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        ui::mouse(false);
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
        use ratatui::crossterm::event::{Event, MouseEventKind};
        while let Ok(ev) = ratatui::crossterm::event::read() {
            // Only clicks and the wheel do anything; moving the mouse would only wake the screen.
            if let Event::Mouse(m) = &ev
                && matches!(m.kind, MouseEventKind::Moved | MouseEventKind::Drag(_) | MouseEventKind::Up(_))
            {
                continue;
            }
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

#[cfg(test)]
mod tls_tests {
    #[test]
    fn a_tls_provider_is_chosen() {
        super::install_tls_provider();
        assert!(rustls::crypto::CryptoProvider::get_default().is_some());
        // Panics without a process default while both ring and aws-lc-rs are compiled in.
        let _ = rustls::ClientConfig::builder();
    }
}
