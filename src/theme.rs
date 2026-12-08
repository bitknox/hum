//! Colour roles from the design system. Every role is an ANSI palette slot, so
//! hum follows the terminal's theme; nothing here ever paints a background.

use ratatui::style::{Color, Modifier, Style};
use std::collections::HashMap;
use std::time::{Duration, Instant};

#[derive(Clone, Copy)]
pub struct Theme {
    pub light: bool,
    pub fg: Color,
    pub secondary: Color,
    pub chrome: Color,
    pub accent: Color,
    pub live: Color,
    pub youtube: Color,
    pub spotify: Color,
    pub ok: Color,
    pub warn: Color,
    pub error: Color,
}

impl Theme {
    pub fn new(light: bool, overrides: &HashMap<String, toml::Value>) -> Self {
        let mut t = Theme {
            light,
            fg: Color::Reset,
            // ANSI 7 is near-white on dark themes and near-background on light ones.
            secondary: if light { Color::DarkGray } else { Color::Gray },
            chrome: Color::DarkGray,
            accent: Color::Blue,
            live: Color::Cyan,
            youtube: Color::Red,
            spotify: Color::Green,
            ok: if light { Color::LightGreen } else { Color::Green },
            warn: Color::Yellow,
            error: Color::LightRed,
        };
        for (role, value) in overrides {
            let Some(c) = parse_color(value) else { continue };
            match role.as_str() {
                "accent" => t.accent = c,
                "live" => t.live = c,
                "secondary" => t.secondary = c,
                "chrome" => t.chrome = c,
                "youtube" | "source-youtube" => t.youtube = c,
                "spotify" | "source-spotify" => t.spotify = c,
                "ok" => t.ok = c,
                "warn" => t.warn = c,
                "error" => t.error = c,
                _ => {}
            }
        }
        t
    }

    pub fn of(&self, c: Color) -> Style {
        Style::new().fg(c)
    }
    pub fn bold(&self, c: Color) -> Style {
        Style::new().fg(c).add_modifier(Modifier::BOLD)
    }
    /// The terminal's own foreground, faint. For everything second-order.
    pub fn dim(&self) -> Style {
        Style::new().fg(Color::Reset).add_modifier(Modifier::DIM)
    }
}

fn parse_color(v: &toml::Value) -> Option<Color> {
    match v {
        toml::Value::Integer(n) if (0..=255).contains(n) => Some(Color::Indexed(*n as u8)),
        toml::Value::String(s) => {
            let hex = s.trim().trim_start_matches('#');
            if hex.len() != 6 {
                return None;
            }
            let n = u32::from_str_radix(hex, 16).ok()?;
            Some(Color::Rgb((n >> 16) as u8, (n >> 8) as u8, n as u8))
        }
        _ => None,
    }
}

/// Ask the terminal for its background colour (OSC 11) and say whether it is
/// light. Raw mode must be on. `None` when the terminal doesn't answer.
pub fn background_is_light() -> Option<bool> {
    use std::io::Write;
    let mut out = std::io::stdout();
    out.write_all(b"\x1b]11;?\x1b\\").ok()?;
    out.flush().ok()?;

    let mut buf = Vec::new();
    let deadline = Instant::now() + Duration::from_millis(200);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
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
        if buf.ends_with(b"\x07") || buf.ends_with(b"\x1b\\") {
            break;
        }
    }

    let text = String::from_utf8_lossy(&buf);
    let rgb = text.split("rgb:").nth(1)?;
    let channels: Vec<f64> = rgb
        .split(['/', '\x07', '\x1b'])
        .take(3)
        .map(|p| {
            let p = &p[..p.len().min(4)];
            let max = (1u32 << (4 * p.len() as u32)) - 1;
            u32::from_str_radix(p, 16).map(|v| v as f64 / max as f64)
        })
        .collect::<Result<_, _>>()
        .ok()?;
    if channels.len() < 3 {
        return None;
    }
    let luminance = 0.2126 * channels[0] + 0.7152 * channels[1] + 0.0722 * channels[2];
    Some(luminance > 0.5)
}
