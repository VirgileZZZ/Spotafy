//! Recherche YouTube et YouTube Music, sans passer par yt-dlp (≈ 0,3 s).

use crate::util::{norm, parse_duration};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const UA: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36";

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Hit {
    pub video_id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration: u32,
    pub cover: String,
    /// Fiche « chanson » officielle, par opposition à une vidéo quelconque.
    pub song: bool,
}

fn collect<'a>(v: &'a Value, key: &str, out: &mut Vec<&'a Value>) {
    match v {
        Value::Object(m) => {
            for (k, v) in m {
                if k == key { out.push(v) } else { collect(v, key, out) }
            }
        }
        Value::Array(a) => a.iter().for_each(|v| collect(v, key, out)),
        _ => {}
    }
}

fn runs(v: &Value) -> Vec<&str> {
    v["runs"].as_array().map(|a| a.iter().filter_map(|r| r["text"].as_str()).collect()).unwrap_or_default()
}

/// `…=w60-h60-l90-rj` → même image en 800 px.
pub fn big_cover(url: &str) -> String {
    match url.rsplit_once("=w") {
        Some((base, _)) => format!("{base}=w800-h800-l90-rj"),
        None => url.to_string(),
    }
}

fn parse_song(v: &Value) -> Option<Hit> {
    let cols = v["flexColumns"].as_array()?;
    let col = |i: usize| &cols.get(i).unwrap_or(&Value::Null)["musicResponsiveListItemFlexColumnRenderer"]["text"];
    let id = v.pointer("/overlay/musicItemThumbnailOverlayRenderer/content/musicPlayButtonRenderer/playNavigationEndpoint/watchEndpoint/videoId")
        .or_else(|| v.pointer("/playlistItemData/videoId"))?
        .as_str()?;
    let line = runs(col(1)).concat();
    let mut parts: Vec<&str> = line.split(" • ").map(str::trim).filter(|s| !s.is_empty()).collect();
    let duration = parts.last().and_then(|s| parse_duration(s)).unwrap_or(0);
    if duration > 0 {
        parts.pop();
    }
    let thumbs = v.pointer("/thumbnail/musicThumbnailRenderer/thumbnail/thumbnails")?.as_array()?;
    Some(Hit {
        video_id: id.to_string(),
        title: runs(col(0)).concat(),
        artist: parts.first().map(|s| s.replace(" et ", ", ").replace(" & ", ", ")).unwrap_or_default(),
        album: parts.get(1).map(|s| s.to_string()).unwrap_or_default(),
        duration,
        cover: thumbs.last().and_then(|t| t["url"].as_str()).map(big_cover).unwrap_or_default(),
        song: true,
    })
}

fn parse_video(v: &Value) -> Option<Hit> {
    let id = v["videoId"].as_str()?;
    Some(Hit {
        video_id: id.to_string(),
        title: runs(&v["title"]).concat(),
        artist: runs(&v["ownerText"]).concat(),
        duration: parse_duration(v["lengthText"]["simpleText"].as_str()?)?,
        cover: format!("https://i.ytimg.com/vi/{id}/mqdefault.jpg"),
        ..Hit::default()
    })
}

async fn call(http: &reqwest::Client, host: &str, client: Value, q: &str, params: &str) -> Result<Value> {
    Ok(http
        .post(format!("https://{host}/youtubei/v1/search?prettyPrint=false"))
        .header("Origin", format!("https://{host}"))
        .header("User-Agent", UA)
        .timeout(std::time::Duration::from_secs(12))
        .json(&json!({ "context": { "client": client }, "query": q, "params": params }))
        .send()
        .await
        .context("YouTube est injoignable, vérifie ta connexion")?
        .error_for_status()?
        .json()
        .await?)
}

pub async fn songs(http: &reqwest::Client, q: &str) -> Result<Vec<Hit>> {
    let c = json!({ "clientName": "WEB_REMIX", "clientVersion": "1.20261201.01.00", "hl": "fr", "gl": "FR" });
    let v = call(http, "music.youtube.com", c, q, "EgWKAQIIAWoKEAkQBRAKEAMQBA==").await?;
    let mut l = vec![];
    collect(&v, "musicResponsiveListItemRenderer", &mut l);
    Ok(l.into_iter().filter_map(parse_song).collect())
}

pub async fn videos(http: &reqwest::Client, q: &str) -> Result<Vec<Hit>> {
    let c = json!({ "clientName": "WEB", "clientVersion": "2.20261201.01.00", "hl": "fr", "gl": "FR" });
    let v = call(http, "www.youtube.com", c, q, "EgIQAQ==").await?;
    let mut l = vec![];
    collect(&v, "videoRenderer", &mut l);
    Ok(l.into_iter().filter_map(parse_video).collect())
}

/// Ce qu'on veut trouver, venu d'une playlist importée.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Wanted {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration: u32,
}

const VARIANTS: &[&str] = &[
    "live", "concert", "cover", "remix", "sped up", "slowed", "nightcore", "karaoke", "instrumental", "reaction",
    "mashup", "8d audio", "1 hour", "extended", "acoustic", "hardstyle",
];

pub fn score(h: &Hit, w: &Wanted, rank: usize) -> i32 {
    let (ht, ha) = (norm(&h.title), norm(&h.artist));
    let (wt, wa) = (norm(&w.title), norm(&w.artist));
    let bare = norm(w.title.split(['(', '[']).next().unwrap_or(""));
    let mut s = -(rank as i32) * 2 + if h.song { 15 } else { 0 };
    let first = norm(w.artist.split([',', '&', '/']).next().unwrap_or(""));
    if !first.is_empty() && (ha.contains(&first) || ht.contains(&first)) {
        s += 35;
    } else if !wa.is_empty() {
        s -= 25;
    }
    if ht == wt {
        s += 35;
    } else if !bare.is_empty() && ht.contains(&bare) {
        s += 25;
    } else {
        s -= 20;
    }
    let wanted = format!(" {wt} {wa} ");
    let have = format!(" {ht} ");
    for v in VARIANTS {
        let v = format!(" {v} ");
        if have.contains(&v) != wanted.contains(&v) {
            s -= 30;
        }
    }
    if w.duration > 0 && h.duration > 0 {
        s += match h.duration.abs_diff(w.duration) {
            0..=3 => 35,
            4..=10 => 20,
            11..=25 => -5,
            _ => -60,
        };
    }
    s
}

/// Meilleure correspondance : fiches officielles d'abord, vidéos ensuite.
pub async fn best_match(http: &reqwest::Client, w: &Wanted) -> Result<Option<Hit>> {
    let first = w.artist.split([',', '&']).next().unwrap_or("").trim();
    let q = format!("{first} {}", w.title).trim().to_string();
    let pick = |hits: Vec<Hit>| {
        hits.into_iter().enumerate().map(|(i, h)| (score(&h, w, i), h)).max_by_key(|x| x.0)
    };
    let a = pick(songs(http, &q).await?);
    if let Some((s, h)) = &a {
        if *s >= 60 {
            return Ok(Some(h.clone()));
        }
    }
    let b = pick(videos(http, &q).await?);
    Ok(a.into_iter().chain(b).max_by_key(|x| x.0).filter(|x| x.0 >= 10).map(|x| x.1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(title: &str, artist: &str, duration: u32, song: bool) -> Hit {
        Hit { title: title.into(), artist: artist.into(), duration, song, ..Hit::default() }
    }

    #[test]
    fn prefers_the_original_over_variants() {
        let w = Wanted { title: "Sparks".into(), artist: "Coldplay".into(), duration: 227, ..Default::default() };
        let good = score(&hit("Sparks", "Coldplay", 227, true), &w, 2);
        assert!(good > score(&hit("Sparks (Live)", "Coldplay", 240, true), &w, 0));
        assert!(good > score(&hit("Sparks - piano cover", "Someone", 227, false), &w, 0));
        assert!(good >= 60);
    }

    #[test]
    fn keeps_the_variant_when_it_is_wanted() {
        let w = Wanted { title: "MONTAGEM ALQUIMIA (Slowed)".into(), ..Default::default() };
        assert!(
            score(&hit("MONTAGEM ALQUIMIA (Slowed)", "X", 268, false), &w, 1)
                > score(&hit("MONTAGEM ALQUIMIA", "X", 120, true), &w, 0)
        );
    }

    #[test]
    fn parses_song_cards() {
        let v = json!({
            "overlay": {"musicItemThumbnailOverlayRenderer": {"content": {"musicPlayButtonRenderer": {
                "playNavigationEndpoint": {"watchEndpoint": {"videoId": "WKZO-CWeOVA"}}}}}},
            "thumbnail": {"musicThumbnailRenderer": {"thumbnail": {"thumbnails": [{"url": "https://yt3.x/abc=w60-h60-l90-rj"}]}}},
            "flexColumns": [
                {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "BIRDS OF A FEATHER"}]}}},
                {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [
                    {"text": "Billie Eilish"}, {"text": " • "}, {"text": "HIT ME HARD AND SOFT"}, {"text": " • "}, {"text": "3:31"}]}}}
            ]});
        let h = parse_song(&v).unwrap();
        assert_eq!((h.artist.as_str(), h.album.as_str(), h.duration), ("Billie Eilish", "HIT ME HARD AND SOFT", 211));
        assert_eq!(h.cover, "https://yt3.x/abc=w800-h800-l90-rj");
    }
}
