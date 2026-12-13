//! Speech recognition for speaking exercises.
//!
//! A recording from the browser (WebM/Ogg/MP4) is converted to 16 kHz mono
//! WAV with ffmpeg and sent to a whisper.cpp server (`whisper/`), which
//! returns what it heard. The app scores the transcript against the sentence
//! itself (`lingo_core::speech`). Recordings aren't stored.

use anyhow::{Context, bail};
use lingo_core::Lang;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::sync::Semaphore;

/// Longest recording passed on, in seconds.
const MAX_SECONDS: &str = "20";

#[derive(Clone)]
pub struct Speech {
    client: reqwest::Client,
    url: String,
    ffmpeg_bin: String,
    /// The GPU does one at a time; others wait rather than pile up.
    permits: Arc<Semaphore>,
}

/// A short example in each language's usual spelling, which nudges Whisper
/// to write numbers as words and keep accents and punctuation, the way the
/// sentences are written. It isn't the sentence being practised, so it
/// doesn't make Whisper hear what it expects.
fn style_prompt(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => "Hola, ¿qué tal? Tengo veintidós años y vivo en la calle Cinco de Mayo, número tres.",
        Lang::Fr => "Bonjour, ça va ? J'ai vingt-deux ans et j'habite au numéro trois, rue de la Paix.",
    }
}

impl Speech {
    pub fn new(url: &str, ffmpeg_bin: &str) -> Speech {
        Speech {
            client: reqwest::Client::builder()
                .timeout(Duration::from_secs(60))
                .build()
                .expect("HTTP client"),
            url: format!("{}/inference", url.trim_end_matches('/')),
            ffmpeg_bin: ffmpeg_bin.to_string(),
            permits: Arc::new(Semaphore::new(1)),
        }
    }

    /// What Whisper heard in `audio` (any format ffmpeg reads from a pipe).
    pub async fn transcribe(&self, lang: Lang, audio: Vec<u8>) -> anyhow::Result<String> {
        let wav = self.to_wav(audio).await?;
        let _permit = self.permits.acquire().await?;
        let form = reqwest::multipart::Form::new()
            .part(
                "file",
                reqwest::multipart::Part::bytes(wav)
                    .file_name("speech.wav")
                    .mime_str("audio/wav")?,
            )
            .text("language", lang.code())
            .text("prompt", style_prompt(lang))
            .text("temperature", "0.0")
            .text("response_format", "json");
        let resp = self
            .client
            .post(&self.url)
            .multipart(form)
            .send()
            .await
            .context("reaching the speech recogniser")?;
        let status = resp.status();
        let body: serde_json::Value = resp.json().await.context("reading the speech recogniser's reply")?;
        if !status.is_success() {
            bail!("speech recogniser returned {status}: {body}");
        }
        let text = body["text"]
            .as_str()
            .context("no text in the speech recogniser's reply")?;
        Ok(clean_transcript(text))
    }

    /// Convert to 16 kHz mono WAV, the input whisper.cpp expects. Only pipes
    /// are allowed, so a crafted upload can't make ffmpeg open files or URLs.
    async fn to_wav(&self, audio: Vec<u8>) -> anyhow::Result<Vec<u8>> {
        let mut child = Command::new(&self.ffmpeg_bin)
            .args(["-loglevel", "error", "-protocol_whitelist", "pipe", "-i", "pipe:0"])
            .args([
                "-t",
                MAX_SECONDS,
                "-vn",
                "-ar",
                "16000",
                "-ac",
                "1",
                "-f",
                "wav",
                "pipe:1",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .with_context(|| format!("starting {}", self.ffmpeg_bin))?;
        let mut stdin = child.stdin.take().context("ffmpeg stdin")?;
        let feed = tokio::spawn(async move {
            // ffmpeg may stop reading early (past MAX_SECONDS); that's fine.
            let _ = stdin.write_all(&audio).await;
        });
        let out = tokio::time::timeout(Duration::from_secs(30), child.wait_with_output())
            .await
            .context("ffmpeg took too long")??;
        let _ = feed.await;
        if !out.status.success() || out.stdout.len() < 1000 {
            bail!(
                "couldn't read the recording: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(out.stdout)
    }
}

/// Drop Whisper's annotations such as `[BLANK_AUDIO]` or `(música)`, which
/// describe the recording rather than words said, and tidy the spacing.
fn clean_transcript(text: &str) -> String {
    let mut out = String::new();
    let mut depth = 0u32;
    for c in text.chars() {
        match c {
            '[' | '(' => depth += 1,
            ']' | ')' => depth = depth.saturating_sub(1),
            c if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::clean_transcript;

    #[test]
    fn annotations_are_dropped() {
        assert_eq!(clean_transcript(" [BLANK_AUDIO]"), "");
        assert_eq!(
            clean_transcript(" ¡Buenas tardes! (música)  adiós."),
            "¡Buenas tardes! adiós."
        );
    }
}
