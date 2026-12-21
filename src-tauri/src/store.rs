//! Favoris, playlists et historique d'écoute (library.json).

use crate::util;
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Playlist {
    pub id: String,
    pub name: String,
    /// Chemins relatifs au dossier de musique, séparés par « / ».
    pub paths: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Plays {
    pub n: u32,
    pub last: u64,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Store {
    pub likes: Vec<String>,
    pub playlists: Vec<Playlist>,
    pub plays: HashMap<String, Plays>,
    #[serde(skip)]
    file: PathBuf,
}

pub fn dedup(v: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    v.into_iter().filter(|p| seen.insert(p.clone())).collect()
}

impl Store {
    pub fn load(file: PathBuf) -> Self {
        let mut s: Store = match std::fs::read(&file) {
            Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|_| {
                // Fichier illisible : on le met de côté plutôt que de l'écraser.
                let _ = std::fs::rename(&file, file.with_extension("json.illisible"));
                Store::default()
            }),
            Err(_) => Store::default(),
        };
        s.file = file;
        s
    }

    pub fn save(&self) {
        if let Ok(b) = serde_json::to_vec_pretty(self) {
            let _ = util::write_atomic(&self.file, &b);
        }
    }

    pub fn like(&mut self, rel: &str, on: bool) {
        self.likes.retain(|p| p != rel);
        if on {
            self.likes.push(rel.to_string());
        }
        self.save();
    }

    pub fn create(&mut self, name: &str) -> String {
        let id = util::random_id("pl_");
        let name: String = name.trim().chars().take(80).collect();
        self.playlists.push(Playlist {
            id: id.clone(),
            name: if name.is_empty() { "Nouvelle playlist".into() } else { name },
            paths: vec![],
        });
        self.save();
        id
    }

    pub fn edit(&mut self, id: &str, f: impl FnOnce(&mut Playlist)) -> bool {
        let Some(p) = self.playlists.iter_mut().find(|p| p.id == id) else { return false };
        f(p);
        p.paths = dedup(std::mem::take(&mut p.paths));
        self.save();
        true
    }

    pub fn played(&mut self, rel: &str) {
        let p = self.plays.entry(rel.to_string()).or_default();
        p.n += 1;
        p.last = util::now_ms();
        self.save();
    }

    /// Un fichier a été renommé ou déplacé : tout le suit.
    pub fn rename(&mut self, moves: &[(String, String)]) {
        let map: HashMap<&str, &str> = moves.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
        let fix = |v: &mut Vec<String>| {
            for p in v.iter_mut() {
                if let Some(n) = map.get(p.as_str()) {
                    *p = (*n).to_string();
                }
            }
        };
        fix(&mut self.likes);
        for p in &mut self.playlists {
            fix(&mut p.paths);
        }
        for (a, b) in moves {
            if let Some(v) = self.plays.remove(a) {
                self.plays.insert(b.clone(), v);
            }
        }
        self.save();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playlists_likes_and_renames() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("library.json");
        let mut s = Store::load(f.clone());
        s.like("a.mp3", true);
        s.like("a.mp3", true);
        let id = s.create("  Phonk ");
        assert!(s.edit(&id, |p| p.paths.extend(["a.mp3".into(), "b.mp3".into(), "a.mp3".into()])));
        s.rename(&[("a.mp3".into(), "Rock/a.mp3".into())]);
        let s = Store::load(f);
        assert_eq!(s.likes, ["Rock/a.mp3"]);
        assert_eq!(s.playlists[0].name, "Phonk");
        assert_eq!(s.playlists[0].paths, ["Rock/a.mp3", "b.mp3"]);
    }

    #[test]
    fn corrupt_file_is_kept_aside() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("library.json");
        std::fs::write(&f, b"{oops").unwrap();
        assert!(Store::load(f.clone()).likes.is_empty());
        assert!(d.path().join("library.json.illisible").exists());
    }
}
