//! The sound bars. hum listens to what the computer plays (see `platform::listen`), splits the
//! last few dozen milliseconds into frequency bands and eases each bar toward its band: up fast,
//! down slowly, flat when nothing plays.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::platform::Listening;

/// Samples per analysis, about 43 ms at 48 kHz.
const WINDOW: usize = 2048;
const LOW_HZ: f32 = 50.0;
const HIGH_HZ: f32 = 12_000.0;
/// Stop listening after this long paused.
const IDLE: Duration = Duration::from_secs(15);
/// How long only silence may arrive while playing before hum says the bars hear nothing.
const DEAF: Duration = Duration::from_secs(5);

struct Heard {
    samples: VecDeque<f32>,
    rate: u32,
    at: Option<Instant>,
    sound_at: Option<Instant>,
}

pub struct Bars {
    heard: Arc<Mutex<Heard>>,
    listening: Option<Listening>,
    since: Option<Instant>,
    failed: bool,
    told_deaf: bool,
    paused_at: Option<Instant>,
    drawn_at: Option<Instant>,
    levels: Vec<f32>,
    peak: f32,
    stepped_at: Option<Instant>,
    /// Fixed levels for snapshots and demos.
    pub demo: Option<Vec<f32>>,
}

impl Default for Bars {
    fn default() -> Self {
        Self::new()
    }
}

impl Bars {
    pub fn new() -> Self {
        Self {
            heard: Arc::new(Mutex::new(Heard { samples: VecDeque::new(), rate: 48_000, at: None, sound_at: None })),
            listening: None,
            since: None,
            failed: false,
            told_deaf: false,
            paused_at: None,
            drawn_at: None,
            levels: Vec::new(),
            peak: 0.0,
            stepped_at: None,
            demo: None,
        }
    }

    /// Listen while the bars are on, on screen and the music plays; let go after a pause.
    /// Returns a note for the status line when listening fails or hears nothing.
    pub fn keep(&mut self, on: bool, playing: bool) -> Option<String> {
        if !on {
            self.failed = false;
            self.told_deaf = false;
            self.stop();
            return None;
        }
        self.paused_at = if playing { None } else { self.paused_at.or(Some(Instant::now())) };
        let shown = self.drawn_at.is_some_and(|t| t.elapsed() < Duration::from_secs(1));
        if !shown || self.paused_at.is_some_and(|t| t.elapsed() > IDLE) {
            self.stop();
            return None;
        }
        if self.listening.is_none() && playing && !self.failed && self.demo.is_none() {
            let heard = self.heard.clone();
            let feed = move |d: &[f32], rate: u32| {
                let mut h = heard.lock().unwrap();
                h.rate = rate;
                let now = Instant::now();
                h.at = Some(now);
                if d.iter().any(|s| *s != 0.0) {
                    h.sound_at = Some(now);
                }
                h.samples.extend(d);
                let extra = h.samples.len().saturating_sub(WINDOW);
                h.samples.drain(..extra);
            };
            match crate::platform::listen(feed) {
                Ok(l) => {
                    self.listening = Some(l);
                    self.since = Some(Instant::now());
                }
                Err(e) => {
                    self.failed = true;
                    return Some(format!("No bars: {e}"));
                }
            }
        }
        if playing && !self.told_deaf && self.since.is_some_and(|t| t.elapsed() > DEAF) {
            let sound = self.heard.lock().unwrap().sound_at;
            if sound.is_none_or(|t| t.elapsed() > DEAF) {
                self.told_deaf = true;
                return Some(if cfg!(target_os = "macos") {
                    "The bars hear nothing. Allow your terminal to record system audio in System Settings › Privacy & Security.".into()
                } else {
                    "The bars hear nothing from the default sound output.".into()
                });
            }
        }
        None
    }

    fn stop(&mut self) {
        self.listening = None;
        self.since = None;
    }

    /// The height of `n` bars, 0 to 1, moved on to now. Drawing them keeps hum listening.
    pub fn levels(&mut self, n: usize, playing: bool) -> &[f32] {
        self.drawn_at = Some(Instant::now());
        if let Some(d) = &self.demo {
            self.levels = (0..n).map(|i| d[i * d.len() / n.max(1)]).collect();
            return &self.levels;
        }
        if self.levels.len() != n {
            self.levels = vec![0.0; n];
        }
        let now = Instant::now();
        let dt = self.stepped_at.map_or(0.0, |t| (now - t).as_secs_f32().min(0.2));
        self.stepped_at = Some(now);

        let target = {
            let h = self.heard.lock().unwrap();
            let fresh = h.at.is_some_and(|t| t.elapsed() < Duration::from_millis(250));
            if playing && fresh && h.samples.len() == WINDOW {
                let s: Vec<f32> = h.samples.iter().copied().collect();
                Some(bands(&s, h.rate, n))
            } else {
                None
            }
        };
        let target = target.map(|b| {
            // Follow the loudest band, forgetting slowly, so quiet songs still move.
            let top = b.iter().copied().fold(0.0, f32::max);
            self.peak = (self.peak * (-dt * 0.25).exp()).max(top).max(0.02);
            b.into_iter().map(|v| (v / self.peak).clamp(0.0, 1.0).powf(0.85)).collect::<Vec<_>>()
        });
        for (i, l) in self.levels.iter_mut().enumerate() {
            let t = target.as_ref().map_or(0.0, |t| t[i]);
            *l = if t > *l { *l + (t - *l) * (dt * 30.0).min(1.0) } else { (*l - dt * 1.4).max(t) };
        }
        &self.levels
    }

    /// Whether any bar is still up, so the screen needs drawing again soon.
    pub fn moving(&self) -> bool {
        self.listening.is_some() || self.levels.iter().any(|l| *l > 0.0)
    }
}

/// `n` log-spaced band strengths between LOW_HZ and HIGH_HZ from the last WINDOW samples.
fn bands(samples: &[f32], rate: u32, n: usize) -> Vec<f32> {
    let len = samples.len();
    let mut re: Vec<f32> = samples
        .iter()
        .enumerate()
        .map(|(i, s)| s * (0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / (len - 1) as f32).cos()))
        .collect();
    let mut im = vec![0.0; len];
    fft(&mut re, &mut im);
    let mag: Vec<f32> = (0..len / 2).map(|k| (re[k] * re[k] + im[k] * im[k]).sqrt() * 4.0 / len as f32).collect();

    let high = HIGH_HZ.min(rate as f32 / 2.0);
    let bin = |hz: f32| ((hz * len as f32 / rate as f32) as usize).clamp(1, len / 2 - 1);
    (0..n)
        .map(|i| {
            let f0 = LOW_HZ * (high / LOW_HZ).powf(i as f32 / n as f32);
            let f1 = LOW_HZ * (high / LOW_HZ).powf((i + 1) as f32 / n as f32);
            let (a, b) = (bin(f0), bin(f1).max(bin(f0) + 1));
            let m = mag[a..b].iter().copied().fold(0.0, f32::max);
            // Music carries less energy up high; lift it so the treble bars move too.
            m * ((f0 * f1).sqrt() / 1000.0).powf(0.5)
        })
        .collect()
}

/// In-place radix-2 FFT. `re.len()` must be a power of two.
fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut size = 2;
    while size <= n {
        let step = -std::f32::consts::TAU / size as f32;
        for start in (0..n).step_by(size) {
            for k in 0..size / 2 {
                let (s, c) = (step * k as f32).sin_cos();
                let (a, b) = (start + k, start + k + size / 2);
                let (tr, ti) = (re[b] * c - im[b] * s, re[b] * s + im[b] * c);
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
            }
        }
        size <<= 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tone_lifts_its_own_band() {
        let rate = 48_000;
        let tone: Vec<f32> =
            (0..WINDOW).map(|i| (std::f32::consts::TAU * 440.0 * i as f32 / rate as f32).sin() * 0.5).collect();
        let b = bands(&tone, rate, 16);
        let loudest = (0..16).max_by(|x, y| b[*x].total_cmp(&b[*y])).unwrap();
        // 440 Hz sits in the band whose edges hold it.
        let edge = |i: usize| LOW_HZ * (HIGH_HZ / LOW_HZ).powf(i as f32 / 16.0);
        assert!(edge(loudest) <= 440.0 && 440.0 < edge(loudest + 1), "band {loudest}");
        let silence = bands(&vec![0.0; WINDOW], rate, 16);
        assert!(silence.iter().all(|v| *v == 0.0));
    }
}
