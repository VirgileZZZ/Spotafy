//! Dossiers de l'application et réglages persistants.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const APP_ID: &str = "com.virgilezzz.spotafy";

#[derive(Clone, Debug)]
pub struct Dirs {
    /// Réglages, playlists, index (sauvegardés avec le profil).
    pub data: PathBuf,
    /// Pochettes réduites, fichiers convertis : supprimable sans perte.
    pub cache: PathBuf,
    /// yt-dlp, Deno, ffmpeg, whisper.
    pub bin: PathBuf,
    pub tmp: PathBuf,
    /// Dossier « Musique » de Windows.
    pub music: PathBuf,
}

impl Dirs {
    pub fn resolve() -> Self {
        // SPOTAFY_HOME isole complètement une instance (tests).
        let (data, local, music) = match std::env::var_os("SPOTAFY_HOME").map(PathBuf::from) {
            Some(h) => (h.join("data"), h.join("local"), h.join("Music")),
            None => (
                dirs::config_dir().unwrap_or_default().join(APP_ID),
                dirs::data_local_dir().unwrap_or_default().join(APP_ID),
                dirs::audio_dir()
                    .or_else(|| dirs::home_dir().map(|h| h.join("Music")))
                    .unwrap_or_default(),
            ),
        };
        let d = Dirs {
            data,
            cache: local.join("cache"),
            bin: local.join("bin"),
            tmp: local.join("tmp"),
            music,
        };
        let _ = std::fs::remove_dir_all(&d.tmp);
        for p in [&d.data, &d.cache, &d.bin, &d.tmp, &d.music] {
            let _ = std::fs::create_dir_all(p);
        }
        d
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub music_dir: PathBuf,
    /// m4a (lu partout, copié sans perte depuis YouTube), mp3 ou opus.
    pub format: String,
    pub auto_lyrics: bool,
    pub close_to_tray: bool,
    pub phone_enabled: bool,
    pub phone_token: String,
    pub whisper_model: String,
    pub whisper_backend: String,
    pub whisper_lang: String,
    pub ai_enabled: bool,
    pub ai_endpoint: String,
    pub ai_model: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            music_dir: PathBuf::new(),
            format: "m4a".into(),
            auto_lyrics: true,
            close_to_tray: true,
            phone_enabled: false,
            phone_token: String::new(),
            whisper_model: "small".into(),
            whisper_backend: "auto".into(),
            whisper_lang: "auto".into(),
            ai_enabled: false,
            ai_endpoint: "http://localhost:8080".into(),
            ai_model: String::new(),
        }
    }
}

impl Settings {
    pub fn load(dirs: &Dirs) -> Self {
        let mut s: Settings = std::fs::read(dirs.data.join("settings.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        if s.music_dir.as_os_str().is_empty() || !s.music_dir.is_dir() {
            s.music_dir = dirs.music.clone();
        }
        if s.phone_token.len() < 32 {
            s.phone_token = format!("{:032x}", rand::random::<u128>());
        }
        s
    }

    pub fn save(&self, dirs: &Dirs) {
        if let Ok(b) = serde_json::to_vec_pretty(self) {
            let _ = crate::util::write_atomic(&dirs.data.join("settings.json"), &b);
        }
    }
}
