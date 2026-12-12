#!/usr/bin/env bash
# Fetch — development sidecar setup.
#
# Downloads the exact pinned binaries into ./bin (gitignored) and verifies each
# SHA-256 before use. Run from anywhere: `bash scripts/setup-dev.sh`.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN="$ROOT/bin"
TMP="$ROOT/.bin-tmp"
mkdir -p "$BIN" "$TMP"

# ---- pinned versions (update the tag AND the hash together) ----------------
YTDLP_TAG="2026.11.24.232653"
YTDLP_WIN_SHA="8c794d80c1be71cc70108cd3e02de6288b92c8c64e961edde96ba3fed4b6f8b0"
YTDLP_LINUX_SHA="4796c133d800d279ccc2bc6e8408bc202fc7b4f04dfa49ce2f7a9152ad17b42a"

FFMPEG_TAG="autobuild-2026-11-29-12-41"
FFMPEG_ASSET="ffmpeg-n9.1-7-gb19b76de55-win64-lgpl-shared-9.1.zip"
FFMPEG_SHA="5f152750d3d12fe64f80c370be7b20846f5fb1f623e5fd114f3529fd21b31361"

DENO_VERSION="2.9.8"
DENO_ASSET="deno-x86_64-pc-windows-msvc.zip"
DENO_SHA="cba84b26e0df5ae7f74fc66b86a95b866872a86292ebd84fa1e959927edd93bf"
# ---------------------------------------------------------------------------

sha256() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | awk '{print $1}'
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1" | awk '{print $1}'
  else
    openssl dgst -sha256 "$1" | awk '{print $NF}'
  fi
}

verify() {
  local file="$1" expected="$2" label="$3"
  local actual
  actual="$(sha256 "$file")"
  if [ "$actual" != "$expected" ]; then
    echo "ERROR: checksum mismatch for $label" >&2
    echo "  expected $expected" >&2
    echo "  actual   $actual" >&2
    exit 1
  fi
  echo "  verified $label"
}

download() {
  echo "  downloading $2"
  curl -fL --retry 5 --retry-delay 3 --retry-all-errors -o "$2" "$1"
}

unzip_into() {
  local zip="$1" dest="$2"
  if command -v unzip >/dev/null 2>&1; then
    unzip -q -o "$zip" -d "$dest"
  else
    powershell -NoProfile -Command "Expand-Archive -Force -Path '$zip' -DestinationPath '$dest'"
  fi
}

case "$(uname -s)" in
  MINGW*|MSYS*|CYGWIN*|Windows_NT)
    echo "Fetch dev setup (Windows)"

    download \
      "https://github.com/yt-dlp/yt-dlp-nightly-builds/releases/download/$YTDLP_TAG/yt-dlp.exe" \
      "$TMP/yt-dlp.exe"
    verify "$TMP/yt-dlp.exe" "$YTDLP_WIN_SHA" "yt-dlp.exe ($YTDLP_TAG)"
    mv -f "$TMP/yt-dlp.exe" "$BIN/yt-dlp.exe"

    download \
      "https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases/download/$FFMPEG_TAG/$FFMPEG_ASSET" \
      "$TMP/ffmpeg.zip"
    verify "$TMP/ffmpeg.zip" "$FFMPEG_SHA" "$FFMPEG_ASSET"
    rm -rf "$TMP/ffmpeg"
    unzip_into "$TMP/ffmpeg.zip" "$TMP/ffmpeg"
    # The archive extracts into its own versioned folder, so locate bin/ instead
    # of assuming a fixed path (a silent `|| true` here once shipped a bundle
    # with no ffmpeg at all).
    ffbin="$(find "$TMP/ffmpeg" -type d -name bin -print -quit)"
    if [ -z "$ffbin" ]; then
      echo "ERROR: no bin/ directory inside $FFMPEG_ASSET" >&2
      exit 1
    fi
    cp -f "$ffbin/ffmpeg.exe" "$BIN/"
    cp -f "$ffbin/ffprobe.exe" "$BIN/"
    cp -f "$ffbin"/*.dll "$BIN/" 2>/dev/null || true
    echo "  installed ffmpeg.exe, ffprobe.exe and shared DLLs"

    download \
      "https://github.com/denoland/deno/releases/download/v$DENO_VERSION/$DENO_ASSET" \
      "$TMP/deno.zip"
    verify "$TMP/deno.zip" "$DENO_SHA" "$DENO_ASSET"
    rm -rf "$TMP/deno"
    unzip_into "$TMP/deno.zip" "$TMP/deno"
    cp -f "$TMP/deno/deno.exe" "$BIN/"
    echo "  installed deno.exe (v$DENO_VERSION)"
    ;;

  Linux)
    echo "Fetch dev setup (Linux)"
    download \
      "https://github.com/yt-dlp/yt-dlp-nightly-builds/releases/download/$YTDLP_TAG/yt-dlp_linux" \
      "$TMP/yt-dlp"
    verify "$TMP/yt-dlp" "$YTDLP_LINUX_SHA" "yt-dlp_linux ($YTDLP_TAG)"
    chmod +x "$TMP/yt-dlp"
    mv -f "$TMP/yt-dlp" "$BIN/yt-dlp"
    if ! command -v ffmpeg >/dev/null 2>&1 || ! command -v ffprobe >/dev/null 2>&1; then
      echo "  NOTE: ffmpeg/ffprobe are not on PATH. Install them:" >&2
      echo "        sudo apt-get install -y ffmpeg" >&2
    fi
    ;;

  Darwin)
    echo "Fetch dev setup (macOS)"
    echo "  This project targets Windows; on macOS install yt-dlp and ffmpeg with Homebrew:" >&2
    echo "        brew install yt-dlp ffmpeg" >&2
    ;;

  *)
    echo "Unsupported platform: $(uname -s)" >&2
    exit 1
    ;;
esac

# Fail loudly if a required sidecar did not land, instead of publishing a build
# that cannot download or merge anything. Windows is the shipped target.
case "$(uname -s)" in
  MINGW*|MSYS*|CYGWIN*|Windows_NT)
    for required in yt-dlp.exe ffmpeg.exe ffprobe.exe deno.exe; do
      if [ ! -f "$BIN/$required" ]; then
        echo "ERROR: $required is missing from $BIN" >&2
        exit 1
      fi
    done
    ;;
esac

rm -rf "$TMP"

echo
echo "Binaries in $BIN:"
ls -1 "$BIN"
echo
echo "Next: cargo run"
