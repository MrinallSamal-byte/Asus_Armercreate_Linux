//! Profile management for storing and loading user profiles

use asus_armoury_common::{
    ArmouryError, ArmouryResult, FanMode, GpuMode, PerformanceMode, Profile,
};
use log::{info, warn};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::config::DaemonConfig;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Profile manager handling loading, saving, and applying profiles
pub struct ProfileManager {
    /// Directory where profiles are stored
    profiles_dir: PathBuf,
    /// Loaded profiles
    profiles: HashMap<String, Profile>,
    /// Source file path for each loaded/saved profile (prevents ghost files on name/filename mismatch)
    profile_paths: HashMap<String, PathBuf>,
    /// Currently active profile name
    current_profile: String,
}

impl Default for ProfileManager {
    fn default() -> Self {
        let mut manager = Self {
            profiles_dir: PathBuf::from("/tmp/asus-armoury/profiles"),
            profiles: HashMap::new(),
            profile_paths: HashMap::new(),
            current_profile: "Balanced".to_string(),
        };
        manager.create_default_profiles();
        manager
    }
}

impl ProfileManager {
    /// Create a new profile manager
    pub fn new(config: &DaemonConfig) -> ArmouryResult<Self> {
        let profiles_dir = config.profiles_dir.clone();

        // Ensure profiles directory exists
        if !profiles_dir.exists() {
            fs::create_dir_all(&profiles_dir)?;
        }

        let mut manager = Self {
            profiles_dir,
            profiles: HashMap::new(),
            profile_paths: HashMap::new(),
            current_profile: config.default_profile.clone(),
        };

        // Load existing profiles
        manager.load_profiles()?;

        // Create default profiles if none exist
        if manager.profiles.is_empty() {
            manager.create_default_profiles();
            manager.save_all_profiles()?;
        }

        manager.ensure_valid_current_profile();

        Ok(manager)
    }

    fn is_valid_profile_name(name: &str) -> bool {
        !name.is_empty()
            && !name.trim().is_empty()
            && name.trim() == name
            && name
                .chars()
                .all(|c| c.is_alphanumeric() || c == '_' || c == '-' || c == ' ')
    }

    fn validate_profile(profile: &Profile) -> ArmouryResult<()> {
        if !Self::is_valid_profile_name(&profile.name) {
            return Err(ArmouryError::InvalidValue(format!(
                "Invalid profile name: {}",
                profile.name
            )));
        }
        profile.validate().map_err(ArmouryError::InvalidValue)
    }

    fn ensure_valid_current_profile(&mut self) {
        if self.profiles.contains_key(&self.current_profile) {
            return;
        }
        let fallback = if self.profiles.contains_key("Balanced") {
            "Balanced".to_string()
        } else {
            self.profiles
                .keys()
                .min()
                .cloned()
                .unwrap_or_else(|| "Balanced".to_string())
        };
        warn!(
            "Configured/current profile \"{}\" not found; falling back to \"{}\"",
            self.current_profile, fallback
        );
        self.current_profile = fallback;
    }

    /// Create default profiles
    fn create_default_profiles(&mut self) {
        // Gaming profile
        let gaming = Profile {
            name: "Gaming".to_string(),
            performance_mode: PerformanceMode::Turbo,
            gpu_mode: GpuMode::Dedicated,
            fan_mode: FanMode::Auto,
            fan_curve: None,
            rgb_settings: asus_armoury_common::RgbSettings {
                effect: asus_armoury_common::RgbEffect::Rainbow,
                color: asus_armoury_common::RgbColor::new(255, 0, 0),
                color_secondary: None,
                brightness: 100,
                speed: 75,
            },
            battery_settings: asus_armoury_common::BatterySettings { charge_limit: 100 },
        };

        // Work profile
        let work = Profile {
            name: "Work".to_string(),
            performance_mode: PerformanceMode::Balanced,
            gpu_mode: GpuMode::Integrated,
            fan_mode: FanMode::Auto,
            fan_curve: None,
            rgb_settings: asus_armoury_common::RgbSettings {
                effect: asus_armoury_common::RgbEffect::Static,
                color: asus_armoury_common::RgbColor::new(255, 255, 255),
                color_secondary: None,
                brightness: 50,
                speed: 50,
            },
            battery_settings: asus_armoury_common::BatterySettings { charge_limit: 80 },
        };

        // Silent profile
        let silent = Profile {
            name: "Silent".to_string(),
            performance_mode: PerformanceMode::Silent,
            gpu_mode: GpuMode::Integrated,
            fan_mode: FanMode::Auto,
            fan_curve: None,
            rgb_settings: asus_armoury_common::RgbSettings {
                effect: asus_armoury_common::RgbEffect::Off,
                color: asus_armoury_common::RgbColor::default(),
                color_secondary: None,
                brightness: 0,
                speed: 0,
            },
            battery_settings: asus_armoury_common::BatterySettings { charge_limit: 60 },
        };

        // Balanced profile
        let balanced = Profile {
            name: "Balanced".to_string(),
            performance_mode: PerformanceMode::Balanced,
            gpu_mode: GpuMode::Hybrid,
            fan_mode: FanMode::Auto,
            fan_curve: None,
            rgb_settings: asus_armoury_common::RgbSettings::default(),
            battery_settings: asus_armoury_common::BatterySettings { charge_limit: 100 },
        };

        self.profiles.insert("Gaming".to_string(), gaming);
        self.profiles.insert("Work".to_string(), work);
        self.profiles.insert("Silent".to_string(), silent);
        self.profiles.insert("Balanced".to_string(), balanced);
    }

    /// Load profiles from disk
    fn load_profiles(&mut self) -> ArmouryResult<()> {
        if !self.profiles_dir.exists() {
            return Ok(());
        }

        let entries = fs::read_dir(&self.profiles_dir)?;
        let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        paths.sort();

        for path in paths {
            if !path.is_file() || path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }

            let content = match fs::read_to_string(&path) {
                Ok(c) => c,
                Err(e) => {
                    warn!("Failed to read profile file {:?}: {}", path, e);
                    continue;
                }
            };

            let profile = match serde_json::from_str::<Profile>(&content) {
                Ok(p) => p,
                Err(e) => {
                    warn!("Failed to parse profile file {:?}: {}", path, e);
                    continue;
                }
            };

            if let Err(e) = Self::validate_profile(&profile) {
                warn!("Skipping invalid profile in {:?}: {}", path, e);
                continue;
            }

            info!("Loaded profile: {} ({:?})", profile.name, path);
            self.profile_paths.insert(profile.name.clone(), path);
            self.profiles.insert(profile.name.clone(), profile);
        }

        Ok(())
    }

    /// Save all profiles to disk
    fn save_all_profiles(&mut self) -> ArmouryResult<()> {
        let profiles: Vec<Profile> = self.profiles.values().cloned().collect();
        for profile in profiles {
            let path = self.save_profile_to_disk(&profile)?;
            self.profile_paths.insert(profile.name, path);
        }
        Ok(())
    }

    /// Save a single profile to disk atomically and return the target path
    fn save_profile_to_disk(&self, profile: &Profile) -> ArmouryResult<PathBuf> {
        let path = self.profiles_dir.join(format!("{}.json", profile.name));
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let temp_path = self.profiles_dir.join(format!(
            ".{}.{}.{}.json.tmp",
            profile.name,
            std::process::id(),
            seq
        ));
        let content = serde_json::to_string_pretty(profile).map_err(|e| {
            ArmouryError::ConfigError(format!("Failed to serialize profile: {}", e))
        })?;
        fs::write(&temp_path, content)?;
        if let Err(e) = fs::rename(&temp_path, &path) {
            let _ = fs::remove_file(&temp_path);
            return Err(ArmouryError::ConfigError(format!(
                "Failed to rename temp profile file: {}",
                e
            )));
        }
        Ok(path)
    }

    /// List all available profiles in deterministic name order
    pub fn list_profiles(&self) -> Vec<&Profile> {
        let mut list: Vec<&Profile> = self.profiles.values().collect();
        list.sort_by(|a, b| a.name.cmp(&b.name));
        list
    }

    /// Get a profile by name
    pub fn get_profile(&self, name: &str) -> Option<&Profile> {
        self.profiles.get(name)
    }

    /// Get current profile name
    pub fn current_profile_name(&self) -> &str {
        &self.current_profile
    }

    /// Set current profile by name.
    ///
    /// Returns `true` if the profile exists and was set, `false` if the name
    /// was not found (the current profile is left unchanged).
    pub fn set_current_profile(&mut self, name: &str) -> bool {
        if self.profiles.contains_key(name) {
            self.current_profile = name.to_string();
            true
        } else {
            warn!("Attempted to set unknown profile: {}", name);
            false
        }
    }

    /// Save or update a profile
    pub fn save_profile(&mut self, profile: Profile) -> ArmouryResult<()> {
        Self::validate_profile(&profile)?;
        let name = profile.name.clone();
        let target_path = self.save_profile_to_disk(&profile)?;

        if let Some(old_path) = self.profile_paths.insert(name.clone(), target_path.clone()) {
            if old_path != target_path && old_path.exists() {
                if let Err(e) = fs::remove_file(&old_path) {
                    warn!(
                        "Failed to remove stale profile file {:?} after saving {:?}: {}",
                        old_path, target_path, e
                    );
                }
            }
        }

        self.profiles.insert(name, profile);
        Ok(())
    }

    /// Delete a profile
    pub fn delete_profile(&mut self, name: &str) -> ArmouryResult<()> {
        if !Self::is_valid_profile_name(name) {
            return Err(ArmouryError::InvalidValue(format!(
                "Invalid profile name: {}",
                name
            )));
        }
        // Don't delete default profiles
        let default_profiles = ["Gaming", "Work", "Silent", "Balanced"];
        if default_profiles.contains(&name) {
            return Err(ArmouryError::InvalidValue(
                "Cannot delete default profiles".to_string(),
            ));
        }

        if self.profiles.remove(name).is_some() {
            if let Some(tracked_path) = self.profile_paths.remove(name) {
                if tracked_path.exists() {
                    fs::remove_file(&tracked_path)?;
                }
            }
            let canonical_path = self.profiles_dir.join(format!("{}.json", name));
            if canonical_path.exists() {
                fs::remove_file(&canonical_path)?;
            }

            if self.current_profile == name {
                self.ensure_valid_current_profile();
            }

            info!("Deleted profile: {}", name);
            Ok(())
        } else {
            Err(ArmouryError::InvalidValue(format!(
                "Profile not found: {}",
                name
            )))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use asus_armoury_common::BatterySettings;

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let id = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "asus_armoury_prof_test_{}_{}_{}",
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

    fn test_config(dir: &std::path::Path, default_profile: &str) -> DaemonConfig {
        DaemonConfig {
            profiles_dir: dir.to_path_buf(),
            default_profile: default_profile.to_string(),
            debug: false,
            poll_interval_ms: 1000,
            use_asusctl: false,
            use_supergfxctl: false,
        }
    }

    #[test]
    fn rejects_invalid_and_whitespace_profile_names() {
        let tmp = TempDir::new("invalid_names");
        let cfg = test_config(&tmp.path, "Balanced");
        let mut mgr = ProfileManager::new(&cfg).unwrap();

        for bad in ["", "   ", " Leading", "Trailing ", "../escape", "bad/name"] {
            let p = Profile {
                name: bad.to_string(),
                ..Default::default()
            };
            assert!(mgr.save_profile(p).is_err(), "expected error for {:?}", bad);
            assert!(mgr.delete_profile(bad).is_err());
        }

        // Also rejects invalid battery charge_limit via Profile::validate()
        let bad_battery = Profile {
            name: "CustomBadBat".to_string(),
            battery_settings: BatterySettings { charge_limit: 77 },
            ..Default::default()
        };
        assert!(mgr.save_profile(bad_battery).is_err());
    }

    #[test]
    fn mismatched_filename_is_deleted_and_not_resurrected() {
        let tmp = TempDir::new("ghost_file");
        let custom_file = tmp.path.join("custom_filename.json");
        let profile = Profile {
            name: "MyProfile".to_string(),
            ..Profile::default()
        };
        fs::write(
            &custom_file,
            serde_json::to_string_pretty(&profile).unwrap(),
        )
        .unwrap();

        // Also write a corrupt JSON file and an invalid traversal-name JSON file
        fs::write(tmp.path.join("corrupt.json"), "{ invalid json").unwrap();
        let bad_profile = Profile {
            name: "../evil".to_string(),
            ..Profile::default()
        };
        fs::write(
            tmp.path.join("bad_name.json"),
            serde_json::to_string_pretty(&bad_profile).unwrap(),
        )
        .unwrap();

        let cfg = test_config(&tmp.path, "MissingDefault");
        let mut mgr = ProfileManager::new(&cfg).unwrap();

        // MissingDefault falls back to existing profile (MyProfile)
        assert_eq!(mgr.current_profile_name(), "MyProfile");
        assert!(mgr.get_profile("../evil").is_none());

        // Overwriting MyProfile saves MyProfile.json and removes stale custom_filename.json
        mgr.save_profile(profile).unwrap();
        assert!(!custom_file.exists());
        assert!(tmp.path.join("MyProfile.json").exists());

        // Deleting MyProfile removes MyProfile.json and resets current_profile to an existing one
        let extra = Profile {
            name: "Balanced".to_string(),
            ..Profile::default()
        };
        mgr.save_profile(extra).unwrap();
        mgr.delete_profile("MyProfile").unwrap();
        assert!(!tmp.path.join("MyProfile.json").exists());
        assert_eq!(mgr.current_profile_name(), "Balanced");

        // Reloading from disk does not resurrect MyProfile
        let mgr2 = ProfileManager::new(&cfg).unwrap();
        assert!(mgr2.get_profile("MyProfile").is_none());
    }
}
