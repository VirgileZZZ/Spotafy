//! Petites fonctions partagées : textes, noms de fichiers, processus.

use regex::Regex;
use std::{ffi::OsStr, io::Write, path::Path, sync::LazyLock};
use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};

/// Identifiant stable d'un morceau : FNV-1a 64 bits du chemin relatif.
pub fn hash_id(s: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.to_lowercase().bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

pub fn random_id(prefix: &str) -> String {
    format!("{prefix}{:012x}", rand::random::<u64>() & 0xffff_ffff_ffff)
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Écrit à côté puis renomme : une coupure ne laisse jamais un fichier tronqué.
pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = std::path::PathBuf::from(tmp);
    let mut f = std::fs::File::create(&tmp)?;
    f.write_all(data)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, path)
}

/// Forme comparable d'un texte : sans accents, casse, ponctuation ni lettres
/// « mathématiques » (𝐌𝐎𝐍𝐓𝐀𝐆𝐄𝐌 → montagem).
pub fn norm(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.nfkd().filter(|c| !is_combining_mark(*c)) {
        if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
        } else if !out.ends_with(' ') && !out.is_empty() {
            out.push(' ');
        }
    }
    out.trim_end().to_string()
}

static NOISE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\s*[\(\[][^\)\]]*\b(official|officiel|lyrics?|lyric|paroles|audio|video|vidéo|visuali[sz]er|clip|m/?v|hd|hq|4k|explicit|remaster(ed)?)\b[^\)\]]*[\)\]]").unwrap()
});
static NOISE_TAIL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\s*[|｜]?\s*\b(official\s+(music\s+)?video|official\s+audio|lyric\s+video|clip\s+officiel|visualizer)\b\s*$").unwrap()
});
static SPACES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").unwrap());

/// Retire « (Official Video) », « [HD] »… d'un titre venu de YouTube.
pub fn clean_title(s: &str) -> String {
    let t = NOISE.replace_all(s, "");
    let t = NOISE_TAIL.replace(&t, "");
    let t = SPACES.replace_all(&t, " ");
    let t = t.trim().trim_end_matches(['-', '|', '｜']).trim();
    if t.is_empty() { s.trim().to_string() } else { t.to_string() }
}

/// « Artiste - Titre » → (artiste, titre). Artiste vide si pas de séparateur.
pub fn split_artist_title(s: &str) -> (String, String) {
    for sep in [" - ", " – ", " — "] {
        if let Some((a, t)) = s.split_once(sep) {
            if !a.trim().is_empty() && !t.trim().is_empty() {
                return (a.trim().to_string(), t.trim().to_string());
            }
        }
    }
    (String::new(), s.trim().to_string())
}

/// Nom de fichier accepté par Windows.
pub fn safe_name(s: &str) -> String {
    let t: String = s
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => ' ',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    let t = SPACES.replace_all(&t, " ");
    let t: String = t.trim().chars().take(120).collect();
    let t = t.trim_end_matches(['.', ' ']).to_string();
    let stem = t.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.ends_with(|c: char| c.is_ascii_digit()));
    if t.is_empty() {
        "Sans titre".into()
    } else if reserved {
        format!("_{t}")
    } else {
        t
    }
}

pub fn ext_of(p: &Path) -> String {
    p.extension().and_then(OsStr::to_str).unwrap_or("").to_ascii_lowercase()
}

pub fn stem_of(p: &Path) -> String {
    p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Texte d'un fichier d'encodage inconnu : UTF-8, UTF-16 ou Windows-1252.
pub fn decode_text(b: &[u8]) -> String {
    let utf16 = |b: &[u8], le: bool| {
        let u: Vec<u16> = b
            .chunks_exact(2)
            .map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) })
            .collect();
        String::from_utf16_lossy(&u)
    };
    match b {
        [0xff, 0xfe, r @ ..] => utf16(r, true),
        [0xfe, 0xff, r @ ..] => utf16(r, false),
        [0xef, 0xbb, 0xbf, r @ ..] => String::from_utf8_lossy(r).into_owned(),
        _ => match std::str::from_utf8(b) {
            Ok(s) => s.to_string(),
            Err(_) => b
                .iter()
                .map(|&c| match c {
                    0x80 => '€',
                    0x85 => '…',
                    0x91 => '‘',
                    0x92 => '’',
                    0x93 => '“',
                    0x94 => '”',
                    0x96 => '–',
                    0x97 => '—',
                    0x8c => 'Œ',
                    0x9c => 'œ',
                    c => c as char,
                })
                .collect(),
        },
    }
}

pub fn parse_duration(s: &str) -> Option<u32> {
    let mut total = 0u32;
    let parts: Vec<&str> = s.trim().split(':').collect();
    if !(2..=3).contains(&parts.len()) {
        return None;
    }
    for p in parts {
        if p.is_empty() || p.len() > 3 {
            return None;
        }
        total = total * 60 + p.parse::<u32>().ok()?;
    }
    Some(total)
}

#[cfg(windows)]
const FLAGS: u32 = 0x0800_0000 | 0x0000_4000; // CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY

/// Processus auxiliaire : sans fenêtre noire, priorité basse, tué si abandonné.
pub fn command(bin: impl AsRef<OsStr>) -> tokio::process::Command {
    let mut c = tokio::process::Command::new(bin);
    c.kill_on_drop(true).stdin(std::process::Stdio::null());
    #[cfg(windows)]
    c.creation_flags(FLAGS);
    c
}

pub fn std_command(bin: impl AsRef<OsStr>) -> std::process::Command {
    let mut c = std::process::Command::new(bin);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_are_cleaned() {
        assert_eq!(clean_title("Billie Eilish - Bellyache (Official Audio)"), "Billie Eilish - Bellyache");
        assert_eq!(clean_title("Homer Let The Barts Out ｜ Official Music Video"), "Homer Let The Barts Out");
        assert_eq!(clean_title("BLACK BEATLES HARDSTYLE (SLOWED)"), "BLACK BEATLES HARDSTYLE (SLOWED)");
        assert_eq!(clean_title("(Official Video)"), "(Official Video)");
    }

    #[test]
    fn norm_folds_fancy_letters() {
        assert_eq!(norm("𝐌𝐎𝐍𝐓𝐀𝐆𝐄𝐌  𝐔𝐑𝐀𝐍𝐈𝐔𝐌"), "montagem uranium");
        assert_eq!(norm("Angèle, Damso - Démons"), "angele damso demons");
    }

    #[test]
    fn names_are_valid_on_windows() {
        assert_eq!(safe_name("AC/DC: Back?  "), "AC DC Back");
        assert_eq!(safe_name("con"), "_con");
        assert_eq!(safe_name("..."), "Sans titre");
        assert_eq!(safe_name("../../x"), ".. .. x");
    }

    #[test]
    fn durations() {
        assert_eq!(parse_duration("3:31"), Some(211));
        assert_eq!(parse_duration("1:02:03"), Some(3723));
        assert_eq!(parse_duration("abc"), None);
    }

    #[test]
    fn text_encodings() {
        assert_eq!(decode_text(b"\xff\xfeh\0i\0"), "hi");
        assert_eq!(decode_text(b"\xe9t\xe9"), "été");
        assert_eq!(decode_text("été".as_bytes()), "été");
    }
}
