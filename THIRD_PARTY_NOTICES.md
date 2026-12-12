# Third-party notices

Fetch is a desktop front end that runs separate command-line programs. It does
not link against or embed them. The binaries are unmodified upstream artifacts,
shipped as sidecars in `bin/` (development) or `%LOCALAPPDATA%\Fetch\bin`
(Windows install).

Fetch's own application code is licensed under the MIT License; see `LICENSE`.

---

## yt-dlp — GPLv3+ combined work

- **Component:** `yt-dlp.exe` (Windows x64) / `yt-dlp` (Linux x64)
- **Version:** nightly tag `2026.11.24.232653`
- **Windows artifact:** `yt-dlp.exe`, 23,628,044 bytes
  SHA-256 `8c794d80c1be71cc70108cd3e02de6288b92c8c64e961edde96ba3fed4b6f8b0`
- **Linux artifact:** `yt-dlp_linux`, 41,184,416 bytes
  SHA-256 `4796c133d800d279ccc2bc6e8408bc202fc7b4f04dfa49ce2f7a9152ad17b42a`
- **Release:** https://github.com/yt-dlp/yt-dlp-nightly-builds/releases/tag/2026.11.24.232653
- **Source:** https://github.com/yt-dlp/yt-dlp
- **License:** the Python package is Unlicense, but the PyInstaller-built
  executables include GPLv3+ code and the combined work is distributed under
  **GNU GPL version 3 or later**. Full text: `licenses/GPL-3.0.txt`.

Fetch launches this program as a separate process. The binary is not modified.
Corresponding source for the exact release is available from the release and
source links above; the distributor of any Fetch build that includes this binary
will provide the corresponding source for that exact tag on written request.

No DRM circumvention is implemented or supported.

---

## FFmpeg / FFprobe — LGPL

- **Component:** `ffmpeg.exe`, `ffprobe.exe` and the shared DLLs they load
- **Build:** BtbN `ffmpeg-n9.1-7-gb19b76de55-win64-lgpl-shared-9.1.zip`
  (FFmpeg n9.1, 64-bit Windows, **LGPL shared** build)
- **Release:** https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases/tag/autobuild-2026-11-29-12-41
- **Archive SHA-256:** `5f152750d3d12fe64f80c370be7b20846f5fb1f623e5fd114f3529fd21b31361`
  (82,792,908 bytes)
- **Source:** https://github.com/FFmpeg/FFmpeg (tag `n9.1`)
- **License:** GNU Lesser General Public License, version 2.1 or later.
  Full text: `licenses/LGPL-2.1.txt`.

The build is dynamically linked and used unmodified as an external executable.
Its source and build configuration are available from the links above.

---

## Deno — MIT

- **Component:** `deno.exe` (Windows x64)
- **Version:** v2.9.8
- **Archive:** `deno-x86_64-pc-windows-msvc.zip`
  SHA-256 `cba84b26e0df5ae7f74fc66b86a95b866872a86292ebd84fa1e959927edd93bf`
- **Release:** https://github.com/denoland/deno/releases/tag/v2.9.8
- **Source:** https://github.com/denoland/deno
- **License:** MIT. Full text: `licenses/MIT-Deno.txt`.

Deno is passed to yt-dlp as `--js-runtimes "deno:<path>"` so YouTube extraction
can run its JavaScript challenge providers. It is optional; without it yt-dlp
falls back to a degraded mode.

---

## Other components

- **Slint** — https://slint.dev — used under the Slint Royalty-free Desktop,
  Mobile, and Web Applications License 2.0. Attribution is shown in the app's
  About panel (the `AboutSlint` widget).
- **rfd** (MIT) — native folder picker.
- **image** (MIT / Apache-2.0) — thumbnail decoding.
- **Rust crates** — see `Cargo.lock` for exact versions and each crate's
  license.

## Size disclosure

The installed payload is roughly 130–160 MB before app code: yt-dlp ≈ 23.6 MB,
LGPL FFmpeg shared build ≈ 83 MB zipped / more unpacked, Deno ≈ 41 MB. The
installer and download page should state this.
