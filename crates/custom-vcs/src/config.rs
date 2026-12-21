//! Optional user configuration loaded from `%APPDATA%\Arke\arke_custom.json`.
//!
//! Call only from background threads (never on the UI thread).

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::SystemTime;

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

/// Root structure of `arke_custom.json`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct CustomFile {
    vcs: VcsConfig,
}

/// Settings controlling TortoiseOverlays VCS badge probing.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct VcsConfig {
    /// Master switch for VCS status badges.
    pub enabled: bool,
    /// When non-empty, only probe directories equal to or inside one of these paths.
    pub include_paths: Vec<PathBuf>,
    /// Directories equal to or inside any of these paths are never probed.
    pub exclude_paths: Vec<PathBuf>,
}

impl Default for VcsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            include_paths: Vec::new(),
            exclude_paths: Vec::new(),
        }
    }
}

struct CachedConfig {
    path: Option<PathBuf>,
    modified: Option<SystemTime>,
    config: VcsConfig,
}

static CACHE: OnceLock<Mutex<CachedConfig>> = OnceLock::new();

fn custom_config_path() -> Option<PathBuf> {
    if let Some(portable) = arke_platform::paths::portable_dir() {
        return Some(portable.join("arke_custom.json"));
    }
    arke_platform::paths::roaming_root().map(|root| {
        root.join(arke_platform::paths::APP_DIR)
            .join("arke_custom.json")
    })
}

/// Loads `arke_custom.json`, re-reading only when the file's modification time changes.
pub(crate) fn load() -> VcsConfig {
    let mut guard = CACHE
        .get_or_init(|| {
            Mutex::new(CachedConfig {
                path: custom_config_path(),
                modified: None,
                config: VcsConfig::default(),
            })
        })
        .lock();

    let Some(path) = guard.path.clone() else {
        return guard.config.clone();
    };
    let modified = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
    if modified == guard.modified && modified.is_some() {
        return guard.config.clone();
    }
    guard.modified = modified;
    guard.config = match modified {
        Some(_) => std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<CustomFile>(&text).ok())
            .map_or_else(VcsConfig::default, |file| file.vcs),
        None => VcsConfig::default(),
    };
    guard.config.clone()
}

/// Evaluates whether `dir` should be probed under `config`.
pub(crate) fn allows_dir(config: &VcsConfig, dir: &Path) -> bool {
    if !config.enabled || dir.as_os_str().is_empty() || arke_core::site::off_disk(dir) {
        return false;
    }
    let normalized = normalize_path(dir);
    if config
        .exclude_paths
        .iter()
        .any(|rule| matches_prefix(&normalized, &normalize_path(rule)))
    {
        return false;
    }
    if config.include_paths.is_empty() {
        return true;
    }
    config
        .include_paths
        .iter()
        .any(|rule| matches_prefix(&normalized, &normalize_path(rule)))
}

fn normalize_path(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('/', "\\");
    let lower = raw.to_ascii_lowercase();
    lower.trim_end_matches('\\').to_owned()
}

fn matches_prefix(dir: &str, prefix: &str) -> bool {
    if prefix.is_empty() {
        return false;
    }
    dir == prefix
        || dir
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with('\\'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_allows_local_and_skips_off_disk() {
        let cfg = VcsConfig::default();
        assert!(allows_dir(&cfg, Path::new(r"D:\work")));
        assert!(!allows_dir(&cfg, Path::new("")));
        assert!(!allows_dir(&cfg, Path::new("sftp://host/repo")));
    }

    #[test]
    fn include_and_exclude_rules_work() {
        let cfg = VcsConfig {
            enabled: true,
            include_paths: vec![PathBuf::from(r"D:\work"), PathBuf::from(r"D:\ai-work")],
            exclude_paths: vec![PathBuf::from(r"D:\work\secret")],
        };
        assert!(allows_dir(&cfg, Path::new(r"d:\work\aigc")));
        assert!(allows_dir(&cfg, Path::new(r"D:\ai-work\arke")));
        assert!(!allows_dir(&cfg, Path::new(r"D:\work\secret")));
        assert!(!allows_dir(&cfg, Path::new(r"D:\work\secret\sub")));
        assert!(!allows_dir(&cfg, Path::new(r"D:\work2")));
        assert!(!allows_dir(&cfg, Path::new(r"C:\Users")));
    }

    #[test]
    fn disabled_config_blocks_all_paths() {
        let cfg = VcsConfig {
            enabled: false,
            ..VcsConfig::default()
        };
        assert!(!allows_dir(&cfg, Path::new(r"D:\work")));
    }
}
