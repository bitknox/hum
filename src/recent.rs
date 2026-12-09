//! The lists you last played from (playlists, albums, mixes, the DJ), newest first. Kept in
//! hum's data folder so Home can offer them again after a restart.

use std::path::PathBuf;

use crate::model::Collection;

const KEEP: usize = 12;

fn path() -> PathBuf {
    crate::config::data_dir().join("recent.json")
}

pub fn load() -> Vec<Collection> {
    std::fs::read(path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn save(list: &[Collection]) {
    let p = path();
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(json) = serde_json::to_vec(list) {
        let _ = std::fs::write(p, json);
    }
}

/// Put `c` first, dropping an older entry for the same list.
pub fn add(list: &mut Vec<Collection>, c: Collection) {
    list.retain(|x| !(x.source == c.source && x.id == c.id));
    list.insert(0, c);
    list.truncate(KEEP);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{CollectionKind, Source};

    fn list(id: &str) -> Collection {
        Collection {
            source: Source::Spotify,
            kind: CollectionKind::Playlist,
            id: id.into(),
            title: id.into(),
            subtitle: String::new(),
            artist: None,
            art: None,
            spotify_uri: None,
            mine: false,
        }
    }

    #[test]
    fn the_newest_comes_first_once() {
        let mut l = Vec::new();
        add(&mut l, list("a"));
        add(&mut l, list("b"));
        add(&mut l, list("a"));
        assert_eq!(l.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        for i in 0..20 {
            add(&mut l, list(&i.to_string()));
        }
        assert_eq!(l.len(), KEEP);
    }
}
