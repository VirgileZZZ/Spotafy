//! Lecture et écriture des tags et pochettes intégrés aux fichiers (lofty).

use crate::util;
use anyhow::{Context, Result};
use lofty::{
    config::{ParseOptions, WriteOptions},
    file::{AudioFile, TaggedFileExt},
    picture::{MimeType, Picture, PictureType},
    probe::Probe,
    tag::{Accessor, ItemKey, Tag, TagExt},
};
use std::path::Path;

#[derive(Default, Debug, Clone)]
pub struct Meta {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub genre: String,
    pub year: u32,
    pub track_no: u32,
    pub duration: f64,
    pub cover: bool,
    pub lyrics: bool,
}

fn open(path: &Path, covers: bool) -> Result<lofty::file::TaggedFile> {
    let mut o = ParseOptions::new();
    let o = o.read_cover_art(covers);
    Ok(Probe::open(path)?.options(o).guess_file_type()?.read()?)
}

pub fn read(path: &Path) -> Meta {
    let mut m = Meta::default();
    let Ok(f) = open(path, true) else { return m };
    m.duration = f.properties().duration().as_secs_f64();
    for t in f.tags() {
        let set = |dst: &mut String, v: Option<String>| {
            if dst.is_empty() {
                if let Some(v) = v {
                    *dst = v.trim_matches(['\0', ' ', '\n', '\r']).to_string();
                }
            }
        };
        set(&mut m.title, t.title().map(|c| c.to_string()));
        set(&mut m.artist, t.artist().map(|c| c.to_string()));
        set(&mut m.album, t.album().map(|c| c.to_string()));
        set(&mut m.genre, t.genre().map(|c| c.to_string()));
        if m.year == 0 {
            m.year = [ItemKey::RecordingDate, ItemKey::Year, ItemKey::ReleaseDate]
                .into_iter()
                .find_map(|k| t.get_string(k).and_then(|s| s.get(..4)).and_then(|s| s.parse().ok()))
                .unwrap_or(0);
        }
        if m.track_no == 0 {
            m.track_no = t.track().unwrap_or(0);
        }
        m.cover |= t.picture_count() > 0;
        m.lyrics |= embedded_lyrics_in(t).is_some();
    }
    m
}

fn embedded_lyrics_in(t: &Tag) -> Option<String> {
    [ItemKey::Lyrics, ItemKey::UnsyncLyrics]
        .into_iter()
        .find_map(|k| t.get_string(k))
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
}

pub fn embedded_lyrics(path: &Path) -> Option<String> {
    open(path, false).ok()?.tags().iter().find_map(embedded_lyrics_in)
}

/// Pochette intégrée : (type MIME, octets).
pub fn cover(path: &Path) -> Option<(String, Vec<u8>)> {
    let f = open(path, true).ok()?;
    let pics: Vec<&Picture> = f.tags().iter().flat_map(|t| t.pictures()).collect();
    let p = pics.iter().find(|p| p.pic_type() == PictureType::CoverFront).or(pics.first())?;
    Some((sniff_mime(p.data()).to_string(), p.data().to_vec()))
}

pub fn sniff_mime(b: &[u8]) -> &'static str {
    match b {
        [0x89, b'P', b'N', b'G', ..] => "image/png",
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => "image/webp",
        [b'G', b'I', b'F', ..] => "image/gif",
        _ => "image/jpeg",
    }
}

#[derive(Default, Debug, Clone)]
pub struct Edit {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub year: Option<u32>,
    pub genre: Option<String>,
    /// Octets JPEG.
    pub cover: Option<Vec<u8>>,
}

pub fn write(path: &Path, e: &Edit) -> Result<()> {
    let mut f = open(path, true).context("format de fichier non modifiable")?;
    let kind = f.primary_tag_type();
    if f.primary_tag().is_none() {
        f.insert_tag(Tag::new(kind));
    }
    let tag = f.primary_tag_mut().context("tags non pris en charge")?;
    let text = |tag: &mut Tag, key: ItemKey, v: &Option<String>| {
        if let Some(v) = v {
            tag.remove_key(key);
            if !v.trim().is_empty() {
                tag.insert_text(key, v.trim().to_string());
            }
        }
    };
    text(tag, ItemKey::TrackTitle, &e.title);
    text(tag, ItemKey::TrackArtist, &e.artist);
    text(tag, ItemKey::AlbumTitle, &e.album);
    text(tag, ItemKey::Genre, &e.genre);
    if let Some(y) = e.year {
        text(tag, ItemKey::RecordingDate, &Some(if y > 0 { y.to_string() } else { String::new() }));
    }
    if let Some(c) = &e.cover {
        while tag.picture_count() > 0 {
            tag.remove_picture(0);
        }
        tag.push_picture(
            Picture::unchecked(c.clone())
                .pic_type(PictureType::CoverFront)
                .mime_type(MimeType::Jpeg)
                .build(),
        );
    }
    // ID3v2.3 : la version que l'Explorateur et le Lecteur multimédia lisent le mieux.
    let mut o = WriteOptions::default();
    let o = o.use_id3v23(true);
    tag.save_to_path(path, o).context("écriture des tags impossible")?;
    Ok(())
}

/// Image quelconque → JPEG carré (recadré au centre) de `max` pixels au plus.
pub fn square_jpeg(bytes: &[u8], max: u32) -> Result<Vec<u8>> {
    let img = image::load_from_memory(bytes)?;
    let (w, h) = (img.width(), img.height());
    let side = w.min(h);
    let img = img.crop_imm((w - side) / 2, (h - side) / 2, side, side);
    let img = if side > max { img.resize_exact(max, max, image::imageops::FilterType::Triangle) } else { img };
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 88).encode_image(&img.to_rgb8())?;
    Ok(out)
}

/// Titre et artiste à afficher quand le fichier n'a pas de tags.
pub fn from_file_name(path: &Path) -> (String, String) {
    let (a, t) = util::split_artist_title(&util::clean_title(&util::stem_of(path)));
    (a, t)
}
