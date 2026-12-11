//! `hum __snapshot DIR`: draws the real UI with demo data into HTML files, in
//! the Frieren palette, so the design can be checked without a terminal.

use crate::app::{App, PageKey, PlayState};
use crate::config::Config;
use crate::model::{Collection, CollectionKind, Row, Source, Track};
use crate::queue::Repeat;
use crate::theme::Theme;
use anyhow::Result;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::style::{Color, Modifier};
use std::path::Path;

const SONGS: &[(&str, &str, &str, &str, char)] = &[
    ("Svefn-g-englar", "Sigur Rós", "Ágætis byrjun", "10:06", 'S'),
    ("Hyperballad", "Björk", "Post", "5:21", 'Y'),
    ("Roygbiv", "Boards of Canada", "Music Has the Right to Children", "2:31", 'S'),
    ("Archangel", "Burial", "Untrue", "3:58", 'Y'),
    ("re:member", "Ólafur Arnalds", "re:member", "6:04", 'S'),
    ("Intro", "The xx", "xx", "2:07", 'Y'),
    ("Midnight City", "M83", "Hurry Up, We're Dreaming", "4:03", 'S'),
    ("Windowlicker", "Aphex Twin", "Windowlicker", "6:07", 'Y'),
    ("Glósóli", "Sigur Rós", "Takk...", "6:15", 'S'),
    ("Strobe", "deadmau5", "For Lack of a Better Name", "10:37", 'Y'),
    ("Glory Box", "Portishead", "Dummy", "5:08", 'Y'),
    ("Kerala", "Bonobo", "Migration", "4:08", 'S'),
    ("Holocene", "Bon Iver", "Bon Iver, Bon Iver", "5:36", 'S'),
    ("Two Weeks", "Grizzly Bear", "Veckatimest", "4:03", 'Y'),
    ("A Case of You", "Joni Mitchell", "Blue", "4:22", 'Y'),
    ("Pyramid Song", "Radiohead", "Amnesiac", "4:49", 'Y'),
    ("Unfinished Sympathy", "Massive Attack", "Blue Lines", "5:08", 'Y'),
    ("Avril 14th", "Aphex Twin", "Drukqs", "2:05", 'Y'),
    ("Hoppípolla", "Sigur Rós", "Takk...", "4:28", 'S'),
    ("Nude", "Radiohead", "In Rainbows", "4:15", 'Y'),
    ("Re: Stacks", "Bon Iver", "For Emma, Forever Ago", "6:41", 'S'),
    ("Lua", "Bright Eyes", "I'm Wide Awake, It's Morning", "4:31", 'Y'),
    ("Night Owl", "Galimatias", "Renaissance", "4:16", 'Y'),
    ("Says", "Nils Frahm", "Spaces", "8:18", 'S'),
    ("An Ending (Ascent)", "Brian Eno", "Apollo", "4:26", 'Y'),
    ("Retrograde", "James Blake", "Overgrown", "3:43", 'Y'),
    ("Pink + White", "Frank Ocean", "Blonde", "3:04", 'S'),
    ("Opus", "Eric Prydz", "Opus", "9:03", 'S'),
    ("Gooey", "Glass Animals", "Zaba", "4:49", 'S'),
    ("Odessa", "Caribou", "Swim", "5:21", 'Y'),
    ("Innerbloom", "RÜFÜS DU SOL", "Bloom", "9:38", 'S'),
    ("Porcelain", "Moby", "Play", "4:01", 'Y'),
    ("Atlas", "Battles", "Mirrored", "7:08", 'Y'),
    ("Plainsong", "The Cure", "Disintegration", "5:12", 'S'),
    ("Electric Feel", "MGMT", "Oracular Spectacular", "3:49", 'S'),
];

fn tracks(src: Option<Source>) -> Vec<Track> {
    SONGS
        .iter()
        .enumerate()
        .map(|(i, (title, artist, album, time, s))| {
            let (m, sec) = time.split_once(':').unwrap();
            let ms = (m.parse::<u64>().unwrap() * 60 + sec.parse::<u64>().unwrap()) * 1000;
            Track {
                source: src.unwrap_or(if *s == 'Y' { Source::YouTube } else { Source::Spotify }),
                id: format!("demo{i}"),
                title: title.to_string(),
                artist: artist.to_string(),
                album: album.to_string(),
                duration_ms: Some(ms),
                artist_id: Some(slug(artist)),
                album_id: Some(slug(album)),
                ..Default::default()
            }
        })
        .collect()
}

fn slug(s: &str) -> String {
    s.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect()
}

/// The setup screen with made-up progress: `done` has a bit for each finished step, and Deno is
/// missing until the programs step is done.
fn demo_guide(app: &mut App, done: u16) {
    app.open_guide();
    if let Some(g) = &mut app.guide {
        g.demo = Some(done);
        g.missing = if done & 0b10 == 0 { vec!["deno"] } else { vec![] };
        g.sel = 0;
        // Forget this machine's own progress, so the made-up one moves the selection.
        g.forget_progress();
    }
    app.guide_tick();
}

/// The song menu's playlist picker over the open menu, or typing a new playlist's name.
fn demo_picker(app: &mut App, naming: Option<&str>) {
    let list = |title: &str| Collection {
        source: Source::YouTube,
        kind: CollectionKind::Playlist,
        id: slug(title),
        title: title.into(),
        subtitle: "Yours".into(),
        artist: None,
        art: None,
        spotify_uri: None,
        mine: true,
    };
    let lists =
        vec![(list("Rainy days"), false), (list("Iceland"), true), (list("Focus"), false), (list("Running"), false)];
    if let Some(m) = &mut app.menu {
        m.picker = Some(crate::app::ListPicker {
            lists: Some(lists),
            sel: if naming.is_some() { 0 } else { 1 },
            naming: naming.map(String::from),
        });
    }
}

/// Sigur Rós's page, as the song menu's "Go to the artist" opens it.
fn demo_artist(app: &mut App) {
    use crate::model::{Artist, ArtistPage};
    let src = Source::YouTube;
    let name = "Sigur Rós";
    let album = |title: &str, year: &str| {
        Row::Collection(Collection {
            source: src,
            kind: CollectionKind::Album,
            id: slug(title),
            title: title.into(),
            subtitle: format!("Album • {year}"),
            artist: None,
            art: None,
            spotify_uri: None,
            mine: false,
        })
    };
    let artist = |n: &str| Row::Artist(Artist { source: src, id: slug(n), name: n.into() });
    let page = ArtistPage {
        name: name.into(),
        songs: tracks(Some(src)).into_iter().filter(|t| t.artist == name).collect(),
        all_songs: Some(Collection {
            source: src,
            kind: CollectionKind::Playlist,
            id: "sigurrosall".into(),
            title: format!("{name}: all songs"),
            subtitle: String::new(),
            artist: Some(name.into()),
            art: None,
            spotify_uri: None,
            mine: false,
        }),
        shelves: vec![
            (
                "Albums".into(),
                vec![
                    album("Ágætis byrjun", "1999"),
                    album("( )", "2002"),
                    album("Takk...", "2005"),
                    album("Kveikur", "2013"),
                ],
            ),
            ("Fans might also like".into(), vec![artist("Jónsi"), artist("múm"), artist("Amiina"), artist("Hammock")]),
        ],
    };
    let key = PageKey::Artist(src, slug(name));
    app.demo_page(key.clone(), crate::app::artist_rows(page));
    if let Some(p) = app.pages.get_mut(&key) {
        p.title = name.into();
        p.sel = 1;
    }
}

/// A stand-in cover, so the colour picked from it can be checked.
fn demo_cover() -> image::DynamicImage {
    let img = image::RgbImage::from_fn(64, 64, |x, y| {
        let (dx, dy) = (x as f32 - 40.0, y as f32 - 37.0);
        if dx * dx + dy * dy < 140.0 {
            image::Rgb([236, 170, 96])
        } else if y > 45 {
            image::Rgb([120, 96, 72])
        } else {
            image::Rgb([20 + y as u8, 40 + y as u8, 60 + y as u8])
        }
    });
    image::DynamicImage::ImageRgb8(img)
}

fn base_app() -> Result<App> {
    let mut cfg: Config = toml::from_str("")?;
    cfg.youtube.enabled = true;
    cfg.spotify.enabled = true;
    cfg.volume = 70;
    let theme = Theme::new(false, &cfg.colors);
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = App::new(cfg, theme, false, None, tx);
    app.art_color = Some(crate::app::cover_color(&demo_cover(), false));
    // A plausible moment of a song: strong bass and low mids, falling off toward the treble.
    app.bars.demo = Some(vec![
        0.62, 0.88, 0.74, 0.95, 0.70, 0.58, 0.81, 0.64, 0.49, 0.66, 0.52, 0.41, 0.57, 0.38, 0.45, 0.31, 0.36, 0.24,
        0.29, 0.18, 0.22, 0.12, 0.16, 0.08,
    ]);
    for (key, n) in [
        (PageKey::Liked(Source::YouTube), 1204),
        (PageKey::Playlists(Source::YouTube), 38),
        (PageKey::Albums(Source::YouTube), 112),
        (PageKey::Liked(Source::Spotify), 862),
        (PageKey::Playlists(Source::Spotify), 21),
        (PageKey::Albums(Source::Spotify), 64),
    ] {
        let src = key.source();
        let mut rows: Vec<Row> = tracks(src).into_iter().map(Row::Track).collect();
        // Pad to the real count so the counts and "4 of 1,204" read true.
        let all = rows.clone();
        while rows.len() < n {
            rows.push(all[rows.len() % all.len()].clone());
        }
        rows.truncate(n);
        app.demo_page(key, rows);
    }
    app.demo_page(PageKey::ForYou(Source::Spotify), made_for_you());
    let place =
        |t: &str| Row::Category(crate::model::Category { source: Source::YouTube, id: slug(t), title: t.into() });
    let mut browse = vec![place("New releases"), place("Charts"), Row::Note(String::new())];
    browse.push(Row::Header("Moods & moments".into()));
    browse.extend(["Chill", "Commute", "Energize", "Feel good", "Focus", "Party", "Sleep"].map(place));
    browse.push(Row::Header("Genres".into()));
    browse.extend(
        ["Ambient", "Classical", "Dance & electronic", "Folk & acoustic", "Indie & alternative", "Jazz"].map(place),
    );
    app.demo_page(PageKey::Browse(Source::YouTube), browse);
    // Home: a few lists played from lately, then the mixes.
    let lists =
        |rows: Vec<Row>| rows.into_iter().filter_map(|r| if let Row::Collection(c) = r { Some(c) } else { None });
    let recent: Vec<Collection> =
        lists(made_for_you()).filter(|c| ["dj", "dailymix2"].contains(&c.id.as_str())).collect();
    let mut shelves = Vec::new();
    for r in made_for_you() {
        match r {
            Row::Header(h) => shelves.push((h, Vec::new())),
            Row::Collection(c) => shelves.last_mut().unwrap().1.push(c),
            _ => {}
        }
    }
    app.demo_home(recent, shelves);
    app.queue.replace(tracks(None)[..12].to_vec(), 0);
    Ok(app)
}

fn made_for_you() -> Vec<Row> {
    let list = |title: &str, sub: &str| {
        Row::Collection(Collection {
            source: Source::Spotify,
            kind: CollectionKind::Playlist,
            id: title.to_lowercase().replace(' ', ""),
            title: title.into(),
            subtitle: sub.into(),
            artist: None,
            art: None,
            spotify_uri: None,
            mine: false,
        })
    };
    vec![
        Row::Header("Your top mixes".into()),
        list("DJ", "Your personal DJ, picking songs and talking you through them"),
        list("Daily Mix 1", "Mili, Kerusu, Hatsune Miku and more"),
        list("Daily Mix 2", "Nujabes, Uyama Hiroto, Fat Jon and more"),
        list("On Repeat", "Songs you love right now"),
        Row::Note(String::new()),
        Row::Header("Discover picks for you".into()),
        list(
            "Discover Weekly",
            "Your weekly mixtape of fresh music. Enjoy new music and deep cuts picked for you. Updates every Monday.",
        ),
        list(
            "Release Radar",
            "Catch all the latest music from artists you follow, plus new singles picked for you. Updates every Friday.",
        ),
    ]
}

fn playing(app: &mut App, idx: usize, state: PlayState, pos_ms: u64) {
    app.queue.current = Some(idx);
    app.now.state = state;
    app.now.source = app.queue.current().map(|t| t.source);
    app.set_pos(pos_ms);
}

fn render(app: &mut App, w: u16, h: u16) -> Result<Buffer> {
    let mut term = Terminal::new(TestBackend::new(w, h))?;
    term.draw(|f| crate::ui::draw(f, app))?;
    Ok(term.backend().buffer().clone())
}

const ANSI: [&str; 16] = [
    "#1c2430", "#e5736a", "#8fd0a8", "#d9b97a", "#82a2ec", "#a993e0", "#8cc8d8", "#c3cad8", "#5a6678", "#ec8a80",
    "#b0e0c2", "#e8cf9c", "#a4bcf2", "#c3b2ec", "#b0dce6", "#e6e9ee",
];
const FG: &str = "#e6e9ee";
const BG: &str = "#0d121a";

fn css(c: Color) -> String {
    let i = match c {
        Color::Reset => return FG.into(),
        Color::Rgb(r, g, b) => return format!("#{r:02x}{g:02x}{b:02x}"),
        Color::Black => 0,
        Color::Red => 1,
        Color::Green => 2,
        Color::Yellow => 3,
        Color::Blue => 4,
        Color::Magenta => 5,
        Color::Cyan => 6,
        Color::Gray => 7,
        Color::DarkGray => 8,
        Color::LightRed => 9,
        Color::LightGreen => 10,
        Color::LightYellow => 11,
        Color::LightBlue => 12,
        Color::LightMagenta => 13,
        Color::LightCyan => 14,
        Color::White => 15,
        Color::Indexed(n) if n < 16 => n as usize,
        _ => return FG.into(),
    };
    ANSI[i].into()
}

fn html(buf: &Buffer, art: Option<ratatui::layout::Rect>, title: &str) -> String {
    html_with(buf, art, None, false, title)
}

fn html_with(
    buf: &Buffer,
    art: Option<ratatui::layout::Rect>,
    cover: Option<&Path>,
    framed: bool,
    title: &str,
) -> String {
    let a = buf.area;
    let mut rows = String::new();
    for y in 0..a.height {
        rows.push_str("<div>");
        for x in 0..a.width {
            let c = &buf[(x, y)];
            let sym = c.symbol();
            if sym.is_empty() {
                continue;
            }
            let mut style = format!("color:{}", css(c.fg));
            if c.modifier.contains(Modifier::BOLD) {
                style.push_str(";font-weight:700");
            }
            if c.modifier.contains(Modifier::DIM) {
                style.push_str(";opacity:.5");
            }
            if c.modifier.contains(Modifier::ITALIC) {
                style.push_str(";font-style:italic");
            }
            if c.modifier.contains(Modifier::UNDERLINED) {
                style.push_str(";text-decoration:underline;text-underline-offset:4px");
            }
            let esc = match sym {
                "<" => "&lt;",
                ">" => "&gt;",
                "&" => "&amp;",
                s => s,
            };
            rows.push_str(&format!("<span style=\"{style}\">{esc}</span>"));
        }
        rows.push_str("</div>");
    }
    let cover = art
        .map(|r| {
            let place = format!(
                "left:calc({}ch + 20px);top:{}px;width:{}ch;height:{}px",
                r.x,
                20 + r.y as u32 * 18,
                r.width,
                r.height as u32 * 18
            );
            match cover {
                Some(p) => format!("<img class=art src=\"file://{}\" style=\"{place};object-fit:cover\">", p.display()),
                None => format!("<div class=art style=\"{place}\"></div>"),
            }
        })
        .unwrap_or_default();
    // The README's screens sit in a window, like a terminal on a desktop.
    let (frame_css, open, close) = if framed {
        (
            ".w{display:inline-block;margin:28px;border-radius:12px;overflow:hidden;background:#0d121a;box-shadow:0 0 0 1px #ffffff1f,0 18px 50px #0009}
.bar{height:30px;display:flex;align-items:center;gap:8px;padding:0 14px;background:#0d121a;font:13px system-ui;color:#8a93a3}
.bar i{width:12px;height:12px;border-radius:50%;display:inline-block}
.bar b{font-weight:600;margin-left:10px}
body{background:transparent!important}",
            "<div class=w><div class=bar><i style=background:#ff5f57></i><i style=background:#febc2e></i><i style=background:#28c840></i><b>hum</b></div>",
            "</div>",
        )
    } else {
        ("", "", "")
    };
    format!(
        "<!doctype html><meta charset=utf-8><title>{title}</title><style>
body{{margin:0;background:#222}}
.t{{position:relative;display:inline-block;padding:20px;background:{BG};font:14px/18px 'JetBrains Mono',Menlo,monospace;font-variant-ligatures:none;white-space:pre}}
.t div{{height:18px}} .t span{{display:inline-block;width:1ch;text-align:center}}
.art{{position:absolute;background:radial-gradient(circle at 62% 58%,#f6d7a7 0,#e2a25c 14%,transparent 24%),linear-gradient(#0f1c2b,#2f5d73 62%,#e2a25c)}}
{frame_css}</style>{open}<div class=t>{rows}{cover}</div>{close}"
    )
}

pub fn run(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    let _guard = rt.enter();
    let mut shots: Vec<(String, Buffer, Option<ratatui::layout::Rect>)> = Vec::new();
    let mut shot = |name: &str, app: &mut App, w: u16, h: u16| -> Result<()> {
        let b = render(app, w, h)?;
        shots.push((name.to_string(), b, app.art_rect));
        Ok(())
    };

    let mut app = base_app()?;
    app.demo_open(PageKey::Liked(Source::YouTube), 3);
    playing(&mut app, 0, PlayState::Playing, 112_000);
    app.queue.shuffle = true;
    app.queue.repeat = Repeat::All;
    shot("library-120x30", &mut app, 120, 30)?;
    shot("library-160x42", &mut app, 160, 42)?;
    shot("library-100x26", &mut app, 100, 26)?;
    app.full = true;
    shot("full-120x30", &mut app, 120, 30)?;
    // Made-up words, timed so the sung line lands mid-list.
    let id = app.current_track().unwrap().id.clone();
    let words = [
        "Morning comes in slowly",
        "over the harbour wall",
        "",
        "the kettle starts to whistle",
        "somebody down the hall",
        "",
        "and every street is quiet",
        "the way it is in snow",
        "a long line of lights that",
        "only seem to come and go",
        "",
        "hum it if you know it",
        "hum it if you don't",
        "the radio is playing",
        "everything we wrote",
    ];
    let lines = words
        .iter()
        .enumerate()
        .map(|(i, w)| crate::model::LyricLine { at_ms: Some(i as u64 * 9_000), text: w.to_string() })
        .collect();
    let l = crate::model::Lyrics { lines, synced: true, by: Some("Musixmatch".into()) };
    app.lyrics = Some((id, crate::app::LyricsState::Found(l)));
    shot("full-lyrics-160x42", &mut app, 160, 42)?;
    shot("full-lyrics-120x30", &mut app, 120, 30)?;
    app.full = false;

    let mut app = base_app()?;
    app.demo_open(PageKey::Liked(Source::Spotify), 4);
    playing(&mut app, 4, PlayState::Paused, 438_000);
    app.queue.repeat = Repeat::One;
    shot("narrow-80x24", &mut app, 80, 24)?;
    app.demo_open(PageKey::Queue, 4);
    shot("queue-120x30", &mut app, 120, 30)?;
    app.help = true;
    shot("help-120x30", &mut app, 120, 30)?;
    app.help = false;
    app.demo_open(PageKey::Settings, 0);
    shot("settings-120x30", &mut app, 120, 30)?;
    // The bottom of Settings, with a newer hum out.
    app.newer = Some("0.3.0".into());
    app.demo_open(PageKey::Settings, 0);
    app.settings.sel = crate::settings::items().len() - 1;
    shot("settings-update-120x30", &mut app, 120, 30)?;
    app.newer = None;
    app.demo_open(PageKey::ForYou(Source::Spotify), 1);
    shot("foryou-120x30", &mut app, 120, 30)?;
    app.demo_open(PageKey::Browse(Source::YouTube), 4);
    shot("browse-120x30", &mut app, 120, 30)?;
    app.demo_open(PageKey::Home, 0);
    shot("home-120x30", &mut app, 120, 30)?;
    shot("home-80x24", &mut app, 80, 24)?;
    let sp = tracks(Some(Source::Spotify));
    app.now.context = Some("Discover Weekly".into());
    app.now.context_track = sp.first().cloned();
    app.now.source = Some(Source::Spotify);
    app.now.state = PlayState::Playing;
    app.sp_upcoming = sp[1..].to_vec();
    app.sync_queue_page();
    app.demo_open(PageKey::Queue, 3);
    shot("spotify-queue-120x30", &mut app, 120, 30)?;

    // The setup screen: from nothing, at the key, and done.
    let mut app = base_app()?;
    app.soloist_state = crate::player::SoloistState::NotInstalled;
    app.settings.jobs.insert(crate::settings::Job::SoloistInstall);
    demo_guide(&mut app, 0);
    shot("setup-120x30", &mut app, 120, 30)?;
    shot("setup-80x24", &mut app, 80, 24)?;
    app.settings.jobs.clear();
    app.soloist_state = crate::player::SoloistState::NeedsKey;
    demo_guide(&mut app, 0b0011_0111);
    app.settings.edit = Some((crate::settings::Item::ApiKey, "x".repeat(24)));
    shot("setup-key-120x30", &mut app, 120, 30)?;
    app.settings.edit = None;
    app.soloist_state = crate::player::SoloistState::NeedsPairing;
    demo_guide(&mut app, 0b0111_1111);
    shot("setup-pair-120x30", &mut app, 120, 30)?;
    app.soloist_state = crate::player::SoloistState::Ready;
    demo_guide(&mut app, 0b1111_1111);
    shot("setup-done-120x30", &mut app, 120, 30)?;

    // The song menu on a song, and the artist page it leads to.
    let mut app = base_app()?;
    app.demo_open(PageKey::Liked(Source::YouTube), 0);
    playing(&mut app, 3, PlayState::Playing, 61_000);
    app.on_key(ratatui::crossterm::event::KeyEvent::from(ratatui::crossterm::event::KeyCode::Char('m')));
    shot("menu-120x30", &mut app, 120, 30)?;
    demo_picker(&mut app, None);
    shot("picker-120x30", &mut app, 120, 30)?;
    demo_picker(&mut app, Some("Late night"));
    shot("picker-name-120x30", &mut app, 120, 30)?;
    app.menu = None;
    let device = |name: &str, kind: &str, playing: bool| crate::spotify::Device {
        id: name.into(),
        name: name.into(),
        kind: kind.into(),
        playing,
    };
    app.devices = Some(crate::app::DevicePicker {
        list: Some(vec![
            device("Pixel 8", "SMARTPHONE", true),
            device("hum", "SPEAKER", false),
            device("Kitchen", "SPEAKER", false),
            device("Living room TV", "TV", false),
        ]),
        sel: 1,
    });
    shot("devices-120x30", &mut app, 120, 30)?;
    app.devices = None;
    demo_artist(&mut app);
    app.stack.push(PageKey::Artist(Source::YouTube, slug("Sigur Rós")));
    shot("artist-120x30", &mut app, 120, 30)?;
    shot("artist-80x24", &mut app, 80, 24)?;

    let mut app = base_app()?;
    app.demo_open(PageKey::Liked(Source::YouTube), 0);
    shot("idle-120x30", &mut app, 120, 30)?;
    shot("idle-80x24", &mut app, 80, 24)?;

    let mut index = String::from(
        "<!doctype html><meta charset=utf-8><body style='background:#222;font:13px system-ui;color:#999'>",
    );
    for (name, buf, art) in &shots {
        std::fs::write(dir.join(format!("{name}.html")), html(buf, *art, name))?;
        index.push_str(&format!(
            "<p>{name}</p><iframe src='{name}.html' style='border:0;width:{}px;height:{}px'></iframe>",
            buf.area.width as u32 * 9 + 60,
            buf.area.height as u32 * 18 + 50
        ));
    }
    std::fs::write(dir.join("index.html"), index)?;
    println!("{} screens in {}", shots.len(), dir.display());
    Ok(())
}

/// File name for an album's cover in the cache.
fn cover_name(artist: &str, album: &str) -> String {
    let slug: String =
        format!("{artist} {album}").to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).collect();
    format!("{}.jpg", slug.split('-').filter(|s| !s.is_empty()).collect::<Vec<_>>().join("-"))
}

/// Each album's cover, from Apple's public iTunes Search API, fetched once
/// into `cache`. Missing ones are left out.
async fn fetch_covers(cache: &Path) -> Result<()> {
    std::fs::create_dir_all(cache)?;
    let http = reqwest::Client::builder().user_agent("hum-readme-shots").build()?;
    let mut seen = std::collections::HashSet::new();
    for (_, artist, album, _, _) in SONGS {
        let file = cache.join(cover_name(artist, album));
        if !seen.insert(file.clone()) || file.exists() {
            continue;
        }
        let term: String = url::form_urlencoded::byte_serialize(format!("{artist} {album}").as_bytes()).collect();
        let res: serde_json::Value = http
            .get(format!("https://itunes.apple.com/search?term={term}&entity=album&limit=5"))
            .send()
            .await?
            .json()
            .await?;
        let hits = res["results"].as_array().cloned().unwrap_or_default();
        let norm = |s: &str| s.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect::<String>();
        let best = hits
            .iter()
            .find(|h| norm(h["collectionName"].as_str().unwrap_or("")).starts_with(&norm(album)))
            .or(hits.first());
        let Some(url) = best.and_then(|h| h["artworkUrl100"].as_str()) else {
            eprintln!("no cover for {artist} · {album}");
            continue;
        };
        let bytes = http.get(url.replace("100x100bb", "600x600bb")).send().await?.error_for_status()?.bytes().await?;
        std::fs::write(&file, &bytes)?;
        println!("cover: {artist} · {album}");
    }
    Ok(())
}

/// The README's screens: the real UI, real songs and their real covers.
pub fn run_real(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let dir = dir.canonicalize()?;
    let covers = dir.join("covers");
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    rt.block_on(fetch_covers(&covers))?;
    let _guard = rt.enter();
    let cover_of = |t: &Track| {
        let p = covers.join(cover_name(&t.artist, &t.album));
        p.exists().then_some(p)
    };
    let with_covers = |mut app: App, idx: usize| -> App {
        let t = app.queue.tracks.get(idx).cloned();
        if let Some(img) = t.as_ref().and_then(&cover_of).and_then(|p| image::open(p).ok()) {
            app.art_color = Some(crate::app::cover_color(&img, false));
        }
        app
    };
    let mut shots: Vec<(String, Buffer, Option<ratatui::layout::Rect>, Option<std::path::PathBuf>)> = Vec::new();
    let mut shot = |name: &str, app: &mut App, w: u16, h: u16| -> Result<()> {
        let b = render(app, w, h)?;
        let cover = app.queue.current().and_then(&cover_of);
        shots.push((name.to_string(), b, app.art_rect, cover));
        Ok(())
    };

    // Playing from Spotify's liked songs, on a wide terminal.
    let mut app = base_app()?;
    app.queue.replace(tracks(Some(Source::Spotify)), 0);
    let mut app = with_covers(app, 0);
    app.demo_open(PageKey::Liked(Source::Spotify), 6);
    playing(&mut app, 0, PlayState::Playing, 131_000);
    app.queue.shuffle = true;
    shot("hero", &mut app, 150, 40)?;

    // Now playing, full screen in the cover's colour.
    let mut app = base_app()?;
    app.queue.replace(tracks(None), 10);
    let mut app = with_covers(app, 10);
    playing(&mut app, 10, PlayState::Playing, 97_000);
    app.full = true;
    shot("now-playing", &mut app, 120, 34)?;

    // Made For You, with the queue playing from YouTube Music.
    let mut app = base_app()?;
    app.queue.replace(tracks(None), 14);
    let mut app = with_covers(app, 14);
    playing(&mut app, 14, PlayState::Playing, 64_000);
    app.demo_open(PageKey::ForYou(Source::Spotify), 2);
    shot("made-for-you", &mut app, 120, 30)?;

    // A narrow terminal: the player becomes a strip.
    let mut app = base_app()?;
    app.queue.replace(tracks(None), 4);
    let mut app = with_covers(app, 4);
    playing(&mut app, 4, PlayState::Paused, 254_000);
    app.demo_open(PageKey::Queue, 4);
    shot("narrow", &mut app, 84, 26)?;

    let mut sizes = String::new();
    for (name, buf, art, cover) in &shots {
        std::fs::write(dir.join(format!("{name}.html")), html_with(buf, *art, cover.as_deref(), true, name))?;
        // Window size for the screenshot: the cells plus padding, frame and margin.
        let (w, h) = (buf.area.width as f32 * 8.43 + 40.0 + 56.0, buf.area.height as u32 * 18 + 40 + 30 + 56);
        sizes.push_str(&format!("{name} {} {h}\n", w.ceil() as u32));
    }
    std::fs::write(dir.join("sizes.txt"), sizes)?;
    println!("{} screens in {}", shots.len(), dir.display());
    Ok(())
}

/// The website's resizable hum: the hero screen at every width from 80 to 150 columns, 32 rows
/// tall, as JSON. Each row is runs of `[text, colour, flags]`, the colour an index into `pal` and
/// the flags 1 bold, 2 dim, 4 underlined; `art` is the cover's cell rectangle, when there is one.
pub fn run_widths(covers: &Path, out: &Path) -> Result<()> {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    rt.block_on(fetch_covers(covers))?;
    let _guard = rt.enter();
    let mut app = base_app()?;
    app.queue.replace(tracks(Some(Source::Spotify)), 0);
    let first = app.queue.tracks.first().map(|t| covers.join(cover_name(&t.artist, &t.album)));
    if let Some(img) = first.and_then(|p| image::open(p).ok()) {
        app.art_color = Some(crate::app::cover_color(&img, false));
    }
    app.demo_open(PageKey::Liked(Source::Spotify), 6);
    playing(&mut app, 0, PlayState::Playing, 131_000);
    app.queue.shuffle = true;
    let mut pal = Vec::new();
    let mut frames = Vec::new();
    // hum's own minimum is 80 columns.
    for w in 80..=150 {
        let buf = render(&mut app, w, 32)?;
        let art = app.art_rect.map(|r| [r.x, r.y, r.width, r.height]);
        frames.push(serde_json::json!({ "w": w, "rows": runs(&buf, &mut pal), "art": art }));
    }
    let json = serde_json::json!({ "pal": pal, "frames": frames });
    std::fs::write(out, serde_json::to_string(&json)?)?;
    println!("{} widths in {}", frames.len(), out.display());
    Ok(())
}

/// A screen as rows of same-looking runs: `[text, colour index into pal, flags]`.
fn runs(buf: &Buffer, pal: &mut Vec<String>) -> Vec<Vec<serde_json::Value>> {
    let mut rows = Vec::new();
    for y in 0..buf.area.height {
        let mut row: Vec<(String, usize, u8)> = Vec::new();
        for x in 0..buf.area.width {
            let c = &buf[(x, y)];
            if c.symbol().is_empty() {
                continue;
            }
            let colour = css(c.fg);
            let i = pal.iter().position(|p| *p == colour).unwrap_or_else(|| {
                pal.push(colour);
                pal.len() - 1
            });
            let m = c.modifier;
            let flags = u8::from(m.contains(Modifier::BOLD))
                | u8::from(m.contains(Modifier::DIM)) << 1
                | u8::from(m.contains(Modifier::UNDERLINED)) << 2;
            match row.last_mut() {
                Some((text, ci, f)) if *ci == i && *f == flags => text.push_str(c.symbol()),
                _ => row.push((c.symbol().to_string(), i, flags)),
            }
        }
        rows.push(row.into_iter().map(|(t, c, f)| serde_json::json!([t, c, f])).collect());
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::crossterm::event::{KeyCode, KeyEvent};

    #[test]
    fn runs_join_cells_that_look_alike() {
        let mut buf = Buffer::empty(ratatui::layout::Rect::new(0, 0, 6, 1));
        buf.set_string(0, 0, "ab", ratatui::style::Style::default().fg(Color::Blue));
        buf.set_string(2, 0, "cd", ratatui::style::Style::default().fg(Color::Blue).add_modifier(Modifier::BOLD));
        let mut pal = Vec::new();
        let rows = runs(&buf, &mut pal);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0][0], serde_json::json!(["ab", 0, 0]));
        assert_eq!(rows[0][1], serde_json::json!(["cd", 0, 1]));
        assert_eq!(rows[0][2], serde_json::json!(["  ", 1, 0]));
        assert_eq!(pal, vec![ANSI[4].to_string(), FG.to_string()]);
    }

    #[test]
    fn the_list_count_never_covers_the_list_names() {
        let _rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let _g = _rt.enter();
        let mut app = base_app().unwrap();
        app.queue.replace(tracks(Some(Source::Spotify)), 0);
        app.demo_open(PageKey::Liked(Source::Spotify), 6);
        let mut shown = 0;
        for w in 100..=150 {
            let b = render(&mut app, w, 32).unwrap();
            let line = (0..b.area.height)
                .map(|y| (0..w).map(|x| b[(x, y)].symbol()).collect::<String>())
                .find(|l| l.contains("Liked songs"))
                .unwrap();
            if let Some(at) = line.find(" of ") {
                shown += 1;
                let start = line[..at].rfind(' ').unwrap();
                assert!(line[..=start].ends_with("  "), "{w} columns: {line:?}");
                assert!(line.contains("Browse"), "{w} columns: {line:?}");
            }
        }
        assert!(shown > 0);
    }

    #[test]
    fn no_screen_sets_an_underline_colour() {
        let _rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let _g = _rt.enter();
        let mut app = base_app().unwrap();
        app.queue.replace(tracks(Some(Source::Spotify)), 0);
        for key in '1'..='9' {
            press(&mut app, KeyCode::Char(key));
            let b = render(&mut app, 120, 32).unwrap();
            let coloured = b.content.iter().filter(|c| c.underline_color != ratatui::style::Color::Reset).count();
            assert_eq!(coloured, 0, "tab {key}");
        }
    }

    fn press(app: &mut App, code: KeyCode) {
        app.on_key(KeyEvent::from(code));
    }

    /// Columns of the tab row (y = 1 in the wide layout) that are underlined.
    fn underline(app: &mut App) -> Vec<u16> {
        let b = render(app, 120, 30).unwrap();
        let y = (0..b.area.height)
            .find(|&y| (0..b.area.width).any(|x| b[(x, y)].modifier.contains(ratatui::style::Modifier::UNDERLINED)))
            .unwrap();
        (0..b.area.width).filter(|&x| b[(x, y)].modifier.contains(ratatui::style::Modifier::UNDERLINED)).collect()
    }

    #[test]
    fn lyrics_glide_a_row_at_a_time_and_fade_the_sung_line() {
        use crate::app::LyricsState;
        use ratatui::style::Modifier;
        let _rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let _g = _rt.enter();
        let mut app = base_app().unwrap();
        playing(&mut app, 0, PlayState::Paused, 0);
        app.full = true;
        let id = app.queue.current().unwrap().id.clone();
        // The long line wraps over two rows in the pane, so moving on from it moves the list two rows.
        let long = "long ".repeat(20);
        let pad: Vec<String> = (0..40).map(|i| format!("filler {i}")).collect();
        let text: Vec<&str> = pad[..20]
            .iter()
            .map(String::as_str)
            .chain([long.as_str(), "four", "five", "six", "seven"])
            .chain(pad[20..].iter().map(String::as_str))
            .collect();
        let lines = text
            .iter()
            .enumerate()
            .map(|(i, w)| crate::model::LyricLine { at_ms: Some(i as u64 * 1000), text: w.to_string() })
            .collect();
        app.lyrics = Some((id, LyricsState::Found(crate::model::Lyrics { lines, synced: true, by: None })));
        let row_of = |b: &Buffer, needle: &str| {
            (0..b.area.height)
                .find(|&y| (0..b.area.width).map(|x| b[(x, y)].symbol()).collect::<String>().contains(needle))
                .unwrap()
        };
        let style_of = |b: &Buffer, needle: &str| {
            let y = row_of(b, needle);
            let line: String = (0..b.area.width).map(|x| b[(x, y)].symbol()).collect();
            b[(line.find(needle).unwrap() as u16, y)].modifier
        };

        app.set_pos(20_500);
        let before = row_of(&render(&mut app, 160, 42).unwrap(), "seven");
        app.set_pos(21_100);
        let b = render(&mut app, 160, 42).unwrap();
        assert_eq!(before - row_of(&b, "seven"), 1, "the first row moves at once, with the singer");
        assert!(!style_of(&b, "long").contains(Modifier::DIM), "the sung line steps down to plain first");
        assert!(style_of(&b, "four").contains(Modifier::BOLD));
        std::thread::sleep(std::time::Duration::from_millis(250));
        let b = render(&mut app, 160, 42).unwrap();
        assert_eq!(before - row_of(&b, "seven"), 2, "then the next row follows");
        assert!(style_of(&b, "long").contains(Modifier::DIM), "and the sung line goes dim");

        // With the switch off, it all changes at once.
        app.cfg.lyrics_motion = false;
        app.set_pos(20_500);
        render(&mut app, 160, 42).unwrap();
        app.set_pos(21_100);
        let b = render(&mut app, 160, 42).unwrap();
        assert_eq!(before - row_of(&b, "seven"), 2);
        assert!(style_of(&b, "long").contains(Modifier::DIM));
    }

    #[test]
    fn ctrl_f_finds_in_the_list_and_esc_goes_back() {
        use ratatui::crossterm::event::KeyModifiers;
        let _rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let _g = _rt.enter();
        let mut app = base_app().unwrap();
        for _ in 0..10 {
            if *app.current_key() == PageKey::Liked(Source::YouTube) {
                break;
            }
            press(&mut app, KeyCode::Tab);
        }
        assert_eq!(*app.current_key(), PageKey::Liked(Source::YouTube));
        let title = |app: &App| match app.page().and_then(|p| p.selected()) {
            Some(Row::Track(t)) => t.title.clone(),
            _ => String::new(),
        };
        let ctrl = |app: &mut App, c: char| app.on_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL));
        let typed = |app: &mut App, s: &str| s.chars().for_each(|c| press(app, KeyCode::Char(c)));
        let screen = |app: &mut App| {
            let b = render(app, 140, 30).unwrap();
            (0..b.area.height)
                .map(|y| (0..b.area.width).map(|x| b[(x, y)].symbol()).collect::<String>())
                .collect::<Vec<_>>()
                .join("\n")
        };
        press(&mut app, KeyCode::Down);
        let was = title(&app);

        ctrl(&mut app, 'f');
        typed(&mut app, "radiohead");
        assert_eq!(title(&app), "Pyramid Song", "the first match after where you were");
        assert!(screen(&mut app).contains("Find radiohead"));
        press(&mut app, KeyCode::Down);
        assert_eq!(title(&app), "Nude", "the next one");
        typed(&mut app, " nude");
        assert_eq!(title(&app), "Nude", "every word has to match");
        press(&mut app, KeyCode::Enter);
        assert!(app.find.is_none());
        assert_eq!(title(&app), "Nude", "enter keeps the place");
        assert!(app.menu.is_none() && app.now.state == PlayState::Idle, "and plays nothing yet");

        ctrl(&mut app, 'f');
        typed(&mut app, "no such song");
        assert!(screen(&mut app).contains("no match"));
        assert_eq!(title(&app), "Nude");
        press(&mut app, KeyCode::Esc);
        assert!(app.find.is_none());
        assert_eq!(title(&app), "Nude");

        ctrl(&mut app, 'f');
        typed(&mut app, "glory");
        assert_eq!(title(&app), "Glory Box");
        press(&mut app, KeyCode::Esc);
        assert_eq!(title(&app), "Nude", "esc goes back to where the find started");
        let _ = was;
    }

    #[test]
    fn d_takes_a_second_press_outside_the_queue_and_the_row_goes_once_done() {
        let _rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let _g = _rt.enter();
        let mut app = base_app().unwrap();
        for _ in 0..10 {
            if *app.current_key() == PageKey::Liked(Source::YouTube) {
                break;
            }
            press(&mut app, KeyCode::Tab);
        }
        let said = |app: &App| app.status.as_ref().map(|s| s.text.clone()).unwrap_or_default();
        let first = |app: &App| match app.page().and_then(|p| p.selected()) {
            Some(Row::Track(t)) => (t.id.clone(), t.title.clone()),
            _ => Default::default(),
        };
        let rows = app.page().unwrap().rows.len();
        let (id, title) = first(&app);
        press(&mut app, KeyCode::Char('d'));
        assert_eq!(said(&app), format!("Press d again to unlike {title}."));
        assert_eq!(app.page().unwrap().rows.len(), rows, "nothing changes on the first press");
        // The service said yes: the row goes.
        app.handle(crate::app::AppMsg::Removed(
            PageKey::Liked(Source::YouTube),
            0,
            id.clone(),
            Ok(format!("Unliked {title}")),
        ));
        assert_eq!(app.page().unwrap().rows.len(), rows - 1);
        assert_ne!(first(&app).0, id);
        assert_eq!(said(&app), format!("Unliked {title}"));
    }

    #[test]
    fn keys_from_the_config_do_their_action_and_the_old_key_stops() {
        let _rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let _g = _rt.enter();
        let mut app = base_app().unwrap();
        app.keys = crate::keys::Keys::new(&std::collections::HashMap::from([("help".into(), "f1".into())]));
        press(&mut app, KeyCode::Char('?'));
        assert!(!app.help, "? gave help away");
        press(&mut app, KeyCode::F(1));
        assert!(app.help);
        // Help closes with its own key too.
        press(&mut app, KeyCode::F(1));
        assert!(!app.help);
        // Typing a search takes ? as a letter.
        press(&mut app, KeyCode::Char('/'));
        press(&mut app, KeyCode::Char('?'));
        assert_eq!(app.search.query, "?");
    }

    #[test]
    fn the_chosen_tab_is_underlined() {
        let _rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let _g = _rt.enter();
        let mut app = base_app().unwrap();
        app.demo_open(PageKey::Queue, 0);
        let queue = underline(&mut app);
        assert_eq!(queue.len(), "Queue".len());
        press(&mut app, KeyCode::Right);
        let search = underline(&mut app);
        assert_eq!(search.len(), "Search".len(), "it moves under Search at once: {search:?}");
        assert!(search[0] > queue[0]);
    }

    #[test]
    fn arrows_change_a_settings_value() {
        let _rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let _g = _rt.enter();
        let mut app = base_app().unwrap();
        app.demo_open(PageKey::Settings, 0);
        let items = crate::settings::items();
        app.settings.sel = items.iter().position(|i| *i == crate::settings::Item::Theme).unwrap();
        let theme = app.cfg.theme.clone();
        press(&mut app, KeyCode::Right);
        assert_ne!(app.cfg.theme, theme);
        press(&mut app, KeyCode::Left);
        assert_eq!(app.cfg.theme, theme, "← undoes →");
        assert_eq!(app.stack, vec![PageKey::Settings], "and stays in Settings");

        // An on/off value goes On with → and Off with ←, however often it's pressed.
        app.settings.sel = items.iter().position(|i| *i == crate::settings::Item::ScrollText).unwrap();
        press(&mut app, KeyCode::Right);
        press(&mut app, KeyCode::Right);
        assert!(app.cfg.scroll_text);
        press(&mut app, KeyCode::Left);
        press(&mut app, KeyCode::Left);
        assert!(!app.cfg.scroll_text);
    }

    #[test]
    fn arrows_walk_every_place_and_never_get_stuck() {
        let _rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let _g = _rt.enter();
        let mut app = base_app().unwrap();
        let chill = PageKey::Collection(Source::Spotify, "chill".into());
        app.demo_page(chill.clone(), tracks(None).into_iter().map(Row::Track).collect());

        // Inside a playlist, → leaves it for the next place.
        app.demo_open(PageKey::Playlists(Source::Spotify), 0);
        app.stack.push(chill.clone());
        press(&mut app, KeyCode::Right);
        assert_eq!(app.stack, vec![PageKey::Albums(Source::Spotify)]);
        // ← lands on the list of playlists, not back inside the one you left, so walking along
        // never drops you into a submenu. Enter opens it again.
        press(&mut app, KeyCode::Left);
        assert_eq!(app.stack, vec![PageKey::Playlists(Source::Spotify)]);

        // Settings opens on Use YouTube Music, which leaves the arrows to the tabs, so ← walks back
        // out rather than turning YouTube Music off.
        app.demo_open(PageKey::Settings, 0);
        let youtube = app.cfg.youtube.enabled;
        press(&mut app, KeyCode::Left);
        assert_eq!(app.cfg.youtube.enabled, youtube);
        assert_eq!(app.stack, vec![PageKey::Browse(Source::Spotify)], "← from the right lands on the last list");

        // From Home, where hum opens, → visits every place in order, and ← at either end stays put.
        app.demo_open(PageKey::Home, 0);
        press(&mut app, KeyCode::Left);
        assert_eq!(app.stack, vec![PageKey::Home]);
        let mut seen = vec![app.stack[0].clone()];
        for _ in 0..14 {
            press(&mut app, KeyCode::Right);
            if seen.last() != Some(&app.stack[0]) {
                seen.push(app.stack[0].clone());
            }
        }
        assert_eq!(seen.first(), Some(&PageKey::Home));
        assert_eq!(seen.last(), Some(&PageKey::Settings));
        assert_eq!(seen.len(), 14, "{seen:?}");
        press(&mut app, KeyCode::Right);
        assert_eq!(app.stack, vec![PageKey::Settings]);
    }

    #[test]
    fn the_mouse_clicks_what_is_drawn_where_it_is_drawn() {
        use ratatui::crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
        let _rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let _g = _rt.enter();
        let mut app = base_app().unwrap();
        playing(&mut app, 0, PlayState::Paused, 0);
        app.demo_open(PageKey::Liked(Source::YouTube), 0);
        let mouse = |app: &mut App, kind, x: u16, y: u16| {
            app.on_mouse(MouseEvent { kind, column: x, row: y, modifiers: KeyModifiers::NONE })
        };
        let click = |app: &mut App, (x, y): (u16, u16)| mouse(app, MouseEventKind::Down(MouseButton::Left), x, y);
        // Where some text was drawn, found the way a person would: by reading the screen.
        let at = |app: &mut App, needle: &str| {
            let b = render(app, 120, 30).unwrap();
            (0..b.area.height)
                .find_map(|y| {
                    let line: Vec<&str> = (0..b.area.width).map(|x| b[(x, y)].symbol()).collect();
                    (0..line.len()).find(|&x| line[x..].concat().starts_with(needle)).map(|x| (x as u16, y))
                })
                .unwrap_or_else(|| panic!("{needle} isn't on screen"))
        };

        // A service's list, then a tab.
        let p = at(&mut app, "Playlists");
        click(&mut app, p);
        assert_eq!(app.stack, vec![PageKey::Playlists(Source::YouTube)]);
        let p = at(&mut app, "Queue");
        click(&mut app, p);
        assert_eq!(app.stack, vec![PageKey::Queue]);

        // One click on a row chooses it; the wheel moves from there.
        app.demo_open(PageKey::Liked(Source::YouTube), 0);
        let title = match &app.page().unwrap().rows[2] {
            Row::Track(t) => t.title.clone(),
            _ => unreachable!(),
        };
        let p = at(&mut app, &title);
        click(&mut app, p);
        assert_eq!(app.page().unwrap().sel, 2);
        mouse(&mut app, MouseEventKind::ScrollDown, p.0, p.1);
        assert_eq!(app.page().unwrap().sel, 3);

        // The wheel over the volume turns it.
        let p = at(&mut app, "vol 70");
        mouse(&mut app, MouseEventKind::ScrollUp, p.0, p.1);
        assert_eq!(app.volume, 75);

        // The progress bar seeks to where it's clicked: its middle is half the song.
        let (bar_x, bar_w) = app
            .hits
            .borrow()
            .iter()
            .find_map(|(_, h)| if let crate::app::Hit::Seek { x, w } = h { Some((*x, *w)) } else { None })
            .unwrap();
        let bar_y = app.hits.borrow().iter().find(|(_, h)| matches!(h, crate::app::Hit::Seek { .. })).unwrap().0.y;
        click(&mut app, (bar_x + bar_w / 2, bar_y));
        let half = app.current_track().unwrap().duration_ms.unwrap() / 2;
        assert!(app.position().abs_diff(half) < half / 10, "{} near {half}", app.position());

        // In the song menu, a click on an item chooses it, and one outside closes the menu.
        press(&mut app, KeyCode::Char('m'));
        render(&mut app, 120, 30).unwrap();
        click(&mut app, (0, 0));
        assert!(app.menu.is_none());
        press(&mut app, KeyCode::Char('m'));
        demo_artist(&mut app);
        let p = at(&mut app, "Go to the artist");
        click(&mut app, p);
        assert!(app.menu.is_none());
        assert!(matches!(app.stack.last(), Some(PageKey::Artist(..))), "{:?}", app.stack);

        // Switched off, the mouse does nothing.
        app.cfg.mouse = false;
        let p = at(&mut app, "Home");
        click(&mut app, p);
        assert!(matches!(app.stack.last(), Some(PageKey::Artist(..))));
    }

    #[test]
    fn search_shows_a_song_on_both_services_once_when_settings_say_so() {
        let _rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let _g = _rt.enter();
        let mut app = base_app().unwrap();
        let song = |src: Source, title: &str, secs: u64| Track {
            source: src,
            id: format!("{src:?}{title}"),
            title: title.into(),
            artist: "Portishead".into(),
            duration_ms: Some(secs * 1000),
            ..Default::default()
        };
        let album = |src: Source| Collection {
            source: src,
            kind: CollectionKind::Album,
            id: format!("{src:?}dummy"),
            title: "Dummy".into(),
            subtitle: String::new(),
            artist: Some("Portishead".into()),
            art: None,
            spotify_uri: None,
            mine: false,
        };
        app.search.seq = 1;
        let yt = vec![song(Source::YouTube, "Glory Box", 306), song(Source::YouTube, "Roads (Live)", 300)];
        let sp = vec![song(Source::Spotify, "Glory Box", 305), song(Source::Spotify, "Roads", 302)];
        app.handle(crate::app::AppMsg::Search(1, Source::YouTube, Ok((yt, vec![album(Source::YouTube)]))));
        app.handle(crate::app::AppMsg::Search(1, Source::Spotify, Ok((sp, vec![album(Source::Spotify)]))));
        let shown = |app: &App| -> Vec<(Source, String)> {
            app.pages[&PageKey::Search]
                .rows
                .iter()
                .filter_map(|r| match r {
                    Row::Track(t) => Some((t.source, t.title.clone())),
                    Row::Collection(c) => Some((c.source, c.title.clone())),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(shown(&app).len(), 6, "both services' results, by default");
        app.cfg.search_prefer = "spotify".into();
        app.rebuild_search_rows();
        assert_eq!(
            shown(&app),
            vec![
                (Source::YouTube, "Roads (Live)".into()),
                (Source::Spotify, "Glory Box".into()),
                (Source::Spotify, "Roads".into()),
                (Source::Spotify, "Dummy".into()),
            ],
            "the live take is another recording, so it stays"
        );
    }

    #[test]
    fn the_song_menu_goes_to_the_artist_and_esc_comes_back() {
        let _rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let _g = _rt.enter();
        let mut app = base_app().unwrap();
        app.demo_open(PageKey::Liked(Source::YouTube), 0);
        demo_artist(&mut app);
        press(&mut app, KeyCode::Char('m'));
        let m = app.menu.as_ref().expect("m opens the menu on a song");
        assert_eq!(m.track.artist, "Sigur Rós");
        // Keys go to the menu while it is open: n moves nothing and skips no song.
        let before = app.queue.current;
        press(&mut app, KeyCode::Char('n'));
        assert_eq!(app.queue.current, before);
        press(&mut app, KeyCode::Enter);
        assert!(app.menu.is_none());
        let artist = PageKey::Artist(Source::YouTube, slug("Sigur Rós"));
        assert_eq!(app.stack, vec![PageKey::Liked(Source::YouTube), artist.clone()]);
        assert_eq!(app.pages[&artist].title, "Sigur Rós");
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.stack, vec![PageKey::Liked(Source::YouTube)]);

        // The album opens the same way, from the second entry.
        press(&mut app, KeyCode::Char('m'));
        press(&mut app, KeyCode::Char('j'));
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.current_key(), &PageKey::Collection(Source::YouTube, slug("Ágætis byrjun")));
    }

    #[test]
    fn a_closed_menu_sends_the_cover_again() {
        let _rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let _g = _rt.enter();
        let mut app = base_app().unwrap();
        playing(&mut app, 0, PlayState::Playing, 0);
        app.picker = Some(ratatui_image::picker::Picker::halfblocks());
        app.demo_cover(demo_cover());
        app.full = true;
        let area = ratatui::layout::Rect::new(0, 0, 120, 30);
        render(&mut app, 120, 30).unwrap();
        assert!(app.art_rect.is_some());
        assert!(app.cover_to_resend(area).is_none());

        // The menu sits over the middle of the cover.
        press(&mut app, KeyCode::Char('m'));
        render(&mut app, 120, 30).unwrap();
        assert!(app.art_hidden.is_some());
        assert!(app.cover_to_resend(area).is_none(), "the menu still hides it");

        // Closed, the cells it hid need the cover again.
        press(&mut app, KeyCode::Char('m'));
        let (at, _) = app.cover_to_resend(area).expect("cover sent again");
        assert_eq!(Some(at), app.art_rect.map(|r| r.as_position()));
        render(&mut app, 120, 30).unwrap();
        assert!(app.art_hidden.is_none());
        assert!(app.cover_to_resend(area).is_none());
    }

    #[test]
    fn the_setup_screen_leads_to_the_next_step_and_keeps_its_keys() {
        use crate::guide::{STEPS, Step};
        let _rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let _g = _rt.enter();
        let mut app = base_app().unwrap();
        let sel = |app: &App| STEPS[app.guide.as_ref().unwrap().sel];
        demo_guide(&mut app, 0);
        assert_eq!(sel(&app), Step::Programs);
        // A key that does something in the library does nothing here.
        press(&mut app, KeyCode::Char('v'));
        assert!(!app.full);

        // Finishing a step moves on to the next one left.
        app.guide.as_mut().unwrap().demo = Some(0b0000_0111);
        app.guide_tick();
        assert_eq!(sel(&app), Step::SpotifyAccount);
        // A move by hand stays until something changes.
        press(&mut app, KeyCode::Up);
        app.guide_tick();
        assert_eq!(sel(&app), Step::UseSpotify);

        // With Spotify off, YouTube Music alone is everything.
        assert!(!app.setup_done());
        app.cfg.spotify.enabled = false;
        assert!(app.setup_done());
        app.cfg.spotify.enabled = true;

        press(&mut app, KeyCode::Esc);
        assert!(app.guide.is_none());
        assert!(app.status.as_ref().unwrap().text.contains("Settings"));

        // Done, enter goes to Home.
        demo_guide(&mut app, 0xff);
        app.demo_open(PageKey::Queue, 0);
        press(&mut app, KeyCode::Enter);
        assert!(app.guide.is_none());
        assert_eq!(app.current_key(), &PageKey::Home);
    }

    #[test]
    fn the_playlist_picker_names_a_new_list_and_knows_where_the_song_is() {
        let _rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let _g = _rt.enter();
        let mut app = base_app().unwrap();
        app.demo_open(PageKey::Liked(Source::YouTube), 0);
        press(&mut app, KeyCode::Char('m'));
        demo_picker(&mut app, None);
        // Iceland holds the song: choosing it says so and changes nothing.
        press(&mut app, KeyCode::Char('j'));
        press(&mut app, KeyCode::Enter);
        assert!(app.menu.is_none());
        assert!(app.status.as_ref().unwrap().text.contains("in Iceland already"));

        press(&mut app, KeyCode::Char('m'));
        demo_picker(&mut app, None);
        press(&mut app, KeyCode::Char('g'));
        press(&mut app, KeyCode::Enter);
        let naming = |app: &App| app.menu.as_ref().and_then(|m| m.picker.as_ref()).and_then(|p| p.naming.clone());
        assert_eq!(naming(&app), Some(String::new()));
        // Every letter types, q and m included.
        for c in "qm 1".chars() {
            press(&mut app, KeyCode::Char(c));
        }
        assert!(!app.quit);
        assert_eq!(naming(&app).as_deref(), Some("qm 1"));
        press(&mut app, KeyCode::Esc);
        assert_eq!(naming(&app), None);
        press(&mut app, KeyCode::Esc);
        assert!(app.menu.as_ref().is_some_and(|m| m.picker.is_none()));
        press(&mut app, KeyCode::Esc);
        assert!(app.menu.is_none());
    }

    #[test]
    fn last_times_song_waits_paused_and_seeks_where_it_was() {
        use crate::player::PlayerEvent;
        let _rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let _g = _rt.enter();
        let mut app = base_app().unwrap();
        let mut q = crate::queue::Queue::new();
        q.replace(tracks(Some(Source::YouTube))[..5].to_vec(), 2);
        app.restore(crate::session::Session { queue: q, pos_ms: 95_000, shuffle: None, repeat: None });
        assert_eq!(app.now.state, PlayState::Paused);
        assert_eq!(app.position(), 95_000);
        // The player, empty, reports nothing useful; the place stays.
        app.handle(crate::app::AppMsg::Player(PlayerEvent::Paused(Source::YouTube, 0)));
        assert_eq!(app.position(), 95_000);
        // , moves the place before anything plays.
        press(&mut app, KeyCode::Char(','));
        assert_eq!(app.position(), 90_000);
        // Play loads the song, and once it plays it seeks there.
        press(&mut app, KeyCode::Char(' '));
        assert_eq!(app.queue.current, Some(2));
        app.handle(crate::app::AppMsg::Player(PlayerEvent::Playing(Source::YouTube, 0)));
        assert!(app.position() >= 90_000);
    }

    #[test]
    fn commands_from_outside_answer_with_whats_playing() {
        let _rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let _g = _rt.enter();
        let mut app = base_app().unwrap();
        assert_eq!(app.on_control("status")["state"], "stopped");
        assert!(app.on_control("dance")["error"].as_str().unwrap().contains("dance"));
        playing(&mut app, 3, PlayState::Paused, 61_000);
        let v = app.on_control("status");
        assert_eq!(v["state"], "paused");
        assert_eq!(v["title"], "Archangel");
        assert_eq!(v["position_ms"], 61_000);
        assert_eq!(crate::control::describe(&v), "Paused on Archangel by Burial, 1:01 of 3:58");
        // Pause on something paused changes nothing.
        assert_eq!(app.on_control("pause")["state"], "paused");
    }

    #[test]
    fn enter_on_a_newer_version_says_how_to_update() {
        let _rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let _g = _rt.enter();
        let mut app = base_app().unwrap();
        app.demo_open(PageKey::Settings, 0);
        app.settings.sel = crate::settings::items().iter().position(|i| *i == crate::settings::Item::Version).unwrap();
        press(&mut app, KeyCode::Enter);
        assert!(app.status.is_none(), "nothing to say when this hum is the newest");
        app.newer = Some("9.0.0".into());
        press(&mut app, KeyCode::Enter);
        let said = app.status.as_ref().map(|s| s.text.clone()).unwrap_or_default();
        assert!(said.contains(crate::update::command()), "{said}");
    }

    #[test]
    fn a_radio_from_the_playing_song_queues_behind_it_without_a_restart() {
        let _rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let _g = _rt.enter();
        let mut app = base_app().unwrap();
        playing(&mut app, 3, PlayState::Playing, 61_000);
        let seed = app.queue.current().unwrap().clone();
        // The service sends the seed back among the songs like it.
        let mut radio = tracks(Some(Source::YouTube))[10..20].to_vec();
        radio.insert(0, seed.clone());
        app.handle(crate::app::AppMsg::Radio(seed.clone(), Ok(radio)));
        assert_eq!(app.queue.tracks.len(), 11);
        assert_eq!(app.queue.current, Some(0));
        assert_eq!(app.queue.tracks[0].id, seed.id);
        assert_eq!(app.queue.tracks.iter().filter(|t| t.id == seed.id).count(), 1);
        assert_eq!(app.now.state, PlayState::Playing);
        // A restart would put it back at 0.
        assert!(app.position() >= 61_000);
    }

    #[test]
    fn home_offers_what_you_last_played_from() {
        let _rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let _g = _rt.enter();
        let mut app = base_app().unwrap();
        app.demo_open(PageKey::Home, 0);
        let mixes = app.pages[&PageKey::Home].rows.len();

        // Play a song from inside a playlist, then go back Home.
        let key = PageKey::Collection(Source::Spotify, "chill".into());
        app.demo_page(key.clone(), tracks(None).into_iter().map(Row::Track).collect());
        app.pages.get_mut(&key).unwrap().collection = Some(Collection {
            source: Source::Spotify,
            kind: CollectionKind::Playlist,
            id: "chill".into(),
            title: "Chill".into(),
            subtitle: String::new(),
            artist: None,
            art: None,
            spotify_uri: None,
            mine: false,
        });
        app.demo_open(PageKey::Playlists(Source::Spotify), 0);
        app.stack.push(PageKey::Collection(Source::Spotify, "chill".into()));
        press(&mut app, KeyCode::Enter);
        app.demo_open(PageKey::Home, 1);

        let rows = &app.pages[&PageKey::Home].rows;
        assert!(rows.len() > mixes);
        assert!(matches!(&rows[0], Row::Header(h) if h == "Jump back in"));
        assert!(matches!(&rows[1], Row::Collection(c) if c.id == "chill"));
        // Enter opens it again.
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.stack.last(), Some(&PageKey::Collection(Source::Spotify, "chill".into())));
    }
}
