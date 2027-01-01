//! TinyASR: Telegram's on-device recognizer, installed as one bundle.
//!
//! The bundle is the helper models (tinylid, Silero VAD) plus every language
//! pack. A recognition takes one language, so the engine picks a pack per
//! clip. Packs stay gzip on disk; the engine decompresses the one it loads.
//! Every file is pinned by size and SHA-256 and installed through the same
//! resumable, verified installer as the Whisper models.

use std::path::Path;

use anyhow::Result;

use crate::models::{self, ModelSpec, ModelState};
pub use crate::tinyasr_packs::{PACKS, SILERO_VAD, TINYLID, TinyPack};

/// Identifier of the bundle in settings and in the model picker.
pub const BUNDLE_ID: &str = "tinyasr-multilingual";

/// Exact bytes of every file in the bundle.
pub const BUNDLE_BYTES: u64 = {
    let mut total = TINYLID.size + SILERO_VAD.size;
    let mut index = 0;
    while index < PACKS.len() {
        total += PACKS[index].spec.size;
        index += 1;
    }
    total
};

/// The bundle as one row in the model picker. It is display data only: the
/// bundle is never downloaded through [`models::install`] (it has no single
/// artifact); use [`missing`] and install each file instead.
pub const BUNDLE: ModelSpec = ModelSpec {
    id: BUNDLE_ID,
    name: "TinyASR",
    quantization: "INT4",
    file_name: "tinyasr-multilingual",
    url: "",
    size: BUNDLE_BYTES,
    sha256: "",
};

/// Every file the bundle needs: the two helpers, then each language pack.
pub fn specs() -> impl Iterator<Item = &'static ModelSpec> {
    [&TINYLID, &SILERO_VAD]
        .into_iter()
        .chain(PACKS.iter().map(|pack| &pack.spec))
}

/// The files of the bundle that are not installed in `dir` yet.
pub fn missing(dir: &Path) -> Result<Vec<&'static ModelSpec>> {
    let mut missing = Vec::new();
    for spec in specs() {
        if !matches!(models::state(spec, dir)?, ModelState::Installed { .. }) {
            missing.push(spec);
        }
    }
    Ok(missing)
}

/// Whether every file of the bundle is installed in `dir`.
pub fn installed(dir: &Path) -> bool {
    missing(dir)
        .map(|missing| missing.is_empty())
        .unwrap_or(false)
}

/// The packs whose file is installed in `dir`, in catalog order.
pub fn installed_packs(dir: &Path) -> Vec<&'static TinyPack> {
    PACKS
        .iter()
        .filter(|pack| {
            matches!(
                models::state(&pack.spec, dir),
                Ok(ModelState::Installed { .. })
            )
        })
        .collect()
}

/// The pack that recognizes `code`.
///
/// An exact match wins (case-insensitive, `_` equals `-`). Otherwise a pack
/// that serves the same base language is used, so `zh` finds the Chinese pack
/// and `ja-Kana` finds the Japanese one. Returns `None` when no pack serves it.
pub fn pack_for(code: &str) -> Option<&'static TinyPack> {
    let wanted = normalize(code);
    let exact = PACKS.iter().find(|pack| {
        pack.languages
            .iter()
            .any(|language| normalize(language) == wanted)
    });
    if exact.is_some() {
        return exact;
    }
    let base = wanted.split('-').next().unwrap_or_default();
    PACKS.iter().find(|pack| {
        pack.languages
            .iter()
            .any(|language| normalize(language).split('-').next() == Some(base))
    })
}

fn normalize(code: &str) -> String {
    code.trim().to_ascii_lowercase().replace('_', "-")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundle_size_is_the_sum_of_its_files() {
        let sum: u64 = specs().map(|spec| spec.size).sum();
        assert_eq!(BUNDLE_BYTES, sum);
        assert_eq!(PACKS.len(), 37);
    }

    #[test]
    fn every_file_name_is_unique() {
        let mut names: Vec<&str> = specs().map(|spec| spec.file_name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), PACKS.len() + 2);
    }

    #[test]
    fn routes_codes_to_their_pack() {
        assert_eq!(pack_for("en").map(|p| p.spec.id), Some("tinyasr-en-ru-uk"));
        assert_eq!(pack_for("RU").map(|p| p.spec.id), Some("tinyasr-en-ru-uk"));
        assert_eq!(
            pack_for("zh-Hant").map(|p| p.spec.id),
            pack_for("zh").map(|p| p.spec.id)
        );
        assert_eq!(
            pack_for("sr_Latn").map(|p| p.spec.id),
            Some("tinyasr-bg-sr-hr-bs-sl-mk")
        );
        assert!(pack_for("xx").is_none());
    }
}
