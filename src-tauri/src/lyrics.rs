//! Paroles : fichiers voisins, tags, LRCLIB, modèle de langage local.

use crate::{
    library::{sidecar, Track},
    tags,
    util::{self, norm},
    App,
};
use anyhow::{bail, Context, Result};
use regex::Regex;
use serde::Serialize;
use serde_json::{json, Value};
use std::{path::Path, sync::LazyLock, time::Duration};

static TIMED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^[ \t]*\[\d{1,3}:\d{2}(?:[.:]\d{1,3})?\]").unwrap());
static MARKER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^\[spotafy-ai(?::([^\]]*))?\][ \t]*\r?\n?").unwrap());

#[derive(Serialize, Default)]
pub struct Lyrics {
    pub text: String,
    pub synced: bool,
    /// Produites automatiquement (whisper ou modèle de langage), et par quoi.
    pub ai: Option<String>,
    pub source: &'static str,
}

pub fn is_synced(t: &str) -> bool {
    TIMED.is_match(t)
}

pub fn read(audio: &Path) -> Lyrics {
    for (ext, source) in [("lrc", "file"), ("txt", "file")] {
        let Some(b) = sidecar(audio, &[ext]).and_then(|p| std::fs::read(p).ok()) else { continue };
        let raw = util::decode_text(&b);
        let ai = MARKER.captures(&raw).map(|c| c.get(1).map_or(String::new(), |m| m.as_str().to_string()));
        let text = MARKER.replace(&raw, "").trim().to_string();
        if !text.is_empty() {
            return Lyrics { synced: is_synced(&text), text, ai, source };
        }
    }
    match tags::embedded_lyrics(audio) {
        Some(t) => Lyrics { synced: is_synced(&t), text: t, ai: None, source: "tag" },
        None => Lyrics::default(),
    }
}

/// Écrit les paroles à côté du morceau : .lrc si synchronisées, .txt sinon.
pub fn save(audio: &Path, text: &str, ai: Option<&str>) -> Result<()> {
    let target = audio.with_extension(if is_synced(text) { "lrc" } else { "txt" });
    let body = match ai {
        Some(m) => format!("[spotafy-ai:{m}]\n{}\n", text.trim()),
        None => format!("{}\n", text.trim()),
    };
    util::write_atomic(&target, body.as_bytes())?;
    Ok(())
}

pub fn delete(audio: &Path) -> Result<bool> {
    let mut n = false;
    for e in ["lrc", "txt"] {
        if let Some(p) = sidecar(audio, &[e]) {
            trash::delete(&p).context("suppression impossible")?;
            n = true;
        }
    }
    Ok(n)
}

/// Choisit, parmi les réponses de LRCLIB, celle qui correspond vraiment.
fn pick(list: &[Value], title: &str, artist: &str, duration: f64) -> Option<String> {
    let (t, a) = (norm(title), norm(artist.split([',', '&']).next().unwrap_or("")));
    let mut best: Option<(i32, String)> = None;
    for v in list {
        let synced = v["syncedLyrics"].as_str().filter(|s| !s.trim().is_empty());
        let Some(text) = synced.or(v["plainLyrics"].as_str().filter(|s| !s.trim().is_empty())) else { continue };
        let (vt, va) = (norm(v["trackName"].as_str().unwrap_or("")), norm(v["artistName"].as_str().unwrap_or("")));
        if vt.is_empty() || !(vt == t || vt.contains(&t) || t.contains(&vt)) {
            continue;
        }
        let artist_ok = !a.is_empty() && !va.is_empty() && (va.contains(&a) || a.contains(&va) || t.contains(&va));
        let gap = (v["duration"].as_f64().unwrap_or(0.0) - duration).abs();
        // Sans artiste concordant, seule une durée identique rassure.
        if !artist_ok && (duration <= 0.0 || gap > 2.0) {
            continue;
        }
        // Une synchro d'une autre version tomberait toujours à côté.
        if synced.is_some() && duration > 0.0 && gap > 8.0 {
            continue;
        }
        let s = i32::from(synced.is_some()) * 50 + i32::from(artist_ok) * 30 + i32::from(vt == t) * 20 - gap.min(20.0) as i32;
        if best.as_ref().is_none_or(|b| s > b.0) {
            best = Some((s, text.to_string()));
        }
    }
    best.map(|b| b.1)
}

pub async fn lrclib(http: &reqwest::Client, title: &str, artist: &str, duration: f64) -> Result<Option<String>> {
    let title = util::clean_title(title);
    let first = artist.split([',', '&']).next().unwrap_or("").trim();
    let mut queries: Vec<Vec<(&str, String)>> = vec![];
    if !first.is_empty() {
        queries.push(vec![("track_name", title.clone()), ("artist_name", first.to_string())]);
    }
    queries.push(vec![("q", format!("{first} {title}").trim().to_string())]);
    for q in queries {
        let l: Vec<Value> = http
            .get("https://lrclib.net/api/search")
            .query(&q)
            .timeout(Duration::from_secs(12))
            .send()
            .await
            .context("LRCLIB est injoignable")?
            .error_for_status()?
            .json()
            .await?;
        if let Some(t) = pick(&l, &title, artist, duration) {
            return Ok(Some(t));
        }
    }
    Ok(None)
}

/// Dernier recours : un modèle local récite de mémoire, sans synchronisation.
pub async fn from_llm(app: &App, t: &Track) -> Result<String> {
    let (endpoint, model) = {
        let s = app.settings.read();
        (s.ai_endpoint.trim_end_matches('/').to_string(), s.ai_model.clone())
    };
    let prompt = format!(
        "Tu restitues les paroles de chansons que tu connais déjà.\n\nTitre : {}\nArtiste : {}\nAlbum : {}\n\n\
         Consignes :\n- Si tu ne connais pas ce morceau avec certitude, réponds exactement NO_LYRICS.\n\
         - N'invente jamais de paroles pour combler un trou.\n- Sinon, écris uniquement les paroles, une ligne par vers, \
         sans horodatage, Markdown ni commentaire.",
        t.title, t.artist, t.album
    );
    let v: Value = app
        .http
        .post(format!("{endpoint}/v1/chat/completions"))
        .timeout(Duration::from_secs(180))
        .json(&json!({ "model": model, "temperature": 0.2, "max_tokens": 1600, "stream": false,
            "messages": [{ "role": "user", "content": prompt }] }))
        .send()
        .await
        .with_context(|| format!("aucun modèle ne répond sur {endpoint}"))?
        .error_for_status()?
        .json()
        .await?;
    let raw = v.pointer("/choices/0/message/content").and_then(Value::as_str).unwrap_or("");
    let text: Vec<&str> = raw.lines().filter(|l| !l.trim_start().starts_with("```")).collect();
    let text = TIMED.replace_all(text.join("\n").trim(), "").trim().to_string();
    if text.is_empty() || text.to_uppercase().contains("NO_LYRICS") {
        bail!("Le modèle ne connaît pas ce morceau.");
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_right_song_and_version() {
        let l = vec![
            json!({"trackName":"Sparks","artistName":"Piano Tribute","duration":300.0,"syncedLyrics":"[00:01.00]faux"}),
            json!({"trackName":"Sparks","artistName":"Coldplay","duration":260.0,"syncedLyrics":"[00:01.00]live"}),
            json!({"trackName":"Sparks","artistName":"Coldplay","duration":227.0,"syncedLyrics":"[00:01.00]bon"}),
        ];
        assert_eq!(pick(&l, "Sparks", "Coldplay", 227.0).unwrap(), "[00:01.00]bon");
        assert!(pick(&l, "Yellow", "Coldplay", 227.0).is_none());
        assert!(pick(&l[..1], "Sparks", "Coldplay", 227.0).is_none());
    }

    #[test]
    fn marker_and_sync_detection() {
        let d = tempfile::tempdir().unwrap();
        let a = d.path().join("x.mp3");
        save(&a, "[00:01.00]salut", Some("whisper:small")).unwrap();
        let l = read(&a);
        assert!(l.synced);
        assert_eq!(l.ai.as_deref(), Some("whisper:small"));
        assert_eq!(l.text, "[00:01.00]salut");
        assert!(!is_synced("rendez-vous à [20:30]"));
    }
}
