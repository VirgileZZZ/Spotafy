//! File de téléchargement : recherche, yt-dlp, conversion, tags, rangement.

use crate::{
    lyrics, tags,
    util::{self, norm},
    yt::{self, Hit, Wanted},
    App,
};
use anyhow::{anyhow, bail, Context, Result};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        atomic::{AtomicU32, AtomicU64, Ordering},
        Arc, LazyLock,
    },
    time::Duration,
};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};

const WORKERS: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Queued,
    Searching,
    Downloading,
    Finishing,
    Done,
    /// Déjà dans la bibliothèque.
    Exists,
    Error,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub id: String,
    pub hit: Hit,
    pub playlist: Option<String>,
    pub status: Status,
    pub percent: f32,
    pub error: String,
    pub track_id: Option<String>,
}

#[derive(Default)]
pub struct Downloads {
    pub jobs: parking_lot::Mutex<Vec<Job>>,
    wake: tokio::sync::Notify,
    last_emit: AtomicU64,
    /// Refus consécutifs de YouTube, et pauses déjà prises.
    blocked: AtomicU32,
    pause_until: AtomicU64,
}

static PROGRESS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"SPT\s+([\d.]+)%").unwrap());

/// YouTube bloque l'accès (et non : la vidéo pose problème).
fn is_blocked(e: &str) -> bool {
    ["HTTP Error 403", "HTTP Error 429", "Sign in to confirm", "not a bot", "needs to be reloaded"].iter().any(|s| e.contains(s))
}

fn friendly(e: &str) -> String {
    if e.contains("Sign in to confirm your age") {
        "Vidéo réservée aux adultes : importe tes cookies YouTube dans les réglages.".into()
    } else if e.contains("not a bot") || e.contains("Sign in to confirm") {
        "YouTube demande une vérification : importe tes cookies dans Réglages › Téléchargements.".into()
    } else if e.contains("Video unavailable") || e.contains("Private video") {
        "Cette vidéo n'est plus disponible.".into()
    } else if is_blocked(e) {
        "YouTube refuse le téléchargement pour le moment. Réessaie dans quelques minutes.".into()
    } else {
        e.trim_start_matches("ERROR: ").chars().take(220).collect()
    }
}

impl App {
    pub fn load_downloads(&self) {
        let jobs: Vec<Job> = std::fs::read(self.dirs.data.join("downloads.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        *self.dl.jobs.lock() = jobs
            .into_iter()
            .map(|mut j| {
                if !matches!(j.status, Status::Done | Status::Exists | Status::Error) {
                    j.status = Status::Queued;
                    j.percent = 0.0;
                }
                j
            })
            .collect();
    }

    fn save_downloads(&self) {
        let b = serde_json::to_vec(&*self.dl.jobs.lock());
        if let Ok(b) = b {
            let _ = util::write_atomic(&self.dirs.data.join("downloads.json"), &b);
        }
    }

    pub fn downloads_json(&self) -> Value {
        let paused = self.dl.pause_until.load(Ordering::Relaxed).saturating_sub(util::now_ms()) / 1000;
        json!({ "jobs": *self.dl.jobs.lock(), "pausedFor": paused })
    }

    fn emit_downloads(&self, force: bool) {
        let now = util::now_ms();
        if force || now.saturating_sub(self.dl.last_emit.load(Ordering::Relaxed)) > 250 {
            self.dl.last_emit.store(now, Ordering::Relaxed);
            self.emit("downloads", self.downloads_json());
        }
    }

    pub fn enqueue(&self, hits: Vec<Hit>, playlist: Option<String>) -> usize {
        let mut n = 0;
        {
            let mut jobs = self.dl.jobs.lock();
            for hit in hits {
                let same = |j: &Job| {
                    if hit.video_id.is_empty() { j.hit.title == hit.title && j.hit.artist == hit.artist } else { j.hit.video_id == hit.video_id }
                };
                // Déjà en file : inutile de le demander deux fois.
                if jobs.iter().any(|j| same(j) && j.playlist == playlist && !matches!(j.status, Status::Done | Status::Exists | Status::Error)) {
                    continue;
                }
                jobs.retain(|j| !same(j) || j.playlist != playlist);
                jobs.push(Job {
                    id: util::random_id("dl_"),
                    hit,
                    playlist: playlist.clone(),
                    status: Status::Queued,
                    percent: 0.0,
                    error: String::new(),
                    track_id: None,
                });
                n += 1;
            }
        }
        self.save_downloads();
        self.emit_downloads(true);
        for _ in 0..WORKERS {
            self.dl.wake.notify_one();
        }
        n
    }

    pub fn retry_downloads(&self, id: Option<&str>) {
        for j in self.dl.jobs.lock().iter_mut() {
            if j.status == Status::Error && id.is_none_or(|i| i == j.id) {
                j.status = Status::Queued;
                j.error.clear();
                j.percent = 0.0;
            }
        }
        self.save_downloads();
        self.emit_downloads(true);
        self.dl.wake.notify_waiters();
        self.dl.wake.notify_one();
    }

    /// Retire des lignes : une précise (l'annule si elle est en cours), ou toutes les terminées.
    pub fn remove_downloads(&self, id: Option<&str>) {
        self.dl.jobs.lock().retain(|j| match id {
            Some(i) => j.id != i,
            None => !matches!(j.status, Status::Done | Status::Exists | Status::Error),
        });
        self.save_downloads();
        self.emit_downloads(true);
    }

    pub fn cancel_queued(&self) {
        self.dl.jobs.lock().retain(|j| j.status != Status::Queued);
        self.save_downloads();
        self.emit_downloads(true);
    }

    fn update(&self, id: &str, f: impl FnOnce(&mut Job)) -> bool {
        let mut jobs = self.dl.jobs.lock();
        match jobs.iter_mut().find(|j| j.id == id) {
            Some(j) => {
                f(j);
                true
            }
            None => false,
        }
    }

    pub fn start_downloads(self: &Arc<Self>) {
        for n in 0..WORKERS {
            let app = self.clone();
            tokio::spawn(async move { app.worker(n).await });
        }
    }

    async fn worker(self: Arc<Self>, n: usize) {
        loop {
            let wait = self.dl.pause_until.load(Ordering::Relaxed).saturating_sub(util::now_ms());
            if wait > 0 {
                tokio::time::sleep(Duration::from_millis(wait.min(5000))).await;
                self.emit_downloads(true);
                continue;
            }
            let next = {
                let mut jobs = self.dl.jobs.lock();
                jobs.iter_mut().find(|j| j.status == Status::Queued).map(|j| {
                    j.status = Status::Searching;
                    j.clone()
                })
            };
            let Some(job) = next else {
                self.dl.wake.notified().await;
                continue;
            };
            self.emit_downloads(true);
            let tmp = self.dirs.tmp.join(format!("dl{n}"));
            let _ = std::fs::remove_dir_all(&tmp);
            let _ = std::fs::create_dir_all(&tmp);
            let res = self.run_job(&job, &tmp).await;
            let _ = std::fs::remove_dir_all(&tmp);
            match res {
                Ok((status, rel)) => {
                    self.dl.blocked.store(0, Ordering::Relaxed);
                    if let Some(pl) = &job.playlist {
                        self.store.lock().edit(pl, |p| p.paths.push(rel.clone()));
                    }
                    self.update(&job.id, |j| {
                        j.status = status;
                        j.percent = 100.0;
                        j.track_id = Some(util::hash_id(&rel));
                    });
                    self.emit("library", json!({}));
                }
                Err(e) => {
                    let msg = format!("{e:#}");
                    let blocked = is_blocked(&msg) && !msg.contains("your age");
                    // Après trois refus d'affilée, insister ne ferait qu'aggraver : pause.
                    let streak = if blocked { self.dl.blocked.fetch_add(1, Ordering::Relaxed) + 1 } else { 0 };
                    let pause = streak >= 3 && streak <= 12;
                    if pause {
                        let secs = 60 * u64::from(streak - 2).min(5);
                        self.dl.pause_until.store(util::now_ms() + secs * 1000, Ordering::Relaxed);
                    }
                    self.update(&job.id, |j| {
                        if pause {
                            j.status = Status::Queued;
                            j.percent = 0.0;
                        } else {
                            j.status = Status::Error;
                            j.error = friendly(&msg);
                        }
                    });
                }
            }
            self.save_downloads();
            self.emit_downloads(true);
        }
    }

    /// Morceau déjà présent (même titre, même artiste principal).
    fn find_existing(&self, h: &Hit) -> Option<String> {
        let first = |a: &str| norm(a.split([',', '&']).next().unwrap_or(""));
        let (t, a) = (norm(&h.title), first(&h.artist));
        if t.is_empty() || a.is_empty() {
            return None;
        }
        self.lib.tracks().iter().find(|x| norm(&x.title) == t && first(&x.artist) == a).map(|x| x.rel.clone())
    }

    async fn run_job(self: &Arc<Self>, job: &Job, tmp: &Path) -> Result<(Status, String)> {
        let mut hit = job.hit.clone();
        if hit.video_id.is_empty() || hit.song {
            if let Some(rel) = self.find_existing(&hit) {
                return Ok((Status::Exists, rel));
            }
        }
        if hit.video_id.is_empty() {
            let w = Wanted { title: hit.title.clone(), artist: hit.artist.clone(), album: hit.album.clone(), duration: hit.duration };
            let found = yt::best_match(&self.http, &w).await?.context("Aucun résultat ne correspond à ce titre")?;
            // Les tags de la playlist d'origine priment sur ceux de YouTube.
            hit = Hit {
                title: w.title,
                artist: if w.artist.is_empty() { found.artist } else { w.artist },
                album: if w.album.is_empty() { found.album } else { w.album },
                ..found
            };
        }
        let exe = self.ensure_ytdlp(false).await?;
        let ff = self.ensure_ffmpeg().await?;
        self.update(&job.id, |j| {
            j.status = Status::Downloading;
            j.hit = hit.clone();
        });
        self.emit_downloads(true);

        let raw = self.fetch_audio(&exe, &hit.video_id, &job.id, tmp).await?;
        if !self.update(&job.id, |j| {
            j.status = Status::Finishing;
            j.percent = 100.0;
        }) {
            bail!("annulé");
        }
        self.emit_downloads(true);

        let info: Value = std::fs::read(tmp.join("a.info.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        if !hit.song && job.hit.video_id == hit.video_id {
            complete_from_video(&mut hit, &info);
        }

        let format = self.settings.read().format.clone();
        let out = tmp.join(format!("out.{format}"));
        convert(&ff, &raw, &out, &format, info["acodec"].as_str().unwrap_or("")).await?;

        let cover = self.fetch_cover(&hit).await;
        let year = info["release_year"].as_u64().unwrap_or(0) as u32;
        let edit = tags::Edit {
            title: Some(hit.title.clone()),
            artist: Some(hit.artist.clone()),
            album: Some(hit.album.clone()).filter(|a| !a.is_empty()),
            year: Some(year).filter(|y| *y > 0),
            genre: None,
            cover,
        };
        let o = out.clone();
        tokio::task::spawn_blocking(move || tags::write(&o, &edit)).await??;

        let base = util::safe_name(&if hit.artist.is_empty() { hit.title.clone() } else { format!("{} - {}", hit.artist, hit.title) });
        let dest = place(&out, &self.music_dir(), &base, &format)?;
        let rel = dest.file_name().unwrap_or_default().to_string_lossy().into_owned();

        if self.settings.read().auto_lyrics {
            if let Ok(Some(t)) = lyrics::lrclib(&self.http, &hit.title, &hit.artist, f64::from(hit.duration)).await {
                let _ = lyrics::save(&dest, &t, None);
            }
        }
        self.rescan_async().await;
        Ok((Status::Done, rel))
    }

    /// Lance yt-dlp, du profil le plus simple au plus permissif.
    async fn fetch_audio(&self, exe: &Path, video: &str, job: &str, tmp: &Path) -> Result<PathBuf> {
        static ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[\w-]{11}$").unwrap());
        if !ID.is_match(video) {
            bail!("identifiant de vidéo invalide");
        }
        let cookies = self.cookie_file();
        let ck = cookies.to_string_lossy().into_owned();
        let mut profiles: Vec<Vec<&str>> = vec![vec![]];
        if cookies.is_file() {
            profiles.push(vec!["--cookies", &ck]);
        }
        profiles.push(vec!["--extractor-args", "youtube:player_client=tv,mweb"]);
        // Flux HLS : muxés, mais souvent les seuls à passer quand le reste est refusé.
        profiles.push(vec!["-f", "93/94/95/96/b[protocol^=m3u8]"]);

        let mut first_err = None;
        for extra in profiles {
            for e in std::fs::read_dir(tmp)?.flatten() {
                let _ = std::fs::remove_file(e.path());
            }
            let mut c = self.ytdlp_cmd(exe);
            c.args(["-f", "ba[ext=m4a][abr>=100]/ba[abr>=100]/ba[ext=m4a]/ba/b"])
                .args(["--no-playlist", "--newline", "--no-mtime", "--write-info-json", "--no-continue"])
                .args(["--retries", "4", "--fragment-retries", "4", "--concurrent-fragments", "4"])
                .args(["--progress-template", "download:SPT %(progress._percent_str)s"])
                .args(&extra)
                .arg("-o")
                .arg(tmp.join("a.%(ext)s"))
                .arg("--")
                .arg(format!("https://www.youtube.com/watch?v={video}"))
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            let mut child = c.spawn().context("lancement de yt-dlp")?;
            let mut lines = BufReader::new(child.stdout.take().context("yt-dlp")?).lines();
            let mut stderr = child.stderr.take().context("yt-dlp")?;
            let errs = tokio::spawn(async move {
                let mut b = Vec::new();
                let _ = stderr.read_to_end(&mut b).await;
                String::from_utf8_lossy(&b).into_owned()
            });
            let status = tokio::time::timeout(Duration::from_secs(20 * 60), async {
                while let Ok(Some(l)) = lines.next_line().await {
                    let Some(p) = PROGRESS.captures(&l).and_then(|c| c[1].parse::<f32>().ok()) else { continue };
                    if !self.update(job, |j| j.percent = p) {
                        return Err(anyhow!("annulé")); // retiré de la liste : on tue yt-dlp
                    }
                    self.emit_downloads(false);
                }
                Ok(child.wait().await?)
            })
            .await
            .context("téléchargement trop long")??;
            let err = errs.await.unwrap_or_default();
            if status.success() {
                let f = std::fs::read_dir(tmp)?
                    .flatten()
                    .map(|e| e.path())
                    .find(|p| util::stem_of(p) == "a" && !matches!(util::ext_of(p).as_str(), "json" | "part" | "ytdl"));
                return f.context("fichier audio introuvable");
            }
            let line = err.lines().rev().find(|l| l.starts_with("ERROR")).or(err.lines().last()).unwrap_or("yt-dlp a échoué").to_string();
            let fatal = line.contains("Video unavailable") || line.contains("Private video");
            first_err.get_or_insert(anyhow!(line));
            if fatal {
                break;
            }
        }
        Err(first_err.unwrap_or_else(|| anyhow!("yt-dlp a échoué")))
    }

    async fn image(&self, url: &str) -> Option<Vec<u8>> {
        let r = self.http.get(url).timeout(Duration::from_secs(15)).send().await.ok()?.error_for_status().ok()?;
        let b = r.bytes().await.ok()?;
        self.cover_jpeg(b.to_vec()).await
    }

    /// Image quelconque → pochette JPEG carrée. ffmpeg prend le relais pour les
    /// formats rares : YouTube sert parfois de l'AVIF sous le nom « .webp ».
    pub async fn cover_jpeg(&self, bytes: Vec<u8>) -> Option<Vec<u8>> {
        let bytes = Arc::new(bytes);
        let b = bytes.clone();
        if let Some(j) = tokio::task::spawn_blocking(move || tags::square_jpeg(&b, 800).ok()).await.ok()? {
            return Some(j);
        }
        let ff = self.ffmpeg()?;
        let src = self.dirs.tmp.join(util::random_id("img"));
        let png = src.with_extension("png");
        std::fs::write(&src, &*bytes).ok()?;
        let o = util::command(ff).args(["-v", "error", "-y", "-i"]).arg(&src).args(["-frames:v", "1"]).arg(&png).output().await;
        let out = o.ok().filter(|o| o.status.success()).and_then(|_| std::fs::read(&png).ok());
        let _ = std::fs::remove_file(&src);
        let _ = std::fs::remove_file(&png);
        let out = out?;
        tokio::task::spawn_blocking(move || tags::square_jpeg(&out, 800).ok()).await.ok()?
    }

    /// Pochette d'album si on en trouve une, sinon la miniature recadrée au carré.
    async fn fetch_cover(&self, h: &Hit) -> Option<Vec<u8>> {
        if h.song && !h.cover.is_empty() {
            if let Some(b) = self.image(&h.cover).await {
                return Some(b);
            }
        }
        if let Some(u) = self.itunes_cover(&h.title, &h.artist, h.duration).await {
            if let Some(b) = self.image(&u).await {
                return Some(b);
            }
        }
        for q in ["maxresdefault", "hqdefault"] {
            if let Some(b) = self.image(&format!("https://i.ytimg.com/vi/{}/{q}.jpg", h.video_id)).await {
                return Some(b);
            }
        }
        None
    }

    /// Catalogue public d'Apple : n'accepte que titre ET artiste concordants.
    pub async fn itunes_cover(&self, title: &str, artist: &str, duration: u32) -> Option<String> {
        let first = artist.split([',', '&']).next()?.trim();
        if first.is_empty() {
            return None;
        }
        let v: Value = self
            .http
            .get("https://itunes.apple.com/search")
            .query(&[("entity", "song"), ("limit", "8"), ("country", "FR"), ("term", &format!("{first} {title}"))])
            .timeout(Duration::from_secs(8))
            .send()
            .await
            .ok()?
            .json()
            .await
            .ok()?;
        let (t, a) = (norm(title), norm(first));
        v["results"].as_array()?.iter().find_map(|r| {
            let (rt, ra) = (norm(r["trackName"].as_str()?), norm(r["artistName"].as_str()?));
            let close = duration == 0 || (r["trackTimeMillis"].as_u64()? / 1000).abs_diff(u64::from(duration)) <= 6;
            (rt == t && ra.contains(&a) && close)
                .then(|| r["artworkUrl100"].as_str().map(|u| u.replace("100x100bb", "800x800bb")))
                .flatten()
        })
    }
}

/// Titre et artiste d'une vidéo ordinaire, à partir de ses informations.
fn complete_from_video(hit: &mut Hit, info: &Value) {
    let get = |k: &str| info[k].as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    if hit.duration == 0 {
        hit.duration = info["duration"].as_f64().unwrap_or(0.0) as u32;
    }
    let raw = get("title").unwrap_or_else(|| hit.title.clone());
    let (a, t) = util::split_artist_title(&util::clean_title(&raw));
    let channel = get("channel").unwrap_or_else(|| hit.artist.clone());
    let channel = channel.trim_end_matches(" - Topic").trim_end_matches("VEVO").trim().to_string();
    // « track » n'existe que si YouTube a identifié le morceau ; sur un remix il
    // désigne l'original, donc on ne le croit que s'il est bien dans le titre.
    match get("track").filter(|x| norm(&raw).contains(&norm(x)) && norm(&t).len() <= norm(x).len() + 2) {
        Some(track) => {
            hit.title = track;
            hit.artist = get("artist").unwrap_or(if a.is_empty() { channel } else { a });
        }
        None => {
            hit.title = t;
            hit.artist = if a.is_empty() { channel } else { a };
        }
    }
    if let Some(al) = get("album") {
        hit.album = al;
    }
}

pub async fn convert(ff: &Path, input: &Path, out: &Path, format: &str, acodec: &str) -> Result<()> {
    let copy = match format {
        "m4a" => acodec.starts_with("mp4a") || acodec == "aac",
        "opus" => acodec == "opus",
        "mp3" => acodec == "mp3",
        _ => false,
    };
    let mut c = util::command(ff);
    c.args(["-v", "error", "-y", "-i"]).arg(input).args(["-map", "0:a:0", "-map_metadata", "-1"]);
    match (copy, format) {
        (true, _) => c.args(["-c", "copy"]),
        (_, "mp3") => c.args(["-c:a", "libmp3lame", "-q:a", "0"]),
        (_, "opus") => c.args(["-c:a", "libopus", "-b:a", "160k"]),
        _ => c.args(["-c:a", "aac", "-b:a", "192k"]),
    };
    if format == "m4a" {
        c.args(["-movflags", "+faststart"]);
    }
    let o = c.arg(out).output().await.context("lancement de ffmpeg")?;
    if !o.status.success() {
        bail!("conversion audio : {}", String::from_utf8_lossy(&o.stderr).lines().last().unwrap_or("échec"));
    }
    Ok(())
}

/// Déplace le fichier fini dans la bibliothèque sans jamais écraser l'existant.
fn place(src: &Path, dir: &Path, base: &str, ext: &str) -> Result<PathBuf> {
    static LOCK: parking_lot::Mutex<()> = parking_lot::Mutex::new(());
    let _g = LOCK.lock();
    let mut dest = dir.join(format!("{base}.{ext}"));
    let mut n = 2;
    while dest.exists() {
        dest = dir.join(format!("{base} ({n}).{ext}"));
        n += 1;
    }
    // Copie sous un nom ignoré par le scan, puis renommage : jamais de fichier à moitié écrit.
    let part = dir.join(format!("{base}.{ext}.spotafy"));
    std::fs::copy(src, &part).with_context(|| format!("écriture dans {}", dir.display()))?;
    std::fs::rename(&part, &dest)?;
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_titles_become_tags() {
        let mut h = Hit { title: "x".into(), ..Default::default() };
        complete_from_video(&mut h, &json!({"title":"Tame Impala - Let It Happen (Official Video)","channel":"tameimpalaVEVO","duration":467.0}));
        assert_eq!((h.artist.as_str(), h.title.as_str(), h.duration), ("Tame Impala", "Let It Happen", 467));

        // Remix : YouTube annonce l'original, on garde le titre de la vidéo.
        let mut h = Hit::default();
        complete_from_video(&mut h, &json!({"title":"MONTAGEM ALQUIMIA (Slowed)","channel":"TrapMusicHDTV","track":"MONTAGEM ALQUIMIA","artist":"h6itam"}));
        assert_eq!((h.artist.as_str(), h.title.as_str()), ("TrapMusicHDTV", "MONTAGEM ALQUIMIA (Slowed)"));
    }

    #[test]
    fn placing_never_overwrites() {
        let d = tempfile::tempdir().unwrap();
        let src = d.path().join("s");
        std::fs::write(&src, b"a").unwrap();
        assert_eq!(place(&src, d.path(), "X", "m4a").unwrap().file_name().unwrap(), "X.m4a");
        assert_eq!(place(&src, d.path(), "X", "m4a").unwrap().file_name().unwrap(), "X (2).m4a");
    }
}
