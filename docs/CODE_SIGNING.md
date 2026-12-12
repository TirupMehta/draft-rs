# Code signing (SignPath Foundation)

Unsigned installers trigger Windows SmartScreen. SignPath Foundation signs
open-source projects for free, with a certificate issued to SignPath
Foundation and a signing policy that only accepts builds produced by this
repository's CI. The workflow wiring is already merged
(`.github/workflows/release-windows.yml`): it uploads unsigned installers,
waits for SignPath when the repository variables exist, swaps in the signed
files, and rewrites the checksums over the signed bytes. What remains is
the application and, after approval, five minutes of configuration.

Status: packet complete, submission pending (needs Tirup's GitHub login).

## 1. Eligibility (verified against this repository)

- Public repository: yes, `github.com/TirupMehta/draft-rs` (MIT, OSI approved).
- Builds run in public GitHub Actions with public logs: yes, `check.yml` on
  every push and `release-windows.yml` by manual dispatch from the tagged
  source.
- Releases are public: yes, installers and SHA-256 files on GitHub Releases.
- One maintainer, one signing policy, artifacts built only by CI: yes.

## 2. Apply (about 10 minutes, then wait for approval)

Apply at https://signpath.org/apply (Foundation edition), signed in as
**TirupMehta**. Suggested answers, copy-paste ready:

- **Project name:** Draft
- **Repository:** https://github.com/TirupMehta/draft-rs
- **License:** MIT (OSI approved)
- **Homepage:** https://draft.tirup.in
- **What it is:** A private, on-device dictation app for Windows 10/11. Hold
  a key, speak, release, and the transcript is pasted at the cursor. Speech
  recognition runs locally with Whisper; audio never leaves the PC.
- **Why signing:** Users download a per-user installer from GitHub Releases.
  Without a signature SmartScreen warns on every first download, which
  discourages installation of a privacy tool whose only network activity is
  a one-time, checksum-verified model download plus an empty version-file
  check for updates (no payload, no identifiers, switchable off).
- **Build system:** GitHub Actions (`.github/workflows/release-windows.yml`,
  manual dispatch from a tagged commit), public logs, reproducible from
  source.
- **Artifacts to sign:** `Draft-Setup-<version>.exe`,
  `Draft-Setup-<version>-offline.exe`, and
  `Draft-Setup-<version>-offline-small.exe` (Inno Setup installers, all
  produced by the same workflow; artifact configuration signs `*.exe`).
- **Users:** early and growing; free and MIT licensed, no paid tier. (Answer
  honestly if asked for numbers: hundreds-to-thousands of downloads, not
  enterprise scale.)
- **Maintainer:** Tirup Mehta, https://github.com/TirupMehta,
  https://tirup.in. Contact for the application: Tirup's own email (fill in
  at submit time; it is deliberately not committed to this repository).
- **Privacy/telemetry:** none. No analytics, no crash reporting, no
  advertising identifiers. The only scheduled request is an empty GET of
  `draft.tirup.in/version.json` at most once a day to offer updates; it can
  be turned off in Settings and installs nothing without a click.

## 3. After approval (about 5 minutes)

1. In SignPath.io, create the project from the GitHub Actions trust system.
   Suggested slugs: organization `TirupMehta`, project `draft`, signing
   policy `release`. Add an artifact configuration that signs `*.exe`.
2. In GitHub (TirupMehta/draft-rs), set:

   ```shell
   gh secret set SIGNPATH_API_TOKEN --repo TirupMehta/draft-rs
   gh variable set SIGNPATH_ORGANIZATION_ID --repo TirupMehta/draft-rs --body "<organization id from SignPath>"
   gh variable set SIGNPATH_PROJECT_SLUG --repo TirupMehta/draft-rs --body "draft"
   gh variable set SIGNPATH_POLICY_SLUG --repo TirupMehta/draft-rs --body "release"
   ```

3. Smoke-test before the next version: run the `release-windows` workflow
   by hand (Actions → release-windows → Run workflow) and confirm the
   `dist-signed` step swaps in signed installers and the published hashes
   are recomputed over the signed bytes.
4. Ship the next minor as the first signed release; update `draft-web`
   (`src/lib/site.ts` hashes and the "not code-signed yet" labels on the
   download/support copy) in the same release commit, then publish.

SmartScreen reputation also builds with downloads, so a warning can remain
for the first days even after signing; the "More info → Run anyway" copy
stays until that settles.

## Fallback

If SignPath approval stalls, Azure Trusted Signing is the paid fallback
(~US$10/month for a certificate usable from GitHub Actions). The workflow
above stays dormant harmlessly until the SignPath variables exist.
