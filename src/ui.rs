//! Drawing, straight onto ratatui's buffer, following the hum design system:
//! ANSI roles, no boxes, and the album art as the one large picture.

use crate::app::{App, Hit, PageKey, PlayState, Tab, library_keys, list_label};
use crate::model::{Row, Source, Track, fmt_duration};
use crate::player::Kind;
use crate::queue::Repeat;
use crate::settings::{self, Line, Tone};
use crate::theme::Theme;
use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::widgets::Clear;
use std::time::{Duration, Instant};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

fn width(s: &str) -> u16 {
    UnicodeWidthStr::width(s) as u16
}

/// Cut `s` to `n` columns, ending in "…" when it doesn't fit.
fn trunc(s: &str, n: u16) -> String {
    let n = n as usize;
    if n == 0 {
        return String::new();
    }
    if UnicodeWidthStr::width(s) <= n {
        return s.to_string();
    }
    let mut out = String::new();
    let mut w = 0;
    for c in s.chars() {
        let cw = c.width().unwrap_or(0);
        if w + cw > n - 1 {
            break;
        }
        out.push(c);
        w += cw;
    }
    out.push('…');
    out
}

/// Seconds text rests at its start before it scrolls, cells per second at full speed, and the
/// seconds it takes to get up to speed and to settle at the end of a lap.
const SCROLL_REST: f32 = 2.0;
const SCROLL_SPEED: f32 = 8.0;
const SCROLL_RAMP: f32 = 0.6;
const SCROLL_GAP: usize = 6;

/// How far into a lap of `span` cells the text is, `t` seconds after it started moving. It speeds
/// up, runs, then slows into the stop, so the steps between cells spread out at both ends.
fn lap_pos(t: f32, span: f32) -> f32 {
    let (v, a) = (SCROLL_SPEED, SCROLL_RAMP);
    let total = span / v + a;
    if t <= 0.0 {
        0.0
    } else if t < a {
        v * t * t / (2.0 * a)
    } else if t < total - a {
        v * a / 2.0 + v * (t - a)
    } else if t < total {
        span - v * (total - t).powi(2) / (2.0 * a)
    } else {
        span
    }
}

fn lap_secs(span: f32) -> f32 {
    span / SCROLL_SPEED + SCROLL_RAMP
}

std::thread_local! {
    /// When the soonest scrolling text next moves a cell, so the frame lands on it.
    static NEXT_STEP: std::cell::Cell<Option<std::time::Duration>> = const { std::cell::Cell::new(None) };
}

/// The wait until scrolling text next moves, gathered over the last draw. None when nothing scrolls.
pub fn take_next_step() -> Option<std::time::Duration> {
    NEXT_STEP.with(|c| c.take())
}

fn note_next_step(span: usize, phase: f32) {
    let cell = |p: f32| lap_pos(p - SCROLL_REST, span as f32).floor();
    let now = cell(phase);
    let mut dt = 0.004;
    while dt < 0.5 && cell(phase + dt) == now {
        dt += 0.004;
    }
    // Resting: wake when it starts moving.
    if phase < SCROLL_REST {
        dt = dt.min(SCROLL_REST - phase);
    }
    want_frame(std::time::Duration::from_secs_f32(dt));
}

/// Ask the main loop to draw again within `d`.
fn want_frame(d: std::time::Duration) {
    NEXT_STEP.with(|c| c.set(Some(c.get().map_or(d, |old| old.min(d)))));
}

/// Bars that move with the sound, growing up from the bottom row in eighths of a cell: one
/// column each, a column apart, centred in `r`. A dim baseline stays when it's quiet.
fn sound_bars(buf: &mut Buffer, app: &mut App, r: Rect, fill: Style) {
    const STEPS: [&str; 9] = [" ", "▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];
    let n = r.width.div_ceil(2) as usize;
    if n == 0 || r.height == 0 {
        return;
    }
    let playing = app.now.state == PlayState::Playing;
    let quiet = track_style(&app.theme);
    let levels = app.bars.levels(n, playing).to_vec();
    let x0 = r.x + (r.width - (2 * n as u16 - 1)) / 2;
    for (i, l) in levels.iter().enumerate() {
        let x = x0 + 2 * i as u16;
        let eighths = (l * r.height as f32 * 8.0).round() as u16;
        for row in 0..r.height {
            let y = r.bottom() - 1 - row;
            let e = eighths.saturating_sub(row * 8).min(8) as usize;
            if e > 0 {
                put(buf, x, y, STEPS[e], r.right(), fill);
            } else if row == 0 {
                put(buf, x, y, STEPS[1], r.right(), quiet);
            }
        }
    }
    if app.bars.moving() {
        want_frame(std::time::Duration::from_millis(33));
    }
}

/// `s` in `n` columns. Text that fits is left alone. Text that doesn't rests
/// at its start (cut with "…"), then slides left until it comes round again.
/// `shown` is how long it has been on screen; None means don't scroll.
fn marquee(s: &str, n: u16, shown: Option<std::time::Duration>) -> String {
    let n = n as usize;
    let w = UnicodeWidthStr::width(s);
    let Some(shown) = shown.filter(|_| w > n && n >= 8) else { return trunc(s, n as u16) };
    let span = w + SCROLL_GAP;
    let phase = shown.as_secs_f32() % (SCROLL_REST + lap_secs(span as f32));
    note_next_step(span, phase);
    let off = lap_pos(phase - SCROLL_REST, span as f32) as usize % span;
    if off == 0 {
        return trunc(s, n as u16);
    }
    let lap = format!("{s}{}{s}", " ".repeat(SCROLL_GAP));
    let (mut out, mut col) = (String::new(), 0);
    for c in lap.chars() {
        let cw = c.width().unwrap_or(0);
        let end = col + cw;
        if end > off + n {
            // A wide character cut by the right edge.
            out.extend(std::iter::repeat_n(' ', off + n - col.max(off)));
            break;
        }
        if col >= off {
            out.push(c);
        } else if end > off {
            // A wide character cut by the left edge.
            out.extend(std::iter::repeat_n(' ', end - off));
        }
        col = end;
    }
    out
}

/// Write `s` at (x, y), never past `limit` (exclusive). Returns the next x.
fn put(buf: &mut Buffer, x: u16, y: u16, s: &str, limit: u16, style: Style) -> u16 {
    if x >= limit || y >= buf.area.bottom() {
        return x;
    }
    let (nx, _) = buf.set_stringn(x, y, s, (limit - x) as usize, style);
    nx
}

/// Right-align `s` so it ends just before `right`.
fn rput(buf: &mut Buffer, right: u16, y: u16, s: &str, style: Style) -> u16 {
    let x = right.saturating_sub(width(s));
    put(buf, x, y, s, right, style);
    x
}

fn pane(buf: &mut Buffer, r: Rect, t: &Theme, title: Option<&str>, rtitle: Option<&str>, focused: bool) {
    if r.width < 4 || r.height < 2 {
        return;
    }
    let border = t.of(if focused { t.accent } else { t.chrome });
    let (x, y, w, h) = (r.x, r.y, r.width, r.height);
    let hz = "─".repeat((w - 2) as usize);
    put(buf, x, y, &format!("╭{hz}╮"), x + w, border);
    put(buf, x, y + h - 1, &format!("╰{hz}╯"), x + w, border);
    for yy in y + 1..y + h - 1 {
        put(buf, x, yy, "│", x + w, border);
        put(buf, x + w - 1, yy, "│", x + w, border);
    }
    let rlen = rtitle.map(|s| width(s) + 3).unwrap_or(0);
    if let Some(title) = title {
        let s = format!(" {} ", trunc(title, w.saturating_sub(6 + rlen)));
        let style = if focused { t.bold(t.accent) } else { t.of(t.secondary) };
        put(buf, x + 2, y, &s, x + w - 1, style);
    }
    if let Some(rt) = rtitle.filter(|s| !s.is_empty()) {
        put(buf, (x + w).saturating_sub(4 + width(rt)), y, &format!(" {rt} "), x + w - 1, t.of(t.secondary));
    }
}

fn hints(buf: &mut Buffer, right: u16, y: u16, items: &[(&str, &str)], t: &Theme) -> u16 {
    let total: u16 = items.iter().map(|(k, l)| width(&crate::keys::shown(k)) + 1 + width(l)).sum::<u16>()
        + 2 * (items.len() as u16 - 1);
    let start = right.saturating_sub(total);
    let mut x = start;
    for (i, (k, l)) in items.iter().enumerate() {
        if i > 0 {
            x += 2;
        }
        x = put(buf, x, y, &crate::keys::shown(k), right, t.bold(t.accent));
        x = put(buf, x, y, &format!(" {l}"), right, t.dim());
    }
    start
}

fn src_color(t: &Theme, s: Source) -> Color {
    match s {
        Source::YouTube => t.youtube,
        Source::Spotify => t.spotify,
    }
}

/// Below this width the stage folds into a player strip at the bottom.
const STAGE_MIN_W: u16 = 100;
const STAGE_MIN_H: u16 = 26;

/// Clicks and the scroll wheel come to hum, or go back to the terminal.
pub fn mouse(on: bool) {
    use ratatui::crossterm::event::{DisableMouseCapture, EnableMouseCapture};
    if cfg!(test) {
        return;
    }
    let mut out = std::io::stdout();
    let _ = if on {
        ratatui::crossterm::execute!(out, EnableMouseCapture)
    } else {
        ratatui::crossterm::execute!(out, DisableMouseCapture)
    };
}

fn hit(app: &App, r: Rect, h: Hit) {
    if r.width > 0 && r.height > 0 {
        app.hits.borrow_mut().push((r, h));
    }
}

/// A span of one line, from `x` up to `end`.
fn span(x: u16, end: u16, y: u16) -> Rect {
    Rect::new(x, y, end.saturating_sub(x), 1)
}

pub fn draw(f: &mut Frame, app: &mut App) {
    let area = f.area();
    let t = app.theme;
    app.art_rect = None;
    app.art_hidden = None;
    app.hits.borrow_mut().clear();
    if area.width < 80 || area.height < 24 {
        let buf = f.buffer_mut();
        let lines = [
            ("hum needs at least 80 × 24".to_string(), t.bold(t.fg)),
            (format!("This window is {} × {}.", area.width, area.height), t.dim()),
        ];
        let y0 = area.height / 2;
        for (i, (s, st)) in lines.iter().enumerate() {
            let x = area.width.saturating_sub(width(s)) / 2;
            put(buf, x, y0.saturating_sub(1) + i as u16, s, area.width, *st);
        }
        return;
    }

    let (w, h) = (area.width, area.height);
    let cursor = if app.guide.is_some() {
        guide_view(f.buffer_mut(), app, area)
    } else if app.full {
        full_view(f, app);
        None
    } else if w >= STAGE_MIN_W && h >= STAGE_MIN_H {
        let m = 3;
        let (ah, aw) = stage_art_size(app, w, h);
        let sw = aw.max(26);
        stage(f, app, Rect::new(m, 1, sw, h - 3), Rect::new(m, 1, aw, ah));
        let bx = m + sw + 5;
        library(f.buffer_mut(), app, bx, 1, w - bx - m, h - 2)
    } else {
        let m = 2;
        let strip_y = h - 7;
        let c = library(f.buffer_mut(), app, m, 1, w - 2 * m, strip_y - 1);
        strip(f, app, Rect::new(m, strip_y, w - 2 * m, 5));
        c
    };

    let margin = if app.full || app.guide.is_some() || w >= STAGE_MIN_W && h >= STAGE_MIN_H { 3 } else { 2 };
    status_line(f.buffer_mut(), app, Rect::new(margin, h - 1, w - 2 * margin, 1));

    let overlay = overlay_area(app, area);
    if let Some(r) = overlay {
        f.render_widget(Clear, r);
        hit(app, r, Hit::Overlay);
    }
    if let Some(r) = overlay.filter(|_| app.help) {
        help(f.buffer_mut(), r, &t);
    } else if let Some(r) = overlay.filter(|_| app.menu.is_some()) {
        if let Some(c) = song_menu(f.buffer_mut(), r, app) {
            f.set_cursor_position(c);
        }
    } else if let (Some(r), Some(p)) = (overlay, &app.devices) {
        device_picker(f.buffer_mut(), r, app, p);
    } else if let Some(c) = cursor {
        f.set_cursor_position(c);
    }
    app.art_hidden = overlay.zip(app.art_rect).map(|(o, a)| o.intersection(a)).filter(|r| !r.is_empty());
}

/// Where help, the song menu or the device picker goes on a screen of this size.
pub fn overlay_area(app: &App, area: Rect) -> Option<Rect> {
    let (w, h) = (area.width, area.height);
    if w < 80 || h < 24 {
        return None;
    }
    let (ow, oh) = if app.help {
        (64, 21)
    } else if let Some(m) = &app.menu {
        let rows = match &m.picker {
            None => m.items.len(),
            Some(p) if p.naming.is_some() => 1,
            Some(p) => p.lists.as_ref().map_or(1, |l| l.len() + 1),
        };
        (56, (rows as u16 + 5).min(h.saturating_sub(4)))
    } else if let Some(p) = &app.devices {
        let rows = p.list.as_ref().map_or(1, |l| l.len().max(1));
        (56, (rows as u16 + 5).min(h.saturating_sub(4)))
    } else {
        return None;
    };
    Some(Rect::new(w.saturating_sub(ow) / 2, h.saturating_sub(oh) / 2, ow, oh).intersection(area))
}

/// `c`: where Spotify plays, to move it.
fn device_picker(buf: &mut Buffer, r: Rect, app: &App, p: &crate::app::DevicePicker) {
    let t = &app.theme;
    let end = r.right() - 3;
    pane(buf, r, t, Some("Play on"), None, true);
    let y0 = r.y + 2;
    let Some(list) = &p.list else {
        put(buf, r.x + 3, y0, &format!("{} Finding your devices", app.spinner()), end, t.dim());
        return;
    };
    if list.is_empty() {
        put(buf, r.x + 3, y0, "Spotify sees no devices", end, t.dim());
    }
    let room = r.height.saturating_sub(5).max(1) as usize;
    let offset = p.sel.saturating_sub(room - 1);
    for (i, d) in list.iter().enumerate().skip(offset).take(room) {
        let y = y0 + (i - offset) as u16;
        let hot = i == p.sel;
        if hot {
            put(buf, r.x + 1, y, "▌", end, t.of(t.accent));
        }
        let kind = match d.kind.as_str() {
            "SMARTPHONE" => "phone".to_string(),
            "TV" | "" => d.kind.clone(),
            k => k.to_lowercase(),
        };
        let here = d.name == app.cfg.spotify.device_name;
        let note = match (d.playing, here) {
            (true, _) => "playing".to_string(),
            (false, true) => "this hum".to_string(),
            _ => kind,
        };
        hit(app, span(r.x + 1, end, y), Hit::Choice(i));
        let right = rput(buf, end, y, &note, if d.playing { t.of(t.secondary) } else { t.dim() });
        let style = if hot { t.bold(t.accent) } else { t.of(t.fg) };
        put(buf, r.x + 3, y, &trunc(&d.name, right.saturating_sub(r.x + 5)), right, style);
    }
    hints(buf, end, r.bottom() - 2, &[("enter", "play there"), ("esc", "close")], t);
}

/// What `m` offers for a song, over whatever is on screen. Returns where the text cursor goes
/// while a new playlist's name is typed.
fn song_menu(buf: &mut Buffer, r: Rect, app: &App) -> Option<Position> {
    let t = &app.theme;
    let m = app.menu.as_ref()?;
    let end = r.right() - 3;
    if let Some(p) = &m.picker {
        return list_picker(buf, r, app, p);
    }
    pane(buf, r, t, Some(&m.track.title), None, true);
    let dx = r.x + 3 + m.items.iter().map(|i| width(m.label(*i))).max().unwrap_or(0) + 3;
    for (i, item) in m.items.iter().enumerate() {
        let y = r.y + 2 + i as u16;
        let hot = i == m.sel;
        hit(app, span(r.x + 1, end, y), Hit::Choice(i));
        if hot {
            put(buf, r.x + 1, y, "▌", end, t.of(t.accent));
        }
        put(buf, r.x + 3, y, m.label(*item), end, if hot { t.bold(t.accent) } else { t.of(t.fg) });
        put(buf, dx, y, &trunc(m.detail(*item), end.saturating_sub(dx)), end, t.dim());
    }
    hints(buf, end, r.bottom() - 2, &[("enter", "go"), ("esc", "close")], t);
    None
}

/// The playlists a song can go into, a new one first.
fn list_picker(buf: &mut Buffer, r: Rect, app: &App, p: &crate::app::ListPicker) -> Option<Position> {
    let t = &app.theme;
    let end = r.right() - 3;
    pane(buf, r, t, Some("Add to a playlist"), None, true);
    let y0 = r.y + 2;
    if let Some(name) = &p.naming {
        let x = put(buf, r.x + 3, y0, "Name  ", end, t.dim());
        let shown = trunc(name, end.saturating_sub(x + 1));
        let cx = put(buf, x, y0, &shown, end, t.of(t.fg));
        hints(buf, end, r.bottom() - 2, &[("enter", "make it"), ("esc", "back")], t);
        return Some(Position::new(cx, y0));
    }
    let Some(lists) = &p.lists else {
        put(buf, r.x + 3, y0, &format!("{} Loading your playlists", app.spinner()), end, t.dim());
        return None;
    };
    // Keep the chosen row in view when there are more playlists than rows.
    let room = r.height.saturating_sub(5).max(1) as usize;
    let offset = p.sel.saturating_sub(room - 1);
    let rows = std::iter::once(("New playlist".to_string(), false))
        .chain(lists.iter().map(|(c, has)| (c.title.clone(), *has)));
    for (i, (title, has)) in rows.enumerate().skip(offset).take(room) {
        let y = y0 + (i - offset) as u16;
        let hot = i == p.sel;
        hit(app, span(r.x + 1, end, y), Hit::Choice(i));
        if hot {
            put(buf, r.x + 1, y, "▌", end, t.of(t.accent));
        }
        let note = if has { "has it" } else { "" };
        let right = rput(buf, end, y, note, t.dim());
        let style = if hot {
            t.bold(t.accent)
        } else if i == 0 {
            t.of(t.secondary)
        } else {
            t.of(t.fg)
        };
        put(buf, r.x + 3, y, &trunc(&title, right.saturating_sub(r.x + 5)), right, style);
    }
    hints(buf, end, r.bottom() - 2, &[("enter", "add"), ("esc", "back")], t);
    None
}

/// Rows of cover in the stage, and the columns that keep it square.
fn stage_art_size(app: &App, w: u16, h: u16) -> (u16, u16) {
    let aspect = app.cell_aspect();
    // Under the cover: song (3), time (2), state (2), next (1) and the gaps.
    let mut ah = h.saturating_sub(if app.cfg.bars { 17 } else { 16 }).max(6);
    let mut aw = (ah as f32 / aspect).round() as u16;
    let max_w = (w as f32 * 0.3) as u16;
    if aw > max_w {
        aw = max_w;
        ah = ((aw as f32 * aspect).round() as u16).max(4);
    }
    (ah, aw)
}

/// Draw the cover, or a quiet note while it loads.
fn cover(f: &mut Frame, app: &mut App, r: Rect) {
    let t = app.theme;
    if let Some(p) = app.art_at(r) {
        f.render_widget(ratatui_image::Image::new(p), r);
    } else {
        put(f.buffer_mut(), r.x + r.width / 2, r.y + r.height / 2, "♪", r.right(), t.of(t.chrome));
    }
    app.art_rect = Some(r);
}

fn playing_track(app: &App) -> Option<Track> {
    app.current_track().filter(|_| app.now.state != PlayState::Idle).cloned()
}

/// The now-playing scroll clock. It rests while paused and starts over on
/// a new song or when playback resumes.
fn now_shown(app: &mut App, tr: &Track) -> Option<std::time::Duration> {
    let playing = app.now.state == PlayState::Playing;
    app.shown_for(0, &(&tr.id, playing)).filter(|_| playing)
}

/// A heavy line with half-cell steps: ━━━━╸━━━━
fn bar(buf: &mut Buffer, x: u16, y: u16, w: u16, frac: f64, fill: Style, track: Style) {
    let halves = (frac.clamp(0.0, 1.0) * w as f64 * 2.0).round() as u16;
    let full = halves / 2;
    let mut nx = put(buf, x, y, &"━".repeat(full as usize), x + w, fill);
    if halves % 2 == 1 {
        nx = put(buf, nx, y, "╸", x + w, fill);
    }
    put(buf, nx, y, &"━".repeat((x + w).saturating_sub(nx) as usize), x + w, track);
}

fn frac(app: &App, tr: &Track) -> f64 {
    match tr.duration_ms {
        Some(d) if d > 0 => app.position() as f64 / d as f64,
        _ => 0.0,
    }
}

fn track_style(t: &Theme) -> Style {
    t.of(t.chrome).add_modifier(Modifier::DIM)
}

/// The left column on wide screens: a big cover, the song, the time.
fn stage(f: &mut Frame, app: &mut App, r: Rect, art: Rect) {
    let t = app.theme;
    let right = r.right();
    let Some(tr) = playing_track(app) else {
        let buf = f.buffer_mut();
        let y = art.y + art.height / 2 - 1;
        put(buf, r.x, y, "Nothing playing", right, t.bold(t.fg));
        let hint = if app.queue.tracks.is_empty() { "Pick a song, press enter." } else { "Space plays the queue." };
        put(buf, r.x, y + 1, &trunc(hint, r.width), right, t.dim());
        return;
    };
    cover(f, app, art);
    let mut y = art.bottom() + 1;
    if app.cfg.bars {
        let playing = app.now.state == PlayState::Playing;
        let fill = if playing { app.theme.of(app.theme.accent) } else { track_style(&app.theme) };
        sound_bars(f.buffer_mut(), app, Rect::new(art.x, art.bottom(), art.width, 1), fill);
        y += 1;
    }
    let shown = now_shown(app, &tr);
    let buf = f.buffer_mut();
    let bottom = r.bottom();
    let mut line = |y: u16, s: &str, st: Style| {
        if y < bottom {
            put(buf, r.x, y, &marquee(s, r.width, shown), right, st);
        }
    };
    line(y, &tr.title, t.bold(t.fg));
    line(y + 1, &tr.artist, t.of(t.fg));
    line(y + 2, &tr.album, t.dim());
    y += 4;
    if y + 1 >= bottom {
        return;
    }
    let playing = app.now.state == PlayState::Playing;
    let fill = if playing { t.of(t.accent) } else { t.dim() };
    bar(buf, r.x, y, r.width, frac(app, &tr), fill, track_style(&t));
    hit(app, span(r.x, right, y), Hit::Seek { x: r.x, w: r.width });
    let pos = app.position();
    put(buf, r.x, y + 1, &fmt_duration(pos), right, t.dim());
    if let Some(d) = tr.duration_ms {
        rput(buf, right, y + 1, &format!("-{}", fmt_duration(d.saturating_sub(pos))), t.dim());
    }
    y += 3;
    if y >= bottom {
        return;
    }
    let mut x = match app.now.state {
        PlayState::Loading => put(buf, r.x, y, &format!("{} ", app.spinner()), right, t.of(t.accent)),
        PlayState::Playing => put(buf, r.x, y, "▶ ", right, t.of(t.live)),
        _ => put(buf, r.x, y, "▮▮ ", right, t.dim()),
    };
    hit(app, span(r.x, x, y), Hit::PlayPause);
    x = put(buf, x, y, "● ", right, t.of(src_color(&t, tr.source)));
    put(buf, x, y, tr.source.name(), right.saturating_sub(8), t.dim());
    let vx = rput(buf, right, y, &format!("vol {}", app.volume), t.dim());
    hit(app, span(vx, right, y), Hit::Volume);
    if y + 1 < bottom {
        toggles(buf, app, r.x, right, y + 1, t.accent);
    }
    if y + 3 < bottom {
        next_line(buf, app, r.x, right, y + 3);
    }
}

/// "Next  Song · Artist", or where Spotify is playing from.
fn next_line(buf: &mut Buffer, app: &mut App, x: u16, right: u16, y: u16) {
    let t = app.theme;
    let (label, text) = if let Some(ctx) = &app.now.context {
        ("From", ctx.clone())
    } else if let Some(n) = app.queue.peek_next() {
        ("Next", format!("{} · {}", n.title, n.artist))
    } else {
        return;
    };
    let nx = put(buf, x, y, label, right, t.dim().add_modifier(Modifier::BOLD));
    let shown = app.shown_for(2, &text).filter(|_| app.now.state == PlayState::Playing);
    put(buf, nx + 2, y, &marquee(&text, right.saturating_sub(nx + 2), shown), right, t.dim());
}

/// Shuffle and repeat, only when on; their presence is the state.
fn toggles(buf: &mut Buffer, app: &App, x: u16, right: u16, y: u16, tone: Color) -> u16 {
    let t = &app.theme;
    let mut x = x;
    let mut first = true;
    let mut part = |g: &str, l: &str| {
        if !first {
            x += 3;
        }
        first = false;
        x = put(buf, x, y, g, right, t.of(tone));
        x = put(buf, x, y, &format!(" {l}"), right, t.dim());
    };
    if app.is_liked() {
        part("♥", "liked");
    }
    if app.queue.shuffle {
        part("⇄", "shuffle");
    }
    match app.queue.repeat {
        Repeat::Off => {}
        Repeat::All => part("↻", "repeat"),
        Repeat::One => part("↻", "repeat 1"),
    }
    x
}

fn indicators(buf: &mut Buffer, app: &App, x: u16, right: u16, y: u16) {
    toggles(buf, app, x, right, y, app.theme.accent);
    let vx = rput(buf, right, y, &format!("vol {}", app.volume), app.theme.dim());
    hit(app, span(vx, right, y), Hit::Volume);
}

/// The player under the list on narrow screens.
fn strip(f: &mut Frame, app: &mut App, r: Rect) {
    let t = app.theme;
    let right = r.right();
    let aw = ((r.height as f32) / app.cell_aspect()).round() as u16;
    let tx = r.x + aw + 3;
    let Some(tr) = playing_track(app) else {
        let buf = f.buffer_mut();
        put(buf, r.x, r.y + 1, "Nothing playing", right, t.bold(t.fg));
        let hint =
            if app.queue.tracks.is_empty() { "Pick a song and press enter." } else { "Press space to play the queue." };
        put(buf, r.x, r.y + 2, hint, right, t.dim());
        indicators(buf, app, r.x, right, r.y + 4);
        return;
    };
    cover(f, app, Rect::new(r.x, r.y, aw, r.height));
    let shown = now_shown(app, &tr);
    let buf = f.buffer_mut();
    let name = tr.source.name();
    let nx = rput(buf, right, r.y, name, t.dim());
    put(buf, nx - 2, r.y, "●", right, t.of(src_color(&t, tr.source)));
    put(buf, tx, r.y, &marquee(&tr.title, (nx - 3).saturating_sub(tx), shown), right, t.bold(t.fg));
    let sub = if tr.album.is_empty() { tr.artist.clone() } else { format!("{} · {}", tr.artist, tr.album) };
    put(buf, tx, r.y + 1, &marquee(&sub, right - tx, shown), right, t.dim());

    let y = r.y + 3;
    let playing = app.now.state == PlayState::Playing;
    let mut x = match app.now.state {
        PlayState::Loading => put(buf, tx, y, &format!("{} ", app.spinner()), right, t.of(t.accent)),
        PlayState::Playing => put(buf, tx, y, "▶  ", right, t.of(t.live)),
        _ => put(buf, tx, y, "▮▮ ", right, t.dim()),
    };
    hit(app, span(tx, x, y), Hit::PlayPause);
    let pos = fmt_duration(app.position());
    x = put(buf, x, y, &pos, right, t.dim()) + 1;
    let dur = tr.duration_ms.map(fmt_duration).unwrap_or_default();
    let bw = right.saturating_sub(x + width(&dur) + 1);
    let fill = if playing { t.of(t.accent) } else { t.dim() };
    bar(buf, x, y, bw, frac(app, &tr), fill, track_style(&t));
    hit(app, span(x, x + bw, y), Hit::Seek { x, w: bw });
    rput(buf, right, y, &dur, t.dim());

    let tw = {
        let mut probe = Buffer::empty(Rect::new(0, 0, r.width, 1));
        toggles(&mut probe, app, 0, r.width, 0, t.accent)
    };
    let vol = format!("vol {}", app.volume);
    let ix = right.saturating_sub(tw + width(&vol) + if tw > 0 { 3 } else { 0 });
    toggles(buf, app, ix, right, r.y + 4, t.accent);
    let vx = rput(buf, right, r.y + 4, &vol, t.dim());
    hit(app, span(vx, right, r.y + 4), Hit::Volume);
    next_line(buf, app, tx, ix.saturating_sub(3), r.y + 4);
}

/// Now playing, full screen. The cover lends the bar its colour.
fn full_view(f: &mut Frame, app: &mut App) {
    let area = f.area();
    let t = app.theme;
    let (w, h) = (area.width, area.height);
    let center_in = |buf: &mut Buffer, rw: u16, y: u16, s: &str, st: Style, shown: Option<std::time::Duration>| {
        let s = marquee(s, rw - 6, shown);
        put(buf, rw.saturating_sub(width(&s)) / 2, y, &s, rw, st);
    };
    let Some(tr) = playing_track(app) else {
        let buf = f.buffer_mut();
        center_in(buf, w, h / 2 - 1, "Nothing playing", t.bold(t.fg), None);
        center_in(buf, w, h / 2 + 1, "Press v to go back to your library.", t.dim(), None);
        return;
    };
    // With room, the lyrics take the right side and the player centres in what's left.
    let lyr_w = if app.cfg.lyrics && w >= LYRICS_MIN_W && h >= 16 { (w * 9 / 20).min(72) } else { 0 };
    let rw = w - lyr_w;
    let center = |buf: &mut Buffer, y: u16, s: &str, st: Style, shown: Option<std::time::Duration>| {
        center_in(buf, rw, y, s, st, shown)
    };
    if lyr_w > 0 {
        let pane = Rect::new(rw, 3, lyr_w - 4, h - 5);
        lyrics_pane(f.buffer_mut(), app, pane);
    }
    {
        let buf = f.buffer_mut();
        let nx = rput(buf, w - 3, 1, tr.source.name(), t.dim());
        put(buf, nx - 2, 1, "●", w, t.of(src_color(&t, tr.source)));
    }
    let aspect = app.cell_aspect();
    let bars_h = if app.cfg.bars { 3 } else { 0 };
    let mut ah = h.saturating_sub(11 + bars_h).max(4);
    let mut aw = (ah as f32 / aspect).round() as u16;
    if aw > rw - 24 {
        aw = rw - 24;
        ah = (aw as f32 * aspect).round() as u16;
    }
    let art = Rect::new((rw - aw) / 2, 1, aw, ah);
    cover(f, app, art);
    let tone = app.art_color.unwrap_or(t.accent);
    let playing = app.now.state == PlayState::Playing;
    if bars_h > 0 {
        let fill = if playing { t.of(tone) } else { track_style(&t) };
        sound_bars(f.buffer_mut(), app, Rect::new(art.x, art.bottom(), art.width, bars_h), fill);
    }

    let shown = now_shown(app, &tr);
    let buf = f.buffer_mut();
    let mut y = art.bottom() + 1 + bars_h;
    center(buf, y, &tr.title, t.bold(t.fg), shown);
    let sub = if tr.album.is_empty() { tr.artist.clone() } else { format!("{} · {}", tr.artist, tr.album) };
    center(buf, y + 1, &sub, t.dim(), shown);
    y += 3;
    let bw = (rw - 20).min(56);
    let bx = (rw - bw) / 2;
    let fill = if playing { t.of(tone) } else { t.dim() };
    bar(buf, bx, y, bw, frac(app, &tr), fill, track_style(&t));
    hit(app, span(bx, bx + bw, y), Hit::Seek { x: bx, w: bw });
    rput(buf, bx - 2, y, &fmt_duration(app.position()), t.dim());
    put(buf, bx + bw + 2, y, &tr.duration_ms.map(fmt_duration).unwrap_or_default(), w, t.dim());
    y += 2;
    if y < h - 2 {
        let tw = {
            let mut probe = Buffer::empty(Rect::new(0, 0, w, 1));
            toggles(&mut probe, app, 0, w, 0, tone)
        };
        let state = match app.now.state {
            PlayState::Loading => "Loading",
            PlayState::Paused => "Paused",
            _ => "",
        };
        let vol = format!("vol {}", app.volume);
        let gap = |n: u16| if n > 0 { 4 } else { 0 };
        let total = width(state) + gap(width(state)) + tw + gap(tw) + width(&vol);
        let mut x = rw.saturating_sub(total) / 2;
        if !state.is_empty() {
            x = put(buf, x, y, state, w, t.dim().add_modifier(Modifier::BOLD)) + 4;
        }
        if tw > 0 {
            x = toggles(buf, app, x, w, y, tone) + 4;
        }
        put(buf, x, y, &vol, w, t.dim());
    }
}

/// Below this width now playing has no room beside the cover for lyrics.
const LYRICS_MIN_W: u16 = 100;

/// How the lyrics move between lines: they glide up a row at a time, slowing as they arrive, and
/// the line that was sung steps down to plain before going dim. Kept between frames.
#[derive(Default)]
pub struct LyricMotion {
    /// The song these belong to; a new song starts still.
    id: String,
    /// The top row on screen, on its way to where the sung line wants it.
    top: Option<usize>,
    /// Rows moved in this glide, and when the last one moved.
    steps: u32,
    stepped_at: Option<Instant>,
    /// The sung line, and the one before it while it fades.
    line: Option<usize>,
    fading: Option<(usize, Instant)>,
}

/// A glide moves its first row at once (with the singer), then each next row a little later.
fn glide_gap(steps: u32) -> Duration {
    Duration::from_millis(50 + 25 * steps as u64)
}
/// Further than this, the lyrics jump: a seek, not the next line.
const GLIDE_MAX: usize = 6;
/// How long the line just sung stays plain before it goes dim.
const FADE: Duration = Duration::from_millis(200);

/// The song's words. Timed lyrics keep the sung line bold and in the upper middle; untimed ones
/// scroll along with the song.
fn lyrics_pane(buf: &mut Buffer, app: &mut App, r: Rect) {
    use crate::app::LyricsState;
    let t = app.theme;
    let right = r.right();
    let note = |buf: &mut Buffer, s: &str| {
        put(buf, r.x, r.y + r.height / 3, s, right, t.dim());
    };
    let (id, l) = match app.lyrics.as_ref() {
        None | Some((_, LyricsState::Loading)) => return note(buf, "Looking for lyrics…"),
        Some((_, LyricsState::None)) => return note(buf, "No lyrics for this song."),
        Some((_, LyricsState::Failed(e))) => return note(buf, &format!("No lyrics: {e}")),
        Some((id, LyricsState::Found(l))) => (id, l),
    };
    // Wrap each line to the pane, remembering which line every row came from.
    let rows: Vec<(usize, String)> = l
        .lines
        .iter()
        .enumerate()
        .flat_map(|(i, line)| wrap(&line.text, r.width).into_iter().map(move |row| (i, row)))
        .collect();
    let credit = l.by.as_ref().map(|by| format!("Lyrics by {by}"));
    let h = r.height.saturating_sub(if credit.is_some() { 2 } else { 0 }) as usize;
    let pos = app.position();
    let now = l.line_at(pos);
    let target = match now {
        Some(cur) => {
            let at = rows.iter().position(|(i, _)| *i == cur).unwrap_or(0);
            at.saturating_sub(h * 2 / 5)
        }
        None if l.synced => 0,
        None => {
            let dur = app.current_track().and_then(|tr| tr.duration_ms).unwrap_or(0);
            let frac = if dur > 0 { pos as f64 / dur as f64 } else { 0.0 };
            (rows.len().saturating_sub(h) as f64 * frac.clamp(0.0, 1.0)) as usize
        }
    };
    let target = target.min(rows.len().saturating_sub(h));
    // Draw again the moment the next line is due, so it lands with the singer.
    if app.now.state == PlayState::Playing
        && let Some(next) = l.lines.iter().filter_map(|x| x.at_ms).find(|at| *at > pos)
    {
        want_frame(Duration::from_millis(next - pos));
    }

    let motion = app.cfg.lyrics_motion;
    let m = &mut app.lyric_motion;
    if m.id != *id {
        *m = LyricMotion { id: id.clone(), ..Default::default() };
    }
    if now != m.line {
        // Only the next line fades the last one out; a seek changes at once.
        m.fading = match (m.line, now) {
            (Some(was), Some(cur)) if motion && cur == was + 1 => Some((was, Instant::now())),
            _ => None,
        };
        m.line = now;
    }
    let top = match m.top {
        Some(shown) if motion && shown != target && shown.abs_diff(target) <= GLIDE_MAX => {
            let since = m.stepped_at.map_or(Duration::MAX, |at| at.elapsed());
            let mut shown = shown;
            if m.steps == 0 || since >= glide_gap(m.steps) {
                shown = if target > shown { shown + 1 } else { shown - 1 };
                m.steps += 1;
                m.stepped_at = Some(Instant::now());
            }
            if shown != target {
                want_frame(glide_gap(m.steps).saturating_sub(m.stepped_at.map_or(Duration::ZERO, |at| at.elapsed())));
            }
            shown
        }
        _ => target,
    };
    if top == target {
        m.steps = 0;
    }
    m.top = Some(top);
    let fading = m.fading.and_then(|(line, at)| {
        let left = FADE.checked_sub(at.elapsed())?;
        want_frame(left);
        Some(line)
    });

    for (n, (i, text)) in rows.iter().skip(top).take(h).enumerate() {
        let style = match now {
            Some(cur) if *i == cur => t.bold(t.fg),
            _ if fading == Some(*i) => t.of(t.fg),
            Some(cur) if *i < cur => t.dim(),
            _ => t.of(t.fg),
        };
        put(buf, r.x, r.y + n as u16, text, right, style);
    }
    if let Some(c) = credit {
        put(buf, r.x, r.bottom() - 1, &trunc(&c, r.width), right, t.dim());
    }
}

/// Word-wrap to `n` columns. An empty line stays one empty row, a gap between verses.
fn wrap(s: &str, n: u16) -> Vec<String> {
    let mut rows = vec![String::new()];
    for word in s.split_whitespace() {
        let cur = rows.last_mut().unwrap();
        if !cur.is_empty() && width(cur) + 1 + width(word) > n {
            rows.push(word.to_string());
        } else {
            if !cur.is_empty() {
                cur.push(' ');
            }
            cur.push_str(word);
        }
    }
    rows.into_iter().map(|r| trunc(&r, n)).collect()
}

/// The tabs, the line under them, then the list.
fn library(buf: &mut Buffer, app: &mut App, x: u16, y: u16, w: u16, bottom: u16) -> Option<Position> {
    tabs(buf, app, x, y, w);
    let head_y = y + 2;
    let list_y = y + 4;
    let h = bottom.saturating_sub(list_y);
    list(buf, app, x, head_y, list_y, w, h)
}

fn tabs(buf: &mut Buffer, app: &App, x: u16, y: u16, w: u16) {
    let t = &app.theme;
    let cur = app.tab();
    // While Spotify runs a list the Queue tab shows Spotify's up-next.
    let queued = if app.now.context.is_some() { app.sp_upcoming.len() } else { app.queue.tracks.len() };
    let queue_n = (queued > 0).then(|| crate::app::thousands(queued));
    let labels = || -> Vec<(Tab, String, Option<String>)> {
        app.tabs
            .iter()
            .map(|tab| {
                let (label, count) = match tab {
                    Tab::Home => ("Home".to_string(), None),
                    Tab::Queue => ("Queue".to_string(), queue_n.clone()),
                    Tab::Search => ("Search".into(), None),
                    Tab::Settings => ("Settings".into(), None),
                    Tab::Source(s) => (s.name().into(), None),
                };
                (*tab, label, count)
            })
            .collect()
    };
    let size = |v: &[(Tab, String, Option<String>)], gap: u16| -> u16 {
        v.iter().map(|(_, l, c)| width(l) + c.as_ref().map(|c| width(c) + 1).unwrap_or(0) + gap).sum()
    };
    // Always the full service names: YouTube and YouTube Music are different things.
    let items = labels();
    let mut gap = 4;
    if size(&items, gap) > w {
        gap = 2;
    }
    let right = x + w;
    let mut cx = x;
    let mut span = None;
    for (tab, label, count) in items {
        let st = if tab == cur { t.bold(t.accent) } else { t.dim() };
        let start = cx;
        cx = put(buf, cx, y, &label, right, st);
        if tab == cur {
            span = Some((start, cx));
        }
        if let Some(c) = count {
            cx = put(buf, cx, y, &format!(" {c}"), right, t.dim());
        }
        hit(app, self::span(start, cx, y), Hit::Tab(tab));
        cx += gap;
    }
    // The chosen tab is underlined. The line takes the label's colour, the accent: an underline
    // colour of its own (SGR 58) reads as blinking text in Windows' console.
    let Some((l, r)) = span else { return };
    let (l, r) = (l.max(x), r.min(right));
    for col in l..r {
        if let Some(cell) = buf.cell_mut((col, y)) {
            cell.set_style(Style::default().add_modifier(Modifier::UNDERLINED));
        }
    }
}

fn count_of(app: &App, key: &PageKey) -> Option<(String, Style)> {
    let t = &app.theme;
    let p = app.pages.get(key)?;
    if p.loading && !p.loaded {
        Some((app.spinner().to_string(), t.of(t.accent)))
    } else if p.error.is_some() {
        Some(("!".into(), t.bold(t.warn)))
    } else if matches!(key, PageKey::Artist(..) | PageKey::Browse(_) | PageKey::Category(..)) {
        // A mix of songs, records and artists adds up to nothing useful.
        None
    } else if p.loaded {
        let n = p.rows.iter().filter(|r| matches!(r, Row::Track(_) | Row::Collection(_) | Row::Category(_))).count();
        Some((crate::app::thousands(n), t.dim()))
    } else {
        None
    }
}

/// The line under the tabs: the lists of a source, a breadcrumb, the search box.
fn heading(buf: &mut Buffer, app: &App, x: u16, y: u16, right: u16) -> Option<Position> {
    let t = &app.theme;
    let key = app.current_key().clone();
    if let Some(f) = app.find.as_ref().filter(|f| f.key == key) {
        let nx = put(buf, x, y, "Find ", right, t.bold(t.accent));
        let q = trunc(&f.query, right.saturating_sub(nx + 40));
        let end = put(buf, nx, y, &q, right, t.of(t.fg));
        let m = app.find_matches();
        let sel = app.page().map_or(0, |p| p.sel);
        let count = match m.iter().position(|&i| i == sel) {
            _ if f.query.trim().is_empty() => String::new(),
            None if m.is_empty() => "no match".into(),
            Some(i) => format!("{} of {}", crate::app::thousands(i + 1), crate::app::thousands(m.len())),
            None => format!("{} matches", crate::app::thousands(m.len())),
        };
        put(buf, end + 2, y, &count, right, t.dim());
        return Some(Position::new(end, y));
    }
    match app.tab() {
        Tab::Source(src) if app.stack.len() == 1 => {
            let mut cx = x;
            for k in library_keys(src) {
                let on = k == key;
                let start = cx;
                cx = put(buf, cx, y, list_label(&k), right, if on { t.bold(t.fg) } else { t.dim() });
                if let Some((c, st)) = count_of(app, &k) {
                    cx = put(buf, cx + 1, y, &c, right, st);
                }
                hit(app, span(start, cx, y), Hit::List(k));
                cx += 4;
            }
        }
        Tab::Home if app.stack.len() == 1 => {}
        _ if app.stack.len() > 1 => {
            let parent = match app.tab() {
                Tab::Home => "Home",
                Tab::Queue => "Queue",
                Tab::Search => "Search",
                Tab::Settings => "Settings",
                Tab::Source(_) => list_label(app.root_key()),
            };
            let mut cx = put(buf, x, y, parent, right, t.dim());
            cx = put(buf, cx, y, "  ›  ", right, t.dim());
            let title = app.page().map(|p| p.title.clone()).unwrap_or_default();
            cx = put(buf, cx, y, &trunc(&title, right.saturating_sub(cx + 16)), right, t.bold(t.fg));
            if let Some((c, st)) = count_of(app, &key) {
                put(buf, cx + 2, y, &c, right, st);
            }
        }
        Tab::Queue if app.now.context.is_some() => {
            let ctx = app.now.context.clone().unwrap_or_default();
            let cx = put(buf, x, y, &trunc(&ctx, right.saturating_sub(x + 40)), right, t.bold(t.fg));
            put(buf, cx, y, " · Spotify runs this list", right, t.dim());
        }
        Tab::Queue => {
            if !app.queue.tracks.is_empty() {
                let n = app.queue.tracks.len();
                let mins = (app.queue.total_ms() + 30_000) / 60_000;
                let cx = put(
                    buf,
                    x,
                    y,
                    &format!("{} {}", crate::app::thousands(n), if n == 1 { "song" } else { "songs" }),
                    right,
                    t.bold(t.fg),
                );
                put(buf, cx, y, &format!(" · {} min", crate::app::thousands(mins as usize)), right, t.dim());
            }
        }
        Tab::Search => {
            let nx = put(buf, x, y, "/", right, t.bold(t.accent));
            let q = trunc(&app.search.query, right.saturating_sub(nx + 24));
            let end = put(buf, nx + 1, y, &q, right, t.of(t.fg));
            if app.search.editing {
                hints(buf, right, y, &[("enter", "search"), ("esc", "done")], t);
                return Some(Position::new(end, y));
            }
            if app.search.query.is_empty() {
                put(buf, nx + 1, y, "Search YouTube Music and Spotify", right, t.dim());
            }
        }
        Tab::Settings => {
            let path = crate::config::config_path();
            let home = dirs::home_dir().unwrap_or_default();
            let shown = match path.strip_prefix(&home) {
                Ok(rel) => format!("~/{}", rel.display()),
                Err(_) => path.display().to_string(),
            };
            put(buf, x, y, &format!("Changes save to {shown}"), right, t.dim());
        }
        // A place's top, handled above.
        Tab::Home | Tab::Source(_) => {}
    }
    None
}

/// Returns where the text cursor goes when something is being typed.
fn list(buf: &mut Buffer, app: &mut App, x: u16, head_y: u16, y: u16, w: u16, h: u16) -> Option<Position> {
    let t = app.theme;
    let key = app.current_key().clone();
    let is_queue = key == PageKey::Queue;
    let is_search = key == PageKey::Search;
    let spinner = app.spinner();
    let right = x + w;
    let cursor = heading(buf, app, x, head_y, right);

    if key == PageKey::Settings {
        return settings_pane(buf, app, x, y, w, h).or(cursor);
    }
    if is_search && app.search.query.is_empty() && app.search.seq == 0 {
        let hint = if app.search.editing {
            "Type and press enter. Results from both services show up here."
        } else {
            "Press / or enter to search both services."
        };
        put(buf, x + 3, y, hint, right, t.dim());
        return cursor;
    }

    app.list_h = h as usize;
    let playing_id = playing_track(app).map(|t| t.id);
    let queue_cur = app.queue.current.filter(|_| app.now.state != PlayState::Idle && app.now.context.is_none());
    // The selected row scrolls once you rest on it; moving starts it over.
    let sel = app.pages.get(&key).map(|p| p.sel);
    let sel_shown = app.shown_for(1, &(&key, sel));
    let Some(page) = app.pages.get_mut(&key) else { return cursor };

    if let Some(err) = &page.error {
        let cy = y + h / 3;
        let lines: Vec<Vec<(String, Style)>> = match &err.command {
            Some(cmd) => vec![
                vec![(err.title.clone(), t.bold(t.fg))],
                vec![],
                vec![
                    ("Connect it in ".into(), t.dim()),
                    ("Settings".into(), t.bold(t.accent)),
                    (", or run ".into(), t.dim()),
                    (cmd.clone(), t.of(t.accent)),
                ],
                vec![
                    ("in a terminal and press ".into(), t.dim()),
                    ("R".into(), t.bold(t.accent)),
                    (" here.".into(), t.dim()),
                ],
            ],
            None => vec![
                vec![(trunc(&err.title, w - 4), t.bold(t.fg))],
                vec![],
                vec![("Press ".into(), t.dim()), ("R".into(), t.bold(t.accent)), (" to try again.".into(), t.dim())],
            ],
        };
        for (i, line) in lines.iter().enumerate() {
            let total: u16 = line.iter().map(|(s, _)| width(s)).sum();
            let mut xx = x + w.saturating_sub(total) / 2;
            for (s, st) in line {
                xx = put(buf, xx, cy + i as u16, s, right, *st);
            }
        }
        return cursor;
    }

    if page.rows.is_empty() {
        if page.loading {
            let what = if is_search { "Searching" } else { "Loading" };
            put(buf, x + 3, y, &format!("{spinner} {what}"), right, t.dim());
        } else if is_queue {
            let cy = y + h / 3;
            let a = "The queue is empty.";
            let b = "Press enter on a song to play it, or a to add it.";
            put(buf, x + w.saturating_sub(width(a)) / 2, cy, a, right, t.bold(t.fg));
            put(buf, x + w.saturating_sub(width(b)) / 2, cy + 2, b, right, t.dim());
        } else if page.loaded {
            put(buf, x + 3, y, "Nothing here yet.", right, t.dim());
        }
        return cursor;
    }

    // Keep the selection on screen with a little context around it.
    let rows_h = h as usize;
    if page.sel < page.offset {
        page.offset = page.sel.saturating_sub(1).min(page.sel);
    } else if page.sel >= page.offset + rows_h {
        page.offset = page.sel + 1 - rows_h;
    }
    if page.sel == page.rows.iter().position(Row::selectable).unwrap_or(0) {
        page.offset = 0;
    }
    page.offset = page.offset.min(page.rows.len().saturating_sub(rows_h));

    // Where you are in a long list, on the heading line.
    if page.rows.len() > rows_h && !(is_search && app.search.editing) {
        let n = page.rows.iter().filter(|r| r.selectable()).count();
        let at = page.rows[..=page.sel.min(page.rows.len() - 1)].iter().filter(|r| r.selectable()).count();
        let s = format!("{} of {}", crate::app::thousands(at), crate::app::thousands(n));
        // Only where the heading left room for it, two columns clear of the list names.
        let from = right.saturating_sub(width(&s) + 2);
        if (from..right).all(|cx| buf.cell((cx, head_y)).is_none_or(|c| c.symbol() == " ")) {
            rput(buf, right, head_y, &s, t.dim());
        }
    }

    let cols = Cols::new(w, w >= 90, is_queue || is_search);
    for (i, row) in page.rows.iter().enumerate().skip(page.offset).take(rows_h) {
        let yy = y + (i - page.offset) as u16;
        let hot = i == page.sel && row.selectable();
        if row.selectable() {
            app.hits.borrow_mut().push((span(x, right, yy), Hit::Row(i)));
        }
        if hot {
            put(buf, x, yy, "▌", right, t.of(t.accent));
        }
        match row {
            Row::Header(text) => {
                put(buf, x + 3, yy, text, right, t.dim().add_modifier(Modifier::BOLD));
                // Rows of the kind the heading is about: songs, not the list of all of them after.
                let run = || page.rows[i + 1..].iter().take_while(|r| r.selectable());
                let kind = run().next().map(std::mem::discriminant);
                let n = run().filter(|r| Some(std::mem::discriminant(*r)) == kind).count();
                rput(buf, right, yy, &n.to_string(), t.dim());
            }
            Row::Note(text) => {
                put(buf, x + 3, yy, &trunc(text, w - 3), right, t.dim());
            }
            Row::Track(tr) => {
                let play = if is_queue { queue_cur == Some(i) } else { playing_id.as_deref() == Some(&tr.id) };
                let dead = app.dead.contains(&tr.id);
                track_row(buf, &t, &cols, x, yy, tr, hot.then_some(sel_shown), play, dead);
            }
            Row::Collection(c) => {
                let (tst, sst) = if hot { (t.bold(t.accent), t.of(t.accent)) } else { (t.of(t.fg), t.dim()) };
                let (second, third) = match &c.artist {
                    Some(a) if !a.is_empty() => (a.clone(), c.subtitle.clone()),
                    _ => (c.subtitle.clone(), String::new()),
                };
                cols.draw(
                    buf,
                    &t,
                    x,
                    yy,
                    &c.title,
                    &second,
                    &third,
                    "",
                    Some(c.source),
                    tst,
                    sst,
                    if hot { sel_shown } else { None },
                );
            }
            Row::Artist(a) => {
                let (tst, sst) = if hot { (t.bold(t.accent), t.of(t.accent)) } else { (t.of(t.fg), t.dim()) };
                let shown = if hot { sel_shown } else { None };
                cols.draw(buf, &t, x, yy, &a.name, "Artist", "", "", Some(a.source), tst, sst, shown);
            }
            Row::Category(c) => {
                let (tst, sst) = if hot { (t.bold(t.accent), t.of(t.accent)) } else { (t.of(t.fg), t.dim()) };
                let shown = if hot { sel_shown } else { None };
                cols.draw(buf, &t, x, yy, &c.title, "", "", "", Some(c.source), tst, sst, shown);
            }
            Row::PlayContext(c) => {
                let st = if hot { t.bold(t.accent) } else { t.of(t.fg) };
                let nx = put(buf, x + 3, yy, "▶ ", right, t.of(if hot { t.accent } else { t.live }));
                let label = if page.rows.iter().any(|r| matches!(r, Row::Track(_))) {
                    "Play all".to_string()
                } else {
                    format!("Play {} on Spotify", c.title)
                };
                put(buf, nx, yy, &trunc(&label, right - nx), right, st);
            }
        }
    }
    if page.loading {
        let ly = (y + h).saturating_sub(1).min(y + page.rows.len() as u16);
        put(buf, x + 3, ly, &format!("{spinner} Loading more"), right, t.dim());
    }
    cursor
}

struct Cols {
    w: u16,
    tw: u16,
    aw: u16,
    bw: u16,
    album: bool,
    source: bool,
}

impl Cols {
    fn new(w: u16, album: bool, source: bool) -> Self {
        let (time_w, src_w, marker_w) = (5u16, if source { 2 } else { 0 }, 3u16);
        let gaps = 3 * (if album { 3 } else { 2 }) + if source { 2 } else { 0 };
        let flex = w.saturating_sub(marker_w + time_w + src_w + gaps);
        let (tw, aw, bw) = if album {
            let tw = flex * 42 / 100;
            let aw = flex * 30 / 100;
            (tw, aw, flex - tw - aw)
        } else {
            let tw = flex * 56 / 100;
            (tw, flex - tw, 0)
        };
        Self { w, tw, aw, bw, album, source }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw(
        &self,
        buf: &mut Buffer,
        t: &Theme,
        x: u16,
        y: u16,
        title: &str,
        artist: &str,
        album: &str,
        time: &str,
        src: Option<Source>,
        tst: Style,
        sst: Style,
        shown: Option<std::time::Duration>,
    ) {
        let right = x + self.w;
        let mut cx = x + 3;
        if self.source {
            if let Some(s) = src {
                put(buf, cx, y, "●", right, t.of(src_color(t, s)));
            }
            cx += 3;
        }
        put(buf, cx, y, &marquee(title, self.tw, shown), right, tst);
        cx += self.tw + 3;
        put(buf, cx, y, &marquee(artist, self.aw, shown), right, sst);
        cx += self.aw + 3;
        if self.album {
            put(buf, cx, y, &marquee(album, self.bw, shown), right, sst);
        }
        rput(buf, right, y, time, sst);
    }
}

#[allow(clippy::too_many_arguments)]
/// `hot` is the selected row, with its scroll clock.
fn track_row(
    buf: &mut Buffer,
    t: &Theme,
    cols: &Cols,
    x: u16,
    y: u16,
    tr: &Track,
    hot: Option<Option<std::time::Duration>>,
    play: bool,
    dead: bool,
) {
    let shown = hot.flatten();
    let hot = hot.is_some();
    if play {
        put(buf, x + 1, y, "♪", x + cols.w, t.of(t.live));
    }
    let (tst, sst) = if hot {
        (t.bold(t.accent), t.of(t.accent))
    } else if play {
        (t.bold(t.live), t.dim())
    } else if dead {
        (t.dim().add_modifier(Modifier::ITALIC), t.dim().add_modifier(Modifier::ITALIC))
    } else {
        (t.of(t.fg), t.dim())
    };
    let time = tr.duration_ms.map(fmt_duration).unwrap_or_default();
    cols.draw(buf, t, x, y, &tr.title, &tr.artist, &tr.album, &time, Some(tr.source), tst, sst, shown);
}

/// The only box left: a modal over everything else.
fn help(buf: &mut Buffer, r: Rect, t: &Theme) {
    pane(buf, r, t, Some("Keys"), None, false);
    let left: &[(&str, Option<&str>)] = &[
        ("PLAYBACK", None),
        ("space", Some("play / pause")),
        ("n  p", Some("next / previous")),
        (",  .", Some("back / ahead 5s")),
        ("-  =", Some("volume")),
        ("s", Some("shuffle")),
        ("r", Some("repeat")),
        ("f", Some("like the song")),
        ("v", Some("now playing")),
        ("b", Some("bars on / off")),
        ("l", Some("lyrics on / off in v")),
        ("q", Some("quit")),
    ];
    let rightc: &[(&str, Option<&str>)] = &[
        ("BROWSE", None),
        ("1–9", Some("go to a tab")),
        ("← →", Some("tabs and lists")),
        ("j  k", Some("move (or ↑ ↓)")),
        ("g  G", Some("top / bottom")),
        ("enter", Some("play / open")),
        ("esc", Some("back")),
        ("/", Some("search")),
        ("ctrl f", Some("find in this list")),
        ("a", Some("add to queue")),
        ("d", Some("remove")),
        ("J  K", Some("move in the queue")),
        ("c", Some("play on a device")),
        ("y", Some("copy the link")),
        ("m", Some("artist, radio, playlist")),
        ("R", Some("reload")),
    ];
    let end = r.right() - 1;
    for (col, items) in [(r.x + 3, left), (r.x + 32, rightc)] {
        for (y, (k, l)) in (r.y + 2..).zip(items.iter()) {
            if y >= r.bottom() - 1 {
                break;
            }
            match l {
                None => {
                    put(buf, col, y, k, end, t.dim().add_modifier(Modifier::BOLD));
                }
                Some(l) if !k.is_empty() => {
                    // "n  p" is two keys; each shows as bound.
                    let k: Vec<String> = k.split("  ").map(crate::keys::shown).collect();
                    put(buf, col, y, &k.join("  "), end, t.bold(t.accent));
                    put(buf, col + 7, y, l, end, t.of(t.fg));
                }
                _ => {}
            }
        }
    }
    hints(buf, r.right() - 3, r.bottom() - 2, &[("?", "close")], t);
}

fn status_line(buf: &mut Buffer, app: &App, r: Rect) {
    let t = &app.theme;
    let key = app.current_key();
    let page = app.page();
    // Esc only does something inside a place; at a place's top, ← → is the way out.
    let deep = app.stack.len() > 1;
    let song = matches!(page.and_then(|p| p.selected()), Some(Row::Track(_)));
    let keys: &[(&str, &str)] = if app.help {
        &[("?", "close"), ("q", "quit")]
    } else if app.find.is_some() {
        &[("↑ ↓", "next match"), ("enter", "keep"), ("esc", "back")]
    } else if let Some(m) = &app.menu {
        match &m.picker {
            None => &[("enter", "go"), ("esc", "close")],
            Some(p) if p.naming.is_some() => &[("enter", "make it"), ("esc", "back")],
            Some(_) => &[("enter", "add"), ("esc", "back")],
        }
    } else if app.guide.is_some() && app.settings.edit.is_none() {
        if app.setup_done() {
            &[("enter", "start listening"), ("esc", "close")]
        } else {
            &[("↑ ↓", "move"), ("esc", "later")]
        }
    } else if app.full {
        &[
            ("v", "library"),
            ("space", if app.now.state == PlayState::Playing { "pause" } else { "play" }),
            ("f", if app.is_liked() { "unlike" } else { "like" }),
            ("l", "lyrics"),
            ("b", "bars"),
            ("m", "more"),
            ("?", "keys"),
        ]
    } else if app.search.editing {
        &[("enter", "search"), ("esc", "done"), ("?", "keys")]
    } else if app.settings.edit.is_some() {
        &[("enter", "save"), ("esc", "cancel")]
    } else if *key == PageKey::Settings {
        let items = settings::items();
        let on_choice = items.get(app.settings.sel).is_some_and(|i| app.arrows_change(*i));
        if on_choice {
            &[("← →", "change"), ("?", "keys")]
        } else {
            &[("enter", "change"), ("← →", "tabs"), ("?", "keys")]
        }
    } else if page.is_some_and(|p| p.error.is_some()) {
        &[("R", "retry"), ("← →", "tabs"), ("?", "keys")]
    } else if *key == PageKey::Queue && app.now.context.is_some() {
        &[("enter", "play from here"), ("← →", "tabs"), ("v", "now playing"), ("?", "keys")]
    } else if *key == PageKey::Queue && song {
        &[("enter", "play"), ("d", "remove"), ("m", "more"), ("← →", "tabs"), ("v", "now playing"), ("?", "keys")]
    } else if *key == PageKey::Queue {
        &[("enter", "play"), ("d", "remove"), ("← →", "tabs"), ("v", "now playing"), ("?", "keys")]
    } else if *key == PageKey::Search && song {
        &[("enter", "play"), ("a", "queue"), ("m", "more"), ("/", "new search"), ("?", "keys")]
    } else if *key == PageKey::Search {
        &[("enter", "play"), ("a", "queue"), ("/", "new search"), ("?", "keys")]
    } else if matches!(page.and_then(|p| p.selected()), Some(Row::Collection(_))) {
        &[("enter", "open"), ("a", "queue"), ("← →", "tabs"), ("?", "keys")]
    } else if !deep && matches!(page.and_then(|p| p.selected()), Some(Row::Category(_))) {
        &[("enter", "open"), ("← →", "tabs"), ("?", "keys")]
    } else if matches!(page.and_then(|p| p.selected()), Some(Row::Artist(_) | Row::Category(_))) {
        &[("enter", "open"), ("esc", "back"), ("?", "keys")]
    } else if page.is_none_or(|p| p.selected().is_none()) {
        if deep {
            &[("esc", "back"), ("← →", "tabs"), ("?", "keys")]
        } else {
            &[("← →", "tabs"), ("/", "search"), ("?", "keys")]
        }
    } else if !deep {
        &[("enter", "play"), ("a", "queue"), ("m", "more"), ("← →", "tabs"), ("/", "search"), ("?", "keys")]
    } else {
        &[("enter", "play"), ("a", "queue"), ("m", "more"), ("esc", "back"), ("?", "keys")]
    };
    let right = r.right();
    let hint_x = hints(buf, right, r.y, keys, t);

    let Some(st) = &app.status else {
        put(buf, r.x, r.y, "hum", hint_x, t.dim().add_modifier(Modifier::BOLD));
        return;
    };
    let (icon, color) = match st.kind {
        Kind::Info => ("", t.secondary),
        Kind::Ok => ("✓ ", t.ok),
        Kind::Warn => ("! ", t.warn),
        Kind::Error => ("✗ ", t.error),
    };
    let limit = hint_x.saturating_sub(3);
    let mut x = r.x;
    if !icon.is_empty() {
        x = put(buf, x, r.y, icon, limit, t.bold(color));
    }
    // Backticked words are commands to run; draw them in the accent.
    let body = if st.kind == Kind::Info { t.dim() } else { t.of(t.fg) };
    let text = trunc(&st.text, limit.saturating_sub(x));
    for (i, part) in text.split('`').enumerate() {
        x = put(buf, x, r.y, part, limit, if i % 2 == 1 { t.of(t.accent) } else { body });
    }
}

/// The setup screen: each service's steps, what the selected one does, and the way out.
fn guide_view(buf: &mut Buffer, app: &mut App, area: Rect) -> Option<Position> {
    use crate::guide::{STEPS, Step};
    let t = app.theme;
    let cw = area.width.saturating_sub(8).min(84);
    let x = (area.width - cw) / 2;
    let right = x + cw;
    put(buf, x + 3, 1, "Set up hum", right, t.bold(t.fg));
    let left = match app.steps_left() {
        _ if !app.cfg.youtube.enabled && !app.cfg.spotify.enabled => "Pick a service to use".to_string(),
        0 => "✓ All set".to_string(),
        1 => "1 step left".to_string(),
        n => format!("{n} steps left"),
    };
    put(buf, x + 3, 2, &left, right, t.dim());

    let sel = app.guide.as_ref().map_or(0, |g| g.sel);
    let views: Vec<settings::View> = STEPS.iter().map(|s| app.step_view(*s)).collect();
    let label_x = x + 3;
    let value_x = label_x + views.iter().map(|v| width(v.label)).max().unwrap_or(10) + 2;
    let spinner = app.spinner();
    let editing = app.settings.edit.clone();
    let done = app.setup_done();
    let mut cursor = None;
    let mut y = 4;
    for (i, step) in STEPS.iter().enumerate() {
        let src = step.source();
        if i == 0 || src != STEPS[i - 1].source() {
            if i > 0 {
                y += 1;
            }
            put(buf, x + 1, y, "●", right, t.of(src_color(&t, src)));
            put(buf, x + 3, y, &src.name().to_uppercase(), right, t.dim().add_modifier(Modifier::BOLD));
            y += 1;
        }
        let hot = i == sel && !done;
        if hot {
            put(buf, x, y, "▌", right, t.of(t.accent));
        }
        let typing = editing
            .as_ref()
            .filter(|(item, _)| *item == settings::Item::ApiKey && *step == Step::ApiKey)
            .map(|(_, text)| text.as_str());
        let row = RowAt { label_x, value_x, y, right, hot, arrows: false, typing };
        if let Some(c) = setting_row(buf, &t, spinner, &views[i], row) {
            cursor = Some(c);
        }
        y += 1;
    }

    y += 1;
    if let Some(help) = app.step_help(STEPS[sel.min(STEPS.len() - 1)]) {
        // Backticked words are commands; the accent carries across a wrapped line.
        let mut command = false;
        for (i, line) in wrap(&help, cw.saturating_sub(3)).iter().take(4).enumerate() {
            let mut lx = label_x;
            for (j, part) in line.split('`').enumerate() {
                if j > 0 {
                    command = !command;
                }
                lx = put(buf, lx, y + i as u16, part, right, if command { t.of(t.accent) } else { t.dim() });
            }
        }
    }
    cursor
}

/// Where a Settings row goes and what state it's in.
struct RowAt<'a> {
    label_x: u16,
    value_x: u16,
    y: u16,
    right: u16,
    /// Selected.
    hot: bool,
    /// ← → change the value.
    arrows: bool,
    /// Being typed into, with what's typed so far.
    typing: Option<&'a str>,
}

/// One row of Settings or the setup screen: the label, then the value with its mark, and the
/// hint for what a key does when selected. Returns the cursor while the row is typed into.
fn setting_row(buf: &mut Buffer, t: &Theme, spinner: char, v: &settings::View, r: RowAt) -> Option<Position> {
    let RowAt { label_x, value_x, y: yy, right, hot, arrows, typing } = r;
    let lstyle = if hot {
        t.bold(t.accent)
    } else if v.tone == Tone::Dim && v.action.is_none() && !v.choice {
        t.dim()
    } else {
        t.of(t.fg)
    };
    put(buf, label_x, yy, v.label, value_x - 1, lstyle);

    if let Some(text) = typing {
        let shown = if v.secret { "•".repeat(text.chars().count().min(32)) } else { text.to_string() };
        let room = right.saturating_sub(value_x + 2);
        let shown = if width(&shown) > room {
            // Keep the end in view while typing.
            let skip = shown.chars().count().saturating_sub(room as usize);
            shown.chars().skip(skip).collect()
        } else {
            shown
        };
        let end = put(buf, value_x, yy, &shown, right, t.of(t.fg));
        return Some(Position::new(end, yy));
    }

    let hint_x = if hot {
        match (arrows, v.action) {
            (true, _) => hints(buf, right - 1, yy, &[("← →", "change")], t),
            (false, Some(a)) => hints(buf, right - 1, yy, &[("enter", a)], t),
            _ => right,
        }
    } else {
        right
    };
    let limit = hint_x.saturating_sub(2);
    let mut vx = value_x;
    let (icon, color) = match v.tone {
        Tone::Ok => ("✓ ", t.ok),
        Tone::Warn => ("! ", t.warn),
        Tone::Error => ("✗ ", t.error),
        _ => ("", t.fg),
    };
    if v.tone == Tone::Busy {
        vx = put(buf, vx, yy, &format!("{spinner} "), limit, t.of(t.accent));
    } else if !icon.is_empty() {
        vx = put(buf, vx, yy, icon, limit, t.bold(color));
    }
    let vstyle = match v.tone {
        Tone::Dim | Tone::Busy => t.dim(),
        _ if hot => t.of(t.accent),
        _ => t.of(t.fg),
    };
    if v.choice && hot {
        vx = put(buf, vx, yy, "‹ ", limit, t.of(t.accent));
        vx = put(buf, vx, yy, &trunc(&v.value, limit.saturating_sub(vx + 2)), limit, vstyle);
        put(buf, vx, yy, " ›", limit, t.of(t.accent));
    } else {
        put(buf, vx, yy, &trunc(&v.value, limit.saturating_sub(vx)), limit, vstyle);
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn settings_pane(buf: &mut Buffer, app: &mut App, x: u16, y: u16, w: u16, h: u16) -> Option<Position> {
    let focused = true;
    let t = app.theme;
    let right = x + w;
    let items = settings::items();
    let sel_item = items[app.settings.sel.min(items.len() - 1)];
    let editing = app.settings.edit.clone();
    let spinner = app.spinner();

    let rows_h = h as usize;
    let sel_line = settings::LINES.iter().position(|l| matches!(l, Line::Item(i) if *i == sel_item)).unwrap_or(0);
    let s = &mut app.settings;
    if sel_line < s.offset + 1 {
        // Show the section header above the first row of a section.
        s.offset = sel_line.saturating_sub(if sel_line > 0 { 1 } else { 0 });
        if sel_line > 0 && matches!(settings::LINES[sel_line - 1], Line::Header(..)) {
            s.offset = sel_line - 1;
        } else {
            s.offset = s.offset.min(sel_line);
        }
    }
    if sel_line >= s.offset + rows_h {
        s.offset = sel_line + 1 - rows_h;
    }
    let offset = s.offset;

    let label_x = x + 3;
    // Values line up two columns after the longest label.
    let longest = crate::settings::items().iter().map(|i| app.setting_view(*i).label.width()).max().unwrap_or(20);
    let value_x = label_x + longest as u16 + 2;
    let mut cursor = None;
    for (i, line) in settings::LINES.iter().enumerate().skip(offset).take(rows_h) {
        let yy = y + (i - offset) as u16;
        match line {
            Line::Gap => {}
            Line::Header(text, src) => {
                if let Some(src) = src {
                    put(buf, x + 1, yy, "●", right, t.of(src_color(&t, *src)));
                }
                put(buf, x + 3, yy, text, right, t.dim().add_modifier(Modifier::BOLD));
            }
            Line::Item(item) => {
                let v = app.setting_view(*item);
                let sel = *item == sel_item;
                if let Some(n) = items.iter().position(|i| i == item) {
                    hit(app, span(x, right, yy), Hit::Setting(n));
                }
                let hot = sel && focused;
                if sel {
                    put(buf, x, yy, "▌", right, t.of(if focused { t.accent } else { t.chrome }));
                }
                let typing = editing.as_ref().filter(|(e, _)| e == item).map(|(_, text)| text.as_str());
                let arrows = app.arrows_change(*item);
                let row = RowAt { label_x, value_x, y: yy, right, hot, arrows, typing };
                if let Some(c) = setting_row(buf, &t, spinner, &v, row) {
                    cursor = Some(c);
                }
            }
        }
    }

    cursor
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn scrolling_eases_into_its_stop() {
        // The time each cell is reached across a lap of 30 cells.
        let at = |cell: f32| {
            let mut t = 0.0;
            while lap_pos(t, 30.0) < cell {
                t += 0.001;
            }
            t
        };
        let mid = at(15.0) - at(14.0);
        let last = at(30.0) - at(29.0);
        assert!((mid - 1.0 / SCROLL_SPEED).abs() < 0.01, "{mid}");
        assert!(last > mid * 2.0, "the last step is slower: {last} vs {mid}");
    }

    #[test]
    fn short_text_never_scrolls() {
        assert_eq!(marquee("Re-Plica", 20, Some(Duration::from_secs(9))), "Re-Plica");
    }

    #[test]
    fn long_text_rests_then_scrolls_at_full_width() {
        let s = "A Turtle's Heart - Key Ingredient";
        assert_eq!(marquee(s, 12, Some(Duration::from_millis(500))), trunc(s, 12));
        assert_eq!(marquee(s, 12, None), trunc(s, 12));
        for ms in (2_000..9_000).step_by(37) {
            let out = marquee(s, 12, Some(Duration::from_millis(ms)));
            assert_eq!(UnicodeWidthStr::width(out.as_str()), 12, "{out:?} at {ms}");
        }
        // A quarter second in it's still getting going; a second in it runs.
        assert_eq!(marquee(s, 12, Some(Duration::from_millis(2_250))), trunc(s, 12));
        assert_eq!(marquee(s, 12, Some(Duration::from_millis(3_000))), "tle's Heart ");
    }

    #[test]
    fn lyrics_wrap_at_words() {
        assert_eq!(wrap("hum it if you know it", 10), ["hum it if", "you know", "it"]);
        assert_eq!(wrap("", 10), [""]);
    }

    #[test]
    fn wide_characters_cut_at_an_edge_become_spaces() {
        let s = "ミセカイ ミセカイ ミセカイ";
        for ms in (2_000..8_000).step_by(29) {
            let out = marquee(s, 9, Some(Duration::from_millis(ms)));
            assert_eq!(UnicodeWidthStr::width(out.as_str()), 9, "{out:?} at {ms}");
        }
    }
}
