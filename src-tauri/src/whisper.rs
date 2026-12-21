//! Transcription des paroles depuis l'audio, avec whisper.cpp.

use crate::{lyrics, tools, util, App};
use anyhow::{bail, Context, Result};
use regex::Regex;
use serde_json::{json, Value};
use std::{
    path::PathBuf,
    process::Stdio,
    sync::{Arc, LazyLock},
};
use tokio::io::AsyncReadExt;

const RELEASE: &str = "https://github.com/ggml-org/whisper.cpp/releases/download/v1.9.2/";
const MODELS_URL: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/";

/// (identifiant, nom, Mo, description)
const MODELS: &[(&str, &str, u32, &str)] = &[
    ("tiny", "Tiny", 78, "Très rapide, peu fiable sur de la musique"),
    ("base", "Base", 148, "Rapide, correct si la voix est bien dégagée"),
    ("small", "Small", 488, "Bon équilibre"),
    ("medium", "Medium", 1530, "Plus précis, plus lent"),
    ("large-v3-turbo-q5_0", "Large v3 Turbo compact", 574, "Le plus précis pour sa taille"),
    ("large-v3-turbo", "Large v3 Turbo", 1620, "Qualité maximale"),
];
/// (identifiant, dossier, archive, Mo)
const BUILDS: &[(&str, &str, &str, u32)] = &[
    ("cpu", "whisper", "whisper-bin-x64.zip", 8),
    ("cuda", "whisper-cuda", "whisper-cublas-12.4.0-bin-x64.zip", 671),
];

static PCT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"progress\s*=\s*(\d+)\s*%").unwrap());

impl App {
    fn whisper_model(&self, id: &str) -> PathBuf {
        self.dirs.bin.join("whisper-models").join(format!("ggml-{id}.bin"))
    }

    fn whisper_cli(&self, build: &str) -> Option<PathBuf> {
        let b = BUILDS.iter().find(|b| b.0 == build)?;
        let d = self.dirs.bin.join(b.1);
        [d.join("whisper-cli.exe"), d.join("Release/whisper-cli.exe"), d.join("bin/whisper-cli.exe")].into_iter().find(|p| p.is_file())
    }

    pub async fn whisper_status(&self) -> Value {
        let gpu = util::command("nvidia-smi").args(["--query-gpu=name", "--format=csv,noheader"]).output().await.ok();
        let gpu = gpu.filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).lines().next().unwrap_or("").trim().to_string());
        let models: Vec<Value> = MODELS
            .iter()
            .map(|m| json!({ "id": m.0, "name": m.1, "size": m.2, "note": m.3, "installed": self.whisper_model(m.0).is_file() }))
            .collect();
        let builds: Vec<Value> =
            BUILDS.iter().map(|b| json!({ "id": b.0, "size": b.3, "installed": self.whisper_cli(b.0).is_some() })).collect();
        json!({ "gpu": gpu, "models": models, "builds": builds })
    }

    fn whisper_event(&self, key: &str, status: &str, percent: u32, step: &str) {
        self.emit("whisper", json!({ "key": key, "status": status, "percent": percent, "step": step }));
    }

    pub async fn install_whisper(&self, kind: &str, id: &str) -> Result<()> {
        let last = parking_lot::Mutex::new(u32::MAX);
        let step = |f: f32| {
            let p = (f * 100.0) as u32;
            if std::mem::replace(&mut *last.lock(), p) != p {
                self.whisper_event(id, "installing", p, "Téléchargement");
            }
        };
        let r = async {
            if kind == "model" {
                let m = MODELS.iter().find(|m| m.0 == id).context("modèle inconnu")?;
                tools::download(&self.http, &format!("{MODELS_URL}ggml-{}.bin", m.0), &self.whisper_model(m.0), step).await
            } else {
                let b = BUILDS.iter().find(|b| b.0 == id).context("moteur inconnu")?;
                let zip = self.dirs.tmp.join(b.2);
                tools::download(&self.http, &format!("{RELEASE}{}", b.2), &zip, step).await?;
                let dest = self.dirs.bin.join(b.1);
                let z = zip.clone();
                tokio::task::spawn_blocking(move || tools::unzip(&z, &dest, false, |_| true)).await??;
                let _ = std::fs::remove_file(&zip);
                Ok(())
            }
        }
        .await;
        match &r {
            Ok(()) => self.whisper_event(id, "done", 100, "Installé"),
            Err(e) => self.whisper_event(id, "error", 0, &format!("{e:#}")),
        }
        r
    }

    pub fn remove_whisper(&self, kind: &str, id: &str) -> Result<()> {
        if kind == "model" {
            let m = MODELS.iter().find(|m| m.0 == id).context("modèle inconnu")?;
            std::fs::remove_file(self.whisper_model(m.0))?;
        } else {
            let b = BUILDS.iter().find(|b| b.0 == id).context("moteur inconnu")?;
            std::fs::remove_dir_all(self.dirs.bin.join(b.1))?;
        }
        Ok(())
    }

    /// Si le modèle choisi n'est pas là, prend le plus précis de ceux qui le sont.
    pub fn select_installed_model(&self) {
        let cur = self.settings.read().whisper_model.clone();
        if self.whisper_model(&cur).is_file() {
            return;
        }
        if let Some(m) = MODELS.iter().rev().find(|m| self.whisper_model(m.0).is_file()) {
            self.settings.write().whisper_model = m.0.into();
            self.settings.read().save(&self.dirs);
        }
    }

    pub fn whisper_ready(&self) -> bool {
        let m = self.settings.read().whisper_model.clone();
        self.whisper_model(&m).is_file() && BUILDS.iter().any(|b| self.whisper_cli(b.0).is_some())
    }

    /// Transcrit un morceau et écrit son .lrc. Un seul à la fois.
    pub async fn transcribe(self: &Arc<Self>, id: &str) -> Result<()> {
        let r = self.transcribe_inner(id).await;
        match &r {
            Ok(()) => self.whisper_event(id, "done", 100, "Terminé"),
            Err(e) => self.whisper_event(id, "error", 0, &format!("{e:#}")),
        }
        r
    }

    async fn transcribe_inner(self: &Arc<Self>, id: &str) -> Result<()> {
        let _g = self.whisper_lock.lock().await;
        let (_, path) = self.track_path(id).context("Morceau introuvable")?;
        let (model, backend, lang) = {
            let s = self.settings.read();
            (s.whisper_model.clone(), s.whisper_backend.clone(), s.whisper_lang.clone())
        };
        let mfile = self.whisper_model(&model);
        if !mfile.is_file() {
            bail!("Installe d'abord un modèle dans Réglages › Paroles.");
        }
        let cli = match backend.as_str() {
            "cpu" => self.whisper_cli("cpu"),
            "cuda" => self.whisper_cli("cuda"),
            _ => self.whisper_cli("cuda").or_else(|| self.whisper_cli("cpu")),
        }
        .context("Installe d'abord un moteur dans Réglages › Paroles.")?;
        let ff = self.ensure_ffmpeg().await?;

        self.whisper_event(id, "running", 2, "Conversion du son");
        let dir = self.dirs.tmp.join("whisper");
        std::fs::create_dir_all(&dir)?;
        let (wav, out) = (dir.join("a.wav"), dir.join("out"));
        let lrc = dir.join("out.lrc");
        let _ = std::fs::remove_file(&lrc);
        let c = util::command(ff).args(["-v", "error", "-y", "-i"]).arg(&path).args(["-map", "0:a:0", "-ac", "1", "-ar", "16000"]).arg(&wav).output().await?;
        if !c.status.success() {
            bail!("conversion du son impossible");
        }
        self.whisper_event(id, "running", 5, "Écoute du morceau");
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).saturating_sub(1).clamp(1, 8);
        let mut child = util::command(&cli)
            .current_dir(cli.parent().context("whisper")?)
            .arg("-m").arg(&mfile).arg("-f").arg(&wav)
            // -mc 0 : sans mémoire du texte précédent. Sinon, sur de la musique, whisper
            // se relit et répète la même phrase inventée jusqu'à la fin du morceau.
            .args(["-mc", "0", "-sns", "--output-lrc", "-l", &lang, "-pp", "-t", &threads.to_string(), "-of"]).arg(&out)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .context("whisper ne démarre pas (il manque peut-être « Microsoft Visual C++ Redistributable x64 »)")?;
        let mut err = child.stderr.take().context("whisper")?;
        let mut buf = [0u8; 4096];
        loop {
            let n = err.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            let s = String::from_utf8_lossy(&buf[..n]);
            if let Some(p) = PCT.captures_iter(&s).last().and_then(|c| c[1].parse::<u32>().ok()) {
                self.whisper_event(id, "running", 5 + p * 93 / 100, "Écoute du morceau");
            }
        }
        if !child.wait().await?.success() {
            bail!("whisper s'est arrêté avant la fin");
        }
        let text = util::decode_text(&std::fs::read(&lrc).context("whisper n'a rien produit")?);
        let _ = std::fs::remove_file(&wav);
        let text = clean(&text);
        if text.is_empty() {
            bail!("Aucune voix détectée : le morceau est sans doute instrumental.");
        }
        lyrics::save(&path, &text.join("\n"), Some(&format!("whisper:{model}")))?;
        Ok(())
    }
}

/// Retire ce que whisper invente : bruitages « [Musique] », phrases fantômes
/// apprises dans des sous-titres de vidéos, et répétitions sans fin.
fn clean(text: &str) -> Vec<&str> {
    static LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\[\d+:\d+[.:]\d+\]\s*([^\s\[\(♪*].*)$").unwrap());
    static NEVER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)amara\.org|sous-titr|subtitle[sd] by|untertitel|thanks? (you )?for watching|we'll be right back|merci d'avoir regard|abonnez-vous").unwrap()
    });
    // Plausibles dans une chanson, suspectes dès qu'elles reviennent seules.
    const DOUBTFUL: &[&str] = &["thank you", "you", "bye", "bye bye", "i'm out", "merci", "okay"];
    let body = |l: &str| LINE.captures(l).map(|c| c[1].trim().trim_end_matches(['.', '!', '?', ',']).to_lowercase());
    let all: Vec<(&str, String)> = text.lines().filter_map(|l| Some((l, body(l)?))).filter(|(l, _)| !NEVER.is_match(l)).collect();
    let doubtful = |b: &str| DOUBTFUL.contains(&b);
    let often = all.iter().filter(|(_, b)| doubtful(b)).count() >= 2;
    let mut out: Vec<(&str, String)> = vec![];
    for (l, b) in all {
        let repeats = out.iter().rev().take_while(|(_, x)| *x == b).count();
        if (often && doubtful(&b)) || repeats >= 4 {
            continue;
        }
        out.push((l, b));
    }
    if out.iter().all(|(_, b)| doubtful(b)) {
        return vec![];
    }
    out.into_iter().map(|(l, _)| l).collect()
}

#[cfg(test)]
mod tests {
    use super::clean;

    #[test]
    fn drops_invented_lines_but_keeps_choruses() {
        let t = "[by:whisper.cpp]\n[00:00.00] Tiki, tiki\n[00:30.00] We'll be right back.\n[01:00.00] Thank you.\n[01:30.00] Thank you.\n[01:40.00] [Musique]\n[02:00.00] Around the world\n[02:04.00] Around the world\n[02:08.00] Around the world";
        assert_eq!(clean(t), ["[00:00.00] Tiki, tiki", "[02:00.00] Around the world", "[02:04.00] Around the world", "[02:08.00] Around the world"]);
        let looped: String = (0..60).map(|i| format!("[{:02}:00.00] I'm a fan of the game.\n", i)).collect();
        assert_eq!(clean(&looped).len(), 4);
        assert!(clean("[00:00.00] Thank you.").is_empty());
        assert_eq!(clean("[00:10.00] Dear love\n[00:20.00] Thank you.").len(), 2);
    }
}
