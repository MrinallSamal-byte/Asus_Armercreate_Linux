//! Daemon configuration management

use anyhow::Result;
use directories::ProjectDirs;
use log::warn;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Daemon configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonConfig {
    /// Path to profiles directory
    pub profiles_dir: PathBuf,
    /// Default profile to load on startup
    pub default_profile: String,
    /// Enable debug logging
    pub debug: bool,
    /// Poll interval for system monitoring (milliseconds)
    pub poll_interval_ms: u64,
    /// Whether to integrate with asusctl if available
    pub use_asusctl: bool,
    /// Whether to integrate with supergfxctl for GPU switching
    pub use_supergfxctl: bool,
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self {
            profiles_dir: Self::default_profiles_dir(),
            default_profile: "Balanced".to_string(),
            debug: false,
            poll_interval_ms: 1000,
            use_asusctl: true,
            use_supergfxctl: true,
        }
    }
}

impl DaemonConfig {
    /// Load configuration from the default system/user path, or return a safe default.
    pub fn load() -> Result<Self> {
        let config_path = Self::config_file_path();
        Self::load_from(&config_path)
    }

    /// Load configuration from an explicit path, or return a safe default.
    ///
    /// If the config file is missing the default is written to disk so that
    /// subsequent runs can edit it. If the file exists but is malformed (e.g.
    /// due to a partial write) a warning is logged and the in-memory default is
    /// returned — the daemon continues to run with safe settings rather than
    /// failing to start.
    pub fn load_from(config_path: &Path) -> Result<Self> {
        if config_path.exists() {
            match fs::read_to_string(config_path) {
                Ok(content) => match serde_json::from_str::<DaemonConfig>(&content) {
                    Ok(mut config) => {
                        if config.poll_interval_ms < 100 {
                            warn!(
                                "Configured poll_interval_ms was {}, increasing to 100ms",
                                config.poll_interval_ms
                            );
                            config.poll_interval_ms = 100;
                        }
                        if config.default_profile.trim().is_empty() {
                            warn!(
                                "Configured default_profile was empty/whitespace; falling back to \"Balanced\""
                            );
                            config.default_profile = "Balanced".to_string();
                        }
                        return Ok(config);
                    }
                    Err(e) => {
                        warn!(
                            "Config file {:?} is malformed ({}); using defaults",
                            config_path, e
                        );
                        return Ok(Self::default());
                    }
                },
                Err(e) => {
                    warn!(
                        "Cannot read config file {:?} ({}); using defaults",
                        config_path, e
                    );
                    return Ok(Self::default());
                }
            }
        }

        // File does not exist yet — write the defaults so the user can edit them.
        let config = Self::default();
        if let Err(e) = config.save_to(config_path) {
            warn!("Could not write default config to {:?}: {}", config_path, e);
        }
        Ok(config)
    }

    /// Save configuration to the default path
    pub fn save(&self) -> Result<()> {
        let config_path = Self::config_file_path();
        self.save_to(&config_path)
    }

    /// Atomically save configuration to an explicit path
    pub fn save_to(&self, config_path: &Path) -> Result<()> {
        if let Some(parent) = config_path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }

        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let file_name = config_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("daemon.json");
        let temp_path = config_path.with_file_name(format!(
            ".{}.{}.{}.tmp",
            file_name,
            std::process::id(),
            seq
        ));

        let content = serde_json::to_string_pretty(self)?;
        fs::write(&temp_path, content)?;
        if let Err(e) = fs::rename(&temp_path, config_path) {
            let _ = fs::remove_file(&temp_path);
            return Err(anyhow::anyhow!("Failed to rename config file: {}", e));
        }
        Ok(())
    }

    fn effective_uid_from_proc_status(content: &str) -> Option<u32> {
        for line in content.lines() {
            if let Some(rest) = line.strip_prefix("Uid:") {
                // /proc/self/status Uid line: <real> <effective> <saved> <fs>
                return rest.split_whitespace().nth(1)?.parse::<u32>().ok();
            }
        }
        None
    }

    fn effective_uid_is_root() -> bool {
        fs::read_to_string("/proc/self/status")
            .ok()
            .and_then(|content| Self::effective_uid_from_proc_status(&content))
            .map(|euid| euid == 0)
            .unwrap_or(false)
    }

    fn first_non_empty_dir(env_val: Option<&str>) -> Option<PathBuf> {
        env_val
            .and_then(|raw| raw.split(':').find(|s| !s.trim().is_empty()))
            .map(|s| PathBuf::from(s.trim()))
    }

    fn resolve_config_file_path(
        config_dir_env: Option<&str>,
        is_root: bool,
        proj_config_dir: Option<&Path>,
    ) -> PathBuf {
        if let Some(dir) = Self::first_non_empty_dir(config_dir_env) {
            return dir.join("daemon.json");
        }
        if is_root {
            return PathBuf::from("/etc/asus-armoury/daemon.json");
        }
        if let Some(dir) = proj_config_dir {
            dir.join("daemon.json")
        } else {
            PathBuf::from("/etc/asus-armoury/daemon.json")
        }
    }

    fn resolve_profiles_dir(
        state_dir_env: Option<&str>,
        is_root: bool,
        proj_data_dir: Option<&Path>,
    ) -> PathBuf {
        if let Some(dir) = Self::first_non_empty_dir(state_dir_env) {
            return dir.join("profiles");
        }
        if is_root {
            return PathBuf::from("/var/lib/asus-armoury/profiles");
        }
        if let Some(dir) = proj_data_dir {
            dir.join("profiles")
        } else {
            PathBuf::from("/var/lib/asus-armoury/profiles")
        }
    }

    /// Get the configuration file path
    pub fn config_file_path() -> PathBuf {
        let env_dir = std::env::var("CONFIGURATION_DIRECTORY").ok();
        let is_root = Self::effective_uid_is_root();
        let proj_dirs = ProjectDirs::from("org", "asuslinux", "armoury");
        Self::resolve_config_file_path(
            env_dir.as_deref(),
            is_root,
            proj_dirs.as_ref().map(|p| p.config_dir()),
        )
    }

    /// Get the default profiles directory
    fn default_profiles_dir() -> PathBuf {
        let env_dir = std::env::var("STATE_DIRECTORY").ok();
        let is_root = Self::effective_uid_is_root();
        let proj_dirs = ProjectDirs::from("org", "asuslinux", "armoury");
        Self::resolve_profiles_dir(
            env_dir.as_deref(),
            is_root,
            proj_dirs.as_ref().map(|p| p.data_dir()),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let id = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "asus_armoury_cfg_test_{}_{}_{}",
                label,
                std::process::id(),
                id
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn load_from_creates_default_and_clamps_values() {
        let tmp = TempDir::new("load_save");
        let cfg_path = tmp.path.join("nested/daemon.json");

        // Missing file -> creates default on disk
        let created = DaemonConfig::load_from(&cfg_path).unwrap();
        assert_eq!(created.default_profile, "Balanced");
        assert!(cfg_path.exists());

        // Write config with poll_interval_ms < 100 and whitespace default_profile
        let custom = DaemonConfig {
            profiles_dir: tmp.path.join("profiles"),
            default_profile: "   ".to_string(),
            debug: true,
            poll_interval_ms: 10,
            use_asusctl: false,
            use_supergfxctl: false,
        };
        custom.save_to(&cfg_path).unwrap();

        let loaded = DaemonConfig::load_from(&cfg_path).unwrap();
        assert_eq!(loaded.poll_interval_ms, 100);
        assert_eq!(loaded.default_profile, "Balanced");
        assert!(loaded.debug);
        assert!(!loaded.use_asusctl);
        assert!(!loaded.use_supergfxctl);
    }

    #[test]
    fn malformed_config_falls_back_to_defaults() {
        let tmp = TempDir::new("malformed");
        let cfg_path = tmp.path.join("daemon.json");
        fs::write(&cfg_path, "{ not valid json").unwrap();

        let loaded = DaemonConfig::load_from(&cfg_path).unwrap();
        assert_eq!(loaded.default_profile, "Balanced");
        assert_eq!(loaded.poll_interval_ms, 1000);
    }

    #[test]
    fn effective_uid_parses_proc_status() {
        let root_status = "Name:\tasus-armoury\nUid:\t1000\t0\t0\t0\nGid:\t0\t0\t0\t0\n";
        assert_eq!(
            DaemonConfig::effective_uid_from_proc_status(root_status),
            Some(0)
        );

        let user_status = "Name:\tasus-armoury\nUid:\t1000\t1000\t1000\t1000\n";
        assert_eq!(
            DaemonConfig::effective_uid_from_proc_status(user_status),
            Some(1000)
        );
    }

    #[test]
    fn path_resolution_precedence_matches_spec() {
        let proj_cfg = Path::new("/home/alice/.config/armoury");
        let proj_data = Path::new("/home/alice/.local/share/armoury");

        // 1. Systemd env vars override root and ProjectDirs
        assert_eq!(
            DaemonConfig::resolve_config_file_path(Some("/etc/asus-armoury"), true, Some(proj_cfg)),
            PathBuf::from("/etc/asus-armoury/daemon.json")
        );
        assert_eq!(
            DaemonConfig::resolve_profiles_dir(
                Some("/var/lib/asus-armoury"),
                false,
                Some(proj_data)
            ),
            PathBuf::from("/var/lib/asus-armoury/profiles")
        );

        // 2. Empty env var + root -> system paths
        assert_eq!(
            DaemonConfig::resolve_config_file_path(Some(""), true, Some(proj_cfg)),
            PathBuf::from("/etc/asus-armoury/daemon.json")
        );
        assert_eq!(
            DaemonConfig::resolve_profiles_dir(None, true, Some(proj_data)),
            PathBuf::from("/var/lib/asus-armoury/profiles")
        );

        // 3. Non-root without env -> ProjectDirs, else system fallback
        assert_eq!(
            DaemonConfig::resolve_config_file_path(None, false, Some(proj_cfg)),
            PathBuf::from("/home/alice/.config/armoury/daemon.json")
        );
        assert_eq!(
            DaemonConfig::resolve_profiles_dir(None, false, Some(proj_data)),
            PathBuf::from("/home/alice/.local/share/armoury/profiles")
        );
        assert_eq!(
            DaemonConfig::resolve_config_file_path(None, false, None),
            PathBuf::from("/etc/asus-armoury/daemon.json")
        );
        assert_eq!(
            DaemonConfig::resolve_profiles_dir(None, false, None),
            PathBuf::from("/var/lib/asus-armoury/profiles")
        );
    }
}
