# Roadmap

The authoritative build order. Each milestone ends with something a user can
run, not a folder of abstractions. Desktop first, then mobile over the same
core.

## Current state (2026-12-13)

Windows x64 is the supported release. The hold-to-talk loop, tray, click-through
HUD, persisted shortcut/microphone/model settings, microphone level check and
device fallback, the pinned resumable model installer, deterministic formatting
(adaptive paragraphs plus spoken commands), and the release Vulkan benchmark are
working. An Apple Silicon macOS preview builds, links Metal, bundles `Draft.app`,
ad-hoc signs it, and ships as a DMG; it has not been run on a physical Mac. The
open release gates are real-speech WER parity, a repeatable end-to-end paste run,
installer and signed updates, and macOS runtime verification. Measured latency
lives in [`PERFORMANCE.md`](PERFORMANCE.md).

Runtime data lives in `%LOCALAPPDATA%\Draft4` so the shipping v3.5 app's
`%LOCALAPPDATA%\Draft` folder is never read or overwritten.

## M0 - Scaffold and proof

- [x] Initialize repo, MIT license, `.gitignore`, CI.
- [x] Write the product spec and architecture.
- [x] Split the platform-neutral core from the CLI.
- [x] Install Rust, VS Build Tools, and the Windows SDK.
- [x] Install the Vulkan SDK.
- [x] Set `GPUI_FXC_PATH` to the Windows SDK shader compiler.
- [x] Open a GPUI window with the Draft theme.
- [x] Add a tray icon with Show, Hide, Paste last, and Quit; closing the window
      hides it to the tray.
- [x] Register a low-level keyboard hook and log a Right Ctrl hold. Six bindings
      ship: Right Ctrl, Right Alt, F8, F9, Pause, and Scroll Lock.
- [x] `cargo fmt --check`, `cargo clippy -D warnings`, and
      `cargo test --workspace` run in CI.

## M1 - Dictation MVP

- [x] Capture the Draft v3.5 speed baseline on the reference RTX 4060, using
      the same clips and the same `large-v3-turbo` model.
- [x] Engine bake-off: `transcribe.cpp` Vulkan selected. Warm `large-v3-turbo`
      F16 is 2.5-4.2x faster than v3.5; CUDA was not pursued, and the
      CTranslate2 shim stays a fallback only if the WER gate fails.
- [x] `bench/baseline.json` records the v3.5 baseline.
- [x] `draftctl bench --json` and the 10% p95 gate. Release F16 p95 is
      239-1,186 ms on the 3-60 second clips, clearing the 1.10x ceiling.
- [x] `cpal` capture at the device rate, downmix to mono, resample to 16 kHz,
      and persist the selected device.
- [x] Shortcut state machine: hold, 300 ms short-tap discard, and Escape cancel.
- [x] Load a local GGUF model through `transcribe-cpp` and keep it warm.
- [x] Whole-clip transcription and paste with clipboard restoration.
- [x] Paste Last from the tray.
- [ ] Direct-typing fallback for applications that block the paste chord.
- [x] Engine fixture: the original 11-second JFK WAV transcribes exactly.
- [ ] End-to-end paste into Notepad, VS Code, and a browser, three times each,
      with the previous clipboard intact.
- [x] **Latency acceptance:** final p95 is no worse than v3.5; target 20% faster
      is met by a wide margin.
- [ ] **Accuracy acceptance:** real-speech WER is within 0.5 percentage points of
      v3.5. This is the remaining release gate.

## M2 - Models and streaming

- [ ] Model catalog with Parakeet Unified English and Whisper large-v3-turbo.
- [x] Pinned Whisper artifacts (length and SHA-256), resumable download with
      progress, verification, atomic install, status, verify, and remove. F16 is
      the default; Q8_0 is the smaller catalog entry.
- [ ] Parakeet Unified English entry in the same catalog.
- [x] A seven-step speed/accuracy ladder with plain names in the picker: Large Turbo
      (F16, Q8, Q5), Small and Small English, Base and Base English. The two
      English-only entries were verified on the JFK clip on Vulkan and CPU
      (`DRAFT_TEST_MODEL=<gguf> cargo test --workspace model_transcribes -- --ignored`).
- [x] Streaming session with partial text; final whole-clip fallback. The
      Windows shell re-transcribes the last ~12 s on the warm model while the key
      is held; previews are display-only and the final pass still uses the whole
      clip.
- [x] HUD: click-through, always-on-top listening and transcribing states.
- [x] HUD waveform and partial text.
- [ ] Two-pass mode: Parakeet preview, Whisper final.
- [x] F16 is the shipping artifact for exact float16 parity with v3.5; Q8_0
      stays a smaller catalog option. Real-speech WER within 0.5 pp of v3.5 is
      still unmeasured.
- [ ] Prove the preview model does not regress final p95 by more than 2%.

## M3 - Settings, history, corrections

- [x] Settings window card and `settings.json` with atomic writes.
- [x] Persist the shortcut, microphone, and model path; restore them at launch.
- [x] Microphone picker, four-second live level check, and device fallback.
- [ ] Shortcut capture UI for arbitrary keys and chords. Six presets ship now.
- [ ] Hold/toggle modes, double-tap lock, and a toggle shortcut.
- [ ] History with retention, search, copy, delete, clear.
- [x] History store: text and duration only, 30-day default window, 2,000
      entries, 8 MB cap, case-insensitive search, delete, clear, and a
      quarantine for a malformed file. Exposed through `draftctl history`.
- [x] Record finished dictations into history from the app thread; a failed
      write never blocks dictation.
- [x] History tab: newest 50 dictations with age and spoken length, copy, delete,
      two-click delete all, and an honest retention line. Text and duration only.
- [ ] History search box and retention controls in the app (search works in
      `draftctl history`; the app has no text-input widget yet).
- [x] Corrections and taught words (4.0.0): `draftctl corrections|vocabulary`,
      Developer terms preset, applied after formatting. Hotwords beyond the
      vocabulary bias still open.
- [ ] Read-only vocabulary/corrections list in Settings (manage stays CLI).
- [x] Launch at login on Windows: a per-user Run entry starts Draft silently in
      the tray, with a Settings > Startup toggle.
- [x] Optional light/dark theme with a system-following mode.
- [x] Deterministic formatting: paragraph breaks only at sentence ends where the
      pause clears the speaker's own learned median (with a floor, a
      never-before-a-continuation rule, and a relief rule for long monotone
      stretches). The word-preservation invariant is unit-tested.
- [x] Learned pause profile (`rhythm.json`): median and p90 gap folded in with a
      25% moving average, saved atomically, and shown honestly in Settings.
- [x] Voice commands as isolated utterances: `new paragraph`, `new line`, and
      `scratch that`. English-only, gated on the detected language.
- [x] Settings > Formatting: paragraphs, break style, spoken commands, the
      learned pause readout, and a command reference.
- [ ] Optional sounds.

## M4 - Distribution

- [x] Per-user installer with Start Menu / Applications entry and clean uninstall.
      Windows ships an Inno Setup wizard under `%LOCALAPPDATA%\Programs\Draft`;
      it is unsigned for now.
- [x] In-app updates (4.1.0): `version.json` check (site, GitHub fallback),
      verified download, silent install, restart. Unsigned until SignPath
      approval; rollback is reinstalling the previous installer.
- [ ] Clean-VM install -> update -> uninstall test.
- [ ] Code signing: application packet complete in
      [`CODE_SIGNING.md`](CODE_SIGNING.md); submission needs Tirup's GitHub
      login. Workflow wiring already merged in `release-windows.yml`.
- [ ] winget manifest (`TirupMehta.Draft`) in microsoft/winget-pkgs.
- [x] Dependabot (cargo/npm/actions, weekly) and a CI check that the root
      `version.json` matches the Cargo version.

## M5 - Modes and commands

- [ ] Foreground application detection on every desktop OS.
- [ ] Per-app modes with corrections and transformations.
- [x] Voice commands: `new paragraph`, `new line`, `scratch that`. Each must be
      its own utterance with real silence on both sides.
- [ ] More voice commands: send, select all, press enter.
- [x] Opt-in lists (0.3.1): numbered and bulleted runs, plus `make a list`.
- [x] ~~Optional local/OpenAI-compatible rewrite.~~ **Rejected.** A rewrite can
      change a word the speaker said; formatting must never do that.

## M6 - Desktop everywhere

- [x] macOS input layer, paste, AppKit window behaviour, LaunchAgent sign-in,
      live permission onboarding, and a `Draft.app` bundle that builds and
      ad-hoc signs on the `macos-14` runner.
- [ ] macOS runtime verification on a real Mac: event-tap suppression, TCC
      grants, HUD over full-screen Spaces, and Metal transcript parity.
- [ ] Developer ID signing and notarization (needs an Apple account and secrets).
- [ ] Linux shell (X11 + Wayland) and Vulkan inference.
- [ ] One settings schema and history store across all three.
- [ ] Platform permission and device-recovery parity.

## Post-4.1.1 queue (prioritized 2026-12-13)

P1 — users will feel these:

- [ ] TinyASR per-pack install instead of the all-languages bundle: the merged
      bundle downloads all 37 packs (~1.3 GB) up front, but each pack is only
      ~32-38 MB. Default to English/Russian/Ukrainian + tinylid + Silero VAD
      (~39 MB total) and offer the remaining packs as an explicit add-on;
      tinylid candidates already follow `installed_packs`, so this is mostly
      installer/UI selection. Queued 2027-01-01 at Tirup's request.
- [ ] Direct-typing paste fallback + UIPI notice (M1 above).
- [ ] Tap-to-talk toggle mode alongside hold (M3 above).
- [ ] Measure real-speech WER; publish the number (M1 gate above).

P2 — cheap, do opportunistically:

- [ ] History search box in the app (M3 above; needs a text-input widget).
- [ ] Read-only vocabulary/corrections list in Settings (M3 above).
- [ ] Settings keyboard navigation.
- [x] Refresh site/README screenshots after UI changes (done 2026-12-13).

## M7 - Mobile

- [ ] Stable C ABI for `draft-core`.
- [ ] iOS shell (SwiftUI) with a keyboard extension and background limits.
- [ ] Android shell (Compose) with an IME and foreground service.
- [ ] Model download and storage policy per platform.
