//! The setup screen: every step from nothing to playing on one page. It opens by itself while no
//! service is signed in, and from Settings. Its rows are Settings' own where Settings has them, so
//! the two never disagree, and each step says in a line or two what it does.

use crate::app::{App, AppMsg, PageKey};
use crate::config;
use crate::model::Source;
use crate::player::{Kind, SoloistState};
use crate::settings::{Item, Job, Tone, View};
use crate::setup::{self, KEY_PAGE};
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Step {
    UseYouTube,
    Programs,
    YouTubeAccount,
    UseSpotify,
    SpotifyAccount,
    Player,
    ApiKey,
    Pairing,
}

pub const STEPS: [Step; 8] = [
    Step::UseYouTube,
    Step::Programs,
    Step::YouTubeAccount,
    Step::UseSpotify,
    Step::SpotifyAccount,
    Step::Player,
    Step::ApiKey,
    Step::Pairing,
];

impl Step {
    pub fn source(self) -> Source {
        match self {
            Step::UseYouTube | Step::Programs | Step::YouTubeAccount => Source::YouTube,
            _ => Source::Spotify,
        }
    }

    /// The Settings row this step is, where there is one.
    fn item(self) -> Option<Item> {
        Some(match self {
            Step::UseYouTube => Item::UseYouTube,
            Step::YouTubeAccount => Item::YouTubeAccount,
            Step::UseSpotify => Item::UseSpotify,
            Step::SpotifyAccount => Item::SpotifyAccount,
            Step::Player => Item::Player,
            Step::ApiKey => Item::ApiKey,
            Step::Programs | Step::Pairing => return None,
        })
    }

    /// The rows that turn a service on or off are choices, not steps to finish.
    fn is_choice(self) -> bool {
        matches!(self, Step::UseYouTube | Step::UseSpotify)
    }
}

pub struct Guide {
    pub sel: usize,
    /// What YouTube Music needs that isn't on the PATH.
    pub missing: Vec<&'static str>,
    looked: Instant,
    /// Which steps were done last frame. The selection moves to the first step left whenever
    /// this changes, so finishing a step leads to the next.
    done: Option<u16>,
    /// The clipboard watch for the Soloist API key. It stops when the guide closes.
    watch: Option<tokio::task::AbortHandle>,
    /// Made-up progress for `hum __snapshot`: which steps count as done, one bit each.
    pub demo: Option<u16>,
}

impl Drop for Guide {
    fn drop(&mut self) {
        if let Some(w) = self.watch.take() {
            w.abort();
        }
    }
}

impl Guide {
    /// Forget which steps were done, so the next tick selects the first step left.
    pub fn forget_progress(&mut self) {
        self.done = None;
    }
}

impl App {
    /// Nothing is signed in, so hum can't play anything yet.
    pub fn needs_setup(&self) -> bool {
        let yt_ever = self.yt.is_some() || self.yt_err.as_ref().is_some_and(|e| e.title.contains("signed out"));
        !yt_ever && !crate::spotify::session::signed_in()
    }

    pub fn open_guide(&mut self) {
        self.guide = Some(Guide {
            sel: 0,
            missing: setup::missing_programs(),
            looked: Instant::now(),
            done: None,
            watch: None,
            demo: None,
        });
        self.guide_tick();
    }

    fn close_guide(&mut self) {
        self.guide = None;
        if self.settings.edit.as_ref().is_some_and(|(i, _)| *i == Item::ApiKey) {
            self.settings.edit = None;
        }
    }

    fn step_on(&self, s: Step) -> bool {
        match s.source() {
            Source::YouTube => self.cfg.youtube.enabled,
            Source::Spotify => self.cfg.spotify.enabled,
        }
    }

    pub fn step_done(&self, s: Step) -> bool {
        if let Some(mask) = self.guide.as_ref().and_then(|g| g.demo) {
            let i = STEPS.iter().position(|x| *x == s).unwrap_or(0);
            return s.is_choice() || mask & 1 << i != 0;
        }
        match s {
            Step::UseYouTube | Step::UseSpotify => true,
            Step::Programs => self.guide.as_ref().is_none_or(|g| g.missing.is_empty()),
            Step::YouTubeAccount => self.yt.is_some(),
            Step::SpotifyAccount => self.sp.is_some(),
            Step::Player => {
                !self.settings.jobs.contains(&Job::SoloistInstall)
                    && self.soloist_state != SoloistState::NotInstalled
                    && self.cfg.soloist_path().exists()
            }
            Step::ApiKey => {
                !self.settings.jobs.contains(&Job::SoloistKey)
                    && self.soloist_state != SoloistState::NeedsKey
                    && config::soloist_has_key()
            }
            Step::Pairing => self.soloist_state == SoloistState::Ready,
        }
    }

    /// Every step of every service in use is done.
    pub fn setup_done(&self) -> bool {
        (self.cfg.youtube.enabled || self.cfg.spotify.enabled)
            && STEPS.iter().all(|s| !self.step_on(*s) || self.step_done(*s))
    }

    /// How many steps are still to do, on the services in use.
    pub fn steps_left(&self) -> usize {
        STEPS.iter().filter(|s| !s.is_choice() && self.step_on(**s) && !self.step_done(**s)).count()
    }

    fn first_left(&self) -> Option<usize> {
        STEPS.iter().position(|s| !s.is_choice() && self.step_on(*s) && !self.step_done(*s))
    }

    /// Once a frame while the guide is open: look for programs again while some are missing, and
    /// move to the next step when one gets done.
    pub(crate) fn guide_tick(&mut self) {
        let Some(g) = &mut self.guide else { return };
        if !g.missing.is_empty() && g.looked.elapsed() > Duration::from_secs(2) {
            g.missing = setup::missing_programs();
            g.looked = Instant::now();
            if g.missing.is_empty() {
                self.start_mpv();
            }
        }
        let done = STEPS
            .iter()
            .enumerate()
            .fold(0u16, |m, (i, s)| if self.step_on(*s) && self.step_done(*s) { m | 1 << i } else { m });
        let first = self.first_left();
        let Some(g) = &mut self.guide else { return };
        if g.done != Some(done) {
            g.done = Some(done);
            if let Some(i) = first {
                g.sel = i;
            }
        }
    }

    pub fn step_view(&self, s: Step) -> View {
        let row = |label: &'static str, value: String, tone: Tone| View {
            label,
            value,
            tone,
            choice: false,
            action: None,
            secret: false,
        };
        let mut v = match s {
            Step::Programs => {
                let missing = self.guide.as_ref().map(|g| g.missing.clone()).unwrap_or_default();
                if self.settings.jobs.contains(&Job::Programs) {
                    let with = setup::install_plan(&missing).map_or("your package manager", |p| p.with);
                    row("Programs", format!("Installing with {with}"), Tone::Busy)
                } else if missing.is_empty() {
                    row("Programs", setup::found_programs(), Tone::Ok)
                } else {
                    let verb = if missing.len() == 1 { "is" } else { "are" };
                    let mut v = row("Programs", format!("{} {verb} missing", setup::and_list(&missing)), Tone::Error);
                    v.action = match setup::install_plan(&missing) {
                        Some(p) if p.sudo => Some("copy the command"),
                        Some(_) => Some("install"),
                        None => None,
                    };
                    v
                }
            }
            Step::Pairing => {
                let d = &self.cfg.spotify.device_name;
                match &self.soloist_state {
                    SoloistState::Ready => row("Pairing", format!("Paired as {d}"), Tone::Ok),
                    SoloistState::NeedsPairing => row("Pairing", format!("Pick {d} in Spotify's devices"), Tone::Busy),
                    SoloistState::Starting if config::soloist_has_key() => {
                        row("Pairing", "Starting Soloist".into(), Tone::Busy)
                    }
                    _ => row("Pairing", "After the key".into(), Tone::Dim),
                }
            }
            Step::Player
                if self.step_done(s)
                    && !matches!(self.soloist_state, SoloistState::Ready | SoloistState::Failed(_)) =>
            {
                row("Player", "Soloist is installed".into(), Tone::Ok)
            }
            Step::ApiKey if !self.step_done(Step::Player) && !self.step_done(s) => {
                row("Soloist API key", "After the player".into(), Tone::Dim)
            }
            Step::ApiKey if self.step_done(Step::ApiKey) => {
                View { action: Some("replace"), secret: true, ..row("Soloist API key", "Saved".into(), Tone::Ok) }
            }
            Step::ApiKey if self.guide.as_ref().is_some_and(|g| g.watch.is_some()) => View {
                action: Some("open the page again"),
                secret: true,
                ..row("Soloist API key", "Watching the clipboard for it".into(), Tone::Busy)
            },
            Step::YouTubeAccount | Step::SpotifyAccount
                if self.guide.as_ref().is_some_and(|g| g.demo.is_some()) && self.step_done(s) =>
            {
                View { action: Some("sign in again"), ..row("Account", "Signed in".into(), Tone::Ok) }
            }
            _ => self.setting_view(s.item().expect("a Settings row")),
        };
        if !self.step_on(s) && !s.is_choice() {
            v.tone = Tone::Dim;
            v.action = None;
        }
        v
    }

    /// What the step is and what enter does, in a line or two. Backticks mark a command.
    /// What the selected step needs that its row and keys don't say, if anything.
    pub fn step_help(&self, s: Step) -> Option<String> {
        if !self.step_on(s) || self.step_done(s) {
            return None;
        }
        match s {
            Step::Programs => {
                let missing = self.guide.as_ref().map(|g| g.missing.clone()).unwrap_or_default();
                Some(match setup::install_plan(&missing) {
                    Some(p) if p.sudo => format!("Run `{}` in another terminal.", p.shown),
                    Some(p) => format!("Runs `{}`.", p.shown),
                    None => missing.iter().map(|m| crate::platform::install_hint(m)).collect::<Vec<_>>().join(". "),
                })
            }
            Step::ApiKey if self.step_done(Step::Player) => {
                Some("On the page: sign in, press Generate, copy the key.".into())
            }
            _ => None,
        }
    }

    pub(crate) fn guide_key(&mut self, k: KeyEvent) {
        let last = STEPS.len() - 1;
        let done = self.setup_done();
        let Some(g) = &mut self.guide else { return };
        match k.code {
            KeyCode::Char('j') | KeyCode::Down => g.sel = (g.sel + 1).min(last),
            KeyCode::Char('k') | KeyCode::Up => g.sel = g.sel.saturating_sub(1),
            KeyCode::Char('g') | KeyCode::Home => g.sel = 0,
            KeyCode::Char('G') | KeyCode::End => g.sel = last,
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Esc => {
                self.close_guide();
                if !done {
                    self.say(Kind::Info, "The setup is under Settings when you want it.");
                }
            }
            KeyCode::Enter if done => {
                self.close_guide();
                self.open_root(PageKey::Home);
            }
            KeyCode::Enter => {
                let step = STEPS[g.sel];
                self.step_act(step);
            }
            KeyCode::Char(' ') if STEPS[g.sel].is_choice() => {
                let step = STEPS[g.sel];
                self.step_act(step);
            }
            _ => {}
        }
    }

    fn step_act(&mut self, s: Step) {
        if !self.step_on(s) && !s.is_choice() {
            self.say(Kind::Info, format!("Turn on {} first.", s.source().name()));
            return;
        }
        match s {
            Step::UseYouTube | Step::UseSpotify => {
                self.cycle(s.item().expect("a Settings row"), 1);
                if let Some(g) = &mut self.guide {
                    g.missing = setup::missing_programs();
                }
            }
            Step::Programs => {
                let missing = self.guide.as_ref().map(|g| g.missing.clone()).unwrap_or_default();
                if missing.is_empty() {
                    return;
                }
                match setup::install_plan(&missing) {
                    Some(p) if p.sudo => match crate::platform::copy(&p.shown) {
                        Ok(()) => self.say(Kind::Ok, "Copied. Run it in another terminal."),
                        Err(e) => self.say(Kind::Error, crate::app::first_line(&e)),
                    },
                    Some(p) => {
                        self.say(Kind::Info, format!("Installing {} with {}", setup::and_list(&missing), p.with));
                        self.run_job(Job::Programs, async move {
                            setup::run_install(&p).await?;
                            Ok(setup::and_list(&missing))
                        });
                    }
                    None => self.say(Kind::Info, format!("Install {}, then come back.", setup::and_list(&missing))),
                }
            }
            Step::YouTubeAccount | Step::SpotifyAccount | Step::Player => {
                self.activate_setting(s.item().expect("a Settings row"))
            }
            Step::ApiKey => {
                if !self.step_done(Step::Player) {
                    self.say(Kind::Info, "Soloist, Spotify's player, is still on its way.");
                    return;
                }
                if !cfg!(test) {
                    let _ = open::that(KEY_PAGE);
                }
                self.watch_for_key();
                self.settings.edit = Some((Item::ApiKey, String::new()));
                self.say(Kind::Info, "Copy the key, or paste it here.");
            }
            Step::Pairing => match self.soloist_state {
                SoloistState::Failed(_) => self.restart_soloist(),
                SoloistState::Ready => {}
                _ => {
                    let d = self.cfg.spotify.device_name.clone();
                    self.say(Kind::Info, format!("In Spotify, open the devices menu and pick {d}."));
                }
            },
        }
    }

    /// Watch the clipboard for ten minutes for a Soloist API key copied from Spotify's page.
    fn watch_for_key(&mut self) {
        let tx = self.tx.clone();
        let task = tokio::spawn(async move {
            let Ok(mut watch) = tokio::task::spawn_blocking(setup::KeyWatch::start).await else { return };
            for _ in 0..600 {
                tokio::time::sleep(Duration::from_secs(1)).await;
                let Ok((w, key)) = tokio::task::spawn_blocking(move || {
                    let key = watch.check();
                    (watch, key)
                })
                .await
                else {
                    return;
                };
                watch = w;
                if let Some(key) = key {
                    let _ = tx.send(AppMsg::KeyCopied(key));
                    return;
                }
            }
        });
        if let Some(g) = &mut self.guide
            && let Some(old) = g.watch.replace(task.abort_handle())
        {
            old.abort();
        }
    }

    /// A key turned up on the clipboard while the guide watched for one.
    pub(crate) fn key_copied(&mut self, key: String) {
        let Some(g) = &mut self.guide else { return };
        g.watch = None;
        if self.settings.edit.as_ref().is_some_and(|(i, _)| *i == Item::ApiKey) {
            self.settings.edit = None;
        }
        self.say(Kind::Info, "Saved the copied key");
        self.save_edit(Item::ApiKey, key);
    }
}
