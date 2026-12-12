use serde::Serialize;
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::paths;
use crate::settings::Settings;
use crate::sidecar;

const UA: &str = "Fetch/0.1 (desktop downloader; +https://github.com/yt-dlp/yt-dlp)";

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct EngineStatus {
    pub version: Option<String>,
    pub path: Option<String>,
    pub channel: String,
    pub latest_tag: Option<String>,
    pub update_available: bool,
    pub error: Option<String>,
}

fn repo(channel: &str) -> &'static str {
    if channel == "stable" {
        "yt-dlp/yt-dlp"
    } else {
        "yt-dlp/yt-dlp-nightly-builds"
    }
}

fn asset_name() -> &'static str {
    if cfg!(windows) {
        "yt-dlp.exe"
    } else {
        "yt-dlp_linux"
    }
}

fn target_path() -> PathBuf {
    paths::bin_dir().join(paths::exe_name("yt-dlp"))
}

fn prev_path() -> PathBuf {
    paths::bin_dir().join(if cfg!(windows) {
        "yt-dlp.prev.exe"
    } else {
        "yt-dlp.prev"
    })
}

fn new_path() -> PathBuf {
    paths::bin_dir().join(if cfg!(windows) {
        "yt-dlp.new.exe"
    } else {
        "yt-dlp.new"
    })
}

fn fetch_json(url: &str) -> Result<serde_json::Value, String> {
    let response = ureq::get(url)
        .set("User-Agent", UA)
        .set("Accept", "application/vnd.github+json")
        .timeout(Duration::from_secs(30))
        .call()
        .map_err(|e| format!("Could not reach GitHub: {e}"))?;
    response
        .into_json::<serde_json::Value>()
        .map_err(|e| format!("GitHub returned unreadable data: {e}"))
}

fn fetch_bytes(url: &str) -> Result<Vec<u8>, String> {
    let response = ureq::get(url)
        .set("User-Agent", UA)
        .timeout(Duration::from_secs(180))
        .call()
        .map_err(|e| format!("Download failed: {e}"))?;
    let mut reader = response.into_reader().take(300 * 1024 * 1024);
    let mut buffer = Vec::new();
    reader
        .read_to_end(&mut buffer)
        .map_err(|e| format!("Download was interrupted: {e}"))?;
    if buffer.is_empty() {
        return Err("Downloaded an empty file.".to_string());
    }
    Ok(buffer)
}

/// Returns (tag, engine asset URL, checksum asset URL) from the same release.
fn fetch_release(channel: &str) -> Result<(String, String, String), String> {
    let url = format!(
        "https://api.github.com/repos/{}/releases/latest",
        repo(channel)
    );
    let value = fetch_json(&url)?;
    let tag = value
        .get("tag_name")
        .and_then(|v| v.as_str())
        .ok_or("The release has no tag.")?
        .to_string();
    let assets = value
        .get("assets")
        .and_then(|v| v.as_array())
        .ok_or("The release has no assets.")?;
    let mut engine_url = None;
    let mut sums_url = None;
    for asset in assets {
        let name = asset.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let url = asset
            .get("browser_download_url")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if name == asset_name() {
            engine_url = Some(url.to_string());
        }
        if name == "SHA2-256SUMS" {
            sums_url = Some(url.to_string());
        }
    }
    let engine_url = engine_url.ok_or_else(|| format!("Release {tag} has no {} asset.", asset_name()))?;
    let sums_url = sums_url.ok_or_else(|| format!("Release {tag} has no SHA2-256SUMS asset."))?;
    Ok((tag, engine_url, sums_url))
}

fn parse_checksums(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.splitn(2, char::is_whitespace);
        let hash = parts.next().unwrap_or("").trim();
        let name = parts.next().unwrap_or("").trim().trim_start_matches('*');
        if hash.len() == 64 && !name.is_empty() {
            out.push((name.to_string(), hash.to_lowercase()));
        }
    }
    out
}

fn find_checksum(text: &str, filename: &str) -> Option<String> {
    parse_checksums(text)
        .into_iter()
        .find(|(name, _)| name == filename || name.ends_with(&format!("/{filename}")))
        .map(|(_, hash)| hash)
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub fn status(settings: &Settings) -> EngineStatus {
    let path = sidecar::engine_path();
    let version = sidecar::engine_version();
    let error = if path.is_none() {
        Some("yt-dlp was not found in bin/ or on PATH.".to_string())
    } else {
        None
    };
    EngineStatus {
        version,
        path: path.map(|p| p.to_string_lossy().to_string()),
        channel: settings.engine_channel.clone(),
        latest_tag: None,
        update_available: false,
        error,
    }
}

pub fn check(settings: &Settings) -> EngineStatus {
    let mut current = status(settings);
    match fetch_release(&settings.engine_channel) {
        Ok((tag, _, _)) => {
            current.update_available = current.version.as_deref() != Some(tag.as_str());
            current.latest_tag = Some(tag);
        }
        Err(error) => current.error = Some(error),
    }
    current
}

pub fn apply(settings: &Settings) -> Result<EngineStatus, String> {
    let (tag, engine_url, sums_url) = fetch_release(&settings.engine_channel)?;
    let bytes = fetch_bytes(&engine_url)?;
    let sums = String::from_utf8_lossy(&fetch_bytes(&sums_url)?).to_string();
    let expected = find_checksum(&sums, asset_name())
        .ok_or_else(|| format!("SHA2-256SUMS has no entry for {}.", asset_name()))?;
    let actual = sha256_hex(&bytes);
    if expected != actual {
        return Err(format!(
            "Checksum mismatch (expected {expected}, got {actual}). The engine was not replaced."
        ));
    }

    std::fs::create_dir_all(paths::bin_dir()).map_err(|e| e.to_string())?;
    let new_file = new_path();
    std::fs::write(&new_file, &bytes).map_err(|e| format!("Could not write the new engine: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&new_file, std::fs::Permissions::from_mode(0o755));
    }

    let smoke = match sidecar::version_of(&new_file, "--version") {
        Ok(version) if version.chars().any(|c| c.is_ascii_digit()) => version,
        Ok(_) => {
            let _ = std::fs::remove_file(&new_file);
            return Err("The downloaded engine failed its version smoke test.".to_string());
        }
        Err(error) => {
            let _ = std::fs::remove_file(&new_file);
            return Err(format!(
                "The downloaded engine failed its smoke test: {error}. The old build is untouched."
            ));
        }
    };

    let target = target_path();
    let prev = prev_path();
    if target.exists() {
        let _ = std::fs::remove_file(&prev);
        std::fs::rename(&target, &prev)
            .map_err(|e| format!("Could not move the old engine aside: {e}"))?;
    }
    if let Err(error) = std::fs::rename(&new_file, &target) {
        if prev.exists() {
            let _ = std::fs::rename(&prev, &target);
        }
        let _ = std::fs::remove_file(&new_file);
        return Err(format!(
            "Could not swap in the new engine: {error}. The old build was restored."
        ));
    }

    let version = sidecar::version_of(&target, "--version").unwrap_or(smoke);
    Ok(EngineStatus {
        version: Some(version),
        path: Some(target.to_string_lossy().to_string()),
        channel: settings.engine_channel.clone(),
        latest_tag: Some(tag),
        update_available: false,
        error: None,
    })
}

fn log_line(message: &str) {
    let _ = std::fs::create_dir_all(paths::logs_dir());
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let path = paths::logs_dir().join("engine.log");
    use std::io::Write;
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(file, "[{stamp}] {message}");
    }
}

/// If the current engine cannot even print its version, put the previous build
/// back before any job can start.
#[derive(Debug, PartialEq)]
enum RollbackAction {
    None,
    NoPrevious,
    Restore,
}

/// Decide what startup should do with whatever survived on disk. A crash
/// between the two renames leaves no `yt-dlp` but a valid `.prev`: that must
/// still restore instead of being treated as "nothing to do".
fn rollback_action(target_exists: bool, target_ok: bool, prev_exists: bool) -> RollbackAction {
    if target_exists && target_ok {
        return RollbackAction::None;
    }
    if prev_exists {
        RollbackAction::Restore
    } else if target_exists {
        RollbackAction::NoPrevious
    } else {
        RollbackAction::None
    }
}

fn restore_previous(target: &Path, prev: &Path) -> bool {
    let broken = paths::bin_dir().join("yt-dlp.broken");
    let _ = std::fs::remove_file(&broken);
    let had_target = target.exists();
    if had_target && std::fs::rename(target, &broken).is_err() {
        log_line("engine rollback failed: could not move the broken build aside");
        return false;
    }
    if std::fs::rename(prev, target).is_ok() {
        log_line(if had_target {
            "engine rolled back to the previous build after a failed version check"
        } else {
            "engine restored from the previous build after a missing executable"
        });
        let _ = std::fs::remove_file(&broken);
        true
    } else {
        if had_target {
            let _ = std::fs::rename(&broken, target);
        }
        log_line("engine rollback failed; the original build was restored");
        false
    }
}

pub fn startup_rollback() {
    let target = target_path();
    let prev = prev_path();
    let target_exists = target.exists();
    let target_ok = target_exists && sidecar::version_of(&target, "--version").is_ok();
    match rollback_action(target_exists, target_ok, prev.exists()) {
        RollbackAction::None => {}
        RollbackAction::NoPrevious => {
            log_line("engine failed its version check and no previous build is available");
        }
        RollbackAction::Restore => {
            restore_previous(&target, &prev);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HASH: &str = "622ed48023cac1daa52a3bf3a6ac38f03514de214b5f0fa069389fd0f6d17e5c";

    #[test]
    fn parses_sha2_sums_file() {
        let text = format!("{HASH}  yt-dlp.exe\n{HASH} *yt-dlp_linux\n# comment\nbad line\n");
        let parsed = parse_checksums(&text);
        assert_eq!(parsed.len(), 2);
        assert_eq!(find_checksum(&text, "yt-dlp.exe"), Some(HASH.to_string()));
        assert_eq!(find_checksum(&text, "missing.exe"), None);
    }

    #[test]
    fn hashes_bytes_with_sha256() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn rejects_short_hashes() {
        assert!(parse_checksums("abc  file.exe\n").is_empty());
    }

    #[test]
    fn restores_when_target_is_missing_and_prev_exists() {
        assert_eq!(rollback_action(false, false, true), RollbackAction::Restore);
    }

    #[test]
    fn restores_when_target_is_broken_and_prev_exists() {
        assert_eq!(rollback_action(true, false, true), RollbackAction::Restore);
    }

    #[test]
    fn reports_no_previous_build_when_target_is_broken() {
        assert_eq!(rollback_action(true, false, false), RollbackAction::NoPrevious);
    }

    #[test]
    fn does_nothing_when_target_is_healthy() {
        assert_eq!(rollback_action(true, true, true), RollbackAction::None);
    }

    #[test]
    fn does_nothing_when_both_builds_are_missing() {
        assert_eq!(rollback_action(false, false, false), RollbackAction::None);
    }
}
