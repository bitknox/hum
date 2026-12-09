//! Finding a song from one service among another's search results, for copying a list across.

use crate::model::{Collection, Track};

/// The result that is the same recording as `want`: the same title and artist, and a length
/// within a few seconds when both say. The closest length wins.
pub fn best<'a>(want: &Track, found: &'a [Track]) -> Option<&'a Track> {
    let title = words(&want.title);
    let artist = words(first_artist(&want.artist));
    found
        .iter()
        .filter(|t| same_title(&title, &words(&t.title)) && version(&want.title) == version(&t.title))
        .filter(|t| {
            let other = words(&t.artist);
            !artist.is_empty() && (other.contains(&artist) || artist.contains(&words(first_artist(&t.artist))))
        })
        .filter_map(|t| match (want.duration_ms, t.duration_ms) {
            (Some(a), Some(b)) if a.abs_diff(b) > 4000 => None,
            (Some(a), Some(b)) => Some((a.abs_diff(b), t)),
            _ => Some((4000, t)),
        })
        .min_by_key(|(off, _)| *off)
        .map(|(_, t)| t)
}

/// The same album on both services: the same title, by the same first artist.
pub fn same_album(a: &Collection, b: &Collection) -> bool {
    let artist = |c: &Collection| words(first_artist(c.artist.as_deref().unwrap_or("")));
    a.kind == b.kind && words(&a.title) == words(&b.title) && !artist(a).is_empty() && artist(a) == artist(b)
}

/// What a search for the song asks the other service.
pub fn query(t: &Track) -> String {
    format!("{} {}", words(&t.title), first_artist(&t.artist))
}

/// Which other take of a song the title names, from what's in brackets or after " - ": a live
/// recording or a remix isn't the song. A remaster or a guest is.
fn version(title: &str) -> Vec<&'static str> {
    const TAKES: [&str; 9] = ["live", "remix", "acoustic", "instrumental", "demo", "karaoke", "edit", "mix", "version"];
    let extra = title.to_lowercase();
    let extra = match (extra.find(['(', '[']), extra.find(" - ")) {
        (Some(a), Some(b)) => extra[a.min(b)..].to_string(),
        (Some(a), None) | (None, Some(a)) => extra[a..].to_string(),
        (None, None) => return Vec::new(),
    };
    let said: Vec<&str> = extra.split(|c: char| !c.is_alphanumeric()).collect();
    TAKES.into_iter().filter(|t| said.contains(t)).collect()
}

/// "Song (feat. X)" is "Song"; "Song - 2011 Remaster" is "Song".
fn same_title(a: &str, b: &str) -> bool {
    !a.is_empty() && (a == b || b.starts_with(&format!("{a} ")) || a.starts_with(&format!("{b} ")))
}

fn first_artist(s: &str) -> &str {
    [", ", " & ", " feat", " x ", " and "].iter().fold(s, |s, sep| s.split(sep).next().unwrap_or(s))
}

/// Lowercase letters and digits, one space between words, with what's in brackets and after
/// " - " left out.
fn words(s: &str) -> String {
    let s = s.split(" - ").next().unwrap_or(s);
    let mut out = String::new();
    let mut depth = 0;
    for c in s.chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = (depth - 1).max(0),
            _ if depth > 0 => {}
            c if c.is_alphanumeric() => out.extend(c.to_lowercase()),
            '\'' | '’' => {}
            _ => out.push(' '),
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(title: &str, artist: &str, secs: u64) -> Track {
        Track {
            title: title.into(),
            artist: artist.into(),
            duration_ms: Some(secs * 1000),
            id: format!("{title}|{artist}|{secs}"),
            ..Default::default()
        }
    }

    #[test]
    fn the_same_recording_is_found_and_others_are_not() {
        let want = song("Glory Box", "Portishead", 306);
        let found = [
            song("Glory Box (Live)", "Portishead", 340),
            song("Glory Box", "Someone Else", 306),
            song("Glory Box - 2014 Remaster", "Portishead", 308),
            song("Glory Box", "Portishead", 305),
        ];
        assert_eq!(best(&want, &found).unwrap().id, found[3].id, "the closest length");
        assert_eq!(best(&want, &found[..3]).unwrap().id, found[2].id, "a remaster of the same length");
        assert!(best(&want, &found[..2]).is_none(), "a live take runs longer; another artist isn't it");

        let want = song("Don't Stop Me Now (feat. Brian)", "Queen, Brian May", 209);
        assert!(best(&want, &[song("Dont Stop Me Now", "Queen", 210)]).is_some());
        assert_eq!(query(&want), "dont stop me now Queen");

        // The same length doesn't make a live take or a remix the song.
        let want = song("Roads", "Portishead", 302);
        assert!(best(&want, &[song("Roads (Live)", "Portishead", 300)]).is_none());
        assert!(best(&want, &[song("Roads - Radio Edit", "Portishead", 302)]).is_none());
        assert!(best(&want, &[song("Roads - Remastered 2014", "Portishead", 302)]).is_some());
    }
}
