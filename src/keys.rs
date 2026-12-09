//! Key bindings from `[keys]` in the config.
//!
//! Each action has a default key, and the code matches on those. A key pressed is turned into
//! the default key of the action it is bound to, and a default key given to something else stops
//! doing its action. `←` `→`, Enter, Esc, Tab and 1 to 9 move between places and can't be bound.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

/// Each action and its default key, as `[keys]` names them.
pub const ACTIONS: &[(&str, &str)] = &[
    ("play_pause", "space"),
    ("next", "n"),
    ("previous", "p"),
    ("seek_back", ","),
    ("seek_ahead", "."),
    ("volume_down", "-"),
    ("volume_up", "="),
    ("shuffle", "s"),
    ("repeat", "r"),
    ("like", "f"),
    ("bars", "b"),
    ("lyrics", "l"),
    ("now_playing", "v"),
    ("song_menu", "m"),
    ("search", "/"),
    ("find", "ctrl+f"),
    ("reload", "R"),
    ("devices", "c"),
    ("copy_link", "y"),
    ("add_to_queue", "a"),
    ("remove", "d"),
    ("move_down", "J"),
    ("move_up", "K"),
    ("down", "j"),
    ("up", "k"),
    ("top", "g"),
    ("bottom", "G"),
    ("half_down", "ctrl+d"),
    ("half_up", "ctrl+u"),
    ("help", "?"),
    ("quit", "q"),
];

type Key = (KeyCode, KeyModifiers);

#[derive(Default)]
pub struct Keys {
    /// A bound key to the default key of its action.
    to: HashMap<Key, Key>,
    /// Default keys whose action moved elsewhere.
    gone: HashSet<Key>,
    /// What's wrong in `[keys]`, to say once hum starts.
    pub problems: Vec<String>,
}

static SHOWN: OnceLock<HashMap<String, String>> = OnceLock::new();

impl Keys {
    pub fn new(bound: &HashMap<String, String>) -> Self {
        let mut keys = Keys::default();
        let mut names: Vec<_> = bound.iter().collect();
        names.sort();
        let mut taken: HashMap<Key, &str> = HashMap::new();
        let mut shown = HashMap::new();
        for (action, text) in names {
            let Some(&(_, default)) = ACTIONS.iter().find(|(a, _)| a == action) else {
                keys.problems.push(format!("[keys] has no action called {action}."));
                continue;
            };
            let Some(key) = parse(text) else {
                keys.problems.push(format!("[keys] {action} = \"{text}\" isn't a key hum knows."));
                continue;
            };
            if fixed(key) {
                keys.problems.push(format!("[keys] {action}: {text} moves between places and can't be bound."));
                continue;
            }
            if let Some(other) = taken.insert(key, action) {
                keys.problems.push(format!("[keys] {other} and {action} both have {text}; {action} gets it."));
            }
            let was = parse(default).expect("every default parses");
            if key != was {
                keys.to.insert(key, was);
                keys.gone.insert(was);
                shown.insert(show(default), show(text));
            }
        }
        // Tests build many apps; help and hints there keep the defaults.
        if !cfg!(test) {
            let _ = SHOWN.set(shown);
        }
        keys
    }

    /// The key the code matches on for one pressed, or None when that key's action moved away.
    pub fn translate(&self, k: KeyEvent) -> Option<KeyEvent> {
        let key = normal(k.code, k.modifiers);
        if let Some(&(code, modifiers)) = self.to.get(&key) {
            return Some(KeyEvent::new(code, modifiers));
        }
        if self.gone.contains(&key) {
            return None;
        }
        Some(k)
    }
}

/// A key as help and hints show it, after `[keys]`: "n" stays "n" unless next moved.
pub fn shown(default: &str) -> String {
    match SHOWN.get().and_then(|m| m.get(default)) {
        Some(s) => s.clone(),
        None => default.to_string(),
    }
}

/// "ctrl+f" as hum writes keys on screen: "ctrl f".
fn show(text: &str) -> String {
    match text.strip_suffix("++") {
        Some(head) => format!("{} +", head.replace('+', " ")),
        None if text.chars().count() > 1 => text.replace('+', " "),
        None => text.to_string(),
    }
}

/// Shift is part of the letter for printable keys, so `J` is J whether or not the terminal
/// reports shift with it.
fn normal(code: KeyCode, modifiers: KeyModifiers) -> Key {
    match code {
        KeyCode::Char(c) => (KeyCode::Char(c), modifiers.difference(KeyModifiers::SHIFT)),
        _ => (code, modifiers),
    }
}

fn fixed((code, modifiers): Key) -> bool {
    matches!(code, KeyCode::Left | KeyCode::Right | KeyCode::Enter | KeyCode::Esc | KeyCode::Tab | KeyCode::BackTab)
        || (modifiers.is_empty() && matches!(code, KeyCode::Char('1'..='9')))
        || (modifiers == KeyModifiers::CONTROL && code == KeyCode::Char('c'))
}

/// "x", "X", "space", "ctrl+x", "alt+up", "f5", "pageup" and so on.
fn parse(text: &str) -> Option<Key> {
    let mut modifiers = KeyModifiers::NONE;
    let mut rest = text;
    // A lone "+" is a key too.
    while let Some((head, tail)) = rest.split_once('+').filter(|(_, t)| !t.is_empty()) {
        modifiers |= match head.to_lowercase().as_str() {
            "ctrl" | "control" => KeyModifiers::CONTROL,
            "alt" | "option" => KeyModifiers::ALT,
            "shift" => KeyModifiers::SHIFT,
            _ => return None,
        };
        rest = tail;
    }
    let mut chars = rest.chars();
    let code = match (chars.next(), chars.next()) {
        (Some(c), None) => KeyCode::Char(c),
        _ => match rest.to_lowercase().as_str() {
            "space" => KeyCode::Char(' '),
            "up" => KeyCode::Up,
            "down" => KeyCode::Down,
            "left" => KeyCode::Left,
            "right" => KeyCode::Right,
            "enter" => KeyCode::Enter,
            "esc" => KeyCode::Esc,
            "tab" => KeyCode::Tab,
            "backspace" => KeyCode::Backspace,
            "delete" => KeyCode::Delete,
            "insert" => KeyCode::Insert,
            "home" => KeyCode::Home,
            "end" => KeyCode::End,
            "pageup" => KeyCode::PageUp,
            "pagedown" => KeyCode::PageDown,
            f if f.starts_with('f') => KeyCode::F(f[1..].parse().ok().filter(|n| (1..=12).contains(n))?),
            _ => return None,
        },
    };
    // ctrl with a letter arrives lowercase.
    let code = match code {
        KeyCode::Char(c) if modifiers.contains(KeyModifiers::CONTROL) => KeyCode::Char(c.to_ascii_lowercase()),
        c => c,
    };
    Some(normal(code, modifiers))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(c: KeyCode, m: KeyModifiers) -> KeyEvent {
        KeyEvent::new(c, m)
    }

    #[test]
    fn a_bound_key_does_the_action_and_the_old_one_stops() {
        let bound = HashMap::from([
            ("next".to_string(), "ctrl+n".to_string()),
            ("like".to_string(), "L".to_string()),
            ("down".to_string(), "e".to_string()),
        ]);
        let keys = Keys::new(&bound);
        assert!(keys.problems.is_empty(), "{:?}", keys.problems);
        let ctrl_n = keys.translate(press(KeyCode::Char('n'), KeyModifiers::CONTROL)).unwrap();
        assert_eq!((ctrl_n.code, ctrl_n.modifiers), (KeyCode::Char('n'), KeyModifiers::NONE));
        assert!(keys.translate(press(KeyCode::Char('n'), KeyModifiers::NONE)).is_none(), "n moved to ctrl n");
        // Shift or not, L is L.
        let l = keys.translate(press(KeyCode::Char('L'), KeyModifiers::SHIFT)).unwrap();
        assert_eq!(l.code, KeyCode::Char('f'));
        assert_eq!(keys.translate(press(KeyCode::Char('e'), KeyModifiers::NONE)).unwrap().code, KeyCode::Char('j'));
        // Keys nobody moved pass through.
        assert_eq!(keys.translate(press(KeyCode::Char('s'), KeyModifiers::NONE)).unwrap().code, KeyCode::Char('s'));
        assert_eq!(keys.translate(press(KeyCode::Down, KeyModifiers::NONE)).unwrap().code, KeyCode::Down);
    }

    #[test]
    fn keys_that_move_between_places_and_unknown_names_are_refused() {
        let bound = HashMap::from([
            ("next".to_string(), "right".to_string()),
            ("skip".to_string(), "x".to_string()),
            ("like".to_string(), "hyper+x".to_string()),
            ("top".to_string(), "3".to_string()),
        ]);
        let keys = Keys::new(&bound);
        assert_eq!(keys.problems.len(), 4, "{:?}", keys.problems);
        assert!(keys.translate(press(KeyCode::Char('n'), KeyModifiers::NONE)).is_some(), "next keeps n");
    }

    #[test]
    fn every_default_parses_and_keys_are_written_as_on_screen() {
        for (_, d) in ACTIONS {
            assert!(parse(d).is_some(), "{d}");
        }
        assert_eq!(parse("+"), Some((KeyCode::Char('+'), KeyModifiers::NONE)));
        assert_eq!(parse("ctrl+F"), Some((KeyCode::Char('f'), KeyModifiers::CONTROL)));
        assert_eq!(parse("f5"), Some((KeyCode::F(5), KeyModifiers::NONE)));
        assert_eq!(parse("f"), Some((KeyCode::Char('f'), KeyModifiers::NONE)));
        assert_eq!(show("ctrl+f"), "ctrl f");
        assert_eq!(show("ctrl++"), "ctrl +");
        assert_eq!(show("+"), "+");
    }
}
