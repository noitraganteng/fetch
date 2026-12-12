# Fetch MVP — build report

**From:** Senior Developer
**To:** Project Leader (for snivy)
**Date:** 2026-11-30
**Scope:** Build the Fetch MVP — Tauri v2 + React/TS Windows-first GUI for yt-dlp,
R1–R8 from PRD v0.2.

## Rework (post-review)

- Fixed `combine()` crashing/returning `null` for video-only catalogs with no
  audio and no size data; added a regression test.
- Fixed AV1/VP9 audio pairing: MP4 choices prefer M4A, WebM choices prefer
  WebM/Opus, and a mismatched choice switches to the audio's native container
  instead of muxing Opus into MP4. Added three regression tests.
- Fixed `startup_rollback()` to restore `.prev` when the engine file is missing
  (crash between renames); added rollback decision-matrix tests.
- Set the Tauri window theme to `Light` to match the UI.

Post-rework totals: **38** Vitest tests, **17** Rust tests, `npm run build` and
`cargo build` green.

## Delivered

1. **`fetch-source.zip`** — complete source repository (excludes `node_modules`,
   `src-tauri/target`, `dist`, the downloaded `bin/` binaries, screenshots'
   originals and sample downloads). Includes:
   - `README.md` — run/build instructions for Linux and Windows, architecture,
     requirements map, known gaps.
   - `TESTLOG.md` — real command output for every requirement.
   - `THIRD_PARTY_NOTICES.md` + `licenses/` — yt-dlp GPLv3+, FFmpeg LGPL-2.1+,
     Deno MIT, exact versions/checksums/source links.
   - `scripts/setup-dev.sh` — pinned, SHA-256-verified sidecar downloader.
   - `docs/screenshots/` — four GUI captures from the app (Slint UI since 1.0.2).

## What works (verified on Linux)

| Req | Result |
|---|---|
| R1 | URL → `yt-dlp -J` metadata + formats. Real public DASH URL returned 11 formats in the GUI. |
| R2 | Grouped by resolution, one choice per codec family, plain labels, sizes with `filesize → approx → duration·tbr/8 → unknown`, raw IDs only under Advanced, mhtml/DRM/no-URL filtered. 38 front-end tests incl. a trimmed real response. |
| R3 | H.264-first selectors + `--merge-output-format mp4`; preflight ffmpeg/ffprobe; per-job work dir; exactly-one-file + ffprobe validation before move. Real **1080p** download produced a 629 MB MP4 (1920×1080 H.264 + AAC), one file, ffprobe-valid. |
| R4 | MP3/M4A/Opus/Best audio-only with `-x --audio-format`. Real MP3 and “Best available” M4A outputs validated as audio-only. |
| R5 | Queue with %/speed/ETA (indeterminate when totals unknown), pause/resume/cancel, retry, plain errors, persistence. GUI pause → resume → complete worked; cancel removed the work dir; interrupted jobs restore as paused; direct-HTTP resume logged `Resuming download at byte 642047`. |
| R6 | Native folder picker wired (`tauri-plugin-dialog`), filename template, remembered defaults, `--windows-filenames --trim-filenames 150`. GUI save persisted to `config.json`. |
| R7 | Sidecar manager locates `bin/*`, preflights all four tools, adds `--js-runtimes "deno:<path>"` when present, explicit cache/temp dirs, `--ignore-config` always. Setup script verified a real checksummed yt-dlp download. |
| R8 | Own updater: GitHub Releases → same-tag `yt-dlp` + `SHA2-256SUMS` → SHA-256 → `.new` → `--version` smoke test → atomic swap + `.prev`; startup rollback. Real update executed; corrupted engine rolled back from `.prev` and logged. |

Additional: UI follows the supplied light/green concept (paste/fetch, presets +
Advanced, queue stages, settings, empty/error/complete states, 1180×780 window
with 1000 px minimum). No telemetry, no DRM handling, no admin writes.

## Exact commands

```bash
# Linux dev
sudo apt-get install -y build-essential pkg-config curl wget file libssl-dev \
  libgtk-3-dev libwebkit2gtk-4.1-dev libjavascriptcoregtk-4.1-dev libsoup-3.0-dev \
  libayatana-appindicator3-dev librsvg2-dev patchelf ffmpeg
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
source "$HOME/.cargo/env"
npm install
bash scripts/setup-dev.sh
npm run tauri:dev

# Tests
npm test                       # 38 passed
cd src-tauri && cargo test --lib   # 17 passed
cd .. && npm run build && cd src-tauri && cargo build

# Windows installer (on Windows, Git Bash)
npm install
bash scripts/setup-dev.sh
npm run tauri:build
# → src-tauri\target\release\bundle\nsis\Fetch_0.1.0_x64-setup.exe
```

## Test summary

- **38** Vitest tests, **17** Rust unit tests, all passing.
- Real engine runs: metadata, 180p and 1080p H.264+AAC merges, MP3, M4A,
  progress, pause/resume/cancel, queue persistence, engine update + rollback.
- Full logs and command output: `TESTLOG.md`.
- Screenshots: `docs/screenshots/{new-download,format-picker,queue,settings}.png`.

## What is not verified (honest status)

1. **Windows packaging.** No Windows host here. NSIS per-user install, WebView2
   bootstrapper, Deno sidecar, shared FFmpeg DLLs, code signing and SmartScreen
   are configured but not executed. This is the M1 exit item.
2. **YouTube/Vimeo.** This datacenter IP gets “Sign in to confirm you're not a
   bot” / “web client only works when logged-in”. Real transfers used public
   DASH and HTTP media instead; the engine path is identical.
3. **Two concurrent jobs.** Scheduler supports 1–2 and the setting persists;
   the GUI run exercised one job at a time.
4. **Native folder picker** — wired but not clicked in automation.
5. **Deno / `--js-runtimes`** — no Deno on the Linux dev box, so that argument
   was not exercised live.
6. **Release/LTO build and installer size** — debug build only.

## Known gaps

- Progress percentage is intentionally indeterminate for fragmented DASH/HLS
  (yt-dlp reports per-fragment bytes and a moving estimate); bytes/speed/ETA are
  shown instead of a false percentage.
- Pause/resume on fragmented streams keeps the work directory but may re-fetch
  some fragments; direct HTTP resumes from the exact `.part` offset.
- App icon is a generated placeholder.
- Subtitles R9, playlists R10, cookie import R11, presets persistence R12+ are
  out of MVP scope.
- Updater verifies SHA-256 from the same GitHub release over TLS; it does not
  verify a GitHub signature (as documented in the spike).
- Engine updates are only for yt-dlp; Deno/FFmpeg updates remain app-release
  bound.

## Assumptions made

- Used the public Blender/Mux DASH asset as the merge fixture because YouTube is
  blocked from this host; the selector/args/validation are unchanged.
- Default destination is the OS Videos folder; default concurrency 2.
- Kept explicit **Save changes** in Settings rather than autosave.
- “Pause” = kill process, keep work dir, resume with `--continue` (cross-platform;
  no OS-level process suspend on Windows).
- Sidecars ship as Tauri bundle resources and are copied to the writable
  `%LOCALAPPDATA%\Fetch\bin` on first launch, preserving no-UAC updates.

## Next task list

1. **M1 Windows proof** on a clean Win11 VM: per-user install, WebView2,
   sidecar preflight, 1080p merge, updater swap/rollback, notices page, offline
   launch.
2. Code signing + published SHA-256 checksums.
3. QA top-20-site matrix (with explicit cookie import), fix per-site errors.
4. Concurrency=2 integration test and large-queue virtualisation.
5. App auto-update (`tauri-plugin-updater`) separate from engine updates.
6. Subtitles (R9), playlist selection (R10), cookie opt-in (R11).
7. Harden updater (signature pinning, proxy support) and add release CI.
