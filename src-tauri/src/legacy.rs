//! Reprise des anciennes versions (Node.js) : musiques, paroles, playlists.

use crate::{
    downloads::convert,
    library::{is_audio, sidecar, IMAGES},
    tags,
    util::{self, ext_of, norm, stem_of},
    App,
};
use anyhow::{bail, Context, Result};
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Serialize, Default, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub folders: Vec<PathBuf>,
    pub imported: usize,
    pub already_there: usize,
    pub playlists: usize,
    pub likes: usize,
    /// Entrées de playlists dont le fichier n'existe dans aucune ancienne version.
    pub missing: Vec<String>,
    pub errors: Vec<String>,
    /// Fichier d'origine → fichier dans Musique.
    pub files: Vec<(PathBuf, String)>,
}

/// Dossiers contenant une ancienne version (server.js + library.json).
fn find_old(root: &Path) -> Vec<PathBuf> {
    walkdir::WalkDir::new(root)
        .max_depth(6)
        .into_iter()
        .filter_entry(|e| e.file_name() != "node_modules" && e.file_name() != "bin")
        .flatten()
        .filter(|e| e.file_type().is_dir() && e.path().join("server.js").is_file())
        .filter(|e| e.path().join("library.json").is_file() || e.path().join("song").is_dir())
        .map(|e| e.path().to_path_buf())
        .collect()
}

/// Retrouve le fichier visé par une vieille entrée de playlist, même s'il a
/// changé de dossier, d'extension ou de suffixe « (Official Video) ».
struct Finder {
    exact: HashMap<String, String>,
    stem: HashMap<String, String>,
    clean: HashMap<String, String>,
}

impl Finder {
    fn new(files: &[(String, String)]) -> Self {
        let mut f = Finder { exact: HashMap::new(), stem: HashMap::new(), clean: HashMap::new() };
        for (old, new) in files {
            let s = stem_of(Path::new(old));
            f.exact.entry(old.clone()).or_insert_with(|| new.clone());
            f.stem.entry(s.to_lowercase()).or_insert_with(|| new.clone());
            f.clean.entry(norm(&util::clean_title(&s))).or_insert_with(|| new.clone());
        }
        f
    }

    fn get(&self, p: &str) -> Option<&String> {
        let s = stem_of(Path::new(p));
        self.exact.get(p).or_else(|| self.stem.get(&s.to_lowercase())).or_else(|| self.clean.get(&norm(&util::clean_title(&s))))
    }
}

impl App {
    pub async fn import_legacy(self: &Arc<Self>, root: &Path) -> Result<Report> {
        let old = find_old(root);
        if old.is_empty() {
            bail!("Aucune ancienne version de Spotafy dans ce dossier.");
        }
        let ff = self.ensure_ffmpeg().await?;
        let music = self.music_dir();
        let mut rep = Report { folders: old.clone(), ..Report::default() };

        let mut sources: Vec<(PathBuf, String)> = vec![];
        for o in &old {
            let song = o.join("song");
            for e in walkdir::WalkDir::new(&song).into_iter().flatten().filter(|e| e.file_type().is_file()) {
                if is_audio(&ext_of(e.path())) && e.metadata().is_ok_and(|m| m.len() > 0) {
                    let rel = e.path().strip_prefix(&song)?.to_string_lossy().replace('\\', "/");
                    sources.push((e.path().to_path_buf(), rel));
                }
            }
        }

        let mut mapped: Vec<(String, String)> = vec![];
        let mut taken: HashSet<String> = HashSet::new();
        let total = sources.len();
        for (i, (src, rel)) in sources.iter().enumerate() {
            if i % 5 == 0 || i + 1 == total {
                self.emit("legacy", json!({ "done": i, "total": total }));
            }
            let ext = ext_of(src);
            // Un .webm n'affiche ni titre ni pochette dans Windows : on en fait un .m4a.
            let target_ext = if matches!(ext.as_str(), "webm" | "mkv") { "m4a".to_string() } else { ext.clone() };
            let new_rel = Path::new(rel).with_extension(&target_ext).to_string_lossy().replace('\\', "/");
            let dest = music.join(&new_rel);
            if !taken.insert(new_rel.to_lowercase()) || dest.is_file() {
                rep.already_there += 1;
            } else {
                let r = self.bring(&ff, src, &dest, &ext, &target_ext).await;
                let _ = std::fs::remove_file(self.dirs.tmp.join(format!("import.{target_ext}")));
                match r {
                    Ok(()) => rep.imported += 1,
                    Err(e) => {
                        rep.errors.push(format!("{} : {e:#}", src.display()));
                        continue;
                    }
                }
            }
            mapped.push((rel.clone(), new_rel.clone()));
            rep.files.push((src.clone(), new_rel));
        }

        // Les dossiers les plus récents décident du contenu des playlists.
        let mut libs: Vec<(std::time::SystemTime, Value)> = old
            .iter()
            .filter_map(|o| {
                let f = o.join("library.json");
                let v = serde_json::from_slice(&std::fs::read(&f).ok()?).ok()?;
                Some((f.metadata().ok()?.modified().ok()?, v))
            })
            .collect();
        libs.sort_by_key(|l| std::cmp::Reverse(l.0));
        let finder = Finder::new(&mapped);
        let mut seen = HashSet::new();
        let mut missing = HashSet::new();
        {
            let mut st = self.store.lock();
            for (n, (_, lib)) in libs.iter().enumerate() {
                let strs = |v: &Value| -> Vec<String> { v.as_array().into_iter().flatten().filter_map(|s| s.as_str().map(String::from)).collect() };
                let mut resolve = |v: &Value| -> Vec<String> {
                    strs(v)
                        .into_iter()
                        .filter_map(|p| {
                            let r = finder.get(&p).cloned();
                            if r.is_none() && n == 0 {
                                missing.insert(p);
                            }
                            r
                        })
                        .collect()
                };
                if n == 0 {
                    for l in resolve(&lib["likes"]) {
                        if !st.likes.contains(&l) {
                            st.likes.push(l);
                            rep.likes += 1;
                        }
                    }
                }
                for p in lib["playlists"].as_array().into_iter().flatten() {
                    let id = p["id"].as_str().unwrap_or("").to_string();
                    if id.is_empty() || !seen.insert(id.clone()) || st.playlists.iter().any(|x| x.id == id) {
                        continue;
                    }
                    let paths = crate::store::dedup(resolve(&p["paths"]));
                    // Une playlist supprimée depuis ne doit pas ressusciter d'une vieille copie.
                    if n == 0 {
                        st.playlists.push(crate::store::Playlist { id, name: p["name"].as_str().unwrap_or("Playlist").into(), paths });
                        rep.playlists += 1;
                    }
                }
            }
            st.save();
        }
        rep.missing = missing.into_iter().collect();
        rep.missing.sort();

        self.reuse_tools(&old);
        self.rescan_async().await;
        let _ = util::write_atomic(&self.dirs.data.join("reprise.json"), &serde_json::to_vec_pretty(&rep)?);
        self.emit("legacy", json!({ "done": total, "total": total, "finished": true }));
        self.emit("library", json!({}));
        Ok(rep)
    }

    /// Copie un morceau (l'original n'est jamais modifié) et complète ses tags.
    async fn bring(&self, ff: &Path, src: &Path, dest: &Path, ext: &str, target_ext: &str) -> Result<()> {
        let mtime = src.metadata()?.modified()?;
        let tmp = self.dirs.tmp.join(format!("import.{target_ext}"));
        if ext == target_ext {
            tokio::fs::copy(src, &tmp).await?;
        } else {
            convert(ff, src, &tmp, target_ext, "").await?;
        }
        let meta = tags::read(&tmp);
        if meta.duration <= 0.0 && ext != target_ext {
            bail!("conversion vide");
        }
        let mut edit = tags::Edit::default();
        if meta.title.is_empty() {
            let (a, t) = tags::from_file_name(src);
            edit.title = Some(t);
            edit.artist = Some(a).filter(|a| !a.is_empty());
        }
        if !meta.cover {
            if let Some(b) = sidecar(src, IMAGES).and_then(|p| std::fs::read(p).ok()) {
                edit.cover = self.cover_jpeg(b).await;
            }
        }
        if edit.title.is_some() || edit.cover.is_some() {
            // Un format sans tags reste lisible : on garde alors le fichier tel quel.
            if tags::write(&tmp, &edit).is_err() && ext == target_ext {
                tokio::fs::copy(src, &tmp).await?;
            }
        }
        if let Some(d) = dest.parent() {
            std::fs::create_dir_all(d)?;
        }
        let part = PathBuf::from(format!("{}.spotafy", dest.display()));
        std::fs::copy(&tmp, &part).context("copie vers Musique")?;
        std::fs::File::options().write(true).open(&part)?.set_modified(mtime)?;
        std::fs::rename(&part, dest)?;
        for e in ["lrc", "txt"] {
            if let Some(l) = sidecar(src, &[e]) {
                let to = dest.with_extension(e);
                if !to.exists() {
                    std::fs::copy(l, to)?;
                }
            }
        }
        // L'image n'est copiée à part que si elle n'a pas pu entrer dans le fichier.
        if !tags::read(dest).cover {
            if let Some(i) = sidecar(src, IMAGES) {
                std::fs::copy(&i, dest.with_extension(ext_of(&i)))?;
            }
        }
        Ok(())
    }

    /// Évite de retélécharger whisper (près de 2 Go) et Deno.
    fn reuse_tools(&self, old: &[PathBuf]) {
        for o in old {
            let bin = o.join("bin");
            for name in ["deno.exe", "whisper", "whisper-cuda", "whisper-models"] {
                let (from, to) = (bin.join(name), self.dirs.bin.join(name));
                if !from.exists() || to.exists() {
                    continue;
                }
                for e in walkdir::WalkDir::new(&from).into_iter().flatten().filter(|e| e.file_type().is_file()) {
                    let Ok(r) = e.path().strip_prefix(&from) else { continue };
                    let d = if r.as_os_str().is_empty() { to.clone() } else { to.join(r) };
                    if let Some(p) = d.parent() {
                        let _ = std::fs::create_dir_all(p);
                    }
                    let _ = std::fs::copy(e.path(), d);
                }
            }
        }
        self.select_installed_model();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_playlist_entries_are_found_again() {
        let f = Finder::new(&[
            ("BLACK BEATLES HARDSTYLE (SLOWED).mp3".into(), "BLACK BEATLES HARDSTYLE (SLOWED).mp3".into()),
            ("Billie Eilish - bad guy.webm".into(), "Billie Eilish - bad guy.m4a".into()),
            ("Billie Eilish - Bellyache (Official Audio).webm".into(), "Billie Eilish - Bellyache (Official Audio).m4a".into()),
        ]);
        assert_eq!(f.get("PLAYLIST 1/BLACK BEATLES HARDSTYLE (SLOWED).mp3").unwrap(), "BLACK BEATLES HARDSTYLE (SLOWED).mp3");
        assert_eq!(f.get("Billie Eilish - bad guy.mp3").unwrap(), "Billie Eilish - bad guy.m4a");
        assert_eq!(f.get("Billie Eilish - Bellyache (Official Music Video).mp3").unwrap(), "Billie Eilish - Bellyache (Official Audio).m4a");
        assert!(f.get("Inconnu.mp3").is_none());
    }
}
