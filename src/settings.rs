use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use crate::paths;

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub download_dir: String,
    pub filename_template: String,
    pub audio_format: String,
    pub max_concurrent: usize,
    pub engine_channel: String,
    pub use_js_runtime: bool,
    pub keep_partial_on_cancel: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            download_dir: paths::default_download_dir().to_string_lossy().to_string(),
            filename_template: "%(title)s [%(id)s].%(ext)s".to_string(),
            audio_format: "mp3".to_string(),
            max_concurrent: 2,
            engine_channel: "nightly".to_string(),
            use_js_runtime: true,
            keep_partial_on_cancel: false,
        }
    }
}

impl Settings {
    pub fn sanitized(mut self) -> Self {
        if self.download_dir.trim().is_empty() {
            self.download_dir = paths::default_download_dir().to_string_lossy().to_string();
        }
        if self.filename_template.trim().is_empty() {
            self.filename_template = "%(title)s [%(id)s].%(ext)s".to_string();
        }
        if !["mp3", "m4a", "opus", "best"].contains(&self.audio_format.as_str()) {
            self.audio_format = "mp3".to_string();
        }
        self.max_concurrent = self.max_concurrent.clamp(1, 4);
        if !["nightly", "stable"].contains(&self.engine_channel.as_str()) {
            self.engine_channel = "nightly".to_string();
        }
        self
    }

    pub fn download_path(&self) -> PathBuf {
        PathBuf::from(&self.download_dir)
    }
}

pub fn load() -> Settings {
    let path = paths::settings_path();
    match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str::<Settings>(&text)
            .map(Settings::sanitized)
            .unwrap_or_default(),
        Err(_) => Settings::default(),
    }
}

pub fn save(settings: &Settings) -> Result<(), String> {
    let path = paths::settings_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let text = serde_json::to_string_pretty(settings).map_err(|e| e.to_string())?;
    std::fs::write(&path, text).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_invalid_values() {
        let mut settings = Settings::default();
        settings.download_dir = "  ".to_string();
        settings.filename_template = "".to_string();
        settings.audio_format = "flac".to_string();
        settings.max_concurrent = 99;
        settings.engine_channel = "beta".to_string();
        let fixed = settings.sanitized();
        assert!(!fixed.download_dir.trim().is_empty());
        assert_eq!(fixed.filename_template, "%(title)s [%(id)s].%(ext)s");
        assert_eq!(fixed.audio_format, "mp3");
        assert_eq!(fixed.max_concurrent, 4);
        assert_eq!(fixed.engine_channel, "nightly");
    }

    #[test]
    fn keeps_valid_values() {
        let mut settings = Settings::default();
        settings.audio_format = "opus".to_string();
        settings.max_concurrent = 1;
        settings.engine_channel = "stable".to_string();
        let fixed = settings.sanitized();
        assert_eq!(fixed.audio_format, "opus");
        assert_eq!(fixed.max_concurrent, 1);
        assert_eq!(fixed.engine_channel, "stable");
    }
}
