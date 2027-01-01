//! The one Draft window: live state, the dictation loop, and the engine
//! hand-off. The model lives on its own thread; this view only polls events.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use draft_audio::Recorder;
use draft_core::format::ParagraphStyle;
use draft_core::rhythm::Rhythm;
use draft_core::settings::Settings;
use draft_engine::{ComputeBackend, EngineTimings};
use draft_hotkey::{HotkeyConfig, HotkeyEvent, HotkeyListener};
use gpui::{
    Animation, AnimationExt, AnyElement, AnyWindowHandle, Context, Div, Entity, IntoElement,
    KeyDownEvent, Render, Rgba, ScrollEvent, ScrollHandle, Stateful, WeakEntity, Window,
    WindowAppearance, WindowControlArea, div, point, prelude::*, px,
};
use tray_icon::menu::MenuEvent;
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconEvent};

use crate::hud::{DraftHud, HudSnapshot};
use crate::motion::Motion;
use crate::startup;
use crate::theme;
use crate::tray;
use crate::updater::{self, UpdateEvent};
use crate::window_control;
use crate::worker::{self, FormatJob, Job};

/// Stable names for the controls that ease. A control is identified by a
/// static key so the animation state survives a repaint.
const HOTKEY_KEYS: [&str; 6] = [
    "chip:hotkey:0",
    "chip:hotkey:1",
    "chip:hotkey:2",
    "chip:hotkey:3",
    "chip:hotkey:4",
    "chip:hotkey:5",
];
const MICROPHONE_KEYS: [&str; 8] = [
    "chip:microphone:0",
    "chip:microphone:1",
    "chip:microphone:2",
    "chip:microphone:3",
    "chip:microphone:4",
    "chip:microphone:5",
    "chip:microphone:6",
    "chip:microphone:7",
];
const SECTION_KEYS: [&str; 8] = [
    "section:0",
    "section:1",
    "section:2",
    "section:3",
    "section:4",
    "section:5",
    "section:6",
    "section:7",
];
const SECTION_HOVER_KEYS: [&str; 8] = [
    "section-hover:0",
    "section-hover:1",
    "section-hover:2",
    "section-hover:3",
    "section-hover:4",
    "section-hover:5",
    "section-hover:6",
    "section-hover:7",
];
const LEVEL_TEST_LENGTH: Duration = Duration::from_secs(4);
/// The shortest gap between preview passes. A preview is display-only, so a
/// little less freshness is a good trade for a much lower, steadier GPU load.
const PREVIEW_BASE_DELAY: Duration = Duration::from_millis(1_200);
const PREVIEW_MAX_DELAY: Duration = Duration::from_millis(3_000);
/// The HUD's level meter is decorative, not an input device. Sixty frames a
/// second keeps the floating capsule as smooth as the main window.
const HUD_INTERVAL: Duration = Duration::from_millis(16);
/// Cap repaints of the visible main window while its level meter is moving.
/// The event poll stays faster than this so a hotkey release is not delayed.
const UI_INTERVAL: Duration = Duration::from_millis(16);
/// Level samples kept for the recording meter. The app only knows the current
/// microphone level, so this is a real amplitude history and nothing more.
const ENVELOPE_SAMPLES: usize = 96;
/// Wheel scrolling runs at half the platform speed. Windows sends the user's
/// lines-per-notch setting (three by default) and GPUI applies it verbatim,
/// which reads as a lurch through short panes. Half speed still tracks
/// high-resolution wheels and trackpads proportionally.
const SCROLL_FACTOR: f32 = 0.5;
/// One arrow press in a focused pane. A little over two body lines.
const KEY_SCROLL_STEP: f32 = 56.0;
/// One Page Down or Page Up press: most of a pane without losing your place.
const KEY_SCROLL_PAGE: f32 = 320.0;

/// One wheel event, applied exactly once at [`SCROLL_FACTOR`] speed.
///
/// GPUI's bubble dispatch runs in reverse registration order, and a pane's
/// internal scroll listener registers just after ours during paint — so by
/// the time this handler runs, GPUI has already applied the full delta to
/// the shared offset. Undo that delta (mirroring its axis choice for a
/// y-only pane), then apply the scaled delta. Instant, deterministic, no
/// second application and no animation state to fight the next event.
/// Offset convention per GPUI prepaint: `y` lives in `[-max, 0]`, negative
/// as you scroll down; every write here clamps back into that range.
fn wheel_scroll(handle: &ScrollHandle, event: &ScrollEvent, window: &Window) {
    let delta = event.delta.pixel_delta(window.line_height());
    let mut effective_y = delta.y;
    if effective_y == px(0.0) && delta.x != px(0.0) {
        effective_y = delta.x;
    }
    let offset = handle.offset();
    let max = f32::from(handle.max_offset().y);
    let mut next = f32::from(offset.y) - f32::from(effective_y) * (1.0 - SCROLL_FACTOR);
    if max > 0.0 {
        next = next.clamp(-max, 0.0);
    }
    handle.set_offset(point(offset.x, px(next)));
}

/// Arrow and page keys for a focused pane, in GPUI's negative-down offset
/// convention. Returns true when the key scrolled, so the caller can keep
/// it from doing anything else.
fn key_scroll(handle: &ScrollHandle, event: &KeyDownEvent) -> bool {
    let offset = handle.offset();
    let max = f32::from(handle.max_offset().y);
    let current = f32::from(offset.y);
    let next = match event.keystroke.key.as_str() {
        "down" => current - KEY_SCROLL_STEP,
        "up" => current + KEY_SCROLL_STEP,
        "pagedown" => current - KEY_SCROLL_PAGE,
        "pageup" => current + KEY_SCROLL_PAGE,
        "home" => 0.0,
        "end" => -max,
        _ => return false,
    };
    let clamped = if max > 0.0 {
        next.clamp(-max, 0.0)
    } else {
        next
    };
    handle.set_offset(point(offset.x, px(clamped)));
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Loading,
    Ready,
    Listening,
    Transcribing,
    Error,
}

/// What the window is showing. The everyday surface is small; configuration
/// gets its own, larger layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum View {
    Dictate,
    Settings,
    History,
}

/// Settings are grouped by intent, not by implementation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    Dictation,
    Formatting,
    Audio,
    Recognition,
    Appearance,
    Privacy,
    Advanced,
    Credits,
}

impl Section {
    fn title(self) -> &'static str {
        match self {
            Section::Dictation => "Dictation",
            Section::Formatting => "Formatting",
            Section::Audio => "Audio",
            Section::Recognition => "Recognition",
            Section::Appearance => "Appearance",
            Section::Privacy => "Privacy",
            Section::Advanced => "Advanced",
            Section::Credits => "Credits",
        }
    }

    fn summary(self) -> &'static str {
        match self {
            Section::Dictation => "How a dictation starts, ends, and reaches the page.",
            Section::Formatting => "How a finished transcript is shaped before it lands.",
            Section::Audio => "Which microphone Draft listens to.",
            Section::Recognition => "The model that turns speech into text.",
            Section::Appearance => "How Draft looks on this screen.",
            Section::Privacy => "What stays on this device, and the one exception.",
            Section::Advanced => "Diagnostics, storage, and the command line.",
            Section::Credits => "Draft and the open projects it is built on.",
        }
    }

    fn all() -> [Section; 8] {
        [
            Section::Dictation,
            Section::Formatting,
            Section::Audio,
            Section::Recognition,
            Section::Appearance,
            Section::Privacy,
            Section::Advanced,
            Section::Credits,
        ]
    }

    fn index(self) -> usize {
        match self {
            Section::Dictation => 0,
            Section::Formatting => 1,
            Section::Audio => 2,
            Section::Recognition => 3,
            Section::Appearance => 4,
            Section::Privacy => 5,
            Section::Advanced => 6,
            Section::Credits => 7,
        }
    }
}

/// One window size for the whole app, so switching views never resizes the
/// drawing surface and there is no path to a fullscreen layout.
pub(crate) const WINDOW_SIZE: (f32, f32) = (680.0, 500.0);

const AUTHOR_URL: &str = "https://tirup.in";
const GITHUB_URL: &str = "https://github.com/TirupMehta";
const X_URL: &str = "https://x.com/TirupMehta";

pub(crate) fn initial_view_size() -> (f32, f32) {
    WINDOW_SIZE
}

/// Debug-only view selection for the inspection tooling. Release builds always
/// open on the everyday view.
fn initial_view() -> View {
    #[cfg(debug_assertions)]
    match std::env::var("DRAFT_VIEW").as_deref() {
        Ok("settings") => return View::Settings,
        Ok("history") => return View::History,
        _ => {}
    }
    View::Dictate
}

fn initial_section() -> Section {
    #[cfg(debug_assertions)]
    if let Ok(name) = std::env::var("DRAFT_SECTION") {
        match name.as_str() {
            "formatting" => return Section::Formatting,
            "audio" => return Section::Audio,
            "recognition" => return Section::Recognition,
            "appearance" => return Section::Appearance,
            "privacy" => return Section::Privacy,
            "advanced" => return Section::Advanced,
            "credits" => return Section::Credits,
            _ => {}
        }
    }
    Section::Dictation
}

/// Where the update check stands, for the Advanced pane. Every variant is
/// a real outcome of a real fetch or download; nothing here is simulated.
#[derive(Clone)]
enum UpdateState {
    Idle,
    Checking,
    Latest,
    Available(draft_core::update::UpdateInfo),
    Downloading { done: u64, total: u64 },
    Downloaded(PathBuf),
    Failed(String),
}

struct LastResult {
    text: String,
    engine_ms: u128,
    audio_s: f64,
    _timings: EngineTimings,
    /// Whether this transcript actually reached the cursor.
    pasted: bool,
    paste_error: Option<String>,
}

struct LevelTest {
    recorder: Recorder,
    started: Instant,
}

pub struct DraftApp {
    phase: Phase,
    engine_ready: bool,
    backend: Option<String>,
    device: Option<String>,
    load_ms: Option<u128>,
    _hotkey: Option<HotkeyListener>,
    hotkey: HotkeyConfig,
    hotkey_events: Option<Receiver<HotkeyEvent>>,
    hotkey_error: Option<String>,
    hotkey_label: String,
    recorder: Option<Recorder>,
    level_test: Option<LevelTest>,
    microphone: Option<String>,
    microphones: Vec<String>,
    default_microphone: Option<String>,
    jobs: Sender<Job>,
    worker_events: Receiver<worker::Event>,
    /// Finals waiting in the worker queue. Previews check this so they cannot
    /// sit in front of a transcript that is already due.
    final_pending: Arc<AtomicUsize>,
    /// Results from the clipboard threads, so the notice is never a guess.
    clipboard_sender: Sender<String>,
    clipboard_notices: Receiver<String>,
    pending_jobs: usize,
    partial: Option<String>,
    preview_pending: bool,
    preview_at: Instant,
    /// Wait at least this long after a finished preview before starting the
    /// next one. It grows with the measured preview cost, which keeps the GPU
    /// duty cycle bounded instead of running previews back-to-back.
    preview_delay: Duration,
    serial: u64,
    last: Option<LastResult>,
    /// The speaker's measured pause profile, as last reported by the worker.
    /// It is a read-only mirror for the Formatting pane; the worker owns the
    /// file and is the only writer.
    rhythm: Rhythm,
    error: Option<String>,
    notice: Option<String>,
    model: PathBuf,
    settings: Settings,
    settings_path: PathBuf,
    /// Whether finished transcripts are inserted at the cursor. A command line
    /// flag can turn it off for one launch; the settings switch owns it after
    /// that.
    paste_enabled: bool,
    history: Option<draft_core::history::History>,
    /// True after the first click on "Delete all"; the second click confirms.
    history_confirm_clear: bool,
    /// False when the system asks for reduced motion; screens then just appear.
    animate: bool,
    /// Bumped on every view or section change so the entrance restarts.
    view_serial: u64,
    hud: Entity<DraftHud>,
    hud_snapshot: Option<HudSnapshot>,
    hud_at: Instant,
    ui_at: Instant,
    hud_visible: bool,
    /// The pill is playing its exit and the window hides when the deadline
    /// passes. A new capture before then cancels the exit.
    hud_exiting: bool,
    hud_hide_at: Option<Instant>,
    hud_hwnd: Option<isize>,
    /// Bumped when the phase changes, so the state column re-enters with the
    /// same fade the views use instead of swapping in one frame.
    phase_serial: u64,
    /// Bumped when a transcript lands, so the result row arrives the same way.
    result_serial: u64,
    /// Bumped when a live preview first appears in the window.
    partial_serial: u64,
    /// Scroll state for the two long panes, so wheel speed can be scaled and
    /// a pane can be returned to the top when its content changes.
    settings_scroll: ScrollHandle,
    history_scroll: ScrollHandle,
    update_sender: Sender<UpdateEvent>,
    update_events: Receiver<UpdateEvent>,
    update_state: UpdateState,
    /// Whether the in-flight check was asked for by the user (the button)
    /// rather than the daily automatic check. Manual checks report even a
    /// skipped version; automatic ones respect the skip.
    update_manual: bool,
    /// The automatic check fires once per run at most.
    update_check_started: bool,
    main_window: Option<AnyWindowHandle>,
    main_hwnd: Option<isize>,
    tray: Option<TrayIcon>,
    clock: Instant,
    view: View,
    section: Section,
    /// A short history of the real microphone level. It is the only waveform
    /// data Draft has, so the interface never invents one.
    envelope: VecDeque<f32>,
    /// When the current capture began, for the honest elapsed readout.
    recording_started: Option<Instant>,
    /// The palette in use. The HUD needs it outside a render pass, so the
    /// last resolved palette is kept here.
    palette: theme::Palette,
    /// Every control that eases instead of snapping.
    motion: Motion,
    /// Real model-download progress (bytes done, bytes total), if one runs.
    download: Option<(u64, u64)>,
    /// The model this launch chose, as a person would read it.
    model_label: Option<String>,
}

impl DraftApp {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        _cx: &mut Context<Self>,
        explicit_model: Option<PathBuf>,
        backend: ComputeBackend,
        paste: bool,
        hotkey: HotkeyConfig,
        microphone: Option<String>,
        settings: Settings,
        settings_path: PathBuf,
        hud: Entity<DraftHud>,
    ) -> Self {
        // Keep the Run entry pointed at this executable after an in-place
        // update. Debug builds never touch the user's startup settings.
        #[cfg(all(target_os = "windows", not(debug_assertions)))]
        if let Err(error) = startup::apply(settings.launch_at_startup) {
            tracing::warn!(%error, "could not update the startup registration");
        }

        let microphones = match draft_audio::input_devices() {
            Ok(devices) => devices,
            Err(error) => {
                tracing::warn!(%error, "could not list microphones");
                Vec::new()
            }
        };
        let default_microphone = draft_audio::default_input_device_name();
        let mut notice = None;
        if let Some(saved) = microphone.as_ref() {
            if !microphones.is_empty() && !microphones.iter().any(|device| device == saved) {
                notice = Some(format!(
                    "Saved microphone \"{saved}\" is unavailable; the system default will be used."
                ));
            }
        }

        let model_display = explicit_model
            .clone()
            .unwrap_or_else(draft_core::paths::default_model_path);
        let backend = if settings.force_cpu {
            ComputeBackend::Cpu
        } else {
            backend
        };
        let (jobs, worker_events, final_pending) = worker::spawn(worker::StartPlan {
            explicit_model,
            model_id: settings.model_id.clone(),
            backend,
        });
        let (clipboard_sender, clipboard_notices) = channel();
        let (update_sender, update_events) = channel();
        // A finished update leaves its throwaway helper copy behind; it is
        // unlocked now that the helper process is gone, so clear it. If a
        // helper is somehow still running the removal simply fails.
        let _ = std::fs::remove_file(draft_core::update::updates_dir().join("draft-helper.exe"));
        // Measured off the UI thread, once; the picker reads it when opened.
        std::thread::spawn(|| {
            let _ = RECOMMENDED_MODEL.set(worker::recommended_for_this_pc().id);
        });
        let hotkey_label = hotkey.name().to_owned();
        let tray = match tray::build(&hotkey_label) {
            Ok(tray) => Some(tray),
            Err(error) => {
                tracing::warn!(%error, "tray icon unavailable");
                None
            }
        };
        let (listener, hotkey_events, hotkey_error) = match draft_hotkey::start(hotkey) {
            Ok((listener, events)) => (Some(listener), Some(events), None),
            Err(error) => (
                None,
                None,
                Some(format!("The global hotkey is unavailable: {error:#}")),
            ),
        };
        let initial_error = hotkey_error.clone();
        let history = match draft_core::history::History::open(
            draft_core::paths::history_path(),
            draft_core::history::HistoryPolicy::default(),
            draft_core::history::now_ms(),
        ) {
            Ok(history) => {
                if history.recovered_from_corruption {
                    tracing::warn!(
                        path = %history.path().display(),
                        "the previous history file was malformed and was moved aside"
                    );
                }
                Some(history)
            }
            Err(error) => {
                tracing::warn!(%error, "history is unavailable; dictation will continue");
                None
            }
        };

        let view = initial_view();
        let section = initial_section();
        let animate = window_control::system_animations_enabled();
        let mut motion = Motion::new(
            if animate {
                std::time::Duration::from_millis(160)
            } else {
                std::time::Duration::ZERO
            },
            if animate {
                std::time::Duration::from_millis(90)
            } else {
                std::time::Duration::ZERO
            },
        );
        // The app opens with a view and a section already chosen. Seed those
        // controls so the first frame shows them selected instead of blank.
        motion.set(
            "view:dictate",
            if view == View::Dictate { 1.0 } else { 0.0 },
        );
        motion.set(
            "view:settings",
            if view == View::Settings { 1.0 } else { 0.0 },
        );
        motion.set(
            "view:history",
            if view == View::History { 1.0 } else { 0.0 },
        );
        for (index, key) in SECTION_KEYS.iter().enumerate() {
            motion.set(key, if index == section.index() { 1.0 } else { 0.0 });
        }
        motion.set(
            "toggle-state:preview",
            if settings.live_preview { 1.0 } else { 0.0 },
        );
        motion.set("toggle-state:paste", if paste { 1.0 } else { 0.0 });
        motion.set(
            "toggle-state:startup",
            if settings.launch_at_startup { 1.0 } else { 0.0 },
        );
        motion.set(
            "toggle-state:paragraphs",
            if settings.paragraphs { 1.0 } else { 0.0 },
        );
        motion.set(
            "toggle-state:commands",
            if settings.voice_commands { 1.0 } else { 0.0 },
        );
        motion.set("toggle-state:lists", if settings.lists { 1.0 } else { 0.0 });
        motion.set(
            "toggle-state:developer-terms",
            if settings.developer_terms { 1.0 } else { 0.0 },
        );
        motion.set(
            "toggle-state:update-auto",
            if settings.auto_update_check { 1.0 } else { 0.0 },
        );
        motion.set(
            "toggle-state:rhythm",
            if settings.learn_rhythm { 1.0 } else { 0.0 },
        );

        Self {
            phase: if hotkey_error.is_some() {
                Phase::Error
            } else {
                Phase::Loading
            },
            engine_ready: false,
            backend: None,
            device: None,
            load_ms: None,
            _hotkey: listener,
            hotkey,
            hotkey_events,
            hotkey_error,
            hotkey_label,
            recorder: None,
            level_test: None,
            microphone,
            microphones,
            default_microphone,
            jobs,
            worker_events,
            final_pending,
            clipboard_sender,
            clipboard_notices,
            pending_jobs: 0,
            partial: None,
            preview_pending: false,
            preview_at: Instant::now(),
            preview_delay: PREVIEW_BASE_DELAY,
            serial: 0,
            last: None,
            rhythm: Rhythm::load_or_default(&Rhythm::default_path()),
            error: initial_error,
            notice,
            model: model_display,
            download: None,
            model_label: None,
            settings,
            settings_path,
            paste_enabled: paste,
            history,
            history_confirm_clear: false,
            animate,
            view_serial: 0,
            hud,
            hud_snapshot: None,
            hud_at: Instant::now(),
            ui_at: Instant::now(),
            hud_visible: false,
            hud_exiting: false,
            hud_hide_at: None,
            phase_serial: 0,
            result_serial: 0,
            partial_serial: 0,
            settings_scroll: ScrollHandle::new(),
            history_scroll: ScrollHandle::new(),
            update_sender,
            update_events,
            update_state: UpdateState::Idle,
            update_manual: false,
            update_check_started: false,
            hud_hwnd: None,
            main_window: None,
            main_hwnd: None,
            tray,
            clock: Instant::now(),
            view,
            section,
            envelope: VecDeque::new(),
            recording_started: None,
            palette: theme::Palette::dark(),
            motion,
        }
    }

    pub fn has_tray(&self) -> bool {
        self.tray.is_some()
    }

    pub fn attach_windows(
        &mut self,
        main_window: Option<AnyWindowHandle>,
        main_hwnd: Option<isize>,
        hud_hwnd: Option<isize>,
    ) {
        self.main_window = main_window;
        self.main_hwnd = main_hwnd;
        self.hud_hwnd = hud_hwnd;
        if let Some(hwnd) = self.hud_hwnd {
            window_control::set_hud_visible(hwnd, false);
        }
    }

    pub fn poll(&mut self, cx: &mut Context<Self>) {
        let mut changed = false;
        while let Ok(event) = self.worker_events.try_recv() {
            self.handle_worker(event);
            changed = true;
        }
        if let Some(events) = self.hotkey_events.take() {
            while let Ok(event) = events.try_recv() {
                self.handle_hotkey(event);
                changed = true;
            }
            self.hotkey_events = Some(events);
        }
        while let Ok(event) = TrayIconEvent::receiver().try_recv() {
            match event {
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
                | TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                } => {
                    self.show_main(cx);
                    changed = true;
                }
                _ => {}
            }
        }
        while let Ok(event) = MenuEvent::receiver().try_recv() {
            match event.id.as_ref() {
                tray::SHOW_ID => {
                    self.show_main(cx);
                    changed = true;
                }
                tray::HIDE_ID => {
                    self.hide_main(cx);
                    changed = true;
                }
                tray::PASTE_LAST_ID => {
                    self.paste_last();
                    changed = true;
                }
                tray::QUIT_ID => {
                    cx.quit();
                    return;
                }
                _ => {}
            }
        }
        while let Ok(message) = self.clipboard_notices.try_recv() {
            self.notice = Some(message);
            changed = true;
        }
        while let Ok(event) = self.update_events.try_recv() {
            self.handle_update_event(event, cx);
            changed = true;
        }
        // The daily automatic check fires once per run, after the first
        // poll, and only when the last completed check is a day old.
        if !self.update_check_started {
            self.update_check_started = true;
            let now = draft_core::history::now_ms();
            if self.settings.auto_update_check
                && now - self.settings.update_last_checked_ms >= updater::CHECK_INTERVAL_MS
            {
                self.start_update_check(false, cx);
            }
        }
        if self
            .level_test
            .as_ref()
            .is_some_and(|test| test.started.elapsed() >= LEVEL_TEST_LENGTH)
        {
            self.level_test = None;
            self.notice = Some("Microphone check finished.".to_owned());
            changed = true;
        }
        // A phase, transcript, or notice change should reach the HUD at once.
        // Level-only updates are throttled separately below.
        let state_changed = changed;
        let ui_due = state_changed || self.ui_at.elapsed() >= UI_INTERVAL;
        let main_visible = self.main_hwnd.is_none_or(window_control::is_visible);
        if self.recorder.is_some() {
            // Keep a short history of the real microphone level. It is the
            // only waveform data Draft has, and it costs one number per poll.
            self.envelope.push_back(self.input_level());
            while self.envelope.len() > ENVELOPE_SAMPLES {
                self.envelope.pop_front();
            }
        }
        if (self.recorder.is_some() || self.level_test.is_some()) && main_visible {
            // Keep the visible window's level meter moving while audio is
            // open. When Draft is hidden in the tray, the HUD is the only
            // thing that needs a repaint.
            changed = true;
        }
        if self.pending_jobs > 0 && main_visible {
            // Inference is short. The window says it is working, so the state
            // animates while the model runs.
            changed = true;
        }
        if self.motion.advance() {
            changed = true;
        }
        self.maybe_preview();
        if state_changed || self.hud_at.elapsed() >= HUD_INTERVAL {
            self.sync_hud(cx);
            self.hud_at = Instant::now();
        }
        if changed && ui_due {
            cx.notify();
            self.ui_at = Instant::now();
        }
    }

    fn show_main(&mut self, cx: &mut Context<Self>) {
        if let Some(hwnd) = self.main_hwnd {
            window_control::show(hwnd);
        }
        if let Some(handle) = self.main_window {
            let _ = handle.update(cx, |_, window, _| window.activate_window());
        }
    }

    fn hide_main(&mut self, cx: &mut Context<Self>) {
        if let Some(handle) = self.main_window {
            let _ = handle.update(cx, |_, window, _| {
                window_control::hide(window);
            });
        }
    }

    fn choose_hotkey(&mut self, config: HotkeyConfig, cx: &mut Context<Self>) {
        if self.hotkey == config {
            // The runtime key can differ from the saved key when a CLI flag
            // overrides this launch. Clicking the visible pill should still make
            // that choice durable for the next launch.
            if self.settings.hotkey != config.id() {
                self.settings.hotkey = config.id().to_owned();
                if self.save_settings() {
                    self.notice = Some(format!("Dictation key: {}", config.name()));
                }
                cx.notify();
            }
            return;
        }
        if self.recorder.is_some() {
            self.notice = Some("Finish the current dictation before changing the key.".to_owned());
            cx.notify();
            return;
        }
        if self.restart_hotkey(config) {
            self.settings.hotkey = config.id().to_owned();
            if self.save_settings() {
                self.notice = Some(format!("Dictation key: {}", config.name()));
            }
        }
        cx.notify();
    }

    /// Replace the global hook. The old listener is dropped first so two hooks
    /// never fight over the same physical key. If the new key cannot be
    /// registered the previous one is restored.
    fn restart_hotkey(&mut self, config: HotkeyConfig) -> bool {
        let previous = self.hotkey;
        self._hotkey = None;
        self.hotkey_events = None;

        match draft_hotkey::start(config) {
            Ok((listener, events)) => {
                self._hotkey = Some(listener);
                self.hotkey_events = Some(events);
                self.hotkey = config;
                self.hotkey_label = config.name().to_owned();
                self.update_tray_tooltip();
                self.hotkey_error = None;
                self.error = None;
                if self.engine_ready {
                    self.refresh_phase();
                } else {
                    self.phase = Phase::Loading;
                }
                true
            }
            Err(error) => {
                tracing::warn!(%error, key = config.name(), "could not switch the dictation key");
                match draft_hotkey::start(previous) {
                    Ok((listener, events)) => {
                        self._hotkey = Some(listener);
                        self.hotkey_events = Some(events);
                        self.hotkey_error = None;
                        self.error = None;
                        self.notice = Some(format!(
                            "Could not use {}; kept {}.",
                            config.name(),
                            previous.name()
                        ));
                        if self.engine_ready {
                            self.refresh_phase();
                        } else {
                            self.phase = Phase::Loading;
                        }
                    }
                    Err(restore_error) => {
                        let message =
                            format!("The global hotkey is unavailable: {restore_error:#}");
                        self.hotkey_error = Some(message.clone());
                        self.error = Some(message);
                        self.phase = Phase::Error;
                    }
                }
                false
            }
        }
    }

    fn update_tray_tooltip(&self) {
        let Some(tray) = self.tray.as_ref() else {
            return;
        };
        let tooltip = format!("Draft - hold {} to dictate", self.hotkey_label);
        if let Err(error) = tray.set_tooltip(Some(tooltip.as_str())) {
            tracing::warn!(%error, "could not update the tray tooltip");
        }
    }

    fn choose_microphone(&mut self, microphone: Option<String>, cx: &mut Context<Self>) {
        if self.recorder.is_some() {
            self.notice =
                Some("Finish the current dictation before changing the microphone.".to_owned());
            cx.notify();
            return;
        }
        let changed = self.microphone != microphone;
        self.level_test = None;
        self.microphone = microphone.clone();
        self.settings.microphone = microphone;
        if changed && self.save_settings() {
            self.notice = Some("Microphone updated.".to_owned());
        }
        cx.notify();
    }

    fn test_microphone(&mut self, cx: &mut Context<Self>) {
        if self.recorder.is_some() {
            self.notice =
                Some("Finish the current dictation before testing the microphone.".to_owned());
            cx.notify();
            return;
        }
        if self.level_test.is_some() {
            self.level_test = None;
            self.notice = Some("Microphone check stopped.".to_owned());
            cx.notify();
            return;
        }

        match Recorder::start_on(self.microphone.as_deref()) {
            Ok(recorder) => {
                self.notice = Some(if recorder.fell_back() {
                    format!(
                        "Saved microphone is unavailable; testing {}.",
                        microphone_display(recorder.device())
                    )
                } else {
                    "Speak to check the level. The check stops after four seconds.".to_owned()
                });
                self.level_test = Some(LevelTest {
                    recorder,
                    started: Instant::now(),
                });
            }
            Err(error) => {
                self.notice = Some(format!("Microphone: {error:#}"));
            }
        }
        cx.notify();
    }

    fn input_level(&self) -> f32 {
        self.recorder
            .as_ref()
            .or_else(|| self.level_test.as_ref().map(|test| &test.recorder))
            .map(Recorder::level)
            .unwrap_or(0.0)
    }

    fn save_settings(&mut self) -> bool {
        match self.settings.save(&self.settings_path) {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(%error, "could not save settings");
                self.notice = Some(format!("Could not save settings: {error:#}"));
                false
            }
        }
    }

    fn set_live_preview(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.settings.live_preview == enabled {
            return;
        }
        let cpu = self.backend_is_cpu();
        if enabled && cpu {
            // A preview is a whole extra encode. Offering the switch on the CPU
            // backend would put words on screen only after the transcript was
            // already due, so the setting is not available there.
            self.notice = Some(
                "Live preview needs a GPU. On this machine the final transcript is the only pass."
                    .to_owned(),
            );
            cx.notify();
            return;
        }
        self.settings.live_preview = enabled;
        self.motion
            .set_hover("toggle-state:preview", if enabled { 1.0 } else { 0.0 });
        if enabled {
            // Start the next preview clock fresh when the user opts in.
            self.preview_at = Instant::now();
            self.preview_delay = PREVIEW_BASE_DELAY;
            self.notice = Some("Live preview on. This uses the GPU while you speak.".to_owned());
        } else {
            // Drop any partial already on screen; a preview still in flight is
            // ignored when it arrives.
            self.partial = None;
            self.notice = Some(
                if cpu {
                    "Live preview off. Dictation uses one final CPU pass."
                } else {
                    "Live preview off. Dictation uses one final GPU pass."
                }
                .to_owned(),
            );
        }
        self.save_settings();
        cx.notify();
    }

    /// Whether the engine resolved to the CPU backend.
    fn backend_is_cpu(&self) -> bool {
        self.backend
            .as_deref()
            .is_some_and(|backend| backend.eq_ignore_ascii_case("cpu"))
    }

    fn set_launch_at_startup(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.settings.launch_at_startup == enabled {
            return;
        }
        match startup::apply(enabled) {
            Ok(()) => {
                self.settings.launch_at_startup = enabled;
                self.motion
                    .set_hover("toggle-state:startup", if enabled { 1.0 } else { 0.0 });
                if self.save_settings() {
                    self.notice = Some(if enabled {
                        "Draft will start in the tray when you sign in.".to_owned()
                    } else {
                        "Draft will no longer start when you sign in.".to_owned()
                    });
                }
            }
            Err(error) => {
                tracing::warn!(%error, "could not update the startup registration");
                self.notice = Some(format!("Could not update startup: {error}"));
            }
        }
        cx.notify();
    }

    fn use_default_model(&mut self, cx: &mut Context<Self>) {
        if self.settings.model.is_none() {
            return;
        }
        self.settings.model = None;
        if self.save_settings() {
            self.notice = Some("The default model will be used next launch.".to_owned());
        }
        cx.notify();
    }

    fn paste_last(&mut self) {
        let Some(last) = self.last.as_ref() else {
            self.notice = Some("No completed dictation yet.".to_owned());
            return;
        };
        let text = draft_core::text::for_paste(&last.text);
        let sender = self.clipboard_sender.clone();
        self.notice = Some("Pasting the last dictation.".to_owned());
        std::thread::spawn(move || {
            let message = match draft_paste::paste_text(&text) {
                Ok(()) => "Pasted the last dictation.".to_owned(),
                Err(error) => {
                    tracing::warn!(%error, "could not paste the last dictation");
                    format!("Could not paste: {error:#}")
                }
            };
            let _ = sender.send(message);
        });
    }

    fn sync_hud(&mut self, cx: &mut Context<Self>) {
        let snapshot = match self.phase {
            Phase::Listening => Some(HudSnapshot::listening(
                self.partial.clone(),
                self.hud_bars(),
                self.recording_started.map(elapsed_label),
                self.palette,
                self.animate,
            )),
            Phase::Transcribing => Some(HudSnapshot::transcribing(
                (self.clock.elapsed().as_millis() % 420) as f32 / 140.0,
                self.palette,
                self.animate,
            )),
            Phase::Loading | Phase::Ready | Phase::Error => None,
        };

        // The pill is leaving: hold the window open until its exit finishes,
        // then hide it. A capture that starts again in that window cancels
        // the exit and the pill simply comes back.
        if self.hud_exiting {
            if snapshot.is_some() {
                self.hud_exiting = false;
                self.hud_hide_at = None;
            } else {
                if self
                    .hud_hide_at
                    .is_some_and(|deadline| Instant::now() >= deadline)
                {
                    self.hud_exiting = false;
                    self.hud_hide_at = None;
                    self.hud_snapshot = None;
                    self.hud.update(cx, |hud, cx| hud.set(None, cx));
                    if let Some(hwnd) = self.hud_hwnd {
                        window_control::set_hud_visible(hwnd, false);
                    }
                    self.hud_visible = false;
                }
                return;
            }
        }

        if snapshot == self.hud_snapshot {
            return;
        }

        let was_visible = self.hud_visible;
        let visible = snapshot.is_some();
        self.hud_snapshot = snapshot.clone();
        self.hud.update(cx, |hud, cx| hud.set(snapshot, cx));
        if visible && !was_visible {
            if let Some(hwnd) = self.hud_hwnd {
                window_control::set_hud_visible(hwnd, true);
            }
            self.hud_visible = true;
        } else if !visible && was_visible {
            if self.animate {
                // DraftHud has started the exit; the deadline above hides
                // the window when the animation completes.
                self.hud_exiting = true;
                self.hud_hide_at =
                    Some(Instant::now() + Duration::from_millis(crate::hud::EXIT_MS));
            } else {
                if let Some(hwnd) = self.hud_hwnd {
                    window_control::set_hud_visible(hwnd, false);
                }
                self.hud_visible = false;
            }
        }
    }

    /// While the key is held, transcribe the last few seconds now and then so
    /// the HUD can show what was heard. The final pass still uses the complete
    /// clip, and previews never paste.
    fn maybe_preview(&mut self) {
        if !self.settings.live_preview || self.phase != Phase::Listening || self.preview_pending {
            return;
        }
        // A preview is a whole extra encode. On the CPU backend that is several
        // seconds of work competing with the final pass, so the cheap HUD meter
        // is the honest preview there.
        if self.backend_is_cpu() {
            return;
        }
        if self.preview_at.elapsed() < self.preview_delay {
            return;
        }
        let Some(recorder) = self.recorder.as_ref() else {
            return;
        };
        let Ok(recording) = recorder.preview(12) else {
            return;
        };
        if recording.samples.len() < 12_000 {
            return;
        }
        // Whisper invents words on pure silence, so only ask for a preview
        // when the tail actually carries voice-level energy.
        let rms = (recording
            .samples
            .iter()
            .map(|sample| sample * sample)
            .sum::<f32>()
            / recording.samples.len() as f32)
            .sqrt();
        if rms < 0.0015 {
            self.preview_at = Instant::now();
            return;
        }
        let job = Job {
            samples: recording.samples,
            serial: self.serial,
            preview: true,
            paste: false,
            format: FormatJob::default(),
        };
        if self.jobs.send(job).is_ok() {
            self.preview_pending = true;
            self.preview_at = Instant::now();
        }
    }

    fn handle_worker(&mut self, event: worker::Event) {
        match event {
            worker::Event::Ready {
                backend,
                device,
                load_ms,
            } => {
                self.download = None;
                self.backend = Some(backend);
                self.device = Some(device);
                self.load_ms = Some(load_ms);
                self.engine_ready = true;
                // A saved preference from a GPU machine cannot work here. Turn it
                // off and say so instead of leaving a switch on that does nothing.
                if self.settings.live_preview && self.backend_is_cpu() {
                    self.settings.live_preview = false;
                    self.motion.set_hover("toggle-state:preview", 0.0);
                    self.save_settings();
                    self.notice =
                        Some("Live preview needs a GPU, so it is off on this machine.".to_owned());
                }
                if self.hotkey_error.is_none() {
                    self.error = None;
                }
                self.refresh_phase();
            }
            worker::Event::Chosen {
                id,
                label,
                downloading,
            } => {
                if let Some(id) = id {
                    if let Some(spec) = draft_core::models::find(id) {
                        self.model = spec.path_in(&draft_core::paths::models_dir());
                    } else if id == draft_core::tinyasr::BUNDLE_ID {
                        self.model = draft_core::paths::models_dir();
                    }
                    if self.settings.model_id.as_deref() != Some(id) {
                        self.settings.model_id = Some(id.to_owned());
                        self.save_settings();
                    }
                }
                self.model_label = Some(label);
                if downloading {
                    self.download = Some((0, 1));
                }
            }
            worker::Event::Downloading { downloaded, total } => {
                self.download = Some((downloaded, total.max(1)));
            }
            worker::Event::FellBack { reason } => {
                tracing::warn!(%reason, "running on the CPU");
                self.download = None;
                if !self.settings.force_cpu {
                    self.settings.force_cpu = true;
                    self.save_settings();
                }
                self.notice = Some(
                    "Your graphics driver did not work with Draft, so it is using the processor instead. Dictation still works; it may be a little slower."
                        .to_owned(),
                );
            }
            worker::Event::Failed(error) => {
                self.download = None;
                self.engine_ready = false;
                self.phase = Phase::Error;
                self.error = Some(error);
            }
            worker::Event::Partial {
                text,
                serial,
                elapsed,
            } => {
                if serial != self.serial {
                    self.preview_pending = false;
                    self.preview_at = Instant::now();
                    return;
                }
                self.preview_pending = false;
                self.preview_at = Instant::now();
                // Hold the next preview off for a few times the cost of this
                // one. The gap has a floor so previews still feel live, and a
                // ceiling so a slow pass does not stall the HUD forever.
                self.preview_delay = elapsed
                    .saturating_mul(3)
                    .clamp(PREVIEW_BASE_DELAY, PREVIEW_MAX_DELAY);
                if self.settings.live_preview
                    && self.phase == Phase::Listening
                    && !text.trim().is_empty()
                {
                    if self.partial.is_none() {
                        self.partial_serial = self.partial_serial.wrapping_add(1);
                    }
                    self.partial = Some(text);
                }
            }
            worker::Event::Transcribed {
                text,
                elapsed,
                timings,
                audio_s,
                pasted,
                paste_error,
                rhythm,
            } => {
                self.pending_jobs = self.pending_jobs.saturating_sub(1);
                self.rhythm = rhythm;
                if !self.settings.onboarded {
                    self.settings.onboarded = true;
                    self.save_settings();
                }
                tracing::info!(
                    audio_s,
                    engine_ms = elapsed.as_millis(),
                    chars = text.len(),
                    "dictation transcribed"
                );
                if let Some(history) = self.history.as_mut() {
                    let duration_ms = (audio_s * 1000.0).round() as u64;
                    if let Err(error) =
                        history.add(&text, Some(duration_ms), draft_core::history::now_ms())
                    {
                        tracing::warn!(%error, "could not record the transcript in history");
                    }
                }
                self.last = Some(LastResult {
                    text,
                    engine_ms: elapsed.as_millis(),
                    audio_s,
                    _timings: timings,
                    pasted,
                    paste_error,
                });
                self.result_serial = self.result_serial.wrapping_add(1);
                self.partial = None;
                self.notice = None;
                self.refresh_phase();
            }
            worker::Event::Empty { elapsed } => {
                self.pending_jobs = self.pending_jobs.saturating_sub(1);
                self.partial = None;
                self.notice = Some(format!(
                    "No speech detected in that clip ({:.0} ms).",
                    elapsed.as_secs_f64() * 1000.0
                ));
                self.refresh_phase();
            }
            worker::Event::JobFailed { error } => {
                self.pending_jobs = self.pending_jobs.saturating_sub(1);
                self.partial = None;
                self.error = Some(format!("Transcription failed: {error}"));
                self.refresh_phase();
            }
        }
    }

    fn handle_hotkey(&mut self, event: HotkeyEvent) {
        match event {
            HotkeyEvent::Pressed => self.start_capture(),
            HotkeyEvent::Released => self.stop_capture(),
            HotkeyEvent::Cancel => self.cancel_capture(),
        }
    }

    fn start_capture(&mut self) {
        if !self.engine_ready {
            self.notice = Some("The model is still preparing.".to_owned());
            return;
        }
        if self.recorder.is_some() {
            return;
        }

        self.error = None;
        self.notice = None;
        self.partial = None;
        self.preview_pending = false;
        self.preview_at = Instant::now();
        self.preview_delay = PREVIEW_BASE_DELAY;
        self.serial = self.serial.wrapping_add(1);
        self.envelope.clear();
        self.recording_started = None;
        // A level check holds the microphone open. A real dictation takes over
        // that stream instead of waiting for the check to expire.
        self.level_test = None;
        match Recorder::start_on(self.microphone.as_deref()) {
            Ok(recorder) => {
                if recorder.fell_back() {
                    self.notice = Some(format!(
                        "Saved microphone is unavailable; using {}.",
                        microphone_display(recorder.device())
                    ));
                }
                self.recorder = Some(recorder);
                self.recording_started = Some(Instant::now());
                self.phase = Phase::Listening;
            }
            Err(error) => {
                self.error = Some(format!("Microphone: {error:#}"));
                self.phase = Phase::Error;
            }
        }
    }

    fn stop_capture(&mut self) {
        let Some(recorder) = self.recorder.take() else {
            return;
        };
        self.recording_started = None;

        match recorder.stop() {
            Ok(recording) => {
                if recording.duration() < Duration::from_millis(300) {
                    self.notice = Some(format!(
                        "Too short. Hold {} while you speak.",
                        self.hotkey_label
                    ));
                    self.refresh_phase();
                    return;
                }

                let job = Job {
                    samples: recording.samples,
                    serial: self.serial,
                    preview: false,
                    paste: self.paste_enabled,
                    format: FormatJob {
                        paragraphs: self.settings.paragraphs,
                        style: ParagraphStyle::from_name(&self.settings.paragraph_style),
                        commands: self.settings.voice_commands,
                        lists: self.settings.lists,
                        learn_rhythm: self.settings.learn_rhythm,
                        vocabulary: draft_core::text::effective_vocabulary(
                            &self.settings.vocabulary,
                            self.settings.developer_terms,
                        ),
                        corrections: draft_core::text::effective_corrections(
                            &self.settings.corrections,
                            self.settings.developer_terms,
                        ),
                    },
                };
                // Announce the final before it enters the queue so the worker
                // drops any preview that is still waiting ahead of it.
                self.final_pending.fetch_add(1, Ordering::AcqRel);
                if self.jobs.send(job).is_err() {
                    self.final_pending.fetch_sub(1, Ordering::AcqRel);
                    self.error = Some("The engine worker stopped.".to_owned());
                    self.phase = Phase::Error;
                } else {
                    self.pending_jobs += 1;
                    self.notice = None;
                    self.refresh_phase();
                }
            }
            Err(error) => {
                self.error = Some(format!("Microphone: {error:#}"));
                self.phase = Phase::Error;
            }
        }
    }

    fn cancel_capture(&mut self) {
        if let Some(recorder) = self.recorder.take() {
            self.recording_started = None;
            let _ = recorder.stop();
            self.partial = None;
            self.notice = Some("Cancelled.".to_owned());
            self.refresh_phase();
        }
    }

    fn refresh_phase(&mut self) {
        let next = if self.hotkey_error.is_some() {
            Phase::Error
        } else if !self.engine_ready {
            return;
        } else if self.recorder.is_some() {
            Phase::Listening
        } else if self.pending_jobs > 0 {
            Phase::Transcribing
        } else {
            Phase::Ready
        };
        if next != self.phase {
            self.phase = next;
            self.phase_serial = self.phase_serial.wrapping_add(1);
        }
    }

    /// The palette for this frame. In `System` mode the window follows the
    /// operating system, including live system changes.
    fn palette_for(&self, window: &Window) -> theme::Palette {
        match theme::Appearance::from_setting(&self.settings.appearance) {
            theme::Appearance::Light => theme::Palette::light(),
            theme::Appearance::Dark => theme::Palette::dark(),
            theme::Appearance::System => match window.appearance() {
                WindowAppearance::Light | WindowAppearance::VibrantLight => theme::Palette::light(),
                _ => theme::Palette::dark(),
            },
        }
    }

    fn set_view(&mut self, view: View, _window: &mut Window, cx: &mut Context<Self>) {
        if self.view == view {
            return;
        }
        self.view = view;
        self.view_serial = self.view_serial.wrapping_add(1);
        self.motion.set_hover(
            "view:dictate",
            if view == View::Dictate { 1.0 } else { 0.0 },
        );
        self.motion.set_hover(
            "view:settings",
            if view == View::Settings { 1.0 } else { 0.0 },
        );
        self.motion.set_hover(
            "view:history",
            if view == View::History { 1.0 } else { 0.0 },
        );
        // A pending "delete everything" confirmation never survives leaving.
        self.history_confirm_clear = false;
        // Each view opens at its top. The panes keep their handles between
        // visits, and landing mid-pane on a shorter section reads as a bug.
        self.settings_scroll.set_offset(point(px(0.0), px(0.0)));
        self.history_scroll.set_offset(point(px(0.0), px(0.0)));
        cx.notify();
    }

    fn set_section(&mut self, section: Section, cx: &mut Context<Self>) {
        if self.section == section {
            return;
        }
        self.section = section;
        self.view_serial = self.view_serial.wrapping_add(1);
        // Sections share one pane; a new one starts at its top.
        self.settings_scroll.set_offset(point(px(0.0), px(0.0)));
        for (index, key) in SECTION_KEYS.iter().enumerate() {
            let selected = index == section.index();
            self.motion.set_hover(key, if selected { 1.0 } else { 0.0 });
        }
        cx.notify();
    }

    fn open_section(&mut self, section: Section, window: &mut Window, cx: &mut Context<Self>) {
        self.section = section;
        self.view_serial = self.view_serial.wrapping_add(1);
        self.set_view(View::Settings, window, cx);
    }

    fn set_appearance(
        &mut self,
        appearance: theme::Appearance,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings.appearance == appearance.id() {
            return;
        }
        self.settings.appearance = appearance.id().to_owned();
        self.save_settings();
        // The native title bar belongs to Windows, so it has to be told which
        // appearance the content uses.
        let dark = match appearance {
            theme::Appearance::Dark => true,
            theme::Appearance::Light => false,
            theme::Appearance::System => matches!(
                window.appearance(),
                WindowAppearance::Dark | WindowAppearance::VibrantDark
            ),
        };
        if let Some(hwnd) = self.main_hwnd {
            window_control::set_title_bar_dark(hwnd, dark);
        }
        cx.notify();
    }

    fn set_paste(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.settings.paste == enabled {
            return;
        }
        self.settings.paste = enabled;
        self.paste_enabled = enabled;
        self.motion
            .set_hover("toggle-state:paste", if enabled { 1.0 } else { 0.0 });
        self.save_settings();
        self.notice = Some(if enabled {
            "Transcripts are pasted at the cursor.".to_owned()
        } else {
            "Transcripts stay in Draft. Use Paste last to insert one.".to_owned()
        });
        cx.notify();
    }

    fn set_paragraphs(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.settings.paragraphs == enabled {
            return;
        }
        self.settings.paragraphs = enabled;
        self.motion
            .set_hover("toggle-state:paragraphs", if enabled { 1.0 } else { 0.0 });
        self.save_settings();
        self.notice = Some(if enabled {
            "Transcripts will break into paragraphs where you pause.".to_owned()
        } else {
            "Transcripts will stay one block of text.".to_owned()
        });
        cx.notify();
    }

    fn set_paragraph_style(&mut self, style: ParagraphStyle, cx: &mut Context<Self>) {
        if ParagraphStyle::from_name(&self.settings.paragraph_style) == style {
            return;
        }
        self.settings.paragraph_style = style.name().to_owned();
        self.save_settings();
        self.notice = Some(
            match style {
                ParagraphStyle::Conservative => "Fewer breaks: only clear topic changes.",
                ParagraphStyle::Balanced => "Balanced: a break at a real pause.",
                ParagraphStyle::Aggressive => "More breaks: structure over a mid-thought cut.",
            }
            .to_owned(),
        );
        cx.notify();
    }

    fn set_voice_commands(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.settings.voice_commands == enabled {
            return;
        }
        self.settings.voice_commands = enabled;
        self.motion
            .set_hover("toggle-state:commands", if enabled { 1.0 } else { 0.0 });
        self.save_settings();
        self.notice = Some(if enabled {
            "Spoken commands are on. Say them as their own phrase.".to_owned()
        } else {
            "Spoken commands are off. Those words are transcribed as speech.".to_owned()
        });
        cx.notify();
    }

    fn set_lists(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.settings.lists == enabled {
            return;
        }
        self.settings.lists = enabled;
        self.motion
            .set_hover("toggle-state:lists", if enabled { 1.0 } else { 0.0 });
        self.save_settings();
        self.notice = Some(if enabled {
            "Lists are on. Say make a list, or count items out loud.".to_owned()
        } else {
            "Lists are off. Items stay in one paragraph.".to_owned()
        });
        cx.notify();
    }

    fn set_developer_terms(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.settings.developer_terms == enabled {
            return;
        }
        self.settings.developer_terms = enabled;
        self.motion.set_hover(
            "toggle-state:developer-terms",
            if enabled { 1.0 } else { 0.0 },
        );
        self.save_settings();
        self.notice = Some(if enabled {
            "Developer terms are on. GitHub, TypeScript and friends now spell right.".to_owned()
        } else {
            "Developer terms are off. Your own corrections still apply.".to_owned()
        });
        cx.notify();
    }

    fn set_auto_update(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.settings.auto_update_check == enabled {
            return;
        }
        self.settings.auto_update_check = enabled;
        self.motion
            .set_hover("toggle-state:update-auto", if enabled { 1.0 } else { 0.0 });
        self.save_settings();
        self.notice = Some(if enabled {
            "Draft will check draft.tirup.in once a day for a newer version.".to_owned()
        } else {
            "Automatic update checks are off. Check manually in Settings, Advanced.".to_owned()
        });
        cx.notify();
    }

    /// Start a version check on its own thread. A check already running, or
    /// a download in flight, keeps the current state instead of racing it.
    fn start_update_check(&mut self, manual: bool, cx: &mut Context<Self>) {
        if matches!(
            self.update_state,
            UpdateState::Checking | UpdateState::Downloading { .. }
        ) {
            return;
        }
        self.update_manual = manual;
        self.update_state = UpdateState::Checking;
        updater::spawn_check(self.update_sender.clone());
        cx.notify();
    }

    fn handle_update_event(&mut self, event: UpdateEvent, cx: &mut Context<Self>) {
        match event {
            UpdateEvent::Checked(result) => {
                match result {
                    Ok(Some(info)) => {
                        self.settings.update_last_checked_ms = draft_core::history::now_ms();
                        self.save_settings();
                        let skipped = self.settings.update_skipped_version.as_deref()
                            == Some(info.version.as_str());
                        if skipped && !self.update_manual {
                            self.update_state = UpdateState::Latest;
                        } else {
                            self.notice = Some(format!(
                                "Draft {} is available. Open Settings, then Advanced, to update.",
                                info.version
                            ));
                            self.update_state = UpdateState::Available(info);
                        }
                    }
                    Ok(None) => {
                        self.settings.update_last_checked_ms = draft_core::history::now_ms();
                        self.save_settings();
                        self.update_state = UpdateState::Latest;
                        if self.update_manual {
                            self.notice = Some(format!(
                                "Draft {} is the latest version.",
                                env!("CARGO_PKG_VERSION")
                            ));
                        }
                    }
                    Err(error) => {
                        tracing::warn!(%error, "update check failed");
                        self.update_state = UpdateState::Failed(error);
                    }
                }
                self.update_manual = false;
            }
            UpdateEvent::Progress(done, total) => {
                self.update_state = UpdateState::Downloading { done, total };
            }
            UpdateEvent::Downloaded(path) => {
                self.notice = Some(
                    "Update downloaded and verified. Install it from Settings, then Advanced."
                        .to_owned(),
                );
                self.update_state = UpdateState::Downloaded(path);
            }
            UpdateEvent::DownloadFailed(error) => {
                tracing::warn!(%error, "update download failed");
                self.update_state = UpdateState::Failed(error);
            }
        }
        cx.notify();
    }

    fn start_update_download(&mut self, cx: &mut Context<Self>) {
        let UpdateState::Available(info) = &self.update_state else {
            return;
        };
        let info = info.clone();
        self.update_state = UpdateState::Downloading {
            done: 0,
            total: info.size_bytes,
        };
        updater::spawn_download(self.update_sender.clone(), info);
        cx.notify();
    }

    fn skip_update(&mut self, cx: &mut Context<Self>) {
        let skipped = match &self.update_state {
            UpdateState::Available(info) => Some(info.version.clone()),
            _ => None,
        };
        if let Some(version) = skipped {
            self.settings.update_skipped_version = Some(version.clone());
            self.save_settings();
            self.notice = Some(format!("Draft {version} won't be offered again."));
        }
        self.update_state = UpdateState::Latest;
        cx.notify();
    }

    /// Hand the verified installer to a detached copy of this exe, then
    /// quit. The helper waits for this process to release the exe, installs
    /// silently, and relaunches Draft in the tray.
    fn install_update(&mut self, cx: &mut Context<Self>) {
        let UpdateState::Downloaded(path) = &self.update_state else {
            return;
        };
        let path = path.clone();
        match updater::spawn_installer(&path) {
            Ok(()) => cx.quit(),
            Err(error) => {
                self.update_state =
                    UpdateState::Failed(format!("could not start the installer: {error}"));
                cx.notify();
            }
        }
    }

    fn set_learn_rhythm(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.settings.learn_rhythm == enabled {
            return;
        }
        self.settings.learn_rhythm = enabled;
        self.motion
            .set_hover("toggle-state:rhythm", if enabled { 1.0 } else { 0.0 });
        self.save_settings();
        self.notice = Some(if enabled {
            "Draft will keep learning your pause from each dictation.".to_owned()
        } else {
            "Draft keeps the pause it already learned and stops measuring.".to_owned()
        });
        cx.notify();
    }

    /// Everything a bug report needs, and nothing personal: versions, the
    /// backend and device, the model, and the last log lines. No transcripts.
    fn copy_diagnostics(&mut self, cx: &mut Context<Self>) {
        let mut report = format!(
            "Draft v{}\nBackend: {}\nDevice: {}\nModel: {}\nForce CPU: {}\nLoad: {} ms\n",
            env!("CARGO_PKG_VERSION"),
            self.backend.as_deref().unwrap_or("not loaded"),
            self.device.as_deref().unwrap_or("unknown"),
            self.model.display(),
            self.settings.force_cpu,
            self.load_ms.unwrap_or(0),
        );
        let hardware = draft_engine::detect_hardware();
        report.push_str(&format!(
            "GPU: {:?} (discrete: {}, VRAM {} MB)\nRAM: {} MB\nCPU threads: {}\n",
            hardware.gpu_name,
            hardware.discrete_gpu,
            hardware.vram_bytes / 1_000_000,
            hardware.ram_bytes / 1_000_000,
            hardware.cpu_threads
        ));
        if let Ok(entries) = std::fs::read_dir(draft_core::paths::data_dir().join("logs")) {
            let mut files: Vec<_> = entries.flatten().map(|entry| entry.path()).collect();
            files.sort();
            if let Some(text) = files
                .last()
                .and_then(|path| std::fs::read_to_string(path).ok())
            {
                let tail: Vec<&str> = text.lines().rev().take(80).collect();
                report.push_str("\n--- last log lines ---\n");
                for line in tail.into_iter().rev() {
                    report.push_str(line);
                    report.push('\n');
                }
            }
        }
        let sender = self.clipboard_sender.clone();
        std::thread::spawn(move || {
            let message = match draft_paste::copy_text(&report) {
                Ok(()) => "Diagnostics copied. Paste them into your bug report.".to_owned(),
                Err(error) => format!("Could not copy: {error:#}"),
            };
            let _ = sender.send(message);
        });
        cx.notify();
    }

    fn copy_last(&mut self, cx: &mut Context<Self>) {
        let Some(last) = self.last.as_ref() else {
            self.notice = Some("No completed dictation yet.".to_owned());
            cx.notify();
            return;
        };
        let text = last.text.clone();
        let sender = self.clipboard_sender.clone();
        std::thread::spawn(move || {
            let message = match draft_paste::copy_text(&text) {
                Ok(()) => "Copied to the clipboard.".to_owned(),
                Err(error) => {
                    tracing::warn!(%error, "could not copy the last dictation");
                    format!("Could not copy: {error:#}")
                }
            };
            let _ = sender.send(message);
        });
        cx.notify();
    }

    fn clear_history(&mut self, cx: &mut Context<Self>) {
        let Some(history) = self.history.as_mut() else {
            self.notice = Some("Local history is unavailable.".to_owned());
            cx.notify();
            return;
        };
        match history.clear() {
            Ok(()) => self.notice = Some("Local history cleared.".to_owned()),
            Err(error) => {
                self.notice = Some(format!("Could not clear the history: {error:#}"));
            }
        }
        cx.notify();
    }

    fn open_data_folder(&mut self, cx: &mut Context<Self>) {
        open_in_file_manager(&draft_core::paths::data_dir());
        self.notice = Some("Opened the Draft data folder.".to_owned());
        cx.notify();
    }

    fn open_model_folder(&mut self, cx: &mut Context<Self>) {
        if let Some(parent) = self.model.parent() {
            open_in_file_manager(parent);
        }
        cx.notify();
    }

    fn open_logs_folder(&mut self, cx: &mut Context<Self>) {
        open_in_file_manager(&draft_core::paths::data_dir().join("logs"));
        self.notice = Some("Opened the Draft log folder.".to_owned());
        cx.notify();
    }
}

impl DraftApp {
    /// The everyday surface. One focal state, one line of guidance, and
    /// nothing else competing for attention.
    fn dictate_view(&mut self, palette: &theme::Palette, cx: &mut Context<Self>) -> Div {
        // A phase change re-enters the state column with the same fade the
        // views arrive with, instead of swapping headline and timer in one
        // frame. On a view switch this animation is already settled, so the
        // outer entrance carries that moment alone.
        let state = entrance(
            self.animate,
            self.phase_serial,
            "state-enter",
            self.state_block(palette, cx),
        );
        let recent = self.recent_panel(palette, cx);
        let mut below = div().flex().flex_col().gap(px(6.0)).w_full();
        if let Some(last) = &self.last {
            // The recent list already echoes the text; the result row stays for
            // what only it knows: a failed paste, or a device with no history.
            if last.paste_error.is_some() || !self.has_recent_history() {
                below = below.child(entrance(
                    self.animate,
                    self.result_serial,
                    "result-enter",
                    self.result_block(palette, last, cx),
                ));
            }
        }
        if let Some(notice) = &self.notice {
            below = below.child(
                div()
                    .text_size(px(theme::type_size::META))
                    .line_height(px(theme::line::META))
                    .text_color(palette.tertiary)
                    .child(notice.clone()),
            );
        }

        div()
            .flex()
            .flex_col()
            .size_full()
            .child(self.title_bar(palette, cx))
            .child(div().h(px(1.0)).bg(palette.hairline))
            .child(entrance(
                self.animate,
                self.view_serial,
                "dictate-enter",
                div()
                    .flex_1()
                    .min_h(px(0.0))
                    .w_full()
                    .flex()
                    .flex_col()
                    .px(px(theme::space::XXL))
                    .pt(px(theme::space::XL))
                    .pb(px(theme::space::LG))
                    .gap(px(theme::space::MD))
                    .child(self.status_row(palette))
                    .child({
                        let left = if self.phase == Phase::Error {
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex()
                                .flex_col()
                                .justify_center()
                                .child(state)
                        } else {
                            div()
                                .w(px(340.0))
                                .flex_shrink_0()
                                .min_w(px(0.0))
                                .flex()
                                .flex_col()
                                .justify_center()
                                .child(state)
                        };
                        let mut main = div()
                            .flex_1()
                            .min_h(px(0.0))
                            .w_full()
                            .flex()
                            .items_center()
                            .gap(px(theme::space::XXL))
                            .child(left);
                        if self.phase == Phase::Listening {
                            main = main.child(self.input_band(palette));
                        } else if self.phase != Phase::Error {
                            main = main.child(recent);
                        }
                        main
                    })
                    .child(below)
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap(px(theme::space::MD))
                            .child(div().h(px(1.0)).bg(palette.hairline))
                            .child(self.footer(palette)),
                    ),
            ))
    }

    /// The one thing the window is saying right now.
    fn state_block(&mut self, palette: &theme::Palette, cx: &mut Context<Self>) -> Div {
        let mut parts: Vec<AnyElement> = Vec::new();
        match self.phase {
            Phase::Loading => {
                if let Some((done, total)) = self.download {
                    let fraction = (done as f32 / total as f32).clamp(0.0, 1.0);
                    parts.push(headline("Getting Draft ready", palette.text).into_any_element());
                    let label = self.model_label.clone().unwrap_or_default();
                    parts.push(
                        secondary(
                            palette,
                            &format!(
                                "One-time download of the speech model for this PC ({label}).                                  After this, Draft works offline."
                            ),
                        )
                        .into_any_element(),
                    );
                    parts.push(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(theme::space::SM))
                            .child(
                                div()
                                    .w(px(300.0))
                                    .h(px(6.0))
                                    .rounded_full()
                                    .bg(palette.track)
                                    .child(
                                        div()
                                            .h_full()
                                            .w(px(300.0 * fraction))
                                            .rounded_full()
                                            .bg(palette.accent),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(theme::type_size::META))
                                    .line_height(px(theme::line::META))
                                    .text_color(palette.tertiary)
                                    .child(format!(
                                        "{} of {} MB",
                                        done / 1_000_000,
                                        total / 1_000_000
                                    )),
                            )
                            .into_any_element(),
                    );
                } else {
                    parts.push(headline("Warming the model", palette.text).into_any_element());
                    parts.push(
                        secondary(palette, "Loading once. It stays ready on this device.")
                            .into_any_element(),
                    );
                }
            }
            Phase::Ready => {
                parts.push(headline("Hold to dictate.", palette.text).into_any_element());
                parts.push(keycap(palette, &self.hotkey_label).into_any_element());
                let support = if !self.settings.onboarded {
                    "Try it now: click in any app, hold the key, say a sentence, and let go."
                } else if self.paste_enabled {
                    "Release and the words appear at your cursor."
                } else {
                    "Release and the transcript stays here."
                };
                parts.push(secondary(palette, support).into_any_element());
            }
            Phase::Listening => {
                parts.push(headline("Speak now", palette.accent_text).into_any_element());
                let timer = self
                    .recording_started
                    .map(elapsed_label)
                    .unwrap_or_else(|| "0:00.0".to_owned());
                parts.push(
                    theme::timer_digits(
                        &timer,
                        theme::type_size::TIMER,
                        theme::line::TIMER,
                        palette.accent_text,
                    )
                    .into_any_element(),
                );
                parts.push(secondary(palette, "Release to transcribe.").into_any_element());
                if let Some(partial) = self.partial.as_deref() {
                    parts.push(entrance(
                        self.animate,
                        self.partial_serial,
                        "partial-enter",
                        div()
                            .w_full()
                            .p(px(10.0))
                            .rounded_lg()
                            .bg(palette.surface)
                            .text_size(px(theme::type_size::BODY))
                            .line_height(px(theme::line::BODY))
                            .text_color(palette.text)
                            .child(partial_preview(partial)),
                    ));
                }
            }
            Phase::Transcribing => {
                parts.push(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(theme::space::MD))
                        .child(headline("Finishing up", palette.text))
                        .child(self.ellipsis(palette))
                        .into_any_element(),
                );
                parts.push(secondary(palette, "This stays on your device.").into_any_element());
            }
            Phase::Error => {
                let hotkey_failure = self.hotkey_error.is_some();
                #[cfg(target_os = "macos")]
                let title = if hotkey_failure {
                    "macOS needs permission"
                } else {
                    "The microphone needs a hand"
                };
                #[cfg(not(target_os = "macos"))]
                let title = if hotkey_failure {
                    "The dictation key is unavailable"
                } else {
                    "The microphone needs a hand"
                };
                parts.push(headline(title, palette.danger).into_any_element());
                parts.push(
                    secondary(
                        palette,
                        &preview(
                            self.error
                                .as_deref()
                                .unwrap_or("Draft could not start dictation."),
                        ),
                    )
                    .into_any_element(),
                );
                let mut action = div()
                    .id("error-action")
                    .px(px(12.0))
                    .py(px(5.0))
                    .rounded_full()
                    .bg(palette.accent_soft)
                    .text_size(px(theme::type_size::SMALL))
                    .line_height(px(theme::line::SMALL))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(palette.accent_text)
                    .cursor_pointer()
                    .hover(|style| style.text_color(palette.text));
                if hotkey_failure {
                    #[cfg(target_os = "macos")]
                    {
                        action = action
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.notice = Some(match draft_hotkey::open_privacy_settings(
                                    draft_hotkey::PrivacyPane::Accessibility,
                                ) {
                                    Ok(()) => "Opened Privacy settings. Grant Accessibility and Input Monitoring, then relaunch Draft.".to_owned(),
                                    Err(error) => format!("Could not open System Settings: {error}"),
                                });
                                cx.notify();
                            }))
                            .child("Open Privacy settings");
                    }
                    #[cfg(not(target_os = "macos"))]
                    {
                        action = action
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_section(Section::Dictation, window, cx)
                            }))
                            .child("Open dictation settings");
                    }
                } else {
                    action = action
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_section(Section::Audio, window, cx)
                        }))
                        .child("Open audio settings");
                }
                parts.push(action.into_any_element());
            }
        }
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .items_start()
            .children(parts)
    }

    /// The last transcript. It is the confirmation: the text is what was
    /// inserted, and the line under it says when.
    fn result_block(
        &self,
        palette: &theme::Palette,
        last: &LastResult,
        cx: &mut Context<Self>,
    ) -> Div {
        let app = cx.entity().downgrade();
        let dot = if last.paste_error.is_some() {
            palette.danger
        } else if last.pasted {
            palette.accent
        } else {
            palette.tertiary
        };
        let status = if last.paste_error.is_some() {
            "Paste failed"
        } else if last.pasted {
            "Pasted"
        } else {
            "Ready"
        };
        div()
            .flex()
            .items_center()
            .gap(px(theme::space::SM))
            .w_full()
            .h(px(40.0))
            .px(px(theme::space::MD))
            .rounded_lg()
            .bg(palette.surface)
            .child(div().w(px(5.0)).h(px(5.0)).rounded_full().bg(dot))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .h(px(theme::line::BODY))
                    .overflow_hidden()
                    .text_size(px(theme::type_size::BODY))
                    .line_height(px(theme::line::BODY))
                    .text_color(palette.text)
                    .child(preview_line(&last.text)),
            )
            .child(
                div()
                    .text_size(px(theme::type_size::META))
                    .line_height(px(theme::line::META))
                    .text_color(if last.paste_error.is_some() {
                        palette.danger
                    } else {
                        palette.tertiary
                    })
                    .child(status),
            )
            .child(
                self.text_button(&app, palette, "button:copy-last", "Copy")
                    .id("copy-last")
                    .on_click(cx.listener(|this, _, _, cx| this.copy_last(cx))),
            )
    }

    /// The same real history as the input band, sampled for the HUD's narrower
    /// meter. Sixteen bars, oldest first, so the newest level is at the right.
    fn hud_bars(&self) -> Vec<f32> {
        const HUD_BARS: usize = 16;
        let recent: Vec<f32> = self
            .envelope
            .iter()
            .rev()
            .take(ENVELOPE_SAMPLES)
            .rev()
            .copied()
            .collect();
        let mut bars = vec![0.0_f32; HUD_BARS];
        if recent.is_empty() {
            return bars;
        }
        let step = (recent.len() / HUD_BARS).max(1);
        let sampled: Vec<f32> = recent.iter().step_by(step).copied().collect();
        let sampled = &sampled[sampled.len().saturating_sub(HUD_BARS)..];
        let offset = HUD_BARS - sampled.len();
        for (slot, level) in bars[offset..].iter_mut().zip(sampled) {
            *slot = (level.sqrt() * 1.15).clamp(0.0, 1.0);
        }
        bars
    }

    /// The last 1.6 seconds of real input level. The band is the recording
    /// instrument: a flat line means silence, and the bars only light while
    /// the key is held.
    fn has_recent_history(&self) -> bool {
        self.history
            .as_ref()
            .is_some_and(|history| !history.entries().is_empty())
    }

    /// The newest saved dictations, so an idle window shows something real
    /// instead of an empty meter.
    fn recent_panel(&self, palette: &theme::Palette, cx: &mut Context<Self>) -> Div {
        let app = cx.entity().downgrade();
        let now = draft_core::history::now_ms();
        let rows: Vec<(String, i64)> = self
            .history
            .as_ref()
            .map(|history| {
                history
                    .recent(3)
                    .into_iter()
                    .map(|entry| (entry.text.clone(), entry.created_at_ms))
                    .collect()
            })
            .unwrap_or_default();
        let mut list = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .px(px(6.0));
        if rows.is_empty() {
            list = list.child(
                div()
                    .px(px(8.0))
                    .text_size(px(theme::type_size::SMALL))
                    .line_height(px(theme::line::SMALL))
                    .text_color(palette.tertiary)
                    .child("Nothing dictated yet."),
            );
        }
        for (index, (text, created_at_ms)) in rows.into_iter().enumerate() {
            let key = format!("recent:row:{index}");
            let hover = self.motion.hover(&key);
            let press = self.motion.press(&key);
            let background = theme::mix(theme::transparent(), palette.raised_hover, hover);
            let background = theme::mix(background, palette.canvas, press * 0.3);
            let row = div()
                .id(("recent-row", index))
                .flex()
                .flex_col()
                .gap(px(1.0))
                .px(px(8.0))
                .py(px(6.0))
                .w_full()
                .rounded_md()
                .bg(background)
                .cursor_pointer()
                .on_click(
                    cx.listener(|this, _, window, cx| this.set_view(View::History, window, cx)),
                )
                .child(
                    div()
                        .w_full()
                        .truncate()
                        .text_size(px(theme::type_size::BODY))
                        .line_height(px(theme::line::BODY))
                        .text_color(palette.text)
                        .child(clipped_line(&text, 27)),
                )
                .child(
                    div()
                        .text_size(px(theme::type_size::META))
                        .line_height(px(theme::line::META))
                        .text_color(palette.tertiary)
                        .child(relative_time(created_at_ms, now)),
                );
            let row = pressable(app.clone(), key.clone(), hoverable(app.clone(), key, row));
            // The newest dictation lands at the top; let it arrive with the
            // same fade as everything else instead of displacing the list.
            // Older rows keep the serial they were born with, so they never
            // replay it.
            list = list.child(if index == 0 {
                entrance(
                    self.animate,
                    created_at_ms.max(0) as u64,
                    "recent-enter",
                    row,
                )
            } else {
                row.into_any_element()
            });
        }

        let all_hover = self.motion.hover("recent:all");
        let see_all = hoverable(
            app.clone(),
            "recent:all",
            div()
                .id("recent-all")
                .text_size(px(theme::type_size::META))
                .line_height(px(theme::line::META))
                .text_color(theme::mix(palette.secondary, palette.text, all_hover))
                .cursor_pointer()
                .on_click(
                    cx.listener(|this, _, window, cx| this.set_view(View::History, window, cx)),
                )
                .child("See all"),
        );
        div()
            .flex_1()
            .min_w(px(0.0))
            .h(px(200.0))
            .py(px(12.0))
            .rounded_lg()
            .bg(palette.raised)
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .w_full()
                    .px(px(14.0))
                    .child(
                        div()
                            .text_size(px(theme::type_size::META))
                            .line_height(px(theme::line::META))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(palette.tertiary)
                            .child("RECENT"),
                    )
                    .child(see_all),
            )
            .child(list)
    }

    fn input_band(&self, palette: &theme::Palette) -> Div {
        const BARS: usize = 32;
        let live = self.phase == Phase::Listening;
        let history: Vec<f32> = self
            .envelope
            .iter()
            .rev()
            .take(ENVELOPE_SAMPLES)
            .rev()
            .copied()
            .collect();
        let stepped: Vec<f32> = history.iter().step_by(3).copied().take(BARS).collect();
        let mut samples = vec![0.0_f32; BARS];
        let offset = BARS - stepped.len();
        samples[offset..].copy_from_slice(&stepped);
        let bars = samples.into_iter().map(|level| {
            let amplitude = if live {
                (level.sqrt() * 1.15).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let height = 2.0 + amplitude * 118.0;
            div()
                .flex_1()
                .h(px(height))
                .rounded_full()
                .bg(if live && amplitude > 0.02 {
                    theme::mix(palette.accent, palette.accent_text, amplitude * 0.5)
                } else {
                    palette.track
                })
        });
        let (status_label, status_color, status_dot) = match self.phase {
            Phase::Listening => ("LIVE", palette.accent_text, palette.accent),
            Phase::Ready | Phase::Loading => ("IDLE", palette.tertiary, palette.track),
            Phase::Transcribing | Phase::Error => ("", palette.tertiary, palette.track),
        };
        let mut header = div()
            .flex()
            .items_center()
            .justify_between()
            .w_full()
            .child(
                div()
                    .text_size(px(theme::type_size::META))
                    .line_height(px(theme::line::META))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(palette.tertiary)
                    .child("INPUT LEVEL"),
            );
        if !status_label.is_empty() {
            header = header.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(div().w(px(5.0)).h(px(5.0)).rounded_full().bg(status_dot))
                    .child(
                        div()
                            .text_size(px(theme::type_size::META))
                            .line_height(px(theme::line::META))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(status_color)
                            .child(status_label),
                    ),
            );
        }
        div()
            .w(px(244.0))
            .h(px(200.0))
            .flex_shrink_0()
            .p(px(14.0))
            .rounded_lg()
            .bg(palette.raised)
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(header)
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.0))
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .children(bars)
                    .child(div().w(px(1.0)).h_full().bg(palette.hairline_strong)),
            )
    }

    /// A quiet sign that work is happening. It never claims a percentage.
    fn ellipsis(&self, palette: &theme::Palette) -> Div {
        let phase = self.clock.elapsed().as_secs_f32() * 2.6;
        let dots = (0..3).map(|index| {
            let wave = ((phase - index as f32 * 0.3).sin() * 0.5 + 0.5).powi(2);
            div().w(px(4.0)).h(px(4.0)).rounded_full().bg(theme::mix(
                palette.tertiary,
                palette.accent_text,
                wave,
            ))
        });
        div().flex().items_center().gap(px(4.0)).children(dots)
    }

    /// The window's own title bar. Draft draws it inside the window so the
    /// chrome and the body are one surface, instead of a system frame stacked
    /// on top of an application header.
    fn title_bar(&self, palette: &theme::Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let app = cx.entity().downgrade();
        div()
            .id("title-bar")
            .h(px(48.0))
            .flex()
            .items_center()
            .justify_between()
            .pl(px(theme::space::LG))
            .pr(px(theme::space::SM))
            .child(
                div()
                    .id("title-bar-brand")
                    .flex()
                    .items_center()
                    .gap(px(theme::space::MD))
                    .window_control_area(WindowControlArea::Drag)
                    .child(brand_mark(palette, 28.0))
                    .child(
                        div()
                            .font_family(theme::text_font())
                            .text_size(px(theme::type_size::TITLE))
                            .line_height(px(theme::line::TITLE))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(palette.text)
                            .child("Draft"),
                    )
                    .child(
                        div()
                            .px(px(7.0))
                            .py(px(2.0))
                            .rounded_full()
                            .bg(palette.accent_soft)
                            .text_size(px(theme::type_size::META))
                            .line_height(px(theme::line::META))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(palette.accent_text)
                            .child("ON-DEVICE"),
                    ),
            )
            .child(
                div()
                    .id("title-bar-drag")
                    .flex_1()
                    .h_full()
                    .window_control_area(WindowControlArea::Drag),
            )
            .child(self.view_control(&app, palette, cx))
            .child(div().w(px(theme::space::SM)))
            .child(self.window_buttons(&app, palette, cx))
    }

    /// The everyday view and the settings view, as one control.
    /// A selectable option. Selection is a quiet wash, hover eases in, and a
    /// press settles it a little darker.
    fn chip(
        &self,
        app: &WeakEntity<DraftApp>,
        palette: &theme::Palette,
        key: &'static str,
        label: impl IntoElement,
        selected: bool,
    ) -> Stateful<Div> {
        let hover = self.motion.hover(key);
        let press = self.motion.press(key);
        let resting = if selected {
            palette.accent_soft
        } else {
            theme::transparent()
        };
        let hovered = if selected {
            theme::mix(palette.accent_soft, palette.raised_hover, 0.5)
        } else {
            palette.raised_hover
        };
        let background = theme::mix(resting, hovered, hover);
        let background = theme::mix(background, palette.canvas, press * 0.3);
        let dot = if selected {
            palette.accent
        } else {
            theme::mix(palette.tertiary, palette.text, hover)
        };
        let element = div()
            .id(key)
            .flex()
            .items_center()
            .gap(px(6.0))
            .px(px(12.0))
            .py(px(6.0))
            .rounded_full()
            .bg(background)
            .text_size(px(theme::type_size::SMALL))
            .line_height(px(theme::line::SMALL))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(theme::mix(
                if selected {
                    palette.text
                } else {
                    palette.secondary
                },
                palette.text,
                hover,
            ))
            .cursor_pointer()
            .child(div().w(px(5.0)).h(px(5.0)).rounded_full().bg(dot))
            .child(label);
        pressable(app.clone(), key, hoverable(app.clone(), key, element))
    }

    /// A quiet text action, such as "Copy", "Open", or "Test".
    fn text_button(
        &self,
        app: &WeakEntity<DraftApp>,
        palette: &theme::Palette,
        key: &'static str,
        label: impl IntoElement,
    ) -> Stateful<Div> {
        let hover = self.motion.hover(key);
        let press = self.motion.press(key);
        let background = theme::mix(theme::transparent(), palette.raised_hover, hover);
        let background = theme::mix(background, palette.canvas, press * 0.45);
        let element = div()
            .id(key)
            .px(px(10.0))
            .py(px(4.0))
            .rounded_md()
            .bg(background)
            .text_size(px(theme::type_size::SMALL))
            .line_height(px(theme::line::SMALL))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(theme::mix(palette.secondary, palette.text, hover))
            .cursor_pointer()
            .child(label);
        pressable(app.clone(), key, hoverable(app.clone(), key, element))
    }

    /// A switch. The knob slides and the track blends with the same eased
    /// value, so the click has one continuous motion instead of a jump.
    fn toggle(
        &self,
        app: &WeakEntity<DraftApp>,
        palette: &theme::Palette,
        key: &'static str,
        state_key: &'static str,
    ) -> Stateful<Div> {
        let hover = self.motion.hover(key);
        let press = self.motion.press(key);
        let position = self.motion.hover(state_key);
        let off = theme::mix(palette.track, palette.raised_hover, hover);
        let track = theme::mix(off, palette.accent, position);
        let track = theme::mix(track, palette.canvas, press * 0.25);
        let element = div()
            .id(key)
            .w(px(46.0))
            .h(px(26.0))
            .rounded_full()
            .bg(track)
            .flex()
            .items_center()
            .cursor_pointer()
            .child(div().w(px(3.0 + 20.0 * position)).h(px(1.0)))
            .child(
                div()
                    .w(px(20.0))
                    .h(px(20.0))
                    .rounded_full()
                    .bg(theme::white()),
            );
        pressable(app.clone(), key, hoverable(app.clone(), key, element))
    }
    fn view_control(
        &self,
        app: &WeakEntity<DraftApp>,
        palette: &theme::Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        div()
            .flex()
            .items_center()
            .gap(px(2.0))
            .p(px(3.0))
            .rounded_lg()
            .bg(palette.raised)
            .child(self.view_tab(app, palette, View::Dictate, cx))
            .child(self.view_tab(app, palette, View::History, cx))
            .child(self.view_tab(app, palette, View::Settings, cx))
    }

    /// Minimize, maximize, and close. Close hides Draft to the tray, which is
    /// what the system frame used to do.
    fn window_buttons(
        &self,
        app: &WeakEntity<DraftApp>,
        palette: &theme::Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let minimize_hover = self.motion.hover("window:minimize");
        let minimize = div()
            .id("window-minimize")
            .w(px(36.0))
            .h(px(30.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded_sm()
            .bg(theme::mix(
                theme::transparent(),
                palette.raised_hover,
                minimize_hover,
            ))
            .cursor_pointer()
            .on_click(cx.listener(|_, _, window, _| {
                window.minimize_window();
            }))
            .child(div().w(px(10.0)).h(px(1.0)).rounded_full().bg(theme::mix(
                palette.secondary,
                palette.text,
                minimize_hover,
            )));

        let close_hover = self.motion.hover("window:close");
        let close = div()
            .id("window-close")
            .w(px(36.0))
            .h(px(30.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded_sm()
            .bg(theme::mix(
                theme::transparent(),
                palette.danger_soft,
                close_hover,
            ))
            .cursor_pointer()
            .on_click(cx.listener(|this, _, window, cx| {
                if this.tray.is_some() {
                    window_control::hide(window);
                } else {
                    cx.quit();
                }
            }))
            .child(
                div()
                    .text_size(px(12.0))
                    .line_height(px(12.0))
                    .text_color(theme::mix(palette.secondary, palette.danger, close_hover))
                    .child("✕"),
            );

        div()
            .flex()
            .items_center()
            .gap(px(2.0))
            .child(hoverable(
                app.clone(),
                "window:minimize",
                pressable(app.clone(), "window:minimize", minimize),
            ))
            .child(hoverable(
                app.clone(),
                "window:close",
                pressable(app.clone(), "window:close", close),
            ))
    }

    fn view_tab(
        &self,
        app: &WeakEntity<DraftApp>,
        palette: &theme::Palette,
        view: View,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (selection_key, hover_key, label) = match view {
            View::Dictate => ("view:dictate", "tab:dictate", "Dictate"),
            View::History => ("view:history", "tab:history", "History"),
            View::Settings => ("view:settings", "tab:settings", "Settings"),
        };
        let selected = self.motion.hover(selection_key);
        let hover = self.motion.hover(hover_key);
        let element = div()
            .id((
                "view-tab",
                match view {
                    View::Dictate => 0usize,
                    View::Settings => 1usize,
                    View::History => 2usize,
                },
            ))
            .px(px(16.0))
            .py(px(5.0))
            .rounded_md()
            .bg(theme::mix(theme::transparent(), palette.elevated, selected))
            .text_size(px(theme::type_size::SMALL))
            .line_height(px(theme::line::SMALL))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(theme::mix(
                palette.secondary,
                palette.text,
                selected.max(hover * 0.7),
            ))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| this.set_view(view, window, cx)))
            .child(label);
        pressable(
            app.clone(),
            hover_key,
            hoverable(app.clone(), hover_key, element),
        )
    }
    /// The state of the instrument: what it is doing and where it runs.
    fn status_row(&self, palette: &theme::Palette) -> Div {
        let (label, color, background) = match self.phase {
            Phase::Loading => ("Preparing", palette.tertiary, palette.raised),
            Phase::Ready => ("Ready", palette.accent_text, palette.accent_soft),
            Phase::Listening => ("Listening", palette.accent_text, palette.accent_soft),
            Phase::Transcribing => ("Transcribing", palette.secondary, palette.raised),
            Phase::Error => ("Attention", palette.danger, palette.danger_soft),
        };
        let dot = if matches!(self.phase, Phase::Ready | Phase::Listening) {
            palette.accent
        } else {
            color
        };
        let pill = div()
            .flex()
            .items_center()
            .gap(px(theme::space::SM))
            .px(px(10.0))
            .py(px(4.0))
            .rounded_full()
            .bg(background)
            .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(dot))
            .child(
                div()
                    .text_size(px(theme::type_size::META))
                    .line_height(px(theme::line::META))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(color)
                    .child(label),
            );
        let mut row = div()
            .flex()
            .items_center()
            .justify_between()
            .w_full()
            .child(pill);
        if self.phase == Phase::Listening {
            row = row.child(
                div()
                    .text_size(px(theme::type_size::META))
                    .line_height(px(theme::line::META))
                    .text_color(palette.tertiary)
                    .child("Esc cancels"),
            );
        }
        row
    }

    /// The quiet last line: the product's promise, centered.
    fn footer(&self, palette: &theme::Palette) -> Div {
        div().flex().items_center().justify_center().w_full().child(
            div()
                .text_size(px(theme::type_size::META))
                .line_height(px(theme::line::META))
                .text_color(palette.tertiary)
                .child("Audio is processed locally and discarded."),
        )
    }

    /// Configuration lives in its own space, grouped by what a person is
    /// trying to change rather than by how the app is built.
    fn copy_history_entry(&mut self, text: String, cx: &mut Context<Self>) {
        let sender = self.clipboard_sender.clone();
        std::thread::spawn(move || {
            let message = match draft_paste::copy_text(&text) {
                Ok(()) => "Copied to the clipboard.".to_owned(),
                Err(error) => {
                    tracing::warn!(%error, "could not copy a history entry");
                    format!("Could not copy: {error:#}")
                }
            };
            let _ = sender.send(message);
        });
        cx.notify();
    }

    fn delete_history_entry(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(history) = self.history.as_mut() else {
            return;
        };
        self.notice = Some(match history.delete(id) {
            Ok(_) => "Removed from history.".to_owned(),
            Err(error) => {
                tracing::warn!(%error, "could not delete a history entry");
                format!("Could not delete: {error:#}")
            }
        });
        cx.notify();
    }

    /// First click arms the button, the second click clears. The Privacy
    /// settings keep their own single-click `clear_history`.
    fn confirm_clear_history(&mut self, cx: &mut Context<Self>) {
        if !self.history_confirm_clear {
            self.history_confirm_clear = true;
            cx.notify();
            return;
        }
        self.history_confirm_clear = false;
        self.clear_history(cx);
    }

    /// A small bordered action. One style for every History button, so Copy,
    /// Delete and Delete all read as one kind of control. Hover and press ease
    /// through the shared motion store; a destructive one turns red.
    fn history_button(
        &self,
        app: &WeakEntity<DraftApp>,
        palette: &theme::Palette,
        key: String,
        id: (&'static str, usize),
        label: String,
        tone: ButtonTone,
    ) -> Stateful<Div> {
        let armed = tone == ButtonTone::Armed;
        let destructive = tone != ButtonTone::Plain;
        let hover = self.motion.hover(&key);
        let press = self.motion.press(&key);
        let (rest_background, rest_text, rest_border) = if armed {
            (palette.danger_soft, palette.danger, palette.danger)
        } else {
            (
                theme::transparent(),
                palette.secondary,
                palette.hairline_strong,
            )
        };
        let (hover_background, hover_text, hover_border) = if destructive {
            (palette.danger_soft, palette.danger, palette.danger)
        } else {
            (palette.raised_hover, palette.text, palette.tertiary)
        };
        let background = theme::mix(rest_background, hover_background, hover);
        let background = theme::mix(background, palette.canvas, press * 0.35);
        let element = div()
            .id(id)
            .h(px(28.0))
            .px(px(12.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded_md()
            .border_1()
            .border_color(theme::mix(rest_border, hover_border, hover))
            .bg(background)
            .text_size(px(theme::type_size::SMALL))
            .line_height(px(theme::line::SMALL))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(theme::mix(rest_text, hover_text, hover))
            .cursor_pointer()
            .child(label);
        pressable(
            app.clone(),
            key.clone(),
            hoverable(app.clone(), key, element),
        )
    }

    /// Saved dictations, newest first. Text and duration only, on this device.
    fn history_view(&mut self, palette: &theme::Palette, cx: &mut Context<Self>) -> Div {
        let app = cx.entity().downgrade();
        let now = draft_core::history::now_ms();
        let (rows, total, policy) = match self.history.as_ref() {
            Some(history) => (
                history
                    .recent(HISTORY_VISIBLE)
                    .into_iter()
                    .map(|entry| {
                        (
                            entry.id.clone(),
                            entry.text.clone(),
                            entry.created_at_ms,
                            entry.duration_ms,
                        )
                    })
                    .collect::<Vec<_>>(),
                history.entries().len(),
                Some(history.policy()),
            ),
            None => (Vec::new(), 0, None),
        };
        let retention = match policy.map(|policy| policy.retention) {
            None => "History is unavailable on this device.".to_owned(),
            Some(draft_core::history::Retention::Off) => {
                "History is off. New dictations are not saved.".to_owned()
            }
            Some(draft_core::history::Retention::Days(days)) => format!(
                "Saved on this device only. Entries older than {days} days are removed automatically."
            ),
            Some(draft_core::history::Retention::Forever) => {
                "Saved on this device only, until the storage limit is reached.".to_owned()
            }
        };

        let mut list = div().flex().flex_col().gap(px(8.0)).w_full();
        for (index, (id, text, created_at_ms, duration_ms)) in rows.into_iter().enumerate() {
            let mut meta = relative_time(created_at_ms, now);
            if let Some(duration_ms) = duration_ms {
                meta = format!("{meta} · {:.1} s spoken", duration_ms as f64 / 1000.0);
            }
            let copy_text = text.clone();
            let delete_id = id;
            let copy = self
                .history_button(
                    &app,
                    palette,
                    format!("history:copy:{index}"),
                    ("history-copy", index),
                    "Copy".to_owned(),
                    ButtonTone::Plain,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.copy_history_entry(copy_text.clone(), cx)
                }));
            let delete = self
                .history_button(
                    &app,
                    palette,
                    format!("history:delete:{index}"),
                    ("history-delete", index),
                    "Delete".to_owned(),
                    ButtonTone::Destructive,
                )
                .on_click(
                    cx.listener(move |this, _, _, cx| this.delete_history_entry(&delete_id, cx)),
                );
            list = list.child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(theme::space::LG))
                    .w_full()
                    .px(px(14.0))
                    .py(px(12.0))
                    .rounded_lg()
                    .bg(palette.raised)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(px(0.0))
                            .gap(px(4.0))
                            .child(
                                div()
                                    .text_size(px(theme::type_size::BODY))
                                    .line_height(px(theme::line::BODY))
                                    .text_color(palette.text)
                                    .child(text),
                            )
                            .child(
                                div()
                                    .text_size(px(theme::type_size::META))
                                    .line_height(px(theme::line::META))
                                    .text_color(palette.tertiary)
                                    .child(meta),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap(px(6.0))
                            .child(copy)
                            .child(delete),
                    ),
            );
        }
        if total == 0 {
            list = list.child(
                div()
                    .py(px(theme::space::XL))
                    .text_size(px(theme::type_size::BODY))
                    .line_height(px(theme::line::BODY))
                    .text_color(palette.secondary)
                    .child(if policy.is_some_and(|p| !p.accepts_new_entries()) {
                        "Nothing is being saved."
                    } else {
                        "No dictations saved yet. Hold your key, speak, and release."
                    }),
            );
        } else if total > HISTORY_VISIBLE {
            list = list.child(
                div()
                    .pt(px(theme::space::SM))
                    .text_size(px(theme::type_size::META))
                    .line_height(px(theme::line::META))
                    .text_color(palette.tertiary)
                    .child(format!(
                        "Showing the newest {HISTORY_VISIBLE} of {total}. Search all of them with draftctl history."
                    )),
            );
        }

        let mut header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(theme::space::LG))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .font_family(theme::display_font())
                    .text_size(px(theme::type_size::HEADLINE))
                    .line_height(px(theme::line::HEADLINE))
                    .text_color(palette.text)
                    .child("History"),
            );
        if total > 0 {
            let confirming = self.history_confirm_clear;
            let label = if confirming {
                format!("Click again to delete all {total}")
            } else {
                "Delete all".to_owned()
            };
            header = header.child(
                div().flex_shrink_0().child(
                    self.history_button(
                        &app,
                        palette,
                        "history:clear".to_owned(),
                        ("history-clear", 0),
                        label,
                        if confirming {
                            ButtonTone::Armed
                        } else {
                            ButtonTone::Destructive
                        },
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.confirm_clear_history(cx))),
                ),
            );
        }

        let pane = div()
            .flex()
            .flex_col()
            .w_full()
            .max_w(px(640.0))
            .child(header)
            .child(
                div()
                    .pt(px(5.0))
                    .pb(px(theme::space::LG))
                    .text_size(px(theme::type_size::SMALL))
                    .line_height(px(theme::line::SMALL))
                    .text_color(if self.notice.is_some() {
                        palette.accent_text
                    } else {
                        palette.secondary
                    })
                    .child(self.notice.clone().unwrap_or(retention)),
            )
            .child(list);

        div()
            .flex()
            .flex_col()
            .size_full()
            .child(self.title_bar(palette, cx))
            .child(div().h(px(1.0)).bg(palette.hairline))
            .child(entrance(
                self.animate,
                self.view_serial,
                "history-enter",
                div()
                    .id("history-pane")
                    .flex_1()
                    .min_h(px(0.0))
                    .px(px(theme::space::XXL))
                    .py(px(theme::space::XL))
                    .track_scroll(&self.history_scroll)
                    .overflow_y_scroll()
                    .focusable()
                    .on_scroll(cx.listener(|this, event, window, cx| {
                        wheel_scroll(&this.history_scroll, event, window);
                        cx.stop_propagation();
                    }))
                    .on_key_down(cx.listener(|this, event, window, _cx| {
                        if key_scroll(&this.history_scroll, event) {
                            window.prevent_default();
                        }
                    }))
                    .child(pane),
            ))
    }

    fn settings_view(&mut self, palette: &theme::Palette, cx: &mut Context<Self>) -> Div {
        let app = cx.entity().downgrade();
        let mut rail = div()
            .w(px(200.0))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .px(px(theme::space::MD))
            .py(px(theme::space::LG))
            .bg(palette.surface)
            .child(
                div()
                    .px(px(10.0))
                    .pb(px(theme::space::MD))
                    .text_size(px(theme::type_size::META))
                    .line_height(px(theme::line::META))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(palette.tertiary)
                    .child("PREFERENCES"),
            );
        for section in Section::all() {
            rail = rail.child(self.section_button(&app, palette, section, cx));
        }
        rail = rail
            .child(div().flex_1())
            .child(div().h(px(1.0)).bg(palette.hairline))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .px(px(10.0))
                    .pt(px(theme::space::MD))
                    .child(
                        div()
                            .text_size(px(theme::type_size::META))
                            .line_height(px(theme::line::META))
                            .text_color(palette.tertiary)
                            .child(format!("Draft {}", env!("CARGO_PKG_VERSION"))),
                    ),
            );
        let pane = self.section_pane(palette, cx);

        div()
            .flex()
            .flex_col()
            .size_full()
            .child(self.title_bar(palette, cx))
            .child(div().h(px(1.0)).bg(palette.hairline))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h(px(0.0))
                    .child(rail)
                    .child(entrance(
                        self.animate,
                        self.view_serial,
                        "settings-enter",
                        div()
                            .id("settings-pane")
                            .flex_1()
                            .min_w(px(0.0))
                            .px(px(theme::space::XXL))
                            .py(px(theme::space::XL))
                            .track_scroll(&self.settings_scroll)
                            .overflow_y_scroll()
                            .focusable()
                            .on_scroll(cx.listener(|this, event, window, cx| {
                                wheel_scroll(&this.settings_scroll, event, window);
                                cx.stop_propagation();
                            }))
                            .on_key_down(cx.listener(|this, event, window, _cx| {
                                if key_scroll(&this.settings_scroll, event) {
                                    window.prevent_default();
                                }
                            }))
                            .child(pane),
                    )),
            )
    }

    fn section_button(
        &self,
        app: &WeakEntity<DraftApp>,
        palette: &theme::Palette,
        section: Section,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let index = section.index();
        let selected = self.motion.hover(SECTION_KEYS[index]);
        let hover = self.motion.hover(SECTION_HOVER_KEYS[index]);
        let element = div()
            .id(("section", index))
            .flex()
            .items_center()
            .gap(px(theme::space::SM))
            .px(px(10.0))
            .py(px(8.0))
            .rounded_md()
            .bg(theme::mix(
                theme::transparent(),
                palette.elevated,
                selected.max(hover * 0.35),
            ))
            .text_size(px(theme::type_size::BODY))
            .line_height(px(theme::line::BODY))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(theme::mix(
                palette.secondary,
                palette.text,
                selected.max(hover),
            ))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| this.set_section(section, cx)))
            .child(
                div()
                    .w(px(2.0))
                    .h(px(16.0))
                    .rounded_full()
                    .bg(palette.accent)
                    .opacity(selected),
            )
            .child(section.title());
        let element = if section == Section::Advanced
            && matches!(
                self.update_state,
                UpdateState::Available(_) | UpdateState::Downloaded(_)
            ) {
            // An update is waiting in Advanced; say so on the rail itself.
            element.child(
                div()
                    .w(px(6.0))
                    .h(px(6.0))
                    .rounded_full()
                    .bg(palette.accent),
            )
        } else {
            element
        };
        pressable(
            app.clone(),
            SECTION_HOVER_KEYS[index],
            hoverable(app.clone(), SECTION_HOVER_KEYS[index], element),
        )
    }

    fn section_pane(&mut self, palette: &theme::Palette, cx: &mut Context<Self>) -> Div {
        let section = self.section;
        let mut pane = div().flex().flex_col().max_w(px(500.0));
        pane = pane.child(
            div()
                .flex()
                .flex_col()
                .gap(px(5.0))
                .pb(px(theme::space::LG))
                .child(
                    div()
                        .font_family(theme::display_font())
                        .text_size(px(theme::type_size::HEADLINE))
                        .line_height(px(theme::line::HEADLINE))
                        .text_color(palette.text)
                        .child(section.title()),
                )
                .child(
                    div()
                        .text_size(px(theme::type_size::SMALL))
                        .line_height(px(theme::line::SMALL))
                        .text_color(palette.secondary)
                        .child(section.summary()),
                ),
        );

        let rows: Vec<AnyElement> = match section {
            Section::Dictation => self.dictation_rows(palette, cx),
            Section::Formatting => self.formatting_rows(palette, cx),
            Section::Audio => self.audio_rows(palette, cx),
            Section::Recognition => self.recognition_rows(palette, cx),
            Section::Appearance => self.appearance_rows(palette, cx),
            Section::Privacy => self.privacy_rows(palette, cx),
            Section::Advanced => self.advanced_rows(palette, cx),
            Section::Credits => self.credits_rows(palette, cx),
        };
        for (index, row) in rows.into_iter().enumerate() {
            if index > 0 {
                pane = pane.child(div().h(px(1.0)).bg(palette.hairline));
            }
            pane = pane.child(row);
        }
        pane
    }

    fn dictation_rows(
        &mut self,
        palette: &theme::Palette,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let app = cx.entity().downgrade();
        let mut hotkey_chips = Vec::new();
        for (index, config) in HotkeyConfig::available().iter().copied().enumerate() {
            hotkey_chips.push(
                self.chip(
                    &app,
                    palette,
                    HOTKEY_KEYS[index],
                    config.name(),
                    self.hotkey == config,
                )
                .flex_1()
                .id(("hotkey", index))
                .on_click(cx.listener(move |this, _, _, cx| this.choose_hotkey(config, cx))),
            );
        }
        let second_row = hotkey_chips.split_off(3.min(hotkey_chips.len()));
        let hotkeys = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .w_full()
            .child(div().flex().w_full().gap(px(6.0)).children(hotkey_chips))
            .child(div().flex().w_full().gap(px(6.0)).children(second_row));

        let live_preview = self
            .toggle(&app, palette, "toggle:preview", "toggle-state:preview")
            .on_click(cx.listener(|this, _, _, cx| {
                let enabled = !this.settings.live_preview;
                this.set_live_preview(enabled, cx);
            }));
        let paste = self
            .toggle(&app, palette, "toggle:paste", "toggle-state:paste")
            .on_click(cx.listener(|this, _, _, cx| {
                let enabled = !this.settings.paste;
                this.set_paste(enabled, cx);
            }));
        let startup = self
            .toggle(&app, palette, "toggle:startup", "toggle-state:startup")
            .on_click(cx.listener(|this, _, _, cx| {
                let enabled = !this.settings.launch_at_startup;
                this.set_launch_at_startup(enabled, cx);
            }));

        // Only macOS appends the permission block below, so Windows would warn
        // about the mutation never happening.
        #[allow(unused_mut)]
        let mut rows = vec![
            setting_block(
                palette,
                "Dictation key",
                "Hold to speak. Release to insert the text.",
                hotkeys,
            )
            .into_any_element(),
            setting_row(
                palette,
                "Live preview",
                "Show words while you speak. Costs extra GPU time.",
                live_preview,
            )
            .into_any_element(),
            setting_row(
                palette,
                "Paste at the cursor",
                "Insert the transcript as soon as it is ready.",
                paste,
            )
            .into_any_element(),
            setting_row(
                palette,
                "Start at sign-in",
                "Launch Draft in the tray when you sign in.",
                startup,
            )
            .into_any_element(),
        ];
        #[cfg(target_os = "macos")]
        rows.extend(self.macos_permission_rows(palette, &app, cx));
        rows
    }

    /// Live macOS permission state with a button that opens the exact pane.
    ///
    /// The system is read on every render rather than cached: a stale "granted"
    /// after someone revokes access is precisely the lie this interface avoids.
    #[cfg(target_os = "macos")]
    fn macos_permission_rows(
        &mut self,
        palette: &theme::Palette,
        app: &WeakEntity<DraftApp>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let state = draft_hotkey::permissions();
        let entries = [
            (
                "Accessibility",
                "Lets Draft see and swallow the dictation key.",
                state.accessibility,
                draft_hotkey::PrivacyPane::Accessibility,
                "permission:accessibility",
            ),
            (
                "Input Monitoring",
                "Lets Draft observe the key at all on recent macOS versions.",
                state.input_monitoring,
                draft_hotkey::PrivacyPane::InputMonitoring,
                "permission:input-monitoring",
            ),
        ];

        let mut rows: Vec<AnyElement> = Vec::new();
        for (title, description, granted, pane, key) in entries {
            let open = self
                .text_button(app, palette, key, "Open Settings")
                .on_click(cx.listener(move |this, _, _, cx| {
                    if pane == draft_hotkey::PrivacyPane::InputMonitoring {
                        draft_hotkey::request_input_monitoring();
                    }
                    this.notice = Some(match draft_hotkey::open_privacy_settings(pane) {
                        Ok(()) => {
                            format!("Opened {title} settings. Grant Draft access, then relaunch.")
                        }
                        Err(error) => format!("Could not open System Settings: {error}"),
                    });
                    cx.notify();
                }));
            let control = div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(px(theme::type_size::SMALL))
                        .line_height(px(theme::line::SMALL))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(if granted {
                            palette.accent_text
                        } else {
                            palette.danger
                        })
                        .child(if granted { "Granted" } else { "Not granted" }),
                )
                .child(open);
            rows.push(setting_row(palette, title, description, control).into_any_element());
        }

        let mut content = div().flex().flex_col().w_full().children(rows);
        if !state.granted() {
            content = content.child(
                div().flex().justify_end().pt(px(2.0)).child(
                    self.text_button(app, palette, "permission:retry", "Try again")
                        .on_click(cx.listener(|this, _, _, cx| {
                            let hotkey = this.hotkey;
                            this.choose_hotkey(hotkey, cx);
                        })),
                ),
            );
        }

        vec![
            setting_block(
                palette,
                "Permissions",
                "macOS grants these per app. Change one, then relaunch Draft.",
                content,
            )
            .into_any_element(),
        ]
    }

    /// The formatting pane. Every control here describes something the app
    /// actually does to the text; nothing is a placeholder for a later version.
    fn formatting_rows(
        &mut self,
        palette: &theme::Palette,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let app = cx.entity().downgrade();

        let paragraphs = self
            .toggle(
                &app,
                palette,
                "toggle:paragraphs",
                "toggle-state:paragraphs",
            )
            .on_click(cx.listener(|this, _, _, cx| {
                let enabled = !this.settings.paragraphs;
                this.set_paragraphs(enabled, cx);
            }));

        let mut style_chips = Vec::new();
        for (index, style) in [
            ParagraphStyle::Conservative,
            ParagraphStyle::Balanced,
            ParagraphStyle::Aggressive,
        ]
        .into_iter()
        .enumerate()
        {
            let key: &'static str = match index {
                0 => "chip:style:0",
                1 => "chip:style:1",
                _ => "chip:style:2",
            };
            style_chips.push(
                self.chip(
                    &app,
                    palette,
                    key,
                    style_label(style),
                    ParagraphStyle::from_name(&self.settings.paragraph_style) == style,
                )
                .flex_1()
                .justify_center()
                .id(("style", index))
                .on_click(cx.listener(move |this, _, _, cx| this.set_paragraph_style(style, cx))),
            );
        }
        let styles = div().flex().w_full().gap(px(6.0)).children(style_chips);

        let commands = self
            .toggle(&app, palette, "toggle:commands", "toggle-state:commands")
            .on_click(cx.listener(|this, _, _, cx| {
                let enabled = !this.settings.voice_commands;
                this.set_voice_commands(enabled, cx);
            }));

        let rhythm = self
            .toggle(&app, palette, "toggle:rhythm", "toggle-state:rhythm")
            .on_click(cx.listener(|this, _, _, cx| {
                let enabled = !this.settings.learn_rhythm;
                this.set_learn_rhythm(enabled, cx);
            }));

        let lists = self
            .toggle(&app, palette, "toggle:lists", "toggle-state:lists")
            .on_click(cx.listener(|this, _, _, cx| {
                let enabled = !this.settings.lists;
                this.set_lists(enabled, cx);
            }));

        // The readout is the real stored number, or an honest statement that
        // there is no number yet. It is never a sample value.
        let rhythm_description = if self.rhythm.is_empty() {
            "Not measured yet. Draft learns it as you dictate.".to_owned()
        } else {
            let clips = self.rhythm.clips;
            format!(
                "Your usual pause: {:.1} s, from {} {}.",
                self.rhythm.median_gap_ms as f64 / 1000.0,
                clips,
                if clips == 1 {
                    "dictation"
                } else {
                    "dictations"
                }
            )
        };

        vec![
            setting_block_with_control(
                palette,
                "Paragraphs",
                "Break at a real pause. Words are never changed.",
                paragraphs,
                styles,
            )
            .into_any_element(),
            setting_block_with_control(
                palette,
                "Spoken commands",
                "Say it alone, with a pause on each side.",
                commands,
                command_reference(palette),
            )
            .into_any_element(),
            setting_block_with_control(
                palette,
                "Lists",
                "One item per line. Draft adds the marker, never a word.",
                lists,
                list_reference(palette),
            )
            .into_any_element(),
            setting_row(palette, "Learn my rhythm", &rhythm_description, rhythm).into_any_element(),
        ]
    }

    fn audio_rows(&mut self, palette: &theme::Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let app = cx.entity().downgrade();
        let mut chips = vec![
            self.chip(
                &app,
                palette,
                "chip:microphone:default",
                "System default",
                self.microphone.is_none(),
            )
            .id("microphone-default")
            .on_click(cx.listener(|this, _, _, cx| this.choose_microphone(None, cx))),
        ];
        for (index, name) in self.microphones.iter().enumerate() {
            let selected = self.microphone.as_deref() == Some(name.as_str());
            let display = microphone_display(name);
            let label = if self.default_microphone.as_deref() == Some(name.as_str()) {
                format!("{display} · default")
            } else {
                display
            };
            let device = name.clone();
            let key = MICROPHONE_KEYS
                .get(index)
                .copied()
                .unwrap_or("chip:microphone:default");
            chips.push(
                self.chip(&app, palette, key, label, selected)
                    .id(("microphone", index))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.choose_microphone(Some(device.clone()), cx)
                    })),
            );
        }
        let level = (self.input_level().sqrt() * 1.25).clamp(0.0, 1.0);
        let meter = div()
            .w(px(120.0))
            .h(px(4.0))
            .rounded_full()
            .bg(palette.raised)
            .child(
                div()
                    .h_full()
                    .w(px(120.0 * level))
                    .rounded_full()
                    .bg(palette.accent),
            );
        let test = self
            .text_button(
                &app,
                palette,
                "button:test",
                if self.level_test.is_some() {
                    "Stop"
                } else {
                    "Test"
                },
            )
            .id("microphone-test")
            .on_click(cx.listener(|this, _, _, cx| this.test_microphone(cx)));

        vec![
            setting_block(
                palette,
                "Input device",
                "If the saved device disappears, Draft uses the system default.",
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(theme::space::SM))
                    .children(chips),
            )
            .into_any_element(),
            setting_row(
                palette,
                "Microphone test",
                "Speak for four seconds to check the level.",
                div()
                    .flex()
                    .items_center()
                    .gap(px(theme::space::MD))
                    .child(meter)
                    .child(test),
            )
            .into_any_element(),
        ]
    }

    /// Switch to another catalog model. The engine thread is replaced: the old
    /// one stops when its job channel closes, and the new one downloads the
    /// model first if it is not on disk yet.
    fn switch_model(&mut self, id: &'static str, cx: &mut Context<Self>) {
        if self.recorder.is_some() {
            self.notice =
                Some("Finish the current dictation before changing the model.".to_owned());
            cx.notify();
            return;
        }
        let models_dir = draft_core::paths::models_dir();
        let model_path = match draft_core::models::find(id) {
            Some(spec) => spec.path_in(&models_dir),
            None if id == draft_core::tinyasr::BUNDLE_ID => models_dir,
            None => return,
        };
        self.settings.model = None;
        self.settings.model_id = Some(id.to_owned());
        self.save_settings();
        self.model = model_path;
        let backend = if self.settings.force_cpu {
            ComputeBackend::Cpu
        } else {
            ComputeBackend::Auto
        };
        let (jobs, worker_events, final_pending) = worker::spawn(worker::StartPlan {
            explicit_model: None,
            model_id: Some(id.to_owned()),
            backend,
        });
        self.jobs = jobs;
        self.worker_events = worker_events;
        self.final_pending = final_pending;
        self.engine_ready = false;
        self.backend = None;
        self.device = None;
        self.download = None;
        self.error = None;
        self.phase = Phase::Loading;
        cx.notify();
    }

    fn recognition_rows(
        &mut self,
        palette: &theme::Palette,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let app = cx.entity().downgrade();
        let model_name = model_label(&self.model);
        let quantization = model_quantization(&self.model);
        let mut actions = Vec::new();
        if self.settings.model.is_some() {
            actions.push(
                self.text_button(&app, palette, "button:model-default", "Use default")
                    .id("model-default")
                    .on_click(cx.listener(|this, _, _, cx| this.use_default_model(cx))),
            );
        }
        actions.push(
            self.text_button(&app, palette, "button:model-folder", "Show in folder")
                .id("model-folder")
                .on_click(cx.listener(|this, _, _, cx| this.open_model_folder(cx))),
        );
        let backend = if self.engine_ready {
            engine_label(self.backend.as_deref(), self.device.as_deref())
        } else {
            "Preparing".to_owned()
        };
        let path = self.model.display().to_string();
        let current_id = self.settings.model_id.clone();
        let recommended = RECOMMENDED_MODEL.get().copied();
        let models_dir = draft_core::paths::models_dir();
        let mut choices = Vec::new();
        for (index, spec) in draft_core::models::CATALOG.iter().enumerate() {
            let selected = self.settings.model.is_none() && current_id.as_deref() == Some(spec.id);
            let installed = draft_core::models::state(spec, &models_dir)
                .map(|state| state.is_installed())
                .unwrap_or(false);
            let id = spec.id;
            let key = format!("model:option:{index}");
            let option = model_option(
                palette,
                index,
                spec,
                ModelRowState {
                    selected,
                    installed,
                    recommended: recommended == Some(spec.id),
                    hover: self.motion.hover(&key),
                    press: self.motion.press(&key),
                },
            );
            choices.push(
                pressable(
                    app.clone(),
                    key.clone(),
                    hoverable(app.clone(), key, option),
                )
                .on_click(cx.listener(move |this, _, _, cx| this.switch_model(id, cx)))
                .into_any_element(),
            );
        }

        {
            // TinyASR is one bundle of many files, so it is one row after the
            // catalog rather than a catalog entry.
            let index = draft_core::models::CATALOG.len();
            let key = format!("model:option:{index}");
            let bundle = &draft_core::tinyasr::BUNDLE;
            let option = model_option(
                palette,
                index,
                bundle,
                ModelRowState {
                    selected: self.settings.model.is_none()
                        && current_id.as_deref() == Some(bundle.id),
                    installed: draft_core::tinyasr::installed(&models_dir),
                    recommended: false,
                    hover: self.motion.hover(&key),
                    press: self.motion.press(&key),
                },
            );
            choices.push(
                pressable(
                    app.clone(),
                    key.clone(),
                    hoverable(app.clone(), key, option),
                )
                .on_click(cx.listener(move |this, _, _, cx| this.switch_model(bundle.id, cx)))
                .into_any_element(),
            );
        }

        let developer_terms = self
            .toggle(
                &app,
                palette,
                "toggle:developer-terms",
                "toggle-state:developer-terms",
            )
            .on_click(cx.listener(|this, _, _, cx| {
                let enabled = !this.settings.developer_terms;
                this.set_developer_terms(enabled, cx);
            }));

        let corrections_count = self.settings.corrections.len();
        let corrections_detail = if corrections_count == 0 {
            "None taught yet. Run draftctl corrections add \"git hub\" \"GitHub\" in a terminal."
                .to_owned()
        } else {
            format!(
                "{} taught. Manage them with draftctl corrections list.",
                if corrections_count == 1 {
                    "1 correction".to_owned()
                } else {
                    format!("{corrections_count} corrections")
                }
            )
        };

        vec![
            setting_block(
                palette,
                "Speed and accuracy",
                "Bigger models are more accurate and want a stronger graphics card. Smaller ones are quicker on older PCs. Pick any of them: a model downloads once, the first time you choose it. English models understand English only.",
                div().flex().flex_col().gap(px(6.0)).children(choices),
            )
            .into_any_element(),
            setting_row(
                palette,
                "Model",
                &format!("{model_name} · {quantization} · local GGUF"),
                div()
                    .flex()
                    .items_center()
                    .gap(px(theme::space::MD))
                    .children(actions),
            )
            .into_any_element(),
            setting_block(
                palette,
                "Model file",
                "A local file, checked against a pinned checksum when it is installed. Draft never downloads a model while you dictate.",
                div()
                    .font_family(theme::text_font())
                    .text_size(px(theme::type_size::META))
                    .line_height(px(15.0))
                    .text_color(palette.tertiary)
                    .child(path),
            )
            .into_any_element(),
            setting_row(
                palette,
                "Backend",
                "Where the model runs.",
                div()
                    .text_size(px(theme::type_size::SMALL))
                    .text_color(palette.secondary)
                    .child(backend),
            )
            .into_any_element(),
            setting_row(
                palette,
                "Developer terms",
                "Tool names spell right: GitHub, TypeScript, VS Code. Your own corrections always win.",
                developer_terms,
            )
            .into_any_element(),
            setting_block(
                palette,
                "Taught corrections and snippets",
                &corrections_detail,
                div()
                    .font_family(theme::text_font())
                    .text_size(px(theme::type_size::META))
                    .line_height(px(15.0))
                    .text_color(palette.tertiary)
                    .child(
                        "Say a trigger phrase, get the stored text. A correction whose written side is long is a spoken snippet.",
                    ),
            )
            .into_any_element(),
        ]
    }

    fn appearance_rows(
        &mut self,
        palette: &theme::Palette,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let app = cx.entity().downgrade();
        let options = div()
            .flex()
            .items_center()
            .gap(px(2.0))
            .p(px(2.0))
            .rounded_md()
            .bg(palette.raised)
            .children(theme::Appearance::all().into_iter().map(|appearance| {
                let selected = self.settings.appearance == appearance.id();
                let appearance_index = appearance.index();
                let key: &'static str = match appearance_index {
                    0 => "chip:theme:system",
                    1 => "chip:theme:light",
                    _ => "chip:theme:dark",
                };
                let hover = self.motion.hover(key);
                let swatch = match appearance {
                    theme::Appearance::System => palette.accent,
                    theme::Appearance::Light => theme::white(),
                    theme::Appearance::Dark => theme::Palette::dark().canvas,
                };
                let element = div()
                    .id(("theme", appearance_index))
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .px(px(12.0))
                    .py(px(5.0))
                    .rounded_md()
                    .bg(theme::mix(
                        if selected {
                            palette.elevated
                        } else {
                            theme::transparent()
                        },
                        palette.raised_hover,
                        hover * 0.6,
                    ))
                    .text_size(px(theme::type_size::SMALL))
                    .line_height(px(theme::line::SMALL))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(if selected {
                        palette.text
                    } else {
                        palette.secondary
                    })
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.set_appearance(appearance, window, cx)
                    }))
                    .child(
                        div()
                            .w(px(9.0))
                            .h(px(9.0))
                            .rounded_full()
                            .bg(swatch)
                            .border_1()
                            .border_color(palette.hairline_strong),
                    )
                    .child(appearance.label());
                pressable(app.clone(), key, hoverable(app.clone(), key, element))
            }));

        vec![
            setting_row(
                palette,
                "Theme",
                "Follow the system, or choose light or dark.",
                options,
            )
            .into_any_element(),
        ]
    }

    fn privacy_rows(
        &mut self,
        palette: &theme::Palette,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let app = cx.entity().downgrade();
        let history_count = self
            .history
            .as_ref()
            .map(|history| history.entries().len())
            .unwrap_or(0);
        let lead = div()
            .flex()
            .flex_col()
            .gap(px(theme::space::SM))
            .py(px(theme::space::SM))
            .child(
                div()
                    .font_family(theme::text_font())
                    .text_size(px(theme::type_size::TITLE))
                    .line_height(px(theme::line::TITLE))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(palette.text)
                    .child("Your voice stays on this device."),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .w_full()
                    .pt(px(theme::space::XS))
                    .child(caption(palette, "WHAT HAPPENS TO ONE DICTATION"))
                    .child(privacy_step(
                        palette,
                        1,
                        "Capture",
                        "Only while you hold the key.",
                    ))
                    .child(privacy_step(
                        palette,
                        2,
                        "Transcribe",
                        "On this machine, never a server.",
                    ))
                    .child(privacy_step(
                        palette,
                        3,
                        "Insert",
                        "At your cursor, when Paste is on.",
                    ))
                    .child(privacy_step(
                        palette,
                        4,
                        "Discard",
                        "Audio is dropped. The text is kept.",
                    )),
            );

        let clear = self
            .text_button(&app, palette, "button:clear-history", "Clear")
            .id("clear-history")
            .on_click(cx.listener(|this, _, _, cx| this.clear_history(cx)));
        let open = self
            .text_button(&app, palette, "button:open-data", "Open")
            .id("open-data")
            .on_click(cx.listener(|this, _, _, cx| this.open_data_folder(cx)));

        // One is not "1 dictations". The count is real, so the grammar has to be
        // too.
        let history_description = if history_count == 1 {
            format!(
                "1 dictation stored in {}",
                draft_core::paths::data_dir_label()
            )
        } else {
            format!(
                "{history_count} dictations stored in {}",
                draft_core::paths::data_dir_label()
            )
        };

        vec![
            lead.into_any_element(),
            setting_row(palette, "Local history", &history_description, clear).into_any_element(),
            setting_row(
                palette,
                "Data folder",
                "Settings, models, logs, and history live here.",
                open,
            )
            .into_any_element(),
        ]
    }

    fn advanced_rows(
        &mut self,
        palette: &theme::Palette,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let app = cx.entity().downgrade();
        let load = match self.load_ms {
            Some(milliseconds) => format!("{:.1} s", milliseconds as f64 / 1000.0),
            None => "Not measured yet".to_owned(),
        };
        let open = self
            .text_button(&app, palette, "button:open-logs", "Open")
            .id("open-logs")
            .on_click(cx.listener(|this, _, _, cx| this.open_logs_folder(cx)));
        let diagnostics = self
            .text_button(&app, palette, "button:copy-diagnostics", "Copy")
            .id("copy-diagnostics")
            .on_click(cx.listener(|this, _, _, cx| this.copy_diagnostics(cx)));
        let last = match self.last.as_ref() {
            Some(result) => format!(
                "{:.0} ms · {:.1} s",
                result.engine_ms as f64, result.audio_s
            ),
            None => "No dictation".to_owned(),
        };
        let version = format!("v{}", env!("CARGO_PKG_VERSION"));
        let metrics = div()
            .flex()
            .w_full()
            .rounded_lg()
            .bg(palette.surface)
            .border_1()
            .border_color(palette.hairline)
            .child(metric(palette, "MODEL LOAD", &load))
            .child(div().w(px(1.0)).h(px(44.0)).bg(palette.hairline))
            .child(metric(palette, "LAST DICTATION", &last))
            .child(div().w(px(1.0)).h(px(44.0)).bg(palette.hairline))
            .child(metric(palette, "VERSION", &version));
        let command = div()
            .px(px(theme::space::SM))
            .py(px(theme::space::XS))
            .rounded_md()
            .bg(palette.keycap)
            .font_family(theme::text_font())
            .text_size(px(theme::type_size::META))
            .line_height(px(theme::line::META))
            .text_color(palette.secondary)
            .child("draftctl model install");

        let update_toggle = self
            .toggle(
                &app,
                palette,
                "toggle:update-auto",
                "toggle-state:update-auto",
            )
            .on_click(cx.listener(|this, _, _, cx| {
                let enabled = !this.settings.auto_update_check;
                this.set_auto_update(enabled, cx);
            }));

        // The update block says only what the last real check or download
        // did. Buttons follow the state; nothing is ever offered that the
        // client cannot actually do next.
        let update_detail = match &self.update_state {
            UpdateState::Idle => {
                if self.settings.auto_update_check {
                    "Draft checks draft.tirup.in once a day for a newer version.".to_owned()
                } else {
                    "Automatic checks are off. Check any time.".to_owned()
                }
            }
            UpdateState::Checking => "Checking draft.tirup.in for a newer version…".to_owned(),
            UpdateState::Latest => {
                format!("Draft {} is the latest version.", env!("CARGO_PKG_VERSION"))
            }
            UpdateState::Available(info) => format!("Draft {} is available.", info.version),
            UpdateState::Downloading { .. } => {
                "Downloading the installer. It is verified before it can run.".to_owned()
            }
            UpdateState::Downloaded(_) => {
                "Downloaded and verified. Installing restarts Draft.".to_owned()
            }
            UpdateState::Failed(message) => {
                format!("Last update attempt failed: {}", preview(message))
            }
        };

        let mut update_body = div().flex().flex_col().gap(px(theme::space::SM));
        if let UpdateState::Downloading { done, total } = &self.update_state {
            let fraction = if *total > 0 {
                *done as f32 / *total as f32
            } else {
                0.0
            };
            update_body = update_body
                .child(
                    div()
                        .w(px(300.0))
                        .h(px(6.0))
                        .rounded_full()
                        .bg(palette.track)
                        .child(
                            div()
                                .h_full()
                                .w(px(300.0 * fraction))
                                .rounded_full()
                                .bg(palette.accent),
                        ),
                )
                .child(div().text_color(palette.tertiary).child(format!(
                    "{} of {} MB",
                    done / 1_000_000,
                    total / 1_000_000
                )));
        }
        // The primary update action is an accent pill, not a quiet text
        // button: it is the one thing in this pane that changes the app.
        // Skip stays a text button — declining should be the quiet path.
        let accent_pill = |label: String| {
            div()
                .px(px(12.0))
                .py(px(5.0))
                .rounded_full()
                .bg(palette.accent_soft)
                .text_size(px(theme::type_size::SMALL))
                .line_height(px(theme::line::SMALL))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(palette.accent_text)
                .cursor_pointer()
                .hover(|style| style.text_color(palette.text))
                .child(label)
        };
        let mut update_buttons = div().flex().items_center().gap(px(theme::space::SM));
        match &self.update_state {
            UpdateState::Available(info) => {
                let version = info.version.clone();
                update_buttons = update_buttons
                    .child(
                        accent_pill(format!("Download {version}"))
                            .id("update-download")
                            .on_click(cx.listener(|this, _, _, cx| this.start_update_download(cx))),
                    )
                    .child(
                        self.text_button(&app, palette, "button:update-skip", "Skip this version")
                            .id("update-skip")
                            .on_click(cx.listener(|this, _, _, cx| this.skip_update(cx))),
                    );
            }
            UpdateState::Downloaded(_) => {
                update_buttons = update_buttons.child(
                    accent_pill("Install and restart".to_owned())
                        .id("update-install")
                        .on_click(cx.listener(|this, _, _, cx| this.install_update(cx))),
                );
            }
            UpdateState::Checking | UpdateState::Downloading { .. } => {}
            UpdateState::Idle | UpdateState::Latest | UpdateState::Failed(_) => {
                update_buttons = update_buttons.child(
                    accent_pill("Check now".to_owned())
                        .id("update-check")
                        .on_click(cx.listener(|this, _, _, cx| this.start_update_check(true, cx))),
                );
            }
        }
        update_body = update_body.child(update_buttons);

        vec![
            metrics.into_any_element(),
            setting_block(palette, "Updates", &update_detail, update_body).into_any_element(),
            setting_row(
                palette,
                "Automatic update check",
                "Once a day from draft.tirup.in. Sends nothing; the manual check above always works.",
                update_toggle,
            )
            .into_any_element(),
            setting_row(palette, "Logs", "Diagnostics from the last sessions.", open)
                .into_any_element(),
            setting_row(
                palette,
                "Diagnostics",
                "Copy your PC details and recent log lines for a bug report. No audio or text.",
                diagnostics,
            )
            .into_any_element(),
            setting_block(
                palette,
                "Command line",
                "Install or verify the model from a terminal.",
                command,
            )
            .into_any_element(),
        ]
    }

    fn credits_rows(
        &mut self,
        palette: &theme::Palette,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let app = cx.entity().downgrade();
        let version = env!("CARGO_PKG_VERSION");
        let github = self
            .text_button(&app, palette, "button:github", "GitHub")
            .id("open-github")
            .on_click(cx.listener(|_, _, _, cx| cx.open_url(GITHUB_URL)));
        let x = self
            .text_button(&app, palette, "button:x", "X")
            .id("open-x")
            .on_click(cx.listener(|_, _, _, cx| cx.open_url(X_URL)));
        let about = div()
            .flex()
            .items_center()
            .gap(px(theme::space::SM))
            .w_full()
            .py(px(theme::space::SM))
            .child(brand_mark(palette, 32.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .font_family(theme::text_font())
                            .text_size(px(theme::type_size::TITLE))
                            .line_height(px(theme::line::TITLE))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(palette.text)
                            .child(format!("Draft {version}")),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(4.0))
                            .text_size(px(theme::type_size::META))
                            .line_height(px(theme::line::META))
                            .text_color(palette.tertiary)
                            .child("Designed and built by")
                            .child(
                                div()
                                    .id("open-author")
                                    .text_color(palette.secondary)
                                    .cursor_pointer()
                                    .hover(|style| style.text_color(palette.text))
                                    .on_click(cx.listener(|_, _, _, cx| cx.open_url(AUTHOR_URL)))
                                    .child("Tirup Mehta"),
                            ),
                    ),
            )
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .child(github)
                    .child(x),
            );
        let built_with = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .w_full()
            .py(px(theme::space::SM))
            .child(caption(palette, "BUILT WITH"))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .p(px(theme::space::SM))
                    .rounded_lg()
                    .bg(palette.surface)
                    .child(credit_line(palette, "Interface", "GPUI · Zed Industries").py(px(5.0)))
                    .child(div().h(px(1.0)).bg(palette.hairline))
                    .child(credit_line(palette, "Inference", "transcribe.cpp").py(px(5.0)))
                    .child(div().h(px(1.0)).bg(palette.hairline))
                    .child(
                        credit_line(palette, "Type", "Instrument Sans · Instrument Serif")
                            .py(px(5.0)),
                    )
                    .child(div().h(px(1.0)).bg(palette.hairline))
                    .child(credit_line(palette, "Model", "Whisper large-v3-turbo").py(px(5.0))),
            );
        let licenses = self
            .text_button(&app, palette, "button:licenses", "Open licenses")
            .id("open-licenses")
            .on_click(cx.listener(|this, _, _, cx| this.open_licenses(cx)));
        let license = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .w_full()
            .py(px(theme::space::SM))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .w_full()
                    .child(caption(palette, "LICENSE"))
                    .child(licenses),
            )
            .child(
                div()
                    .text_size(px(theme::type_size::SMALL))
                    .line_height(px(18.0))
                    .text_color(palette.secondary)
                    .child("Draft is MIT-licensed. The parts it bundles keep their own terms."),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .pt(px(2.0))
                    .child(credit_line(palette, "Fonts", "SIL Open Font License 1.1").py(px(4.0)))
                    .child(div().h(px(1.0)).bg(palette.hairline))
                    .child(credit_line(palette, "Model", "Whisper large-v3-turbo").py(px(4.0))),
            );

        vec![
            about.into_any_element(),
            built_with.into_any_element(),
            license.into_any_element(),
        ]
    }

    fn open_licenses(&mut self, cx: &mut Context<Self>) {
        let Some(dir) = licenses_dir() else {
            self.notice = Some("The full license texts are in the repository.".to_owned());
            cx.notify();
            return;
        };
        if dir.is_dir() {
            open_in_file_manager(&dir);
            self.notice = Some("Opened the license folder.".to_owned());
        } else {
            self.notice = Some(
                "The full license texts ship with the installer and live in the repository."
                    .to_owned(),
            );
        }
        cx.notify();
    }
}

impl Render for DraftApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette_for(window);
        self.palette = palette;
        let view = self.view;
        let root = div()
            .id("draft-root")
            .size_full()
            .bg(palette.canvas)
            .text_color(palette.text)
            .font_family(theme::text_font());

        match view {
            View::Dictate => root.child(self.dictate_view(&palette, cx)),
            View::Settings => root.child(self.settings_view(&palette, cx)),
            View::History => root.child(self.history_view(&palette, cx)),
        }
    }
}

fn credit_line(palette: &theme::Palette, label: &str, value: &str) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(theme::space::LG))
        .w_full()
        .child(
            div()
                .text_size(px(theme::type_size::META))
                .line_height(px(theme::line::META))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(palette.tertiary)
                .child(label.to_owned()),
        )
        .child(
            div()
                .text_size(px(theme::type_size::SMALL))
                .line_height(px(theme::line::SMALL))
                .text_color(palette.secondary)
                .child(value.to_owned()),
        )
}

fn headline(text: &str, color: Rgba) -> Div {
    div()
        .font_family(theme::display_font())
        .text_size(px(theme::type_size::DISPLAY))
        .line_height(px(theme::line::DISPLAY))
        .text_color(color)
        .child(text.to_owned())
}

/// The physical key under the hero line. The label is set in the interface face; the cap and its shade make it read as hardware, not a button.
fn keycap(palette: &theme::Palette, label: &str) -> Div {
    div()
        .flex()
        .flex_col()
        .child(
            div()
                .h(px(56.0))
                .px(px(18.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded_lg()
                .bg(palette.raised)
                .border_1()
                .border_color(palette.hairline_strong)
                .font_family(theme::text_font())
                .text_size(px(theme::type_size::KEYCAP))
                .line_height(px(theme::line::KEYCAP))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(palette.text)
                .child(label.to_owned()),
        )
        .child(div().w_full().h(px(3.0)).rounded_full().bg(palette.shade))
}

fn secondary(palette: &theme::Palette, text: &str) -> Div {
    div()
        .text_size(px(theme::type_size::BODY))
        .line_height(px(theme::line::BODY))
        .text_color(palette.secondary)
        .child(text.to_owned())
}

/// The small all-caps label above a group of rows or points.
fn caption(palette: &theme::Palette, text: &str) -> Div {
    div()
        .text_size(px(theme::type_size::META))
        .line_height(px(theme::line::META))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(palette.tertiary)
        .child(text.to_owned())
}

/// One numbered step in the life of a dictation. The number and the label sit
/// in fixed columns so every description starts on the same line.
fn privacy_step(palette: &theme::Palette, number: usize, label: &str, text: &str) -> Div {
    div()
        .flex()
        .items_start()
        .gap(px(theme::space::SM))
        .w_full()
        .child(
            div()
                .w(px(16.0))
                .flex_shrink_0()
                .font_family(theme::text_font())
                .text_size(px(11.0))
                .line_height(px(theme::line::SMALL))
                .text_color(palette.tertiary)
                .child(format!("{number:02}")),
        )
        .child(
            div()
                .w(px(74.0))
                .flex_shrink_0()
                .text_size(px(theme::type_size::SMALL))
                .line_height(px(theme::line::SMALL))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(palette.text)
                .child(label.to_owned()),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(theme::type_size::SMALL))
                .line_height(px(theme::line::SMALL))
                .text_color(palette.secondary)
                .child(text.to_owned()),
        )
}

/// Ease a control's hover state instead of switching it instantly.
fn hoverable(
    app: WeakEntity<DraftApp>,
    key: impl Into<String>,
    element: Stateful<Div>,
) -> Stateful<Div> {
    let key: String = key.into();
    element.on_hover(move |hovered, _, cx| {
        let _ = app.update(cx, |this, cx| {
            this.motion
                .set_hover(&key, if *hovered { 1.0 } else { 0.0 });
            cx.notify();
        });
    })
}

/// Give a control a press state, so a click is felt as well as seen.
fn pressable(
    app: WeakEntity<DraftApp>,
    key: impl Into<String>,
    element: Stateful<Div>,
) -> Stateful<Div> {
    let key: String = key.into();
    let (down, up, up_out) = (app.clone(), app.clone(), app);
    let (down_key, up_key, out_key) = (key.clone(), key.clone(), key);
    element
        .on_mouse_down(gpui::MouseButton::Left, move |_, _, cx| {
            let _ = down.update(cx, |this, cx| {
                this.motion.set_press(&down_key, 1.0);
                cx.notify();
            });
        })
        .on_mouse_up(gpui::MouseButton::Left, move |_, _, cx| {
            let _ = up.update(cx, |this, cx| {
                this.motion.set_press(&up_key, 0.0);
                cx.notify();
            });
        })
        .on_mouse_up_out(gpui::MouseButton::Left, move |_, _, cx| {
            let _ = up_out.update(cx, |this, cx| {
                this.motion.set_press(&out_key, 0.0);
                cx.notify();
            });
        })
}

/// The Draft mark: three rising signal bars and the half-disc D. It is drawn
/// from primitives in the theme's text color, so it stays monochrome like the
/// source mark on both backgrounds. Amber is reserved for live state.
fn brand_mark(palette: &theme::Palette, size: f32) -> Div {
    // Proportions taken from the source mark: bar width 0.115H, bar gap
    // 0.094H, a 0.115H gap before the half-disc, and a D that is 0.51H wide.
    let bar = (size * 0.115).max(2.0);
    let gap = (size * 0.094).max(1.0);
    let spacer = (size * 0.115).max(1.0);
    let heights = [0.292, 0.521, 1.0];
    div()
        .flex()
        .items_center()
        .h(px(size))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(gap))
                .children(heights.into_iter().map(|factor| {
                    div()
                        .flex_shrink_0()
                        .w(px(bar))
                        .h(px(size * factor))
                        .rounded_full()
                        .bg(palette.text)
                })),
        )
        .child(div().w(px(spacer)))
        .child(
            div()
                .w(px(size * 0.51))
                .h(px(size))
                .overflow_hidden()
                .flex()
                .justify_end()
                .child(
                    div()
                        .flex_shrink_0()
                        .w(px(size))
                        .h(px(size))
                        .rounded_full()
                        .bg(palette.text),
                ),
        )
}

/// The installed license folder.
///
/// Windows and a loose macOS binary keep `licenses` beside the executable. A
/// `.app` keeps it in `Contents/Resources`, the only place codesign seals;
/// extra files under `Contents/MacOS` make signature verification fail.
fn licenses_dir() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let parent = exe.parent()?;
    let beside = parent.join("licenses");
    if beside.is_dir() {
        return Some(beside);
    }
    #[cfg(target_os = "macos")]
    {
        let resources = parent.parent()?.join("Resources").join("licenses");
        if resources.is_dir() {
            return Some(resources);
        }
    }
    Some(beside)
}

/// The three break styles as a person would describe them. The stored names
/// (`conservative`, `balanced`, `aggressive`) are an implementation detail.
fn style_label(style: ParagraphStyle) -> &'static str {
    match style {
        ParagraphStyle::Conservative => "Fewer breaks",
        ParagraphStyle::Balanced => "Balanced",
        ParagraphStyle::Aggressive => "More breaks",
    }
}

/// The command reference: the phrases the app listens for, and what each does.
/// The wording mirrors `draft_core::format::command_for`; this pane is a
/// reference for the person, not a second source of truth.
fn command_reference(palette: &theme::Palette) -> Div {
    phrase_reference(
        palette,
        &[
            ("new paragraph", "Start a new paragraph"),
            ("new line", "Start a new line"),
            ("scratch that", "Delete the last sentence"),
        ],
    )
}

/// The list cues, shown only inside the Lists block. These words are inert
/// until lists are on, which is why they live here rather than in the general
/// command reference.
fn list_reference(palette: &theme::Palette) -> Div {
    phrase_reference(
        palette,
        &[
            ("make a list", "Start a bulleted list"),
            ("make a numbered list", "Start a numbered list"),
            ("next item", "Start the next item"),
            ("end list", "Return to prose"),
        ],
    )
}

fn phrase_reference(palette: &theme::Palette, rows: &[(&'static str, &'static str)]) -> Div {
    let mut list = div().flex().flex_col().gap(px(6.0)).w_full();
    for (phrase, meaning) in rows {
        list = list.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(theme::space::MD))
                .child(
                    div()
                        .font_family(theme::text_font())
                        .text_size(px(theme::type_size::META))
                        .line_height(px(theme::line::META))
                        .text_color(palette.text)
                        .child(*phrase),
                )
                .child(
                    div()
                        .text_size(px(theme::type_size::SMALL))
                        .line_height(px(theme::line::SMALL))
                        .text_color(palette.tertiary)
                        .child(*meaning),
                ),
        );
    }
    list
}

/// A label and its explanation, with the control on the right.
/// What a History button means. Destructive buttons turn red on hover; an armed
/// one is already red and waits for the confirming click.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ButtonTone {
    Plain,
    Destructive,
    Armed,
}

/// Everything a model row needs to draw itself.
struct ModelRowState {
    selected: bool,
    installed: bool,
    recommended: bool,
    hover: f32,
    press: f32,
}

/// How a screen arrives: it fades in and rises a few pixels, once, when you
/// switch view or section. GPUI only asks for frames while the animation plays,
/// so an idle window still costs nothing. A new `serial` restarts it. When the
/// system asks for reduced motion the element is returned untouched.
fn entrance<E>(animate: bool, serial: u64, id: &'static str, element: E) -> AnyElement
where
    E: IntoElement + Styled + 'static,
{
    if !animate {
        return element.into_any_element();
    }
    element
        .with_animation(
            (id, serial as usize),
            Animation::new(Duration::from_millis(220)).with_easing(gpui::ease_out_quint()),
            |element, progress| element.opacity(progress).mt(px((1.0 - progress) * 10.0)),
        )
        .into_any_element()
}

/// The model Draft would pick for this PC, measured once in the background so
/// the picker can say so without probing hardware while it draws.
static RECOMMENDED_MODEL: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();

/// One choice on the speed/accuracy ladder: what it is, who it suits, how big
/// it is, and whether it is already on this PC. `hover` and `press` come from
/// the motion store so the row eases like every other control.
fn model_option(
    palette: &theme::Palette,
    index: usize,
    spec: &'static draft_core::models::ModelSpec,
    state: ModelRowState,
) -> Stateful<Div> {
    let ModelRowState {
        selected,
        installed,
        recommended,
        hover,
        press,
    } = state;
    let profile = draft_core::models::profile(spec);
    let pill = |text: &'static str, color: Rgba, background: Rgba| {
        div()
            .px(px(7.0))
            .py(px(1.0))
            .rounded_full()
            .bg(background)
            .text_size(px(theme::type_size::META))
            .line_height(px(theme::line::META))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(color)
            .child(text)
    };
    let mut title = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(theme::space::SM))
        .child(
            div()
                .text_size(px(theme::type_size::BODY))
                .line_height(px(theme::line::BODY))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(palette.text)
                .child(profile.label),
        );
    if recommended {
        title = title.child(pill(
            "Recommended for this PC",
            palette.accent_text,
            palette.accent_soft,
        ));
    }
    if profile.english_only {
        title = title.child(pill("English only", palette.secondary, palette.raised));
    }
    let (status, status_color) = if selected {
        ("In use", palette.accent_text)
    } else if installed {
        ("On this PC", palette.tertiary)
    } else {
        ("Downloads once", palette.tertiary)
    };
    let dot = div()
        .mt(px(5.0))
        .w(px(10.0))
        .h(px(10.0))
        .flex_shrink_0()
        .rounded_full()
        .border_1()
        .border_color(if selected {
            palette.accent
        } else {
            theme::mix(palette.tertiary, palette.secondary, hover)
        })
        .bg(if selected {
            palette.accent
        } else {
            theme::transparent()
        });
    let background = if selected {
        palette.accent_soft
    } else {
        theme::mix(theme::transparent(), palette.raised_hover, hover)
    };
    let background = theme::mix(background, palette.canvas, press * 0.3);
    div()
        .id(("model-option", index))
        .flex()
        .items_start()
        .gap(px(theme::space::MD))
        .px(px(12.0))
        .py(px(10.0))
        .rounded_lg()
        .bg(background)
        .cursor_pointer()
        .child(dot)
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(0.0))
                .gap(px(2.0))
                .child(title)
                .child(
                    div()
                        .text_size(px(theme::type_size::SMALL))
                        .line_height(px(theme::line::SMALL))
                        .text_color(palette.secondary)
                        .child(profile.summary),
                )
                .child(
                    div()
                        .font_family(theme::text_font())
                        .text_size(px(theme::type_size::META))
                        .line_height(px(theme::line::META))
                        .text_color(palette.tertiary)
                        .child(format!("{} · {}", spec.name, spec.quantization)),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .items_end()
                .flex_shrink_0()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(px(theme::type_size::SMALL))
                        .line_height(px(theme::line::SMALL))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(palette.text)
                        .child(model_size_label(spec.size)),
                )
                .child(
                    div()
                        .text_size(px(theme::type_size::META))
                        .line_height(px(theme::line::META))
                        .text_color(status_color)
                        .child(status),
                ),
        )
}

fn setting_row(
    palette: &theme::Palette,
    title: &str,
    description: &str,
    control: impl IntoElement,
) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(theme::space::LG))
        .py(px(theme::space::MD))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .flex_1()
                .min_w(px(0.0))
                .child(
                    div()
                        .text_size(px(theme::type_size::BODY))
                        .line_height(px(theme::line::BODY))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(palette.text)
                        .child(title.to_owned()),
                )
                .child(
                    div()
                        .text_size(px(theme::type_size::SMALL))
                        .line_height(px(theme::line::SMALL))
                        .text_color(palette.tertiary)
                        .child(description.to_owned()),
                ),
        )
        .child(div().flex_shrink_0().child(control))
}

/// A label, its explanation, and content that needs the full width.
fn setting_block(
    palette: &theme::Palette,
    title: &str,
    description: &str,
    content: impl IntoElement,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(theme::space::SM))
        .py(px(theme::space::MD))
        .child(
            div()
                .text_size(px(theme::type_size::BODY))
                .line_height(px(theme::line::BODY))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(palette.text)
                .child(title.to_owned()),
        )
        .child(
            div()
                .text_size(px(theme::type_size::SMALL))
                .line_height(px(theme::line::SMALL))
                .text_color(palette.tertiary)
                .child(description.to_owned()),
        )
        .child(content)
}

/// A block whose switch sits on the header line, with content underneath.
/// Used where the switch governs the block rather than a single value.
fn setting_block_with_control(
    palette: &theme::Palette,
    title: &str,
    description: &str,
    control: impl IntoElement,
    content: impl IntoElement,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(theme::space::SM))
        .py(px(theme::space::MD))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(theme::space::LG))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .flex_1()
                        .min_w(px(0.0))
                        .child(
                            div()
                                .text_size(px(theme::type_size::BODY))
                                .line_height(px(theme::line::BODY))
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(palette.text)
                                .child(title.to_owned()),
                        )
                        .child(
                            div()
                                .text_size(px(theme::type_size::SMALL))
                                .line_height(px(theme::line::SMALL))
                                .text_color(palette.tertiary)
                                .child(description.to_owned()),
                        ),
                )
                .child(div().flex_shrink_0().child(control)),
        )
        .child(content)
}

/// One reading in a metric strip. The label is quiet; the number is not.
fn metric(palette: &theme::Palette, label: &str, value: &str) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(3.0))
        .flex_1()
        .min_w(px(0.0))
        .px(px(theme::space::MD))
        .py(px(10.0))
        .child(
            div()
                .text_size(px(theme::type_size::META))
                .line_height(px(theme::line::META))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(palette.tertiary)
                .child(label.to_owned()),
        )
        .child(
            div()
                .font_family(theme::text_font())
                .text_size(px(theme::type_size::BODY))
                .line_height(px(theme::line::BODY))
                .text_color(palette.text)
                .child(value.to_owned()),
        )
}

/// Open a path in the platform file manager without flashing a console.
fn open_in_file_manager(path: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let _ = std::process::Command::new("explorer")
            .arg(path)
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(path).spawn();
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(path).spawn();
    }
}

fn microphone_display(name: &str) -> String {
    // Windows friendly names occasionally carry a space before the closing
    // parenthesis, e.g. "Headset (Rockerz 425 )". Keep the stored name exact for
    // device matching and clean only what the person sees.
    name.replace(" )", ")")
}

fn engine_label(backend: Option<&str>, device: Option<&str>) -> String {
    let Some(backend) = backend else {
        return "Preparing".to_owned();
    };
    let family = backend.trim_end_matches(|ch: char| ch.is_ascii_digit());
    if family.is_empty() {
        return device.unwrap_or(backend).to_owned();
    }
    if family.eq_ignore_ascii_case("cpu") {
        return "CPU".to_owned();
    }
    match device {
        Some(device) if device.starts_with(family) => {
            let index = device[family.len()..].trim();
            if index.is_empty() {
                format!("{family} · GPU")
            } else {
                format!("{family} · GPU {index}")
            }
        }
        Some(device) => format!("{family} · {device}"),
        None => family.to_owned(),
    }
}

/// A size in decimal units, rounded to the nearest whole megabyte so the
/// number matches what the website and README say (85 MB, not 84 MB).
fn model_size_label(bytes: u64) -> String {
    if bytes >= 1_000_000_000 {
        format!("{:.1} GB", bytes as f64 / 1e9)
    } else {
        format!("{} MB", (bytes as f64 / 1e6).round() as u64)
    }
}

fn model_label(path: &Path) -> String {
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("Local model");
    let lower = stem.to_ascii_lowercase();
    if lower.contains("large-v3-turbo") {
        "Whisper large-v3-turbo".to_owned()
    } else if lower.contains("large-v3") {
        "Whisper large-v3".to_owned()
    } else if lower.contains("whisper-small") {
        "Whisper small".to_owned()
    } else if lower.contains("whisper-base") {
        "Whisper base".to_owned()
    } else {
        stem.to_owned()
    }
}

fn model_quantization(path: &Path) -> String {
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("");
    stem.rsplit_once('-')
        .map(|(_, quantization)| quantization.to_ascii_uppercase())
        .filter(|quantization| !quantization.is_empty())
        .unwrap_or_else(|| "GGUF".to_owned())
}

fn elapsed_label(start: Instant) -> String {
    let total = start.elapsed().as_secs_f32();
    format!("{}:{:04.1}", (total / 60.0) as u64, total % 60.0)
}

/// One line of transcript for the result strip. The full text lives in the
/// history; this is the confirmation that it arrived.
/// How many saved dictations the History view lists. The store keeps more.
const HISTORY_VISIBLE: usize = 50;

/// "just now", "5 min ago", "3 h ago", "2 d ago", from real timestamps.
fn relative_time(created_at_ms: i64, now_ms: i64) -> String {
    let seconds = (now_ms.saturating_sub(created_at_ms) / 1000).max(0);
    match seconds {
        0..=44 => "just now".to_owned(),
        45..=3_599 => format!("{} min ago", (seconds + 30) / 60),
        3_600..=86_399 => format!("{} h ago", seconds / 3_600),
        _ => format!("{} d ago", seconds / 86_400),
    }
}

fn preview_line(text: &str) -> String {
    clipped_line(text, 64)
}

/// One line of text, whitespace collapsed, ended with an ellipsis when it is
/// longer than `max` characters.
fn clipped_line(text: &str, max: usize) -> String {
    let normalized = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = normalized.chars();
    let head: String = chars.by_ref().take(max).collect();
    if chars.next().is_some() {
        format!("{}…", head.trim_end())
    } else {
        head
    }
}

fn preview(text: &str) -> String {
    let mut chars = text.chars();
    let head: String = chars.by_ref().take(140).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

/// The newest words of a rolling preview, so the live view keeps up as the
/// speaker continues instead of showing the start of the window.
fn partial_preview(text: &str) -> String {
    let chars = text.chars().collect::<Vec<_>>();
    if chars.len() <= 200 {
        text.to_owned()
    } else {
        format!("…{}", chars[chars.len() - 200..].iter().collect::<String>())
    }
}

#[cfg(test)]
mod tests {
    use super::relative_time;

    #[test]
    fn relative_time_reads_naturally() {
        let now = 10_000_000_000;
        assert_eq!(relative_time(now, now), "just now");
        assert_eq!(relative_time(now - 44_000, now), "just now");
        assert_eq!(relative_time(now - 60_000, now), "1 min ago");
        assert_eq!(relative_time(now - 5 * 60_000, now), "5 min ago");
        assert_eq!(relative_time(now - 3_600_000, now), "1 h ago");
        assert_eq!(relative_time(now - 2 * 86_400_000, now), "2 d ago");
    }

    #[test]
    fn model_sizes_round_to_the_nearest_megabyte() {
        use draft_core::models::{
            WHISPER_BASE_Q8_0, WHISPER_LARGE_V3_TURBO_F16, WHISPER_LARGE_V3_TURBO_Q5_K_M,
            WHISPER_SMALL_Q8_0,
        };
        assert_eq!(super::model_size_label(WHISPER_BASE_Q8_0.size), "85 MB");
        assert_eq!(super::model_size_label(WHISPER_SMALL_Q8_0.size), "270 MB");
        assert_eq!(
            super::model_size_label(WHISPER_LARGE_V3_TURBO_Q5_K_M.size),
            "620 MB"
        );
        assert_eq!(
            super::model_size_label(WHISPER_LARGE_V3_TURBO_F16.size),
            "1.6 GB"
        );
    }

    #[test]
    fn clipped_line_ends_with_an_ellipsis_only_when_it_cuts() {
        assert_eq!(super::clipped_line("short  text", 27), "short text");
        assert_eq!(super::clipped_line("one two three four", 7), "one two…");
        assert_eq!(super::clipped_line("héllo wörld", 5), "héllo…");
    }

    #[test]
    fn relative_time_never_goes_negative() {
        // A clock that moved backwards must not print a negative age.
        assert_eq!(relative_time(2_000, 1_000), "just now");
    }
}
