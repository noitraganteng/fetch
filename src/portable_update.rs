//! Self-update for the portable Windows build.
//!
//! The portable exe (a raw copy of the built binary) updates itself here:
//! fetch `portable.json` from the latest GitHub release, download the new
//! exe, verify SHA-256 + minisign signature, rename the running exe aside,
//! move the new one into place and relaunch. The `.old` file is cleaned up
//! on the next start.

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

const MANIFEST_URL: &str =
    "https://github.com/noitradesu21-lang/fetch/releases/latest/download/portable.json";
const UA: &str = "Fetch (portable updater)";
const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
// Minisign public key of the release signing key (TAURI_SIGNING_PRIVATE_KEY in CI).
const PUBKEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDYxRDI5MkI1Mzk4OUFDODEKUldTQnJJazV0WkxTWVM2Rk05eVdjaGRBaXN0YmtEMkFzcUZ5ajJPSWk0VUZ3SEtIYVhUNUY5Q3AK";

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct PortableStatus {
    pub portable: bool,
    pub version: String,
    pub latest_version: Option<String>,
    pub update_available: bool,
    pub error: Option<String>,
}

#[derive(Deserialize, Debug)]
struct Manifest {
    version: String,
    url: String,
    sha256: String,
    signature: String,
}

fn base_status() -> PortableStatus {
    PortableStatus {
        portable: is_portable(),
        version: CURRENT_VERSION.to_string(),
        latest_version: None,
        update_available: false,
        error: None,
    }
}

pub fn status() -> PortableStatus {
    base_status()
}

pub fn is_portable() -> bool {
    if !cfg!(windows) {
        return false;
    }
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let install_dir = dirs::data_local_dir().map(|d| d.join("Programs").join("Fetch"));
    portable_from_paths(&exe, install_dir.as_deref())
}

/// Pure decision logic (kept platform-free so it can be unit tested):
/// portable when the file name says so, or when the exe does not live in
/// the NSIS per-user install directory.
fn portable_from_paths(exe: &Path, install_dir: Option<&Path>) -> bool {
    let name = exe
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if name.contains("portable") {
        return true;
    }
    let Some(install) = install_dir else {
        return false;
    };
    !paths_equal(exe.parent(), install)
}

fn paths_equal(a: Option<&Path>, b: &Path) -> bool {
    let Some(a) = a else {
        return false;
    };
    let canon = |p: &Path| -> String {
        let resolved = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        resolved
            .to_string_lossy()
            .trim_start_matches("\\\\?\\")
            .to_lowercase()
    };
    canon(a) == canon(b)
}

fn parse_version(text: &str) -> Vec<u64> {
    text.trim()
        .trim_start_matches('v')
        .split('.')
        .map(|part| {
            part.chars()
                .take_while(|c| c.is_ascii_digit())
                .collect::<String>()
                .parse::<u64>()
                .unwrap_or(0)
        })
        .collect()
}

fn version_newer(candidate: &str, current: &str) -> bool {
    let cand = parse_version(candidate);
    let cur = parse_version(current);
    let len = cand.len().max(cur.len());
    for i in 0..len {
        let a = cand.get(i).copied().unwrap_or(0);
        let b = cur.get(i).copied().unwrap_or(0);
        if a != b {
            return a > b;
        }
    }
    false
}

fn fetch_manifest() -> Result<Manifest, String> {
    let response = ureq::get(MANIFEST_URL)
        .set("User-Agent", UA)
        .timeout(Duration::from_secs(30))
        .call()
        .map_err(|e| format!("Could not reach GitHub: {e}"))?;
    response
        .into_json::<Manifest>()
        .map_err(|e| format!("The portable update manifest was unreadable: {e}"))
}

fn fetch_bytes(url: &str) -> Result<Vec<u8>, String> {
    let response = ureq::get(url)
        .set("User-Agent", UA)
        .timeout(Duration::from_secs(300))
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

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn verify_signature(data: &[u8], signature_b64: &str) -> Result<(), String> {
    let pubkey_text = String::from_utf8(
        BASE64
            .decode(PUBKEY)
            .map_err(|e| format!("Update public key is unreadable: {e}"))?,
    )
    .map_err(|e| format!("Update public key is unreadable: {e}"))?;
    let public_key = minisign_verify::PublicKey::decode(&pubkey_text)
        .map_err(|e| format!("Update public key is invalid: {e}"))?;
    let signature_text = String::from_utf8(
        BASE64
            .decode(signature_b64.trim())
            .map_err(|e| format!("Update signature is unreadable: {e}"))?,
    )
    .map_err(|e| format!("Update signature is unreadable: {e}"))?;
    let signature = minisign_verify::Signature::decode(&signature_text)
        .map_err(|e| format!("Update signature is invalid: {e}"))?;
    public_key
        .verify(data, &signature, true)
        .map_err(|e| format!("Update signature verification failed: {e}"))
}

fn sibling_with_suffix(exe: &Path, suffix: &str) -> PathBuf {
    let mut os = exe.as_os_str().to_owned();
    os.push(suffix);
    PathBuf::from(os)
}

pub fn check() -> PortableStatus {
    let mut current = base_status();
    match fetch_manifest() {
        Ok(manifest) => {
            current.update_available = version_newer(&manifest.version, CURRENT_VERSION);
            current.latest_version = Some(manifest.version);
        }
        Err(error) => current.error = Some(error),
    }
    current
}

/// On a real update the new build is launched and `exit` is called so this
/// instance can close; it is not called when already current.
pub fn apply(exit: impl FnOnce()) -> Result<PortableStatus, String> {
    let manifest = fetch_manifest()?;
    if !version_newer(&manifest.version, CURRENT_VERSION) {
        let mut current = base_status();
        current.latest_version = Some(manifest.version);
        return Ok(current);
    }

    let bytes = fetch_bytes(&manifest.url)?;
    let actual = sha256_hex(&bytes);
    if !actual.eq_ignore_ascii_case(manifest.sha256.trim()) {
        return Err(format!(
            "Checksum mismatch (expected {}, got {actual}). The portable build was not replaced.",
            manifest.sha256
        ));
    }
    verify_signature(&bytes, &manifest.signature)?;
    if bytes.len() < 2 || &bytes[..2] != b"MZ" {
        return Err("The downloaded file is not a Windows executable.".to_string());
    }

    let exe = std::env::current_exe().map_err(|e| format!("Could not locate Fetch.exe: {e}"))?;
    let new_file = sibling_with_suffix(&exe, ".new");
    let old_file = sibling_with_suffix(&exe, ".old");

    std::fs::write(&new_file, &bytes)
        .map_err(|e| format!("Could not write the new build next to Fetch.exe: {e}"))?;

    // A running exe cannot be overwritten on Windows, but it can be renamed.
    let _ = std::fs::remove_file(&old_file);
    std::fs::rename(&exe, &old_file)
        .map_err(|e| format!("Could not move the current build aside: {e}"))?;
    if let Err(error) = std::fs::rename(&new_file, &exe) {
        let _ = std::fs::rename(&old_file, &exe);
        let _ = std::fs::remove_file(&new_file);
        return Err(format!(
            "Could not swap in the new build: {error}. The current build was restored."
        ));
    }

    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::Command::new(&exe)
        .args(&args)
        .spawn()
        .map_err(|e| format!("Updated, but could not relaunch Fetch: {e}"))?;
    exit();

    let mut current = base_status();
    current.version = manifest.version.clone();
    current.latest_version = Some(manifest.version);
    Ok(current)
}

/// Remove the previous build left behind by a portable update, plus any
/// half-downloaded `.new` file from an interrupted update.
pub fn startup_cleanup() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::fs::remove_file(sibling_with_suffix(&exe, ".old"));
        let _ = std::fs::remove_file(sibling_with_suffix(&exe, ".new"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_versions() {
        assert!(version_newer("0.3.7", "0.3.6"));
        assert!(version_newer("v0.4.0", "0.3.9"));
        assert!(version_newer("1.0", "0.9.9"));
        assert!(!version_newer("0.3.6", "0.3.6"));
        assert!(!version_newer("0.3.5", "0.3.6"));
        assert!(!version_newer("0.3", "0.3.0"));
    }

    #[test]
    fn detects_portable_by_name() {
        let exe = Path::new("C:/Users/x/Downloads/Fetch_0.3.6_x64-portable.exe");
        let install = Path::new("C:/Users/x/AppData/Local/Programs/Fetch");
        assert!(portable_from_paths(exe, Some(install)));
    }

    #[test]
    fn detects_installed_build() {
        let exe = Path::new("C:/Users/x/AppData/Local/Programs/Fetch/Fetch.exe");
        let install = Path::new("C:/Users/x/AppData/Local/Programs/Fetch");
        assert!(!portable_from_paths(exe, Some(install)));
    }

    #[test]
    fn treats_other_folders_as_portable() {
        let exe = Path::new("D:/Tools/Fetch.exe");
        let install = Path::new("C:/Users/x/AppData/Local/Programs/Fetch");
        assert!(portable_from_paths(exe, Some(install)));
    }


    #[test]
    fn verifies_real_minisign_signature() {
        // Signed with the project's updater key over b"fetch-portable-test-payload".
        let sig = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVTQnJJazV0WkxTWWNSVmYyZ1ZPZ2VzZkdnRWRDamgyMEpTTXpMZEc3VVo2UGNqZGJ2MEgzQVJ1UGNtZEFNZzJSWmh6alJ5RmRBNGFUc0Z3SmFhalJ2S25zQ0RZOEJSYVFzPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk2MTQ1MTI0CWZpbGU6cGF5bG9hZC5iaW4KUFdMTk5aN0wyNGkxUkpDSjdqSjNQazkvUGtkMk1XRzNMc1N3c010eEY0eTZLc0dqdHBETE9jenRkZDIwck9neDcwU3FXTm5mUXRmZld4ajdCWHk0QkE9PQo=";
        assert!(verify_signature(b"fetch-portable-test-payload", sig).is_ok());
        assert!(verify_signature(b"tampered", sig).is_err());
    }


    /// Manual release check: PORTABLE_FILE=/path/to.exe PORTABLE_SIG=<b64> cargo test -- --ignored
    #[test]
    #[ignore]
    fn verifies_release_portable_signature() {
        let file = std::env::var("PORTABLE_FILE").expect("PORTABLE_FILE not set");
        let sig = std::env::var("PORTABLE_SIG").expect("PORTABLE_SIG not set");
        let bytes = std::fs::read(&file).expect("could not read PORTABLE_FILE");
        verify_signature(&bytes, &sig).expect("release signature did not verify");
    }

    #[test]
    fn sibling_suffix_appends_to_full_name() {
        let exe = Path::new("C:/x/Fetch_0.3.6_x64-portable.exe");
        assert_eq!(
            sibling_with_suffix(exe, ".new"),
            PathBuf::from("C:/x/Fetch_0.3.6_x64-portable.exe.new")
        );
    }
}
