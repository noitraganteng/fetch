use std::path::PathBuf;

/// Binaries, work dirs and caches live under the local app data folder.
/// Windows: %LOCALAPPDATA%\Fetch ; Linux: ~/.local/share/Fetch
pub fn local_data_root() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Fetch")
}

/// Config and logs live under the roaming app data folder.
/// Windows: %APPDATA%\Fetch ; Linux: ~/.config/Fetch
pub fn config_root() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Fetch")
}

pub fn bin_dir() -> PathBuf {
    local_data_root().join("bin")
}

pub fn work_root() -> PathBuf {
    local_data_root().join("work")
}

pub fn cache_dir() -> PathBuf {
    local_data_root().join("cache")
}

pub fn logs_dir() -> PathBuf {
    config_root().join("logs")
}

pub fn settings_path() -> PathBuf {
    config_root().join("config.json")
}

pub fn jobs_path() -> PathBuf {
    config_root().join("jobs.json")
}

pub fn exe_name(base: &str) -> String {
    if cfg!(windows) {
        format!("{base}.exe")
    } else {
        base.to_string()
    }
}

pub fn ensure_dirs() -> std::io::Result<()> {
    for dir in [
        local_data_root(),
        config_root(),
        bin_dir(),
        work_root(),
        cache_dir(),
        logs_dir(),
    ] {
        std::fs::create_dir_all(dir)?;
    }
    Ok(())
}

pub fn default_download_dir() -> PathBuf {
    dirs::video_dir()
        .or_else(|| dirs::home_dir().map(|home| home.join("Videos")))
        .unwrap_or_else(|| PathBuf::from("."))
}
