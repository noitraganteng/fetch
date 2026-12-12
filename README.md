# Fetch

A Windows-first desktop front end for [yt-dlp](https://github.com/yt-dlp/yt-dlp).
Paste a link, pick a resolution, get a playable file. Written in **Rust with a
[Slint](https://slint.dev) UI** (software renderer, no WebView), shipped as a
**single portable executable**, with sidecar binaries (`yt-dlp`, FFmpeg/FFprobe,
Deno). Task Manager shows about 9–14 MB for the app; the 1.0.1 WebView build
showed 85–170 MB.

Status: **R1–R8 implemented and exercised on Linux.** Windows packaging is
configured but not executed in this pass (no Windows host here). See
[Known gaps](#known-gaps--untested).

The UI follows the supplied concept: light, calm, green accent, minimum window
width 1000 px. UI concept: <https://backend.composio.dev/api/v3/sl/BqdbErm7qp>

![screenshot](docs/screenshots/new-download.png)

## Build and run

Requirements: Windows 10/11 x64, Rust (MSVC toolchain) and Visual Studio Build
Tools with the C++ workload (for `rc.exe`, which embeds the icon). Git Bash runs
the optional setup script. No Node.js is needed.

```bash
cargo run                      # debug build
cargo build --release          # target\release\fetch.exe
bash scripts/setup-dev.sh      # optional: pinned sidecars into bin\ for offline dev
```

Ship `target\release\fetch.exe` as `Fetch_<version>_x64-portable.exe`. On first
launch Fetch downloads yt-dlp, FFmpeg/FFprobe and Deno into
`%LOCALAPPDATA%\Fetch\bin` (existing files are never overwritten, so engine
updates survive app updates).

On Linux the same code builds after installing the Slint/winit system
packages (`libfontconfig1-dev libxkbcommon-dev` and friends) plus `ffmpeg`.

**Code signing is not configured.** Unsigned builds trigger SmartScreen; add an
Authenticode certificate before wide distribution.

## Where files live

| | Windows | Linux (dev) |
|---|---|---|
| Binaries, work dirs, cache | `%LOCALAPPDATA%\Fetch\{bin,work,cache}` | `~/.local/share/Fetch/{bin,work,cache}` |
| Settings, queue, logs | `%APPDATA%\Fetch\{config.json,jobs.json,logs}` | `~/.config/Fetch/…` |

No registry writes, no admin install, no writes next to `Program Files`.

## How it works

```
Slint UI (ui/*.slint)  ──  app.rs  ──  Rust core
                              ├─ formats.rs  format list → picker choices
                              ├─ sidecar.rs  locate/preflight, first-run download
                              ├─ jobs.rs     metadata, queue, process, validate
                              ├─ updater.rs  GitHub release → SHA-256 → swap
                              └─ settings.rs config.json persistence
                                        │
                                        ├─ bin/yt-dlp(.exe)
                                        ├─ bin/ffmpeg(.exe) / ffprobe(.exe)
                                        └─ bin/deno(.exe)
```

- **Metadata (R1)** — `yt-dlp -J --skip-download --no-warnings --ignore-config
  --no-playlist`, parsed into title/duration/thumbnail/site/formats.
- **Formats (R2)** — storyboards (`mhtml`), `has_drm`, and url-less entries are
  dropped; rows are grouped by height, one choice per codec family. Size chain:
  `filesize` → `filesize_approx` → `duration × tbr × 1000 / 8` (“~”) →
  “size unknown”. Raw IDs are only in **Advanced**. Implemented in
  `src/formats.rs` (pure, unit-tested).
- **Video (R3)** — H.264-first chain:
  `bv*[height<=N][vcodec^=avc1]+ba[ext=m4a]/bv*[height<=N]+ba/b[height<=N]`
  plus `--merge-output-format mp4`. AV1/VP9 are offered as “smaller file”.
  FFmpeg and FFprobe are preflighted **before** transfer. Downloads go to a
  per-job work dir; after the process exits Fetch asserts **exactly one** output
  file and runs `ffprobe` before moving it to the destination. Exit code 0 alone
  is never treated as success (`jobs.rs::validate`).
- **Audio (R4)** — `-x --audio-format mp3|m4a|opus|best`; output validated to
  have an audio stream and no video stream.
- **Queue (R5)** — one process per job, max 1–2 concurrent, progress from
  `--newline --progress-template` (adds `--progress`, required because
  `--print` implies quiet). Indeterminate when totals are unknown. Pause kills
  the process and keeps the work dir; resume re-runs with `--continue` (verified
  resuming from a `.part` at byte 642047). Cancel kills and deletes the work
  dir unless “keep partial files” is enabled. Queue persists in `jobs.json`;
  an interrupted job is restored as **paused**.
- **Settings (R6)** — native folder picker (`rfd`), filename
  template default `%(title)s [%(id)s].%(ext)s`, remembered defaults,
  `--windows-filenames --trim-filenames 150`.
- **Sidecars (R7)** — `bin/yt-dlp.exe`, `ffmpeg.exe`, `ffprobe.exe`,
  `deno.exe`; `--js-runtimes "deno:<path>"` when Deno exists; explicit
  `--cache-dir`, `-P temp:<work>/tmp`, always `--ignore-config`.
  `scripts/setup-dev.sh` fetches the pinned artifacts below with SHA-256 checks.
- **Engine updater (R8)** — GitHub Releases API
  (`yt-dlp/yt-dlp-nightly-builds`, or stable), downloads `yt-dlp.exe` and
  `SHA2-256SUMS` from the **same tag**, verifies SHA-256, writes `.new`,
  smoke-tests `--version`, swaps atomically and keeps `.prev`. On startup a
  broken engine is rolled back automatically. `yt-dlp -U` is never used.

### Pinned development binaries

| Artifact | Version | SHA-256 |
|---|---|---|
| `yt-dlp.exe` | nightly `2026.11.24.232653` | `8c794d80…6f8b0` |
| `yt-dlp_linux` | nightly `2026.11.24.232653` | `4796c133…7b42a` |
| FFmpeg (BtbN, win64-lgpl-shared) | `n9.1-7-gb19b76de55` | `5f152750…31361` |
| Deno (`deno-x86_64-pc-windows-msvc.zip`) | `v2.9.8` | `cba84b26…d93bf` |

Full hashes and source links are in `THIRD_PARTY_NOTICES.md`; license texts are
in `licenses/`.

## Requirements status

| # | Requirement | Status | Evidence |
|---|---|---|---|
| R1 | URL → metadata + formats | Done | Real `yt-dlp -J` against a public DASH manifest; UI shows title/site/duration/8 resolutions |
| R2 | Plain format labels, grouping, size fallback, Advanced | Done | `formats.rs` unit tests, including a trimmed real response; UI screenshot |
| R3 | Download, H.264-first, merge, validate output | Done | Real 1080p H.264+AAC merge: 629,281,071-byte MP4, ffprobe height 1080, one file |
| R4 | Audio-only MP3/M4A/Opus/Best | Done | Real MP3 (19 MB) and “Best available” (M4A, AAC only) downloads validated |
| R5 | Queue, progress, pause/resume/cancel/retry, persistence | Done | Real GUI pause → resume → complete; cancel removed work dir; `jobs.json` restart test; ≥1 concurrent tested |
| R6 | Folder, filename template, remembered defaults | Done | GUI save wrote `maxConcurrent: 1` to `config.json`; native picker wired (not clicked in automation) |
| R7 | Ship engine, FFmpeg, JS runtime | Linux verified; Windows **untested** | Sidecar preflight/health UI; setup script verified both checksummed downloads; Windows payload/NSIS untested |
| R8 | Own updater: checksum + smoke test + atomic swap + rollback | Done | Real update from GitHub; `.prev` created; corrupted engine rolled back and logged |

## Tests

```bash
cargo test               # 50 tests
cargo build              # debug app
```

The suite covers format filtering/grouping/selector strings, size fallback,
checksum-file parsing, output validation (including the two-unmerged-stream
case), progress parsing, settings sanitising and error humanisation. Real command
outputs are recorded in [`TESTLOG.md`](TESTLOG.md).

## Security and privacy

- No telemetry, no accounts, no network calls except the engine and the
  GitHub update check.
- `--ignore-config` always: a user's yt-dlp config cannot change behaviour.
- Args are passed as arrays (no shell string), one process per job, per-job
  temp dir, process killed on cancel.
- No DRM handling; `has_drm` formats are filtered out.
- Cookies are never read unless the user opts into `--cookies-from-browser`
  (not implemented in this MVP).
- The updater pins `github.com/yt-dlp` over TLS and verifies SHA-256 from the
  same release; this protects against truncation/mirror tampering, not a
  compromised upstream account.

## Known gaps / untested

1. **Code signing** — the portable executable is unsigned, so SmartScreen
   warns on first run.
2. **YouTube/Vimeo** from this datacenter IP hit “Sign in to confirm you're not
   a bot” / “web client only works when logged-in”. Real-site testing used
   public DASH/HTTP media instead. Site matrix belongs to QA (M1).
3. **Two concurrent jobs** are implemented and configurable, but the GUI test
   exercised one at a time. Add a concurrency test with two throttled URLs.
4. **Deno path** — no Deno on the Linux dev host, so `--js-runtimes` was not
   exercised live; it is added only when `bin/deno(.exe)` exists.
5. **Native folder picker** — wired through `rfd` but not clicked in the
   automated run.
6. **Pause/resume on fragmented DASH/HLS** keeps the work dir, but yt-dlp may
   re-fetch some fragments. Direct HTTP downloads resume from the `.part`
   offset (verified).
7. **Progress percentage** for fragmented streams is indeterminate by design:
   yt-dlp reports per-fragment bytes and a moving estimate, so Fetch shows
   bytes/speed/ETA instead of a false percentage.
8. **Icon** is a placeholder generated from an SVG.
9. **Should/Could requirements** (subtitles R9, playlists R10, cookies R11,
   presets R12, raw args R13, clipboard R14, archive R15) are out of this MVP.

## Next tasks

1. **M1 Windows proof:** clean Windows 11 VM, per-user install, sidecar
   preflight, 1080p merge, updater swap, notices page, offline launch error.
2. Add code signing and publish SHA-256 checksums with releases.
3. QA top-20-site matrix with cookie import; fix per-site error copy.
4. Exercise two-way concurrency and large-queue virtualisation.
6. Subtitles (R9), playlist selection (R10), explicit cookie opt-in (R11).
7. Harden updater: optional signature pinning/rollback telemetry, proxy support.

## Repository layout

```
ui/                  Slint UI: theme/controls, three views, shared state globals
src/app.rs           window glue: fills the UI from the core, routes callbacks
src/thumbs.rs        thumbnail fetch + downscale off the UI thread
src/                 Rust core: formats, jobs, sidecar, updater, settings, paths
tests/fixtures/      trimmed real yt-dlp response
examples/            fetch-smoke: headless harness for real engine tests
assets/              window and executable icons
scripts/setup-dev.sh pinned sidecar download + checksum verification
licenses/            GPL-3.0, LGPL-2.1, Deno MIT
THIRD_PARTY_NOTICES.md
TESTLOG.md
```

## License

Fetch's own code is MIT licensed — see [`LICENSE`](LICENSE). Bundled third-party
tools keep their own licenses; see [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md).

## UI

The UI is written in Slint and drawn by its software renderer, so there is no
browser engine and no GPU process: one process, about 9–14 MB in Task Manager.
Colours and shared controls live in `ui/theme.slint`. Below 760 px of width the
sidebar becomes a top bar. Thumbnails are downscaled to their display size as
they load. The About panel carries the Slint attribution required by its
royalty-free license.

## App updates

Fetch is a single portable executable that updates itself. There is no
installer.

- The app checks `portable.json` on the latest GitHub release of this
  repository. The manifest carries the new version, the download URL, the
  SHA-256 of the executable and a minisign signature.
- The signature is verified against the public key embedded in
  `src/portable_update.rs` before anything is swapped. The
  matching private key is **not** in this repository; keep it offline and
  back it up. Losing it means portable copies can never update again.
  Anyone with it can sign executables as you.
- On update, the new executable is downloaded next to the running one,
  verified (SHA-256 + signature), swapped into place, and relaunched.
- The app checks quietly a few seconds after it starts. Settings -> App
  updates shows the current version and updates with one click.

### Publishing a release

Releases are built by GitHub Actions (`.github/workflows/release.yml`):

1. Bump `version` in `Cargo.toml`, run `cargo build` so `Cargo.lock`
   follows, commit, and push.
2. Push a matching tag, e.g. `git tag v1.0.0 && git push origin v1.0.0`.
3. The workflow builds the portable executable, signs it, and publishes
   the release with `Fetch_<version>_x64-portable.exe` and `portable.json`.
4. Portable copies on older versions will find it on their next check.

