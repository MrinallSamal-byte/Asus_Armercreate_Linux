//! ASUS Armoury Crate Linux Daemon
//!
//! Background service providing hardware control for ASUS laptops via D-Bus.

use anyhow::Result;
use asus_armoury_common::{FanMode, SystemStatus};
use log::{info, warn};
use std::sync::Arc;
use tokio::sync::{watch, RwLock};

mod config;
mod dbus_server;
mod hardware;
mod profiles;

use config::DaemonConfig;
use hardware::HardwareController;
use profiles::ProfileManager;

/// Application state shared between D-Bus handlers
pub struct AppState {
    pub hardware: HardwareController,
    pub profiles: ProfileManager,
    pub config: DaemonConfig,
    pub cached_status: Arc<RwLock<SystemStatus>>,
}

impl AppState {
    pub fn new() -> Result<Self> {
        let config = DaemonConfig::load()?;
        Ok(Self::new_with_config(config))
    }

    pub fn new_with_config(config: DaemonConfig) -> Self {
        let hardware = match HardwareController::new_with_full_config(
            config.use_asusctl,
            config.use_supergfxctl,
        ) {
            Ok(hw) => hw,
            Err(e) => {
                warn!("Failed to initialize hardware: {}", e);
                warn!("Running in limited mode - some features may not be available");
                HardwareController::dummy()
            }
        };

        Self::new_with_parts(config, hardware)
    }

    pub fn new_with_parts(config: DaemonConfig, hardware: HardwareController) -> Self {
        let mut profiles = match ProfileManager::new(&config) {
            Ok(p) => p,
            Err(e) => {
                warn!(
                    "Failed to initialize profile manager ({}); using built-in default profiles",
                    e
                );
                ProfileManager::default()
            }
        };

        Self::apply_startup_profile(&hardware, &mut profiles, &config.default_profile);

        let initial_status = hardware.get_system_status();
        let cached_status = Arc::new(RwLock::new(initial_status));

        Self {
            hardware,
            profiles,
            config,
            cached_status,
        }
    }

    fn apply_startup_profile(
        hardware: &HardwareController,
        profiles: &mut ProfileManager,
        default_profile_name: &str,
    ) {
        let Some(profile) = profiles.get_profile(default_profile_name).cloned() else {
            warn!(
                "Default profile \"{}\" not found; keeping \"{}\"",
                default_profile_name,
                profiles.current_profile_name()
            );
            return;
        };

        if let Err(e) = profile.validate() {
            warn!(
                "Default profile \"{}\" failed validation ({}); skipping startup apply",
                profile.name, e
            );
            return;
        }

        let caps = &hardware.capabilities;

        if caps.performance_modes || hardware.uses_asusctl() {
            if let Err(e) = hardware.set_performance_mode(profile.performance_mode) {
                warn!(
                    "Startup default profile: failed to set performance mode: {}",
                    e
                );
            }
        }

        if caps.fan_control {
            match profile.fan_mode {
                FanMode::Auto => {
                    if let Err(e) = hardware.reset_fan_auto() {
                        warn!(
                            "Startup default profile: failed to reset fan control: {}",
                            e
                        );
                    }
                }
                FanMode::Manual => {
                    if let Some(ref curve) = profile.fan_curve {
                        if let Err(e) = hardware.set_fan_curve(curve) {
                            warn!("Startup default profile: failed to set fan curve: {}", e);
                        }
                    }
                }
            }
        }

        if caps.rgb_keyboard || hardware.uses_asusctl() {
            if let Err(e) = hardware.set_rgb_settings(&profile.rgb_settings) {
                warn!("Startup default profile: failed to set RGB settings: {}", e);
            }
        }

        if caps.battery_limit || hardware.uses_asusctl() {
            if let Err(e) = hardware.set_battery_limit(profile.battery_settings.charge_limit) {
                warn!(
                    "Startup default profile: failed to set battery limit: {}",
                    e
                );
            }
        }

        if caps.gpu_switching
            && hardware.uses_supergfxctl()
            && profile.gpu_mode != hardware.get_gpu_mode()
        {
            if let Err(e) = hardware.set_gpu_mode(profile.gpu_mode) {
                warn!("Startup default profile: failed to set GPU mode: {}", e);
            }
        }

        profiles.set_current_profile(&profile.name);
        info!("Applied default startup profile: {}", profile.name);
    }
}

/// Perform a single non-blocking status poll and update `cached_status`.
pub async fn poll_status_once(
    hardware: HardwareController,
    cached_status: Arc<RwLock<SystemStatus>>,
) {
    match tokio::task::spawn_blocking(move || hardware.get_system_status()).await {
        Ok(status) => {
            let mut guard = cached_status.write().await;
            *guard = status;
        }
        Err(e) => {
            warn!("Status polling task failed: {}", e);
        }
    }
}

/// Periodically refresh `cached_status` using `config.poll_interval_ms` until shutdown.
pub async fn run_monitoring_loop(
    state: Arc<RwLock<AppState>>,
    mut shutdown: watch::Receiver<bool>,
) {
    let (hardware, cached_status, poll_interval_ms) = {
        let guard = state.read().await;
        (
            guard.hardware.clone(),
            guard.cached_status.clone(),
            guard.config.poll_interval_ms.max(100),
        )
    };
    let interval = tokio::time::Duration::from_millis(poll_interval_ms);

    loop {
        tokio::select! {
            _ = tokio::time::sleep(interval) => {
                poll_status_once(hardware.clone(), cached_status.clone()).await;
            }
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    break;
                }
            }
        }
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    // Load daemon configuration first so config.debug can configure default log filtering
    let config = match DaemonConfig::load() {
        Ok(cfg) => cfg,
        Err(e) => {
            eprintln!("Failed to load daemon config ({}); using defaults", e);
            DaemonConfig::default()
        }
    };

    let default_filter = if config.debug { "debug" } else { "info" };
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or(default_filter))
        .init();

    info!("ASUS Armoury Crate Linux Daemon starting...");

    // Initialize application state off the async worker threads
    let app_state = tokio::task::spawn_blocking(move || AppState::new_with_config(config)).await?;
    let state = Arc::new(RwLock::new(app_state));

    // Check hardware capabilities
    {
        let state_guard = state.read().await;
        let caps = &state_guard.hardware.capabilities;
        info!("Detected hardware capabilities:");
        info!("  Performance modes: {}", caps.performance_modes);
        info!("  GPU switching: {}", caps.gpu_switching);
        info!("  Fan control: {}", caps.fan_control);
        info!("  RGB keyboard: {}", caps.rgb_keyboard);
        info!("  Battery limit: {}", caps.battery_limit);
        if let Some(model) = &caps.model_name {
            info!("  Model: {}", model);
        }
        info!(
            "  Active profile: {} (poll interval: {} ms)",
            state_guard.profiles.current_profile_name(),
            state_guard.config.poll_interval_ms.max(100)
        );
    }

    // Start D-Bus server
    info!("Starting D-Bus server...");

    let (_shutdown_tx, shutdown_rx) = watch::channel(false);
    let monitor_state = state.clone();
    tokio::spawn(async move {
        run_monitoring_loop(monitor_state, shutdown_rx).await;
    });

    // Run D-Bus server (blocks)
    dbus_server::run_server(state).await?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hardware::{CommandOutput, MockCommandRunner, SysfsInterface};
    use asus_armoury_common::{BatterySettings, PerformanceMode, Profile, RgbEffect, RgbSettings};
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempDir {
        root: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!(
                "asus_armoury_main_test_{}_{}_{}",
                label,
                std::process::id(),
                id
            ));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(&root).unwrap();
            Self { root }
        }

        fn write(&self, rel: &str, content: &str) {
            let path = self.root.join(rel.trim_start_matches('/'));
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::write(path, content).unwrap();
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn setup_mock_sysfs_at(root: &std::path::Path) {
        let write_rel = |rel: &str, content: &str| {
            let path = root.join(rel.trim_start_matches('/'));
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::write(path, content).unwrap();
        };
        write_rel("sys/class/dmi/id/product_name", "ROG Strix G16\n");
        write_rel("sys/devices/platform/asus-nb-wmi/fan_curve", "auto");
        write_rel("sys/firmware/acpi/platform_profile", "balanced\n");
        write_rel("sys/class/leds/asus::kbd_backlight/brightness", "1\n");
        write_rel("sys/class/leds/asus::kbd_backlight/max_brightness", "3\n");
        write_rel("sys/class/power_supply/ACAD/type", "Mains\n");
        write_rel("sys/class/power_supply/ACAD/online", "1\n");
        write_rel("sys/class/power_supply/BAT1/type", "Battery\n");
        write_rel("sys/class/power_supply/BAT1/capacity", "85\n");
        write_rel(
            "sys/class/power_supply/BAT1/charge_control_end_threshold",
            "100\n",
        );
        write_rel("sys/class/power_supply/BAT1/power_now", "15000000\n");
        write_rel("sys/class/hwmon/hwmon1/name", "k10temp\n");
        write_rel("sys/class/hwmon/hwmon1/temp1_input", "48000\n");
        write_rel("sys/class/hwmon/hwmon2/name", "asus\n");
        write_rel("sys/class/hwmon/hwmon2/fan1_input", "1800\n");
        write_rel("sys/class/hwmon/hwmon2/fan2_input", "1900\n");
        write_rel("proc/loadavg", "0.20 0.15 0.10 1/100 1\n");
    }

    fn setup_mock_sysfs(tmp: &TempDir) {
        setup_mock_sysfs_at(&tmp.root);
    }

    #[test]
    fn startup_applies_default_profile_and_populates_cached_status() {
        let tmp = TempDir::new("startup_default");
        let sys_root = tmp.root.join("sysroot");
        let profiles_dir = tmp.root.join("profiles");
        fs::create_dir_all(&sys_root).unwrap();
        setup_mock_sysfs_at(&sys_root);

        let runner = Arc::new(MockCommandRunner::new());
        runner.set_exists("supergfxctl", true);
        // Hardware is currently in Hybrid mode; Silent profile wants Integrated
        runner.push_response(
            "supergfxctl",
            Ok(CommandOutput {
                success: true,
                stdout: "Hybrid\n".to_string(),
                stderr: String::new(),
            }),
        );
        runner.push_response(
            "supergfxctl",
            Ok(CommandOutput {
                success: true,
                stdout: String::new(),
                stderr: String::new(),
            }),
        );

        let hw = HardwareController::new_with_deps(
            false,
            true,
            SysfsInterface::with_root(&sys_root),
            runner.clone(),
        )
        .unwrap();

        let config = DaemonConfig {
            profiles_dir,
            default_profile: "Silent".to_string(),
            debug: false,
            poll_interval_ms: 250,
            use_asusctl: false,
            use_supergfxctl: true,
        };

        let state = AppState::new_with_parts(config, hw);

        assert_eq!(state.profiles.current_profile_name(), "Silent");
        assert_eq!(
            state.hardware.get_performance_mode(),
            PerformanceMode::Silent
        );
        assert_eq!(state.hardware.get_battery_limit(), 60);
        assert_eq!(state.hardware.get_rgb_settings().effect, RgbEffect::Off);

        let status = state.cached_status.blocking_read().clone();
        assert_eq!(status.battery_percent, 85);
        assert_eq!(status.cpu_fan_rpm, 1800);
        assert!((status.cpu_temp - 48.0).abs() < 0.01);

        let calls = runner.calls();
        assert!(calls
            .iter()
            .any(|(prog, args)| prog == "supergfxctl" && args == &["-m", "Integrated"]));
    }

    #[test]
    fn profile_dir_failure_keeps_hardware_controller_and_config() {
        let tmp = TempDir::new("profile_err");
        setup_mock_sysfs(&tmp);

        // Point profiles_dir at a regular file so ProfileManager::new fails
        let blocking_file = tmp.root.join("not_a_directory");
        fs::write(&blocking_file, "blocker").unwrap();

        let runner = Arc::new(MockCommandRunner::new());
        let hw = HardwareController::new_with_deps(
            false,
            false,
            SysfsInterface::with_root(&tmp.root),
            runner,
        )
        .unwrap();

        // Save a custom config with poll_interval_ms = 200 and default_profile = "Work"
        let config = DaemonConfig {
            profiles_dir: blocking_file,
            default_profile: "Work".to_string(),
            debug: true,
            poll_interval_ms: 200,
            use_asusctl: false,
            use_supergfxctl: false,
        };

        let state = AppState::new_with_parts(config, hw);
        // HardwareController capabilities from sysfs must NOT be replaced by dummy()
        assert!(state.hardware.capabilities.performance_modes);
        assert_eq!(
            state.hardware.capabilities.model_name.as_deref(),
            Some("ROG Strix G16")
        );
        // Config is preserved and default profile "Work" from ProfileManager::default() applied
        assert_eq!(state.config.poll_interval_ms, 200);
        assert!(state.config.debug);
        assert_eq!(state.profiles.current_profile_name(), "Work");
        assert_eq!(state.hardware.get_battery_limit(), 80);
    }

    #[tokio::test]
    async fn monitoring_loop_honors_poll_interval_and_refreshes_cached_status() {
        let tmp = TempDir::new("monitor_loop");
        setup_mock_sysfs(&tmp);

        let runner = Arc::new(MockCommandRunner::new());
        let hw = HardwareController::new_with_deps(
            false,
            false,
            SysfsInterface::with_root(&tmp.root),
            runner,
        )
        .unwrap();

        let config = DaemonConfig {
            profiles_dir: tmp.root.join("profiles"),
            default_profile: "Balanced".to_string(),
            debug: false,
            poll_interval_ms: 100,
            use_asusctl: false,
            use_supergfxctl: false,
        };

        let state = Arc::new(RwLock::new(AppState::new_with_parts(config, hw)));
        {
            let guard = state.read().await;
            let initial = guard.cached_status.read().await.clone();
            assert!((initial.cpu_temp - 48.0).abs() < 0.01);
        }

        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let monitor_state = state.clone();
        let handle = tokio::spawn(async move {
            run_monitoring_loop(monitor_state, shutdown_rx).await;
        });

        // Update sysfs temperature and fan RPM dynamically
        tmp.write("sys/class/hwmon/hwmon1/temp1_input", "73500\n");
        tmp.write("sys/class/hwmon/hwmon2/fan1_input", "4100\n");

        // Wait up to 600ms for the 100ms polling loop to update cached_status
        let mut updated = false;
        let deadline = tokio::time::Instant::now() + tokio::time::Duration::from_millis(600);
        while tokio::time::Instant::now() < deadline {
            tokio::time::sleep(tokio::time::Duration::from_millis(50)).await;
            let cache = state.read().await.cached_status.clone();
            let status = cache.read().await.clone();
            if (status.cpu_temp - 73.5).abs() < 0.01 && status.cpu_fan_rpm == 4100 {
                updated = true;
                break;
            }
        }

        let _ = shutdown_tx.send(true);
        handle.await.unwrap();
        assert!(
            updated,
            "cached_status was not refreshed within 600ms at 100ms poll interval"
        );
    }

    #[test]
    fn startup_profile_ignores_unvalidated_or_missing_profile() {
        let tmp = TempDir::new("startup_missing");
        setup_mock_sysfs(&tmp);

        let profiles_dir = tmp.root.join("profiles");
        fs::create_dir_all(&profiles_dir).unwrap();
        let bad_profile = Profile {
            name: "Broken".to_string(),
            performance_mode: PerformanceMode::Turbo,
            gpu_mode: asus_armoury_common::GpuMode::Hybrid,
            fan_mode: FanMode::Auto,
            fan_curve: None,
            rgb_settings: RgbSettings {
                effect: RgbEffect::Static,
                ..Default::default()
            },
            battery_settings: BatterySettings { charge_limit: 99 },
        };
        fs::write(
            profiles_dir.join("Broken.json"),
            serde_json::to_string_pretty(&bad_profile).unwrap(),
        )
        .unwrap();

        let runner = Arc::new(MockCommandRunner::new());
        let hw = HardwareController::new_with_deps(
            false,
            false,
            SysfsInterface::with_root(&tmp.root),
            runner,
        )
        .unwrap();

        let config = DaemonConfig {
            profiles_dir,
            default_profile: "NonExistent".to_string(),
            debug: false,
            poll_interval_ms: 1000,
            use_asusctl: false,
            use_supergfxctl: false,
        };

        let state = AppState::new_with_parts(config, hw);
        assert_eq!(state.profiles.current_profile_name(), "Balanced");
        assert_eq!(
            state.hardware.get_performance_mode(),
            PerformanceMode::Balanced
        );
    }
}
