//! Outils externes (yt-dlp, Deno, ffmpeg) : trouvés sur le PC, sinon installés.

use crate::{util, App};
use anyhow::{bail, Context, Result};
use futures_util::StreamExt;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::io::AsyncWriteExt;

const YTDLP_URL: &str = "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe";
const DENO_URL: &str = "https://github.com/denoland/deno/releases/latest/download/deno-x86_64-pc-windows-msvc.zip";
const FFMPEG_URL: &str =
    "https://github.com/yt-dlp/FFmpeg-Builds/releases/latest/download/ffmpeg-master-latest-win64-gpl.zip";
/// YouTube change souvent : un yt-dlp de plus de quelques jours finit par casser.
const YTDLP_MAX_AGE: Duration = Duration::from_secs(4 * 24 * 3600);

fn on_path(exe: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(exe)).find(|p| p.is_file())
}

pub async fn download(http: &reqwest::Client, url: &str, dest: &Path, progress: impl Fn(f32)) -> Result<()> {
    let r = http.get(url).send().await?.error_for_status()?;
    let total = r.content_length().unwrap_or(0);
    let mut part = dest.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    if let Some(p) = dest.parent() {
        tokio::fs::create_dir_all(p).await?;
    }
    let mut f = tokio::fs::File::create(&part).await?;
    let mut s = r.bytes_stream();
    let mut got = 0u64;
    while let Some(c) = tokio::time::timeout(Duration::from_secs(60), s.next()).await.context("connexion interrompue")? {
        let c = c?;
        f.write_all(&c).await?;
        got += c.len() as u64;
        if total > 0 {
            progress(got as f32 / total as f32);
        }
    }
    f.flush().await?;
    drop(f);
    if total > 0 && got != total {
        let _ = tokio::fs::remove_file(&part).await;
        bail!("téléchargement incomplet");
    }
    tokio::fs::rename(&part, dest).await?;
    Ok(())
}

/// Extrait d'un zip les fichiers retenus par `keep` (à plat ou avec leurs dossiers).
pub fn unzip(zip: &Path, dest: &Path, flat: bool, keep: impl Fn(&str) -> bool) -> Result<usize> {
    let mut z = zip::ZipArchive::new(std::fs::File::open(zip)?)?;
    let mut n = 0;
    for i in 0..z.len() {
        let mut e = z.by_index(i)?;
        // enclosed_name refuse les chemins qui sortent du dossier.
        let Some(name) = e.enclosed_name() else { continue };
        if e.is_dir() || !keep(&name.to_string_lossy().replace('\\', "/")) {
            continue;
        }
        let out = if flat { dest.join(name.file_name().unwrap_or_default()) } else { dest.join(&name) };
        if let Some(p) = out.parent() {
            std::fs::create_dir_all(p)?;
        }
        std::io::copy(&mut e, &mut std::fs::File::create(&out)?)?;
        n += 1;
    }
    Ok(n)
}

impl App {
    pub fn ffmpeg(&self) -> Option<PathBuf> {
        let p = self.dirs.bin.join("ffmpeg.exe");
        if p.is_file() { Some(p) } else { on_path("ffmpeg.exe") }
    }

    fn deno(&self) -> Option<PathBuf> {
        let p = self.dirs.bin.join("deno.exe");
        if p.is_file() { Some(p) } else { on_path("deno.exe") }
    }

    pub async fn ensure_ffmpeg(&self) -> Result<PathBuf> {
        let _g = self.tools_lock.lock().await;
        if let Some(p) = self.ffmpeg() {
            return Ok(p);
        }
        self.fetch_zip(FFMPEG_URL, "ffmpeg", |n| n.ends_with("/bin/ffmpeg.exe")).await?;
        self.ffmpeg().context("ffmpeg introuvable après installation")
    }

    async fn fetch_zip(&self, url: &str, label: &str, keep: impl Fn(&str) -> bool) -> Result<()> {
        let zip = self.dirs.tmp.join(format!("{label}.zip"));
        download(&self.http, url, &zip, |f| self.tool_progress(label, f)).await.with_context(|| format!("installation de {label}"))?;
        unzip(&zip, &self.dirs.bin, true, keep)?;
        let _ = std::fs::remove_file(&zip);
        Ok(())
    }

    fn tool_progress(&self, label: &str, f: f32) {
        let pct = (f * 100.0) as u32;
        let mut last = self.tool_pct.lock();
        if *last != (label.to_string(), pct) {
            *last = (label.to_string(), pct);
            self.emit("tool", serde_json::json!({ "name": label, "percent": pct }));
        }
    }

    /// yt-dlp prêt et récent, avec le moteur JavaScript dont il a besoin.
    pub async fn ensure_ytdlp(&self, force_update: bool) -> Result<PathBuf> {
        let _g = self.tools_lock.lock().await;
        let exe = self.dirs.bin.join("yt-dlp.exe");
        let age = std::fs::metadata(&exe).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
        let stale = force_update || age.is_none_or(|a| a > YTDLP_MAX_AGE);
        if stale {
            match download(&self.http, YTDLP_URL, &exe, |f| self.tool_progress("yt-dlp", f)).await {
                Ok(()) => {}
                Err(e) if exe.is_file() => eprintln!("yt-dlp : mise à jour impossible ({e:#}), on garde l'actuel"),
                Err(e) => return Err(e.context("installation de yt-dlp")),
            }
        }
        if self.deno().is_none() {
            self.fetch_zip(DENO_URL, "deno", |n| n.ends_with("deno.exe")).await?;
        }
        Ok(exe)
    }

    /// Commande yt-dlp avec les options communes.
    pub fn ytdlp_cmd(&self, exe: &Path) -> tokio::process::Command {
        let mut c = util::command(exe);
        let mut path = vec![self.dirs.bin.clone()];
        path.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()));
        if let Ok(p) = std::env::join_paths(path) {
            c.env("PATH", p);
        }
        c.env("PYTHONIOENCODING", "utf-8").args([
            "--ignore-config",
            "--no-warnings",
            "--encoding",
            "utf-8",
            // Certificats de Windows plutôt que la liste embarquée : passe derrière
            // un antivirus sans désactiver la vérification.
            "--compat-options",
            "no-certifi",
        ]);
        c
    }

    pub fn cookie_file(&self) -> PathBuf {
        self.dirs.data.join("youtube-cookies.txt")
    }

    pub fn save_cookies(&self, text: &str) -> Result<()> {
        let body: Vec<&str> = text
            .lines()
            .filter(|l| !l.trim_start().starts_with("# Netscape") && !l.trim_start().starts_with("# HTTP Cookie"))
            .collect();
        if !body.iter().any(|l| l.contains("\tTRUE\t") || l.contains("\tFALSE\t")) {
            bail!("Ce n'est pas un fichier cookies.txt (format Netscape attendu).");
        }
        if !text.contains("youtube.com") && !text.contains("google.com") {
            bail!("Aucun cookie YouTube dans ce fichier.");
        }
        let out = format!("# Netscape HTTP Cookie File\n{}\n", body.join("\n").trim());
        util::write_atomic(&self.cookie_file(), out.as_bytes())?;
        Ok(())
    }

    pub async fn tool_versions(self: &Arc<Self>) -> serde_json::Value {
        let ver = |p: Option<PathBuf>, arg: &'static str| async move {
            let out = util::command(p?).arg(arg).output().await.ok()?;
            let s = String::from_utf8_lossy(&out.stdout).lines().next().unwrap_or("").trim().to_string();
            Some(s)
        };
        let yt = Some(self.dirs.bin.join("yt-dlp.exe")).filter(|p| p.is_file());
        let (y, f, d) = tokio::join!(ver(yt, "--version"), ver(self.ffmpeg(), "-version"), ver(self.deno(), "--version"));
        let short = |s: Option<String>, i: usize| s.map(|s| s.split(' ').nth(i).unwrap_or(&s).to_string());
        serde_json::json!({ "ytdlp": y, "ffmpeg": short(f, 2), "deno": short(d, 1), "cookies": self.cookie_file().is_file() })
    }
}
