//! Lecture d'une playlist à importer : lien Spotify ou YouTube, ou texte collé.

use crate::{
    util::{self, parse_duration},
    yt::{Hit, UA},
    App,
};
use anyhow::{bail, Context, Result};
use futures_util::StreamExt;
use regex::Regex;
use serde::Serialize;
use serde_json::Value;
use std::{sync::LazyLock, time::Duration};

static SP_LIST: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(playlist|album)[/:]([A-Za-z0-9]{22})").unwrap());
static SP_TRACK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:spotify:track:|open\.spotify\.com/(?:intl-[a-z]{2}/)?track/)([A-Za-z0-9]{22})").unwrap());
static YT_LIST: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"youtu(?:be\.com|\.be)/\S*[?&]list=([\w-]+)").unwrap());
static YT_VIDEO: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:youtube\.com/(?:watch\?(?:\S*&)?v=|shorts/)|youtu\.be/)([\w-]{11})").unwrap());
static NEXT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?s)<script id="__NEXT_DATA__" type="application/json">(.*?)</script>"#).unwrap());
static YEAR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(19|20)\d{2}\b").unwrap());

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Import {
    pub name: String,
    pub tracks: Vec<Hit>,
    /// Message à afficher quand la liste est peut-être incomplète.
    pub note: String,
}

impl App {
    async fn spotify_entity(&self, kind: &str, id: &str) -> Result<Value> {
        let html = self
            .http
            .get(format!("https://open.spotify.com/embed/{kind}/{id}"))
            .header("User-Agent", UA)
            .timeout(Duration::from_secs(20))
            .send()
            .await
            .context("Spotify est injoignable")?
            .text()
            .await?;
        let j: Value = serde_json::from_str(&NEXT.captures(&html).context("page Spotify illisible")?[1])?;
        let e = j.pointer("/props/pageProps/state/data/entity").cloned().unwrap_or_default();
        if e.is_null() {
            bail!("Cette page Spotify est privée ou n'existe plus.");
        }
        Ok(e)
    }

    async fn spotify_track(&self, id: String) -> Result<Hit> {
        let e = self.spotify_entity("track", &id).await?;
        let artists: Vec<&str> = e["artists"].as_array().into_iter().flatten().filter_map(|a| a["name"].as_str()).collect();
        Ok(Hit {
            title: e["title"].as_str().or(e["name"].as_str()).context("morceau introuvable")?.to_string(),
            artist: artists.join(", "),
            duration: (e["duration"].as_u64().unwrap_or(0) / 1000) as u32,
            ..Hit::default()
        })
    }

    pub async fn resolve_import(&self, text: &str) -> Result<Import> {
        let text = text.trim();
        if text.is_empty() {
            bail!("Colle un lien ou une liste de morceaux.");
        }
        let ids: Vec<String> = SP_TRACK.captures_iter(text).map(|c| c[1].to_string()).collect();
        if !ids.is_empty() {
            let total = ids.len();
            let tracks: Vec<Hit> = futures_util::stream::iter(ids)
                .map(|id| self.spotify_track(id))
                .buffered(6)
                .filter_map(|r| async { r.ok() })
                .collect()
                .await;
            let missing = total - tracks.len();
            let note = if missing > 0 { format!("{missing} lien(s) illisible(s) sur {total}.") } else { String::new() };
            return Ok(Import { name: "Import Spotify".into(), tracks, note });
        }
        if let Some(c) = SP_LIST.captures(text) {
            let e = self.spotify_entity(&c[1], &c[2]).await?;
            let s = |v: &Value| v.as_str().unwrap_or("").to_string();
            let tracks: Vec<Hit> = e["trackList"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|t| Hit {
                    title: s(&t["title"]),
                    artist: s(&t["subtitle"]).replace('\u{a0}', " "),
                    duration: (t["duration"].as_u64().unwrap_or(0) / 1000) as u32,
                    ..Hit::default()
                })
                .filter(|h| !h.title.is_empty())
                .collect();
            if tracks.is_empty() {
                bail!("Cette playlist est privée ou vide.");
            }
            let note = if tracks.len() >= 90 {
                "Spotify ne montre publiquement que les 100 premiers titres. Pour le reste : dans l'appli Spotify, \
                 Ctrl+A puis Ctrl+C dans la playlist, et colle ici."
                    .into()
            } else {
                String::new()
            };
            return Ok(Import { name: s(&e["title"]).trim().to_string(), tracks, note });
        }
        if let Some(c) = YT_LIST.captures(text) {
            return self.youtube_playlist(&c[1]).await;
        }
        let vids: Vec<Hit> = YT_VIDEO
            .captures_iter(text)
            .map(|c| Hit { video_id: c[1].to_string(), title: format!("Vidéo {}", &c[1]), cover: format!("https://i.ytimg.com/vi/{}/mqdefault.jpg", &c[1]), ..Hit::default() })
            .collect();
        if !vids.is_empty() {
            return Ok(Import { name: "Import YouTube".into(), tracks: vids, note: String::new() });
        }
        if text.starts_with("http") {
            bail!("Lien non reconnu : utilise un lien Spotify ou YouTube.");
        }
        Ok(Import { name: "Import".into(), tracks: parse_text(text), note: String::new() })
    }

    async fn youtube_playlist(&self, id: &str) -> Result<Import> {
        let exe = self.ensure_ytdlp(false).await?;
        let out = tokio::time::timeout(
            Duration::from_secs(120),
            self.ytdlp_cmd(&exe)
                .args(["--flat-playlist", "-J", "--"])
                .arg(format!("https://www.youtube.com/playlist?list={id}"))
                .output(),
        )
        .await
        .context("YouTube ne répond pas")??;
        let v: Value = serde_json::from_slice(&out.stdout).context("Playlist YouTube privée ou introuvable")?;
        let tracks = v["entries"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|e| {
                let vid = e["id"].as_str()?;
                Some(Hit {
                    video_id: vid.to_string(),
                    title: e["title"].as_str()?.to_string(),
                    artist: e["channel"].as_str().unwrap_or("").trim_end_matches(" - Topic").to_string(),
                    duration: e["duration"].as_f64().unwrap_or(0.0) as u32,
                    cover: format!("https://i.ytimg.com/vi/{vid}/mqdefault.jpg"),
                    ..Hit::default()
                })
            })
            .collect();
        Ok(Import { name: v["title"].as_str().unwrap_or("Import YouTube").to_string(), tracks, note: String::new() })
    }
}

fn is_date(l: &str) -> bool {
    let low = l.to_lowercase();
    YEAR.is_match(l) || low.starts_with("il y a ") || low.ends_with(" ago") || ["hier", "aujourd'hui", "yesterday", "today"].contains(&low.as_str())
}

/// Texte collé : soit la liste copiée depuis Spotify (plusieurs lignes par
/// morceau, terminées par la durée), soit une ligne « Artiste - Titre ».
pub fn parse_text(text: &str) -> Vec<Hit> {
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).collect();
    if lines.iter().any(|l| parse_duration(l).is_some()) {
        let (mut out, mut buf) = (vec![], Vec::<&str>::new());
        for l in lines {
            let Some(d) = parse_duration(l) else {
                buf.push(l);
                continue;
            };
            let mut b: Vec<&str> = buf.drain(..).filter(|x| *x != "E" && !x.eq_ignore_ascii_case("explicit")).collect();
            if b.len() > 2 && is_date(b[b.len() - 1]) {
                b.pop();
            }
            // Le numéro n'est retiré que s'il reste titre + artiste + album.
            if b.len() > 3 && b[0].chars().all(|c| c.is_ascii_digit()) {
                b.remove(0);
            }
            let album = if b.len() >= 3 { b.pop().unwrap_or("") } else { "" };
            let artist = if b.len() >= 2 { b.pop().unwrap_or("") } else { "" };
            let title = b.join(" ");
            if !title.is_empty() {
                out.push(Hit { title, artist: artist.into(), album: album.into(), duration: d, ..Hit::default() });
            }
        }
        return out;
    }
    static NUM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d{1,4}[.)]\s+").unwrap());
    lines
        .iter()
        .map(|l| {
            let (artist, title) = util::split_artist_title(&NUM.replace(l, ""));
            Hit { title, artist, ..Hit::default() }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pasted_spotify_rows() {
        let t = parse_text("542\nlucy & les chanteurs\nE\nKrisy, Marc Lavoine\neuphoria\nJun 22, 2026\n4:00\n543\n1987\nAlex G\nTrick\nHier\n2:10");
        assert_eq!(t.len(), 2);
        assert_eq!((t[0].title.as_str(), t[0].artist.as_str(), t[0].album.as_str(), t[0].duration), ("lucy & les chanteurs", "Krisy, Marc Lavoine", "euphoria", 240));
        assert_eq!((t[1].title.as_str(), t[1].artist.as_str()), ("1987", "Alex G"));
    }

    #[test]
    fn pasted_lines() {
        let t = parse_text("  1. girl in red — we fell in love in october\nColdplay - Sparks\nZombie");
        assert_eq!((t[0].artist.as_str(), t[0].title.as_str()), ("girl in red", "we fell in love in october"));
        assert_eq!((t[1].artist.as_str(), t[1].title.as_str()), ("Coldplay", "Sparks"));
        assert_eq!((t[2].artist.as_str(), t[2].title.as_str()), ("", "Zombie"));
    }

    #[test]
    fn link_shapes() {
        assert_eq!(&YT_LIST.captures("https://www.youtube.com/watch?v=abc&list=PL123-x").unwrap()[1], "PL123-x");
        assert_eq!(&YT_VIDEO.captures("https://youtu.be/WKZO-CWeOVA?t=3").unwrap()[1], "WKZO-CWeOVA");
        assert_eq!(&SP_LIST.captures("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M?si=1").unwrap()[2], "37i9dQZF1DXcBWIGoYBM5M");
    }
}
