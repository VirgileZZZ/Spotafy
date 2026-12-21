//! Volume perçu (EBU R128) et forme d'onde de chaque morceau.

use crate::{util, App};
use anyhow::{bail, Context, Result};
use ebur128::{EbuR128, Mode};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, path::Path, process::Stdio, sync::Arc, time::Duration};
use tokio::io::AsyncReadExt;

pub const BARS: usize = 400;

#[derive(Clone, Serialize, Deserialize)]
pub struct Analysis {
    size: u64,
    /// Volume intégré, en LUFS.
    pub lufs: f32,
    /// Crête, de 0 à 1 (et au-delà si le fichier sature).
    pub peak: f32,
    /// Une lettre par barre, de « 0 » à « _ » (64 niveaux).
    pub wave: String,
}

pub type Cache = HashMap<String, Analysis>;

pub fn load(p: &Path) -> Cache {
    std::fs::read(p).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn wave_string(blocks: &[f32]) -> String {
    if blocks.is_empty() {
        return String::new();
    }
    let bars: Vec<f32> = (0..BARS)
        .map(|i| {
            let a = i * blocks.len() / BARS;
            let b = ((i + 1) * blocks.len() / BARS).max(a + 1).min(blocks.len());
            blocks[a..b].iter().sum::<f32>() / (b - a) as f32
        })
        .collect();
    let max = bars.iter().copied().fold(1e-6, f32::max);
    bars.iter().map(|v| (b'0' + ((v / max).powf(0.8) * 63.0).round() as u8) as char).collect()
}

async fn analyse(ffmpeg: &Path, file: &Path, size: u64) -> Result<Analysis> {
    let mut child = util::command(ffmpeg)
        .args(["-v", "error", "-nostdin", "-threads", "1", "-i"])
        .arg(file)
        .args(["-map", "0:a:0", "-ac", "2", "-ar", "48000", "-f", "f32le", "-"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut out = child.stdout.take().context("ffmpeg")?;
    let mut meter = EbuR128::new(2, 48000, Mode::I | Mode::SAMPLE_PEAK)?;
    let (mut buf, mut fill) = (vec![0u8; 9600 * 4], 0usize); // 100 ms stéréo
    let mut blocks = Vec::new();
    let mut samples = vec![0f32; 9600];
    loop {
        let n = out.read(&mut buf[fill..]).await?;
        fill += n;
        if fill == buf.len() || n == 0 {
            let whole = fill / 8 * 2;
            for (s, b) in samples.iter_mut().zip(buf[..whole * 4].chunks_exact(4)) {
                *s = f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
            }
            if whole > 0 {
                meter.add_frames_f32(&samples[..whole])?;
                blocks.push((samples[..whole].iter().map(|s| s * s).sum::<f32>() / whole as f32).sqrt());
            }
            fill = 0;
            if n == 0 {
                break;
            }
        }
    }
    if !child.wait().await?.success() || blocks.is_empty() {
        bail!("décodage impossible");
    }
    let lufs = meter.loudness_global()? as f32;
    let peak = meter.sample_peak(0)?.max(meter.sample_peak(1)?) as f32;
    Ok(Analysis { size, lufs: if lufs.is_finite() { lufs } else { -70.0 }, peak, wave: wave_string(&blocks) })
}

impl App {
    /// Analyse d'un morceau, calculée au besoin.
    pub async fn analysis_of(&self, id: &str) -> Result<Analysis> {
        let (t, path) = self.track_path(id).context("Morceau introuvable")?;
        if let Some(a) = self.analysis.lock().get(&t.rel).filter(|a| a.size == t.size) {
            return Ok(a.clone());
        }
        let ff = self.ffmpeg().context("ffmpeg n'est pas installé")?;
        let a = tokio::time::timeout(Duration::from_secs(300), analyse(&ff, &path, t.size)).await??;
        self.analysis.lock().insert(t.rel.clone(), a.clone());
        Ok(a)
    }

    fn save_analysis(&self) {
        let b = serde_json::to_vec(&*self.analysis.lock());
        if let Ok(b) = b {
            let _ = util::write_atomic(&self.dirs.data.join("analysis.json"), &b);
        }
    }

    /// Tâche de fond : analyse doucement tout ce qui ne l'a pas été.
    pub async fn analysis_loop(self: Arc<Self>) {
        use futures_util::StreamExt;
        let failed = parking_lot::Mutex::new(std::collections::HashSet::<(String, u64)>::new());
        loop {
            let todo: Vec<_> = {
                let done = self.analysis.lock();
                let bad = failed.lock();
                self.lib
                    .tracks()
                    .into_iter()
                    .filter(|t| done.get(&t.rel).is_none_or(|a| a.size != t.size) && !bad.contains(&(t.rel.clone(), t.size)))
                    .collect()
            };
            if self.ffmpeg().is_some() {
                for group in todo.chunks(24) {
                    futures_util::stream::iter(group)
                        .for_each_concurrent(2, |t| async {
                            if self.analysis_of(&t.id).await.is_err() {
                                failed.lock().insert((t.rel.clone(), t.size));
                            }
                        })
                        .await;
                    self.save_analysis();
                }
            }
            self.analysis_wake.notified().await;
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waveform_has_fixed_length_and_range() {
        let w = wave_string(&(0..1234).map(|i| i as f32 / 1234.0).collect::<Vec<_>>());
        assert_eq!(w.len(), BARS);
        assert!(w.bytes().all(|b| (b'0'..=b'0' + 63).contains(&b)));
        assert!(w.as_bytes()[399] > w.as_bytes()[0]);
        assert_eq!(wave_string(&[0.5; 3]).len(), BARS);
    }
}
