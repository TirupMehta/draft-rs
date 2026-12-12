//! Update checks off the UI thread.
//!
//! A check is one fetch of `version.json`; a download is one verified
//! installer file. Both run on their own threads and report back over a
//! channel, so dictation never waits on the network. Installing is the
//! delicate part: the running `draft.exe` cannot replace itself, so the app
//! spawns a detached copy of itself with `--update-helper`, quits, and the
//! helper waits for the lock to clear, runs the installer silently, and
//! relaunches Draft in the tray.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::Sender;
use std::time::Duration;

use draft_core::update::{self, UpdateInfo};

#[derive(Debug)]
pub enum UpdateEvent {
    /// A check finished. `Ok(None)` means the running version is latest.
    Checked(Result<Option<UpdateInfo>, String>),
    /// Installer download progress, byte counts.
    Progress(u64, u64),
    /// The installer downloaded and verified.
    Downloaded(PathBuf),
    /// The download failed; the running app is untouched.
    DownloadFailed(String),
}

/// How long between automatic checks.
pub const CHECK_INTERVAL_MS: i64 = 24 * 60 * 60 * 1000;

pub fn spawn_check(sender: Sender<UpdateEvent>) {
    std::thread::Builder::new()
        .name("draft-update-check".to_owned())
        .spawn(move || {
            let result = update::check(&update::endpoint_url(), env!("CARGO_PKG_VERSION"))
                .map_err(|error| format!("{error:#}"));
            let _ = sender.send(UpdateEvent::Checked(result));
        })
        .ok();
}

pub fn spawn_download(sender: Sender<UpdateEvent>, info: UpdateInfo) {
    std::thread::Builder::new()
        .name("draft-update-download".to_owned())
        .spawn(move || {
            let dir = update::updates_dir();
            let progress_sender = sender.clone();
            let result = update::download(&info, &dir, move |done, total| {
                let _ = progress_sender.send(UpdateEvent::Progress(done, total));
            });
            match result {
                Ok(path) => {
                    let _ = sender.send(UpdateEvent::Downloaded(path));
                }
                Err(error) => {
                    let _ = sender.send(UpdateEvent::DownloadFailed(format!("{error:#}")));
                }
            }
        })
        .ok();
}

/// Relaunch as the detached install helper, then let the caller quit. The
/// helper outlives the app on purpose — and it must not run from the
/// installed exe itself: Windows locks a running image against overwrite,
/// so the installer could never replace the file the helper is executing
/// from. The app therefore copies itself into the updates folder and spawns
/// the copy; the copy's second argument is the real installed exe to
/// relaunch afterwards.
pub fn spawn_installer(installer: &Path) -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    let dir = update::updates_dir();
    std::fs::create_dir_all(&dir)?;
    let helper = dir.join("draft-helper.exe");
    std::fs::copy(&exe, &helper)?;
    Command::new(helper)
        .arg("--update-helper")
        .arg(installer)
        .arg(&exe)
        .spawn()?;
    Ok(())
}

/// The helper's whole job: wait for the app to release its exe, install
/// silently, relaunch in the tray. Runs before any window exists. Every
/// outcome is appended to `updates/helper.log` next to the download, since
/// a windows-subsystem process has no console to print to. The app is
/// relaunched even when the installer fails: the installed exe is either
/// the old version or the new one, and both are runnable — leaving the
/// person without Draft over a failed update click would be the bug.
pub fn run_helper(installer: &Path, launch_exe: &Path) {
    let log = |line: &str| {
        let dir = update::updates_dir();
        let _ = std::fs::create_dir_all(&dir);
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("helper.log"))
        {
            let _ = writeln!(file, "{line}");
        }
        tracing::info!("update helper: {line}");
    };

    // The parent quits right after spawning us; two seconds is far more
    // than its exit needs to release the exe lock.
    std::thread::sleep(Duration::from_secs(2));
    log(&format!("installing {}", installer.display()));
    let status = Command::new(installer)
        .args(["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART"])
        .status();
    match status {
        Ok(status) if status.success() => log("installer succeeded"),
        Ok(status) => log(&format!(
            "installer exited with {status}; relaunching the installed version"
        )),
        Err(error) => log(&format!(
            "could not run the installer: {error}; relaunching the installed version"
        )),
    }
    match Command::new(launch_exe).arg("--background").spawn() {
        Ok(_) => log("relaunched"),
        Err(error) => log(&format!("relaunch failed: {error}")),
    }
}
