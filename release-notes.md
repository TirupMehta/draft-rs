## Draft 4.1.1

Two fixes worth a patch release.

- **Scrolling fixed.** In Settings and History the mouse wheel used to move the pane twice per notch — once by the platform default and once by Draft's own handler — with the smooth-scroll easing fighting on top. The wheel now moves the pane exactly once, at the calmer scaled speed, and arrow keys, Page Up/Down, Home, and End scroll the focused pane the right way round.
- **Update checks survive the website going down.** If `draft.tirup.in` cannot be reached, Draft reads the same version file from the GitHub repository copy instead. Same answers, same nothing-sent privacy.

Free and MIT licensed. Windows 10/11 x64.

**Not code-signed yet**, so Windows SmartScreen may warn: choose More info, then Run anyway. Verify the SHA-256 files first.

---

## Draft 4.1.0

Draft updates itself, carefully.

- **One-click updates in Settings, under Advanced.** Draft fetches `draft.tirup.in/version.json` once a day (or when you press Check now). If a newer version exists, one click downloads the installer, verifies its SHA-256, installs it silently, and restarts Draft. Nothing installs without that click.
- **Automatic checks, honestly labelled.** The check sends nothing: no account data, no identifiers, just one small file fetch. Turn it off in the same place if you prefer manual checks only. A version you skip stays skipped until you check manually.
- **From the terminal too.** `draftctl update check` prints whether a newer Draft exists.

Free and MIT licensed. Windows 10/11 x64.

**Not code-signed yet**, so Windows SmartScreen may warn: choose More info, then Run anyway. Verify the SHA-256 files first.

---

## Draft 4.0.0

The v4 rewrite leaves beta. This is the private, offline dictation app built for people who dictate prompts into Cursor, Claude Code, Codex, and VS Code.

**Why 4.0.0?** Draft's numbering counts product generations, not just this rewrite. The original Draft reached v3.5 as the shipping Windows app, and this codebase is the v4 rewrite; its 0.2 to 0.5.1 releases were that rewrite's pre-releases, the same lineage before it was stable. 4.0.0 is the first stable release of the v4 generation, so the pre-release series ends here. From this version Draft uses plain SemVer on the 4.x line: minor numbers for features, patch numbers for fixes, and 5.0.0 reserved for the next generation.

- **Developer terms.** One switch in Settings, under Recognition. Draft favours developer vocabulary while recognising speech and fixes the mishearings Whisper makes most often: "git hub" becomes GitHub, "type script" becomes TypeScript, "vs code" becomes VS Code.
- **Taught corrections and snippets.** Teach Draft a replacement once, from the terminal: `draftctl corrections add "git hub" "GitHub"`. Say the trigger phrase, get the stored text. A correction whose written side is long is a spoken snippet, so a whole command can sit behind a short phrase. `draftctl vocabulary add` favours your project names and jargon the same way. Your corrections always win over the preset.
- **A popup that moves like one object.** The listening pill fades and rises in, fades and sinks out, and morphs its width when the live preview or the working state arrives, instead of jumping between sizes in one frame. The meter bars glide rather than step.
- **Calmer scrolling.** Settings and History scroll at half the platform speed with a smooth glide, respond to arrow and page keys when focused, and open at the top on every visit.
- **Credits link.** The author name in Settings, under Credits, now opens tirup.in.

Formatting still never changes a word. Corrections are the one deliberate exception, and you teach every one of them; the developer preset only applies when you turn it on.

Free and MIT licensed. Windows 10/11 x64.

**Not code-signed yet**, so Windows SmartScreen may warn: choose More info, then Run anyway. Verify the SHA-256 files first. The standard installer (about 11 MB) downloads your model once on first launch; `Draft-Setup-4.0.0-offline.exe` (1.43 GB) bundles the large model and needs no download, and `Draft-Setup-4.0.0-offline-small.exe` (257 MB) bundles Whisper Small for older PCs.

---

## Draft 0.5.1

A quieter listening popup, and a smaller offline installer.

- **A simpler recording HUD.** The popup is now one small pill: a dot, the live input meter, and the length of the take. The title, the hint and the ESC key cap are gone. It widens only when live preview has words to show, and while the model works it shows three dots and "Transcribing".
- **No more stray rectangle.** On Windows 11 the HUD drew a dark frame and shadow around its whole transparent window, which showed up as a rectangle behind the pill. It is gone.
- **A smaller offline installer.** `Draft-Setup-0.5.1-offline-small.exe` (257 MB) includes the Whisper Small model, for offline installs on older PCs and machines without a GPU. The 1.43 GB offline installer still includes the large model.

Free and MIT licensed. Windows 10/11 x64.

**Not code-signed yet**, so Windows SmartScreen may warn: choose More info, then Run anyway. Verify the SHA-256 files first. The standard installer (about 11 MB) downloads your model once on first launch; `Draft-Setup-0.5.1-offline.exe` (1.43 GB) bundles the large model and needs no download.
