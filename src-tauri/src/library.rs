//! Index de la bibliothèque : parcours du dossier, tags, surveillance.

use crate::{
    tags,
    util::{ext_of, hash_id, stem_of},
    App,
};
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::{Duration, UNIX_EPOCH},
};

/// Lus directement par le navigateur.
pub const NATIVE: &[&str] = &["mp3", "m4a", "aac", "flac", "wav", "ogg", "opus", "webm", "mp4", "m4v", "mov"];
/// Convertis à la volée avant lecture.
pub const TRANSCODED: &[&str] = &["wma", "aif", "aiff", "mkv", "ape", "wv"];
pub const IMAGES: &[&str] = &["jpg", "jpeg", "png", "webp"];

pub fn is_audio(ext: &str) -> bool {
    NATIVE.contains(&ext) || TRANSCODED.contains(&ext)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Track {
    pub id: String,
    pub rel: String,
    pub folder: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub genre: String,
    pub year: u32,
    pub track_no: u32,
    pub duration: f64,
    pub cover: bool,
    /// Un fichier de paroles ou des paroles intégrées existent.
    pub lyrics: bool,
    embedded_cover: bool,
    embedded_lyrics: bool,
    pub added: u64,
    pub size: u64,
    pub mtime: u64,
    pub ext: String,
}

#[derive(Default)]
struct Inner {
    tracks: Vec<Arc<Track>>,
    by_id: HashMap<String, Arc<Track>>,
}

#[derive(Default)]
pub struct Library {
    inner: RwLock<Inner>,
    pub version: AtomicU64,
    scan_lock: Mutex<()>,
}

struct Found {
    rel: String,
    path: PathBuf,
    size: u64,
    mtime: u64,
    created: u64,
}

fn ms(t: std::io::Result<std::time::SystemTime>) -> u64 {
    t.ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as u64)
}

impl Library {
    pub fn tracks(&self) -> Vec<Arc<Track>> {
        self.inner.read().tracks.clone()
    }

    pub fn get(&self, id: &str) -> Option<Arc<Track>> {
        self.inner.read().by_id.get(id).cloned()
    }

    fn set(&self, tracks: Vec<Arc<Track>>) {
        let by_id = tracks.iter().map(|t| (t.id.clone(), t.clone())).collect();
        *self.inner.write() = Inner { tracks, by_id };
        self.version.fetch_add(1, Ordering::Relaxed);
    }

    /// Charge le dernier index connu : la liste s'affiche avant même le scan.
    pub fn load_index(&self, file: &Path, root: &Path) {
        if let Some((r, t)) = std::fs::read(file)
            .ok()
            .and_then(|b| serde_json::from_slice::<(PathBuf, Vec<Track>)>(&b).ok())
        {
            if r == root {
                self.set(t.into_iter().map(Arc::new).collect());
            }
        }
    }

    /// Relit le dossier. Seuls les fichiers nouveaux ou modifiés sont ouverts.
    /// Renvoie les renommages détectés, ou None si rien n'a changé.
    pub fn scan(&self, root: &Path, index: &Path) -> Option<Vec<(String, String)>> {
        let _g = self.scan_lock.lock();
        let mut found = Vec::new();
        let mut names: HashSet<String> = HashSet::new();
        let walker = walkdir::WalkDir::new(root).follow_links(false).into_iter().filter_entry(|e| {
            e.depth() == 0 || !e.file_name().to_string_lossy().starts_with(['.', '$'])
        });
        for e in walker.flatten().filter(|e| e.file_type().is_file()) {
            let Ok(r) = e.path().strip_prefix(root) else { continue };
            let rel = r.to_string_lossy().replace('\\', "/");
            let ext = ext_of(e.path());
            if is_audio(&ext) {
                let Ok(m) = e.metadata() else { continue };
                if m.len() == 0 {
                    continue;
                }
                found.push(Found { size: m.len(), mtime: ms(m.modified()), created: ms(m.created()), path: e.path().into(), rel });
            } else if IMAGES.contains(&ext.as_str()) || ext == "lrc" || ext == "txt" {
                names.insert(rel.to_lowercase());
            }
        }

        let old = self.tracks();
        let old_by: HashMap<&str, &Arc<Track>> = old.iter().map(|t| (t.rel.as_str(), t)).collect();
        let here: HashSet<&str> = found.iter().map(|f| f.rel.as_str()).collect();

        // Disparu ici, réapparu là avec la même taille et la même date : déplacé.
        let mut gone: HashMap<(u64, u64), &Arc<Track>> =
            old.iter().filter(|t| !here.contains(t.rel.as_str())).map(|t| ((t.size, t.mtime), t)).collect();
        let mut moves = Vec::new();
        let mut origin: HashMap<&str, &Arc<Track>> = HashMap::new();
        for f in found.iter().filter(|f| !old_by.contains_key(f.rel.as_str())) {
            if let Some(t) = gone.remove(&(f.size, f.mtime)) {
                moves.push((t.rel.clone(), f.rel.clone()));
                origin.insert(f.rel.as_str(), t);
            }
        }

        let build = |f: &Found| -> Arc<Track> {
            let prev = old_by.get(f.rel.as_str()).or_else(|| origin.get(f.rel.as_str())).copied();
            let base = f.rel.rsplit_once('.').map_or(f.rel.as_str(), |x| x.0).to_lowercase();
            let has = |exts: &[&str]| exts.iter().any(|e| names.contains(&format!("{base}.{e}")));
            let (side_cover, side_lyrics) = (has(IMAGES), has(&["lrc", "txt"]));
            if let Some(p) = prev.filter(|p| p.size == f.size && p.mtime == f.mtime) {
                let mut t = (**p).clone();
                t.id = hash_id(&f.rel);
                t.folder = folder_of(&f.rel);
                t.rel = f.rel.clone();
                t.cover = t.embedded_cover || side_cover;
                t.lyrics = t.embedded_lyrics || side_lyrics;
                return Arc::new(t);
            }
            let m = tags::read(&f.path);
            let (fa, ft) = tags::from_file_name(&f.path);
            let untagged = m.title.is_empty();
            Arc::new(Track {
                id: hash_id(&f.rel),
                folder: folder_of(&f.rel),
                title: if untagged { ft } else { m.title },
                artist: if m.artist.is_empty() && untagged { fa } else { m.artist },
                album: m.album,
                genre: m.genre,
                year: m.year,
                track_no: m.track_no,
                duration: m.duration,
                cover: m.cover || side_cover,
                lyrics: m.lyrics || side_lyrics,
                embedded_cover: m.cover,
                embedded_lyrics: m.lyrics,
                added: prev.map_or(if f.created > 0 { f.created } else { f.mtime }, |p| p.added),
                size: f.size,
                mtime: f.mtime,
                ext: ext_of(&f.path),
                rel: f.rel.clone(),
            })
        };

        let n = std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(2, 8);
        let chunk = found.len().div_ceil(n).max(1);
        let mut tracks: Vec<Arc<Track>> = std::thread::scope(|s| {
            let hs: Vec<_> = found.chunks(chunk).map(|c| s.spawn(|| c.iter().map(&build).collect::<Vec<_>>())).collect();
            hs.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
        });
        tracks.sort_by_cached_key(|t| (crate::util::norm(&t.artist), crate::util::norm(&t.title), t.rel.clone()));

        let same = tracks.len() == old.len()
            && tracks.iter().zip(&old).all(|(a, b)| {
                a.rel == b.rel && a.mtime == b.mtime && a.size == b.size && a.cover == b.cover && a.lyrics == b.lyrics
            });
        if same {
            return None;
        }
        let flat: Vec<&Track> = tracks.iter().map(|t| &**t).collect();
        if let Ok(b) = serde_json::to_vec(&(root, flat)) {
            let _ = crate::util::write_atomic(index, &b);
        }
        self.set(tracks);
        Some(moves)
    }
}

fn folder_of(rel: &str) -> String {
    rel.rsplit_once('/').map_or(String::new(), |x| x.0.to_string())
}

/// Fichier voisin portant le même nom (paroles, pochette).
pub fn sidecar(audio: &Path, exts: &[&str]) -> Option<PathBuf> {
    let dir = audio.parent()?;
    let stem = stem_of(audio);
    exts.iter().map(|e| dir.join(format!("{stem}.{e}"))).find(|p| p.is_file())
}

/// Pochette d'un morceau, en taille réelle.
pub fn cover_bytes(path: &Path) -> Option<(String, Vec<u8>)> {
    tags::cover(path).or_else(|| {
        let b = std::fs::read(sidecar(path, IMAGES)?).ok()?;
        Some((tags::sniff_mime(&b).to_string(), b))
    })
}

impl App {
    pub fn music_dir(&self) -> PathBuf {
        self.settings.read().music_dir.clone()
    }

    pub fn track_path(&self, id: &str) -> Option<(Arc<Track>, PathBuf)> {
        let t = self.lib.get(id)?;
        let p = self.music_dir().join(&t.rel);
        p.is_file().then_some((t, p))
    }

    /// Rescan bloquant ; prévient l'interface si quelque chose a bougé.
    pub fn rescan(&self) {
        if let Some(moves) = self.lib.scan(&self.music_dir(), &self.dirs.data.join("index.json")) {
            if !moves.is_empty() {
                self.store.lock().rename(&moves);
            }
            self.emit("library", serde_json::json!({}));
            self.analysis_wake.notify_one();
        }
    }

    pub async fn rescan_async(self: &Arc<Self>) {
        let a = self.clone();
        let _ = tokio::task::spawn_blocking(move || a.rescan()).await;
    }

    /// (Re)lance la surveillance du dossier de musique.
    pub fn watch(self: &Arc<Self>) {
        use notify::{RecursiveMode, Watcher};
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let w = notify::recommended_watcher(move |e: notify::Result<notify::Event>| {
            if e.is_ok_and(|e| !e.kind.is_access()) {
                let _ = tx.send(());
            }
        });
        let Ok(mut w) = w else { return };
        if w.watch(&self.music_dir(), RecursiveMode::Recursive).is_err() {
            return;
        }
        *self.watcher.lock() = Some(w); // l'ancien est lâché, son fil s'arrête
        let app = self.clone();
        std::thread::spawn(move || {
            while rx.recv().is_ok() {
                // On attend que ça se calme : une copie produit des centaines d'événements.
                while rx.recv_timeout(Duration::from_millis(700)).is_ok() {}
                app.rescan();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_detects_new_moved_and_sidecar_files() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("m");
        std::fs::create_dir_all(root.join("Rock")).unwrap();
        std::fs::write(root.join("Alex G - Mary.mp3"), b"pas un vrai mp3").unwrap();
        std::fs::write(root.join("vide.mp3"), b"").unwrap();
        std::fs::write(root.join("note.pdf"), b"x").unwrap();
        let idx = d.path().join("index.json");
        let l = Library::default();
        assert_eq!(l.scan(&root, &idx).unwrap().len(), 0);
        let t = l.tracks();
        assert_eq!(t.len(), 1);
        assert_eq!((t[0].artist.as_str(), t[0].title.as_str()), ("Alex G", "Mary"));
        assert!(!t[0].lyrics);
        assert!(l.scan(&root, &idx).is_none(), "rien n'a changé");

        std::fs::write(root.join("Alex G - Mary.lrc"), b"[00:01.00]x").unwrap();
        l.scan(&root, &idx).unwrap();
        assert!(l.tracks()[0].lyrics);

        std::fs::rename(root.join("Alex G - Mary.mp3"), root.join("Rock/Mary.mp3")).unwrap();
        let mv = l.scan(&root, &idx).unwrap();
        assert_eq!(mv, [("Alex G - Mary.mp3".to_string(), "Rock/Mary.mp3".to_string())]);
        assert_eq!(l.tracks()[0].folder, "Rock");

        let l2 = Library::default();
        l2.load_index(&idx, &root);
        assert_eq!(l2.tracks().len(), 1);
    }
}
