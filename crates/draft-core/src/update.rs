//! In-app update checks and installer downloads.
//!
//! The check is one small HTTPS GET of `version.json` from the project site.
//! It sends no payload and no identifiers: the request itself is the whole
//! interaction, which is what `AGENTS.md` §1.6 allows (user-initiated or
//! explicitly enabled once-a-day automatic checks only). Downloads are
//! streamed to a `.part` file, hashed while they land, and only renamed into
//! place when the byte count and SHA-256 match the published values, so a
//! truncated or substituted installer can never be handed to the OS.

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use sha2::{Digest, Sha256};

/// Where the published version file lives.
pub const DEFAULT_URL: &str = "https://draft.tirup.in/version.json";

/// The same file committed to the app repo, served by GitHub's raw CDN. The
/// website is a hobby-tier host and can be down (quota pauses answer 402);
/// an update check must not depend on one host's good month.
pub const FALLBACK_URL: &str =
    "https://raw.githubusercontent.com/TirupMehta/draft-rs/main/version.json";

/// The endpoint to check. `DRAFT_UPDATE_URL` overrides it (local test
/// servers, mirrors); anything else uses the project site.
pub fn endpoint_url() -> String {
    std::env::var("DRAFT_UPDATE_URL")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_URL.to_owned())
}

/// The ordered endpoints an automatic or manual check tries. An explicit
/// primary override is authoritative on its own (tests, mirrors); otherwise
/// the site is tried first and the GitHub copy only when the site errs —
/// a site that answers "latest" is never second-guessed.
pub fn candidates(
    primary_override: Option<String>,
    fallback_override: Option<String>,
) -> Vec<String> {
    let clean = |value: Option<String>| {
        value
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    };
    if let Some(primary) = clean(primary_override) {
        return vec![primary];
    }
    vec![
        DEFAULT_URL.to_owned(),
        clean(fallback_override).unwrap_or_else(|| FALLBACK_URL.to_owned()),
    ]
}

/// Check every candidate endpoint in order until one answers. The last
/// error is returned when none do.
pub fn check_auto(current: &str) -> Result<Option<UpdateInfo>> {
    let urls = candidates(
        std::env::var("DRAFT_UPDATE_URL").ok(),
        std::env::var("DRAFT_UPDATE_FALLBACK_URL").ok(),
    );
    let mut last_error: Option<anyhow::Error> = None;
    for url in &urls {
        match check(url, current) {
            Ok(result) => return Ok(result),
            Err(error) => last_error = Some(error),
        }
    }
    Err(last_error.expect("candidates is never empty"))
}

/// What `version.json` publishes. Generated from the website's release block
/// by `scripts/gen-version.mjs` in draft-web; keep the shapes in step.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct VersionFile {
    pub version: String,
    pub url: String,
    pub sha256: String,
    pub size_bytes: u64,
    #[serde(default)]
    pub notes_url: Option<String>,
}

/// A newer version than the running one, validated and ready to download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateInfo {
    pub version: String,
    pub url: String,
    pub sha256: String,
    pub size_bytes: u64,
    pub notes_url: Option<String>,
}

/// Parse `1.2.3`, `v1.2.3`, or `1.2` into numeric parts. Anything else is
/// not a version this checker is willing to act on.
pub fn parse_version(text: &str) -> Option<(u64, u64, u64)> {
    let text = text.trim().trim_start_matches('v');
    let mut parts = text.split('.');
    let major: u64 = parts.next()?.parse().ok()?;
    let minor: u64 = parts.next()?.parse().ok()?;
    let patch: u64 = match parts.next() {
        Some(part) => part.parse().ok()?,
        None => 0,
    };
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

/// Whether `candidate` is a newer version than `current`. An unparseable
/// candidate is never newer; an unparseable current version (should not
/// happen) defers to any parseable candidate.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (parse_version(candidate), parse_version(current)) {
        (Some(candidate), Some(current)) => candidate > current,
        (Some(_), None) => true,
        _ => false,
    }
}

fn is_loopback(url: &str) -> bool {
    let Some((_, rest)) = url.split_once("://") else {
        return false;
    };
    let host = rest.split(['/', ':', '?', '#']).next().unwrap_or("");
    host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1" || host == "[::1]"
}

/// Fetch and parse one version file. The body is capped: a version file is
/// a few hundred bytes, and anything larger is not one.
pub fn fetch(url: &str) -> Result<VersionFile> {
    require_safe_url(url)?;
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(15))
        .build();
    let response = agent
        .get(url)
        .call()
        .with_context(|| format!("fetch {url}"))?;
    if response.status() != 200 {
        bail!("{url} answered HTTP {}", response.status());
    }
    let mut body = String::new();
    response
        .into_reader()
        .take(64 * 1024)
        .read_to_string(&mut body)
        .with_context(|| format!("read {url}"))?;
    let parsed: VersionFile =
        serde_json::from_str(&body).with_context(|| format!("parse {url}"))?;
    validate(&parsed)?;
    Ok(parsed)
}

/// Check `url` for a version newer than `current`.
pub fn check(url: &str, current: &str) -> Result<Option<UpdateInfo>> {
    let file = fetch(url)?;
    if !is_newer(&file.version, current) {
        return Ok(None);
    }
    Ok(Some(UpdateInfo {
        version: file.version,
        url: file.url,
        sha256: file.sha256,
        size_bytes: file.size_bytes,
        notes_url: file.notes_url,
    }))
}

fn validate(file: &VersionFile) -> Result<()> {
    if parse_version(&file.version).is_none() {
        bail!(
            "version file names version {:?}, which is not numeric",
            file.version
        );
    }
    require_safe_url(&file.url)?;
    if !is_sha256(&file.sha256) {
        bail!("version file for {} has a malformed SHA-256", file.version);
    }
    if installer_file_name(&file.url).is_none() {
        bail!(
            "version file for {} names an unusable installer file",
            file.version
        );
    }
    Ok(())
}

fn is_sha256(text: &str) -> bool {
    text.len() == 64 && text.chars().all(|ch| ch.is_ascii_hexdigit())
}

/// HTTPS everywhere, except loopback endpoints for local testing. An
/// installer fetched over plain HTTP from the network would be installed
/// on a checksum alone, and the checksum comes from the same fetch.
fn require_safe_url(url: &str) -> Result<()> {
    if url.starts_with("https://") || is_loopback(url) {
        return Ok(());
    }
    bail!("refusing a non-HTTPS update URL: {url}");
}

/// The installer file name inside an update URL, or `None` when the URL
/// does not end in a plain `.exe` name safe to use on disk.
pub fn installer_file_name(url: &str) -> Option<String> {
    let path = url.split(['?', '#']).next()?;
    if path.split('/').any(|segment| segment == "..") {
        return None;
    }
    let name = path.rsplit('/').next()?;
    if name.is_empty()
        || !name.ends_with(".exe")
        || name.contains("..")
        || !name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_'))
    {
        return None;
    }
    Some(name.to_owned())
}

/// Download an installer into `dir`, verified against the published size
/// and SHA-256. Progress is reported per chunk; the file only appears under
/// its final name once the hash matches. A repeat call with the finished
/// file already in place returns it without downloading again.
pub fn download<F>(info: &UpdateInfo, dir: &Path, mut on_progress: F) -> Result<PathBuf>
where
    F: FnMut(u64, u64),
{
    require_safe_url(&info.url)?;
    if !is_sha256(&info.sha256) {
        bail!("refusing an update with a malformed SHA-256");
    }
    let name = installer_file_name(&info.url)
        .with_context(|| format!("installer name in {}", info.url))?;
    std::fs::create_dir_all(dir)
        .with_context(|| format!("create the updates folder {}", dir.display()))?;
    let final_path = dir.join(&name);
    if final_path.is_file() {
        match hash_file(&final_path, info.size_bytes) {
            Ok(actual) if actual.eq_ignore_ascii_case(&info.sha256) => {
                on_progress(info.size_bytes, info.size_bytes);
                return Ok(final_path);
            }
            _ => {
                let _ = std::fs::remove_file(&final_path);
            }
        }
    }

    let partial_path = dir.join(format!("{name}.part"));
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(30))
        .timeout_read(Duration::from_secs(60))
        .build();
    let response = agent
        .get(&info.url)
        .call()
        .with_context(|| format!("download {}", info.url))?;
    if response.status() != 200 {
        bail!("{} answered HTTP {}", info.url, response.status());
    }

    let mut reader = response.into_reader();
    let mut file = OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .open(&partial_path)
        .with_context(|| format!("open {}", partial_path.display()))?;
    let mut hasher = Sha256::new();
    let mut written = 0u64;
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = reader
            .read(&mut buffer)
            .with_context(|| format!("read {}", info.url))?;
        if read == 0 {
            break;
        }
        if info.size_bytes > 0 && written + read as u64 > info.size_bytes {
            drop(file);
            let _ = std::fs::remove_file(&partial_path);
            bail!(
                "the server sent more than the published {} bytes",
                info.size_bytes
            );
        }
        file.write_all(&buffer[..read])
            .with_context(|| format!("write {}", partial_path.display()))?;
        hasher.update(&buffer[..read]);
        written += read as u64;
        on_progress(written, info.size_bytes);
    }
    file.flush()
        .with_context(|| format!("flush {}", partial_path.display()))?;
    file.sync_all()
        .with_context(|| format!("sync {}", partial_path.display()))?;
    drop(file);
    drop(reader);

    if info.size_bytes > 0 && written != info.size_bytes {
        let _ = std::fs::remove_file(&partial_path);
        bail!(
            "the download ended early: expected {} bytes, got {written}",
            info.size_bytes
        );
    }
    let actual = hex(&hasher.finalize());
    if !actual.eq_ignore_ascii_case(&info.sha256) {
        let _ = std::fs::remove_file(&partial_path);
        bail!(
            "checksum mismatch: expected {}, got {actual}",
            info.sha256.to_lowercase()
        );
    }
    std::fs::rename(&partial_path, &final_path)
        .with_context(|| format!("move {} into place", final_path.display()))?;
    Ok(final_path)
}

fn hash_file(path: &Path, cap: u64) -> Result<String> {
    let mut file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        total += read as u64;
        if cap > 0 && total > cap {
            bail!("{} is larger than the published artifact", path.display());
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex(&hasher.finalize()))
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// The folder downloaded installers wait in. Kept out of the models folder
/// so the engine never mistakes an installer for a model.
pub fn updates_dir() -> PathBuf {
    crate::paths::data_dir().join("updates")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_ordering_is_numeric() {
        assert!(is_newer("4.1.0", "4.0.0"));
        assert!(is_newer("4.0.1", "4.0.0"));
        assert!(is_newer("5.0.0", "4.9.9"));
        assert!(is_newer("v4.1.0", "4.0.0"));
        assert!(!is_newer("4.0.0", "4.0.0"));
        assert!(!is_newer("4.0.0", "4.1.0"));
        assert!(!is_newer("4.0", "4.0.0"));
        assert!(is_newer("4.1", "4.0.9"));
    }

    #[test]
    fn unparseable_versions_are_never_newer() {
        assert!(!is_newer("latest", "4.0.0"));
        assert!(!is_newer("4.0.0.1", "4.0.0"));
        assert!(!is_newer("", "4.0.0"));
        assert!(!is_newer("4.x.0", "4.0.0"));
        assert!(is_newer("4.1.0", "dev-build"));
    }

    #[test]
    fn installer_names_must_be_plain_exe_names() {
        assert_eq!(
            installer_file_name("https://example.com/Draft-Setup-4.1.0.exe").as_deref(),
            Some("Draft-Setup-4.1.0.exe")
        );
        assert_eq!(
            installer_file_name("https://example.com/Draft-Setup-4.1.0.exe?dl=1").as_deref(),
            Some("Draft-Setup-4.1.0.exe")
        );
        assert!(installer_file_name("https://example.com/").is_none());
        assert!(installer_file_name("https://example.com/payload.zip").is_none());
        assert!(installer_file_name("https://example.com/../evil.exe").is_none());
        assert!(installer_file_name("https://example.com/my setup.exe").is_none());
    }

    #[test]
    fn non_https_urls_are_refused_off_loopback() {
        assert!(require_safe_url("https://draft.tirup.in/version.json").is_ok());
        assert!(require_safe_url("http://127.0.0.1:8799/version.json").is_ok());
        assert!(require_safe_url("http://localhost:8799/version.json").is_ok());
        assert!(require_safe_url("http://draft.tirup.in/version.json").is_err());
        assert!(require_safe_url("http://192.168.1.5/version.json").is_err());
        assert!(require_safe_url("ftp://example.com/version.json").is_err());
    }

    #[test]
    fn endpoint_candidates_prefer_the_override_then_fall_back() {
        assert_eq!(
            candidates(Some("http://127.0.0.1:9/v.json".to_owned()), None),
            vec!["http://127.0.0.1:9/v.json"]
        );
        assert_eq!(candidates(None, None), vec![DEFAULT_URL, FALLBACK_URL]);
        assert_eq!(
            candidates(None, Some("https://example.com/v.json".to_owned())),
            vec![DEFAULT_URL, "https://example.com/v.json"]
        );
        assert_eq!(
            candidates(
                Some("  ".to_owned()),
                Some(" https://example.com/v.json ".to_owned())
            ),
            vec![DEFAULT_URL, "https://example.com/v.json"]
        );
    }

    #[test]
    fn a_version_file_round_trips_and_validates() {
        let parsed: VersionFile = serde_json::from_str(
            r#"{"version":"4.1.0","url":"https://example.com/Draft-Setup-4.1.0.exe","sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","size_bytes":11443830,"notes_url":"https://example.com/notes"}"#,
        )
        .unwrap();
        assert!(validate(&parsed).is_ok());
        assert!(is_newer(&parsed.version, "4.0.0"));
    }

    #[test]
    fn malformed_version_files_are_rejected() {
        for body in [
            r#"{"version":"next","url":"https://example.com/a.exe","sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","size_bytes":1}"#,
            r#"{"version":"4.1.0","url":"http://example.com/a.exe","sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","size_bytes":1}"#,
            r#"{"version":"4.1.0","url":"https://example.com/a.exe","sha256":"xyz","size_bytes":1}"#,
            r#"{"version":"4.1.0","url":"https://example.com/a.zip","sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","size_bytes":1}"#,
        ] {
            let parsed: VersionFile = serde_json::from_str(body).unwrap();
            assert!(validate(&parsed).is_err(), "accepted {body}");
        }
    }
}
