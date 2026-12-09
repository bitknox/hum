//! Timed lyrics from LRCLIB (lrclib.net), an open lyrics database, for songs whose service has
//! none with timing. It's asked by title, artist, album and length; no account.

use crate::model::{LyricLine, Lyrics, Track};
use anyhow::Result;
use serde::Deserialize;

const API: &str = "https://lrclib.net/api";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Found {
    #[serde(default)]
    synced_lyrics: Option<String>,
    #[serde(default)]
    instrumental: bool,
    #[serde(default)]
    duration: f64,
}

/// The song's timed lyrics, or None when LRCLIB has none with timing.
pub async fn timed(http: &reqwest::Client, t: &Track) -> Result<Option<Lyrics>> {
    let ua = format!("hum/{} (https://github.com/bitknox/hum)", env!("CARGO_PKG_VERSION"));
    let secs = t.duration_ms.map(|d| (d as f64 / 1000.0).round() as u64);
    // The exact match first, then a search by title and artist when the album differs.
    let mut q = vec![("track_name", t.title.clone()), ("artist_name", t.artist.clone())];
    if !t.album.is_empty() {
        q.push(("album_name", t.album.clone()));
    }
    if let Some(s) = secs {
        q.push(("duration", s.to_string()));
    }
    let r = http.get(format!("{API}/get")).header("User-Agent", &ua).query(&q).send().await?;
    if r.status().is_success() {
        let f: Found = r.json().await?;
        if let Some(l) = usable(f) {
            return Ok(Some(l));
        }
    } else if r.status() != reqwest::StatusCode::NOT_FOUND {
        r.error_for_status()?;
    }
    let q = [("track_name", t.title.as_str()), ("artist_name", t.artist.as_str())];
    let found: Vec<Found> = http
        .get(format!("{API}/search"))
        .header("User-Agent", &ua)
        .query(&q)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    // Another recording of the same name can run longer; only a close length is the same one.
    let close = |f: &Found| secs.is_none_or(|s| (f.duration - s as f64).abs() <= 3.0);
    Ok(found.into_iter().filter(close).find_map(usable))
}

fn usable(f: Found) -> Option<Lyrics> {
    if f.instrumental {
        return None;
    }
    let lines = parse(f.synced_lyrics.as_deref()?);
    (!lines.is_empty()).then(|| Lyrics { lines, synced: true, by: Some("LRCLIB".into()) })
}

/// `[01:02.34] words`, one or more stamps a line. Lines without a stamp (tags like `[ar:…]`
/// aren't stamps) are left out.
fn parse(lrc: &str) -> Vec<LyricLine> {
    let mut lines = Vec::new();
    for raw in lrc.lines() {
        let mut rest = raw.trim();
        let mut stamps = Vec::new();
        while let Some(inner) = rest.strip_prefix('[').and_then(|r| r.split_once(']')) {
            let Some(ms) = stamp(inner.0) else { break };
            stamps.push(ms);
            rest = inner.1;
        }
        for at in stamps {
            lines.push(LyricLine { at_ms: Some(at), text: rest.trim().to_string() });
        }
    }
    lines.sort_by_key(|l| l.at_ms);
    lines
}

/// "01:02.34" as milliseconds.
fn stamp(s: &str) -> Option<u64> {
    let (m, rest) = s.split_once(':')?;
    let (sec, frac) = rest.split_once('.').unwrap_or((rest, "0"));
    let m: u64 = m.parse().ok()?;
    let sec: u64 = sec.parse().ok()?;
    // .3 is 300 ms, .34 is 340, .345 is 345.
    let frac: String = frac.chars().chain("000".chars()).take(3).collect();
    Some(m * 60_000 + sec * 1000 + frac.parse::<u64>().ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lrc_lines_come_in_time_order_and_tags_are_left_out() {
        let lrc = "[ar:Someone]\n[00:12.50]second\n[00:01.2]first\n[00:30.00][01:10.345]twice\n[00:40.00]\n";
        let lines = parse(lrc);
        let got: Vec<(Option<u64>, &str)> = lines.iter().map(|l| (l.at_ms, l.text.as_str())).collect();
        assert_eq!(
            got,
            vec![
                (Some(1200), "first"),
                (Some(12_500), "second"),
                (Some(30_000), "twice"),
                (Some(40_000), ""),
                (Some(70_345), "twice"),
            ]
        );
    }
}
