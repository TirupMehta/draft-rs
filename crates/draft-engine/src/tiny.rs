//! TinyASR, Telegram's multilingual recognizer, as a second engine.
//!
//! One language is recognized per clip, so the engine first asks tinylid which
//! of the installed languages is spoken, then loads the language pack that
//! serves it. Only one pack stays in memory; switching languages unloads the
//! old pack before the new one is read. Packs are gzip on disk and are
//! decompressed in memory when loaded.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use draft_core::tinyasr as catalog;
use draft_core::tinyasr::{SILERO_VAD, TINYLID};
use flate2::read::GzDecoder;
use tinyasr::lid;
use tinyasr::{Files, Models, Word};

use crate::{EngineTimings, Error, Segment, Transcription, TranscriptionOptions};

/// A clip shorter than this needs a more certain language before it is trusted.
const SHORT_CLIP_S: f32 = 2.0;

/// The language identifier must be at least this sure of a clip this short.
fn sure_enough(seconds: f32) -> f32 {
    if seconds < 1.0 {
        0.85
    } else if seconds < SHORT_CLIP_S {
        0.75
    } else {
        0.6
    }
}

/// Below this the identifier's best guess is not used, and the previous
/// language is kept instead.
const GUESS_FLOOR: f32 = 0.4;

/// A TinyASR recognizer backed by the language packs installed in one folder.
pub struct TinyEngine {
    dir: PathBuf,
    identifier: lid::Model,
    vad: Vec<u8>,
    /// Every language code the installed packs serve, catalog order.
    candidates: Vec<&'static str>,
    /// The pack in memory: its catalog id and the loaded models.
    loaded: Option<(&'static str, Models)>,
    /// The language of the last clip the identifier was sure about.
    last_language: Option<&'static str>,
    threads: usize,
    load_time: Duration,
}

impl TinyEngine {
    /// Load tinylid and the voice detector, and note the installed packs.
    /// No language pack is read until a clip needs one.
    pub fn load(dir: &Path, threads: usize) -> Result<Self, Error> {
        let started = Instant::now();
        let packs = catalog::installed_packs(dir);
        if packs.is_empty() {
            return Err(Error::Tiny(
                "no TinyASR language pack is installed".to_owned(),
            ));
        }
        let candidates: Vec<&'static str> = packs
            .iter()
            .flat_map(|pack| pack.languages.iter().copied())
            .collect();

        let identifier_bytes = read_gzip(&dir.join(TINYLID.file_name))?;
        let mut identifier = lid::Model::from_bytes(&identifier_bytes).map_err(tiny_error)?;
        let vad = read_gzip(&dir.join(SILERO_VAD.file_name))?;
        identifier.set_vad(&vad).map_err(tiny_error)?;
        identifier.set_threads(threads);

        let load_time = started.elapsed();
        tracing::info!(
            packs = packs.len(),
            languages = candidates.len(),
            threads,
            load_ms = load_time.as_secs_f64() * 1000.0,
            "TinyASR loaded"
        );
        Ok(Self {
            dir: dir.to_path_buf(),
            identifier,
            vad,
            candidates,
            loaded: None,
            last_language: None,
            threads,
            load_time,
        })
    }

    /// Recognize `pcm` (16 kHz mono, `[-1, 1]`).
    ///
    /// The language is `options.language` when given, otherwise the one
    /// tinylid hears. A clip with no speech returns an empty transcript.
    pub fn transcribe(
        &mut self,
        pcm: &[f32],
        options: &TranscriptionOptions,
    ) -> Result<Transcription, Error> {
        let started = Instant::now();
        if pcm.is_empty() {
            return Ok(Transcription::default());
        }

        let requested = options
            .language
            .as_deref()
            .map(str::trim)
            .filter(|code| !code.is_empty());
        let language = match requested {
            Some(code) => code.to_owned(),
            None => match self.identify(pcm) {
                Some(code) => code,
                None => {
                    return Ok(Transcription {
                        elapsed: started.elapsed(),
                        ..Transcription::default()
                    });
                }
            },
        };

        let pack = catalog::pack_for(&language)
            .ok_or_else(|| Error::Tiny(format!("no installed TinyASR pack serves {language}")))?;
        self.load_pack(pack.spec.id, pack.spec.file_name)?;
        let models = match &self.loaded {
            Some((_, models)) => models,
            None => return Err(Error::Tiny("the language pack did not load".to_owned())),
        };

        let mut run = tinyasr::Transcription::new(models, &language, tinyasr::DEFAULT_BEAM)
            .map_err(tiny_error)?;
        if !options.vocabulary.is_empty() {
            let phrases: Vec<&str> = options.vocabulary.iter().map(String::as_str).collect();
            run.set_context_phrases(&phrases, 0.0);
        }
        run.push(pcm);
        run.finish();
        let mut words = Vec::new();
        for piece in run.by_ref() {
            words.extend(piece);
        }
        let spoken_language = run.lang().to_owned();

        let (text, segments) = assemble(&words);
        Ok(Transcription {
            text,
            language: Some(spoken_language),
            timings: EngineTimings::default(),
            segments,
            elapsed: started.elapsed(),
        })
    }

    /// The language tinylid hears in `pcm`, or `None` when there is no speech.
    ///
    /// A guess the identifier is not sure of falls back to the last language
    /// it was sure of, so a noisy clip cannot switch the language for good.
    fn identify(&mut self, pcm: &[f32]) -> Option<String> {
        let (code, probability) = self.identifier.detect(pcm, &self.candidates)?;
        let seconds = pcm.len() as f32 / tinyasr::SAMPLE_RATE as f32;
        if probability >= sure_enough(seconds) {
            self.last_language = self.candidates.iter().copied().find(|c| *c == code);
            return Some(code);
        }
        if probability >= GUESS_FLOOR {
            return Some(code);
        }
        let fallback = self
            .last_language
            .or_else(|| self.candidates.first().copied())?;
        Some(fallback.to_owned())
    }

    /// Make `id` the pack in memory, unloading the previous one first so at
    /// most one pack is held at a time.
    fn load_pack(&mut self, id: &'static str, file_name: &str) -> Result<(), Error> {
        if matches!(&self.loaded, Some((loaded, _)) if *loaded == id) {
            return Ok(());
        }
        self.loaded = None;
        let started = Instant::now();
        let bytes = read_gzip(&self.dir.join(file_name))?;
        let mut models = Models::load(Files {
            asr: &bytes,
            vad: &self.vad,
        })
        .map_err(tiny_error)?;
        models.set_threads(self.threads);
        tracing::info!(
            pack = id,
            load_ms = started.elapsed().as_secs_f64() * 1000.0,
            "TinyASR language pack loaded"
        );
        self.loaded = Some((id, models));
        Ok(())
    }

    /// TinyASR runs on the CPU.
    pub fn backend(&self) -> &str {
        "cpu"
    }

    pub fn device(&self) -> &str {
        "CPU"
    }

    pub fn load_time(&self) -> Duration {
        self.load_time
    }
}

/// Join the words into text, and make one timed segment per word.
fn assemble(words: &[Word]) -> (String, Vec<Segment>) {
    let mut text = String::new();
    let mut segments = Vec::with_capacity(words.len());
    for word in words {
        let piece = word.text.trim();
        if piece.is_empty() {
            continue;
        }
        if !word.join && !text.is_empty() {
            text.push(' ');
        }
        text.push_str(piece);
        segments.push(Segment {
            text: piece.to_owned(),
            start_ms: (word.start * 1000.0).round() as i64,
            end_ms: (word.end * 1000.0).round() as i64,
        });
    }
    (text, segments)
}

/// Read a gzip file fully into memory.
fn read_gzip(path: &Path) -> Result<Vec<u8>, Error> {
    let file = File::open(path)
        .map_err(|error| Error::Tiny(format!("open {}: {error}", path.display())))?;
    let mut bytes = Vec::new();
    GzDecoder::new(file)
        .read_to_end(&mut bytes)
        .map_err(|error| Error::Tiny(format!("decompress {}: {error}", path.display())))?;
    Ok(bytes)
}

fn tiny_error(message: impl Into<String>) -> Error {
    Error::Tiny(message.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(text: &str, join: bool) -> Word {
        Word {
            text: text.to_owned(),
            start: 0.5,
            end: 0.75,
            join,
        }
    }

    #[test]
    fn short_clips_need_a_surer_language() {
        assert!(sure_enough(0.5) > sure_enough(1.5));
        assert!(sure_enough(1.5) > sure_enough(5.0));
    }

    #[test]
    fn words_join_with_spaces_unless_marked() {
        let words = [
            word("Hel", false),
            word("lo", true),
            word("world.", false),
            word("  ", false),
        ];
        let (text, segments) = assemble(&words);
        assert_eq!(text, "Hello world.");
        assert_eq!(segments.len(), 3);
        assert_eq!(segments[0].text, "Hel");
        assert_eq!(segments[0].start_ms, 500);
        assert_eq!(segments[0].end_ms, 750);
    }
}
