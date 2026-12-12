//! Persisted, user-facing settings.
//!
//! The core owns the schema and the atomic file write, but it does not know
//! which keys exist or which microphone names are valid. The desktop shell
//! validates those against its live platform state before saving.
//!
//! Missing fields use the default value, so adding a field is a compatible
//! change for older files. Unknown fields are ignored for the same reason.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

/// The user's persisted choices. `None` means "use the platform default".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// A short name understood by the platform hotkey layer, for example
    /// `right-ctrl` or `f8`.
    pub hotkey: String,
    /// An absolute path to a local GGUF model. `None` uses the app default.
    pub model: Option<PathBuf>,
    /// The catalog id chosen for this PC (see `models::recommend`). `None`
    /// means "decide at first launch from the hardware".
    pub model_id: Option<String>,
    /// Set once the first-run welcome has been completed or skipped.
    pub onboarded: bool,
    /// Run on the CPU even when a GPU exists. Draft sets this itself when the
    /// GPU backend fails to start or to decode, so a bad driver never blocks
    /// dictation; the user can turn it off again in Settings.
    pub force_cpu: bool,
    /// Names and jargon to spell correctly, comma or newline separated. Passed
    /// to the recognizer as context; it never rewrites finished text.
    pub vocabulary: String,
    /// Taught corrections: what the model tends to hear, replaced with what
    /// should be written. Managed with `draftctl corrections`. A long written
    /// side is a spoken snippet.
    pub corrections: Vec<crate::text::Correction>,
    /// Whether the built in developer terms apply: a recognised tool-name
    /// vocabulary bias plus a small set of high-confidence corrections
    /// (GitHub, TypeScript, VS Code). Off by default; user corrections win
    /// over the preset on a tie.
    pub developer_terms: bool,
    /// Whether Draft fetches `version.json` once a day to look for a newer
    /// release. The fetch sends nothing; turning this off still leaves the
    /// manual check in Settings. On by default (asked for explicitly).
    pub auto_update_check: bool,
    /// When the last update check completed, in epoch milliseconds. Zero
    /// means never. Drives the once-a-day automatic check.
    pub update_last_checked_ms: i64,
    /// A version the user chose to skip. Automatic checks stay quiet about
    /// it; a manual check still reports it honestly.
    pub update_skipped_version: Option<String>,
    /// The preferred input device name. `None` uses the system default.
    pub microphone: Option<String>,
    /// Whether a finished transcript is pasted at the cursor.
    pub paste: bool,
    /// Whether the HUD asks for rolling partial transcripts during capture.
    /// This is off by default because each preview is a full GPU pass; on a
    /// laptop that can keep the fans running for the whole dictation. The
    /// final transcript always uses the complete clip.
    pub live_preview: bool,
    /// Whether Draft starts in the tray when the user signs in. The desktop
    /// shell owns the Windows Run entry; this field is the source of truth and
    /// lets the user turn it off again without hunting through Task Manager.
    pub launch_at_startup: bool,
    /// Which palette the interface uses. `light` is the default; `system`
    /// follows the operating system.
    pub appearance: String,
    /// Whether a finished transcript breaks into paragraphs where the speaker
    /// paused. On by default: a newline pastes harmlessly almost everywhere,
    /// and long dictation without it is a wall of text.
    pub paragraphs: bool,
    /// `conservative`, `balanced` (the default), or `aggressive`. How much of a
    /// pause counts as a paragraph break, relative to the speaker's own rhythm.
    pub paragraph_style: String,
    /// Whether spoken commands such as `new paragraph` and `scratch that` are
    /// obeyed. On by default; a command only fires when it is its own utterance.
    pub voice_commands: bool,
    /// Whether enumerated runs and spoken `make a list` blocks become one item
    /// per line. Off by default: a list marker is the only character the
    /// formatter adds, and that deserves an explicit choice.
    pub lists: bool,
    /// Whether each clip may update the stored pause profile. Turning this off
    /// keeps the existing numbers and stops learning new ones.
    pub learn_rhythm: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            hotkey: "right-ctrl".to_owned(),
            model: None,
            model_id: None,
            onboarded: false,
            force_cpu: false,
            vocabulary: String::new(),
            corrections: Vec::new(),
            developer_terms: false,
            auto_update_check: true,
            update_last_checked_ms: 0,
            update_skipped_version: None,
            microphone: None,
            paste: true,
            live_preview: false,
            launch_at_startup: true,
            appearance: "light".to_owned(),
            paragraphs: true,
            paragraph_style: "balanced".to_owned(),
            voice_commands: true,
            lists: false,
            learn_rhythm: true,
        }
    }
}

impl Settings {
    /// The one settings file, next to the model cache.
    ///
    /// This lives in [`crate::paths::data_dir`], which is deliberately not the
    /// Draft v3.5 folder (`%LOCALAPPDATA%\Draft`). The shipping app's
    /// `config.json`, `history.json`, and logs are never overlapped.
    pub fn default_path() -> PathBuf {
        crate::paths::data_dir().join("settings.json")
    }

    /// Read settings from `path`. A missing file is not an error; a malformed
    /// file is, so the caller can warn without silently overwriting it.
    pub fn load(path: &Path) -> Result<Option<Self>> {
        match fs::read(path) {
            Ok(bytes) => {
                let settings = serde_json::from_slice(&bytes)
                    .with_context(|| format!("parse settings at {}", path.display()))?;
                Ok(Some(settings))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => {
                Err(error).with_context(|| format!("read settings at {}", path.display()))
            }
        }
    }

    /// Load the file, or return defaults when it is absent or unreadable.
    ///
    /// A malformed file is left on disk for the user to inspect; the next
    /// successful save replaces it.
    pub fn load_or_default(path: &Path) -> Self {
        match Self::load(path) {
            Ok(Some(settings)) => settings,
            Ok(None) => Self::default(),
            Err(error) => {
                tracing::warn!(%error, "could not read settings; using defaults");
                Self::default()
            }
        }
    }

    /// Write the settings atomically. Readers see either the old file or the
    /// complete new file, never a half-written one.
    pub fn save(&self, path: &Path) -> Result<()> {
        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent)
            .with_context(|| format!("create settings directory {}", parent.display()))?;

        let mut temporary = tempfile::NamedTempFile::new_in(parent)
            .with_context(|| format!("create a temporary file in {}", parent.display()))?;
        serde_json::to_writer_pretty(&mut temporary, self).context("serialize settings")?;
        temporary.write_all(b"\n").context("finish settings file")?;
        temporary
            .as_file()
            .sync_all()
            .context("sync settings file")?;
        temporary
            .persist(path)
            .map_err(|error| error.error)
            .with_context(|| format!("replace settings at {}", path.display()))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::Settings;

    #[test]
    fn defaults_are_the_shipping_choices() {
        let settings = Settings::default();
        assert_eq!(settings.hotkey, "right-ctrl");
        assert_eq!(settings.model, None);
        assert_eq!(settings.microphone, None);
        assert!(settings.paste);
        assert!(!settings.live_preview);
        assert!(settings.launch_at_startup);
        assert_eq!(settings.appearance, "light");
        assert!(settings.paragraphs, "paragraphs ship on");
        assert_eq!(settings.paragraph_style, "balanced");
        assert!(settings.voice_commands, "commands ship on");
        assert!(!settings.lists, "lists ship off");
        assert!(
            settings.corrections.is_empty(),
            "no taught corrections by default"
        );
        assert!(!settings.developer_terms, "developer terms ship off");
        assert!(settings.auto_update_check, "daily update checks ship on");
        assert_eq!(settings.update_last_checked_ms, 0);
        assert_eq!(settings.update_skipped_version, None);
        assert!(settings.learn_rhythm, "learning ships on");
    }

    #[test]
    fn missing_file_is_not_an_error() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        assert!(Settings::load(&path).unwrap().is_none());
        assert_eq!(Settings::load_or_default(&path), Settings::default());
    }

    #[test]
    fn round_trip_preserves_every_field() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("nested").join("settings.json");
        let settings = Settings {
            hotkey: "f8".to_owned(),
            model: Some(directory.path().join("models/turbo.gguf")),
            microphone: Some("USB Microphone".to_owned()),
            paste: false,
            live_preview: true,
            launch_at_startup: false,
            appearance: "dark".to_owned(),
            paragraphs: false,
            paragraph_style: "aggressive".to_owned(),
            voice_commands: false,
            lists: true,
            learn_rhythm: false,
            model_id: Some("whisper-small-q8_0".to_owned()),
            onboarded: true,
            force_cpu: true,
            vocabulary: "Tirup, Whisper".to_owned(),
            corrections: vec![crate::text::Correction::new("git hub", "GitHub")],
            developer_terms: true,
            auto_update_check: false,
            update_last_checked_ms: 1_700_000_000_000,
            update_skipped_version: Some("4.2.0".to_owned()),
        };

        settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path).unwrap(), Some(settings));
        assert!(
            directory
                .path()
                .join("nested")
                .read_dir()
                .unwrap()
                .all(|entry| entry.unwrap().file_name() == "settings.json"),
            "the save must not leave temporary files behind"
        );
    }

    #[test]
    fn missing_fields_use_defaults_and_unknown_fields_are_ignored() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        std::fs::write(
            &path,
            br#"{"hotkey":"f9","microphone":"Desk Mic","future_option":true}"#,
        )
        .unwrap();

        let settings = Settings::load(&path).unwrap().unwrap();
        assert_eq!(settings.hotkey, "f9");
        assert_eq!(settings.microphone.as_deref(), Some("Desk Mic"));
        assert_eq!(settings.model, None);
        assert!(settings.paste);
        assert!(
            !settings.live_preview,
            "older files must keep the quiet default"
        );
        assert!(
            settings.launch_at_startup,
            "older files opt into the tray-first startup default"
        );
        assert_eq!(
            settings.appearance, "light",
            "older files use the light default"
        );
        assert!(
            settings.paragraphs && settings.voice_commands && settings.learn_rhythm,
            "older files opt into the formatting defaults"
        );
        assert!(!settings.lists, "older files keep lists off");
        assert_eq!(settings.paragraph_style, "balanced");
    }

    #[test]
    fn malformed_file_is_reported_and_survives_until_the_next_save() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        std::fs::write(&path, b"not json").unwrap();

        assert!(Settings::load(&path).is_err());
        assert_eq!(Settings::load_or_default(&path), Settings::default());
        assert_eq!(std::fs::read(&path).unwrap(), b"not json");

        Settings::default().save(&path).unwrap();
        assert_eq!(Settings::load(&path).unwrap(), Some(Settings::default()));
    }
}
