//! Text-to-speech with Piper, converted to MP3 with ffmpeg. Files are
//! cached by a hash of (voice, text) under `<data>/audio/<id>.mp3`.

use anyhow::{Context, bail};
use lingo_core::Lang;
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::process::Stdio;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

#[derive(Clone)]
pub struct Tts {
    pub piper_bin: String,
    pub ffmpeg_bin: String,
    pub voices: Vec<(Lang, PathBuf)>,
    pub audio_dir: PathBuf,
}

impl Tts {
    pub fn voice(&self, lang: Lang) -> Option<&PathBuf> {
        self.voices.iter().find(|(l, _)| *l == lang).map(|(_, p)| p)
    }

    pub fn has_voice(&self, lang: Lang) -> bool {
        self.voice(lang).is_some()
    }

    /// Synthesize `text` and return the audio ID.
    pub async fn synthesize(&self, lang: Lang, text: &str) -> anyhow::Result<String> {
        let voice = self
            .voice(lang)
            .with_context(|| format!("no Piper voice configured for {lang}"))?;
        let text = text.trim();
        let id = {
            let mut h = Sha256::new();
            h.update(voice.to_string_lossy().as_bytes());
            h.update([0]);
            h.update(text.as_bytes());
            hex::encode(&h.finalize()[..16])
        };
        let mp3 = self.audio_dir.join(format!("{id}.mp3"));
        if tokio::fs::try_exists(&mp3).await.unwrap_or(false) {
            return Ok(id);
        }
        tokio::fs::create_dir_all(&self.audio_dir).await?;
        let wav = self.audio_dir.join(format!("{id}.{}.wav", std::process::id()));

        let mut child = Command::new(&self.piper_bin)
            .arg("--model")
            .arg(voice)
            .arg("--output_file")
            .arg(&wav)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("starting {}", self.piper_bin))?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(text.as_bytes()).await?;
            stdin.write_all(b"\n").await?;
        }
        let out = child.wait_with_output().await?;
        if !out.status.success() {
            bail!("piper failed: {}", String::from_utf8_lossy(&out.stderr));
        }

        let tmp_mp3 = self.audio_dir.join(format!("{id}.{}.tmp.mp3", std::process::id()));
        let out = Command::new(&self.ffmpeg_bin)
            .args(["-y", "-loglevel", "error", "-i"])
            .arg(&wav)
            .args(["-codec:a", "libmp3lame", "-b:a", "64k", "-ac", "1"])
            .arg(&tmp_mp3)
            .output()
            .await
            .with_context(|| format!("starting {}", self.ffmpeg_bin))?;
        let _ = tokio::fs::remove_file(&wav).await;
        if !out.status.success() {
            bail!("ffmpeg failed: {}", String::from_utf8_lossy(&out.stderr));
        }
        tokio::fs::rename(&tmp_mp3, &mp3).await?;
        Ok(id)
    }
}
