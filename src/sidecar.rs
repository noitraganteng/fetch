use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::paths;

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ToolStatus {
    pub name: String,
    pub path: Option<String>,
    pub version: Option<String>,
    pub ok: bool,
    pub error: Option<String>,
}

pub fn which(name: &str) -> Option<PathBuf> {
    let exe = paths::exe_name(name);
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            let candidate = dir.join(&exe);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Locate a bundled sidecar first, then a development `bin/` folder, then PATH.
pub fn resolve(name: &str) -> Option<PathBuf> {
    let file = paths::exe_name(name);
    let bundled = paths::bin_dir().join(&file);
    if bundled.is_file() {
        return Some(bundled);
    }

    let mut dev_dirs: Vec<PathBuf> = Vec::new();
    if let Ok(dir) = std::env::var("FETCH_BIN_DIR") {
        dev_dirs.push(PathBuf::from(dir));
    }
    if let Ok(cwd) = std::env::current_dir() {
        dev_dirs.push(cwd.join("bin"));
        dev_dirs.push(cwd.join("..").join("bin"));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            dev_dirs.push(dir.join("bin"));
            dev_dirs.push(dir.join("..").join("..").join("..").join("bin"));
        }
    }
    for dir in dev_dirs {
        let candidate = dir.join(&file);
        if candidate.is_file() {
            return Some(candidate);
        }
        if !cfg!(windows) {
            let plain = dir.join(name);
            if plain.is_file() {
                return Some(plain);
            }
        }
    }

    which(name)
}

/// Build a child process with the Windows console window suppressed.
pub fn command(program: &Path) -> Command {
    #[allow(unused_mut)]
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    command
}

pub fn version_of(path: &Path, flag: &str) -> Result<String, String> {
    let output = command(path)
        .arg(flag)
        .output()
        .map_err(|e| format!("could not run {}: {e}", path.display()))?;
    if !output.status.success() {
        return Err(format!(
            "{} exited with {}",
            path.display(),
            output.status.code().unwrap_or(-1)
        ));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let first = stdout
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    if first.is_empty() {
        return Err("no version output".to_string());
    }
    Ok(first.to_string())
}

pub fn probe_one(name: &str) -> ToolStatus {
    let path = resolve(name);
    let Some(path) = path else {
        return ToolStatus {
            name: name.to_string(),
            path: None,
            version: None,
            ok: false,
            error: Some("Not found".to_string()),
        };
    };
    let flag = if name == "ffmpeg" || name == "ffprobe" {
        "-version"
    } else {
        "--version"
    };
    match version_of(&path, flag) {
        Ok(version) => ToolStatus {
            name: name.to_string(),
            path: Some(path.to_string_lossy().to_string()),
            version: Some(version),
            ok: true,
            error: None,
        },
        Err(error) => ToolStatus {
            name: name.to_string(),
            path: Some(path.to_string_lossy().to_string()),
            version: None,
            ok: false,
            error: Some(error),
        },
    }
}

pub fn probe_all() -> Vec<ToolStatus> {
    ["yt-dlp", "ffmpeg", "ffprobe", "deno"]
        .iter()
        .map(|name| probe_one(name))
        .collect()
}

pub fn engine_path() -> Option<PathBuf> {
    resolve("yt-dlp")
}

pub fn engine_version() -> Option<String> {
    engine_path().and_then(|path| version_of(&path, "--version").ok())
}

/// Arguments shared by metadata and download invocations.
pub fn base_args(use_js_runtime: bool) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "--ignore-config".into(),
        "--no-playlist".into(),
        "--windows-filenames".into(),
        "--trim-filenames".into(),
        "150".into(),
        "--cache-dir".into(),
        paths::cache_dir().to_string_lossy().to_string(),
        "--socket-timeout".into(),
        "25".into(),
    ];
    if use_js_runtime {
        if let Some(deno) = resolve("deno") {
            args.push("--js-runtimes".into());
            args.push(format!("deno:{}", deno.to_string_lossy()));
        }
    }
    args
}

// ---------------------------------------------------------------------------
// First-run sidecar bootstrap (portable builds)
//
// The portable exe ships alone, so on Windows any sidecar missing from
// bin_dir is downloaded here at startup: pinned versions, SHA-256 verified,
// the same assets scripts/setup-dev.sh installs for development. Existing
// files are never overwritten (the engine updater owns yt-dlp refreshes).
// ---------------------------------------------------------------------------

const YTDLP_URL: &str =
    "https://github.com/yt-dlp/yt-dlp-nightly-builds/releases/download/2026.11.24.232653/yt-dlp.exe";
const YTDLP_SHA: &str = "8c794d80c1be71cc70108cd3e02de6288b92c8c64e961edde96ba3fed4b6f8b0";
const FFMPEG_URL: &str = "https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases/download/autobuild-2026-11-29-12-41/ffmpeg-n9.1-7-gb19b76de55-win64-lgpl-shared-9.1.zip";
const FFMPEG_SHA: &str = "5f152750d3d12fe64f80c370be7b20846f5fb1f623e5fd114f3529fd21b31361";
const DENO_URL: &str =
    "https://github.com/denoland/deno/releases/download/v2.9.8/deno-x86_64-pc-windows-msvc.zip";
const DENO_SHA: &str = "cba84b26e0df5ae7f74fc66b86a95b866872a86292ebd84fa1e959927edd93bf";

fn bootstrap_fetch(url: &str) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let response = ureq::get(url)
        .set("User-Agent", "Fetch (sidecar bootstrap)")
        .timeout(std::time::Duration::from_secs(600))
        .call()
        .map_err(|e| format!("download failed: {e}"))?;
    let mut reader = response.into_reader().take(400 * 1024 * 1024);
    let mut buffer = Vec::new();
    reader
        .read_to_end(&mut buffer)
        .map_err(|e| format!("download interrupted: {e}"))?;
    if buffer.is_empty() {
        return Err("downloaded an empty file".to_string());
    }
    Ok(buffer)
}

fn bootstrap_sha256(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn bootstrap_download_verified(url: &str, expected_sha: &str) -> Result<Vec<u8>, String> {
    let bytes = bootstrap_fetch(url)?;
    let actual = bootstrap_sha256(&bytes);
    if !actual.eq_ignore_ascii_case(expected_sha) {
        return Err(format!(
            "checksum mismatch (expected {expected_sha}, got {actual})"
        ));
    }
    Ok(bytes)
}

fn ffmpeg_entry_wanted(name: &str) -> bool {
    let normalized = name.replace('\\', "/");
    let Some((_, rest)) = normalized.split_once("/bin/") else {
        return false;
    };
    !rest.contains('/')
        && (rest == "ffmpeg.exe" || rest == "ffprobe.exe" || rest.ends_with(".dll"))
}

fn deno_entry_wanted(name: &str) -> bool {
    name.replace('\\', "/").ends_with("deno.exe")
}

fn bootstrap_extract(
    bytes: &[u8],
    wanted: fn(&str) -> bool,
    dest: &Path,
) -> Result<(), String> {
    use std::io::Read;
    let reader = std::io::Cursor::new(bytes);
    let mut archive = zip::ZipArchive::new(reader).map_err(|e| e.to_string())?;
    for i in 0..archive.len() {
        let mut file = archive.by_index(i).map_err(|e| e.to_string())?;
        if file.is_dir() {
            continue;
        }
        let name = file.name().to_string();
        if !wanted(&name) {
            continue;
        }
        let base = name
            .replace('\\', "/")
            .rsplit('/')
            .next()
            .unwrap_or(&name)
            .to_string();
        let target = dest.join(&base);
        if target.exists() {
            continue;
        }
        let mut buf = Vec::new();
        file.read_to_end(&mut buf).map_err(|e| e.to_string())?;
        std::fs::write(&target, &buf).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Download any missing sidecars into bin_dir. Best effort: failures are
/// retried on the next launch, and the tools panel shows what is missing.
pub fn ensure_sidecars() {
    if !cfg!(windows) {
        return;
    }
    let bin = paths::bin_dir();
    if std::fs::create_dir_all(&bin).is_err() {
        return;
    }

    if !bin.join("yt-dlp.exe").is_file() {
        if let Ok(bytes) = bootstrap_download_verified(YTDLP_URL, YTDLP_SHA) {
            let _ = std::fs::write(bin.join("yt-dlp.exe"), &bytes);
        }
    }

    if !bin.join("ffmpeg.exe").is_file() || !bin.join("ffprobe.exe").is_file() {
        if let Ok(bytes) = bootstrap_download_verified(FFMPEG_URL, FFMPEG_SHA) {
            let _ = bootstrap_extract(&bytes, ffmpeg_entry_wanted, &bin);
        }
    }

    if !bin.join("deno.exe").is_file() {
        if let Ok(bytes) = bootstrap_download_verified(DENO_URL, DENO_SHA) {
            let _ = bootstrap_extract(&bytes, deno_entry_wanted, &bin);
        }
    }
}

#[cfg(test)]
mod bootstrap_tests {
    use super::*;

    #[test]
    fn picks_ffmpeg_bin_entries() {
        assert!(ffmpeg_entry_wanted(
            "ffmpeg-n9.1-7-gb19b76de55-win64-lgpl-shared-9.1/bin/ffmpeg.exe"
        ));
        assert!(ffmpeg_entry_wanted("x/bin/ffprobe.exe"));
        assert!(ffmpeg_entry_wanted("x/bin/avcodec-62.dll"));
        assert!(!ffmpeg_entry_wanted("x/doc/readme.txt"));
        assert!(!ffmpeg_entry_wanted("x/bin/sub/ffmpeg.exe"));
        assert!(!ffmpeg_entry_wanted("ffmpeg.exe"));
    }

    #[test]
    fn picks_deno_entry() {
        assert!(deno_entry_wanted("deno.exe"));
        assert!(deno_entry_wanted("deno/deno.exe"));
        assert!(!deno_entry_wanted("deno/README.md"));
    }
}
