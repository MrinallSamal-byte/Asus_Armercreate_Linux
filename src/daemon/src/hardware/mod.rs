//! Hardware abstraction layer for ASUS laptops

use asus_armoury_common::{
    ArmouryError, ArmouryResult, FanCurve, GpuMode, HardwareCapabilities, PerformanceMode,
    RgbSettings, SystemStatus,
};
use log::{info, warn};
use std::sync::{Arc, Mutex};

mod asusctl;
mod sysfs;

#[cfg(test)]
pub use asusctl::{CommandOutput, MockCommandRunner};
pub use asusctl::{CommandRunner, SystemCommandRunner};
pub use sysfs::SysfsInterface;

struct HardwareInner {
    current_performance_mode: PerformanceMode,
    current_gpu_mode: GpuMode,
    current_rgb_settings: RgbSettings,
    use_asusctl: bool,
    use_supergfxctl: bool,
    runner: Arc<dyn CommandRunner>,
}

/// Main hardware controller managing all hardware interactions.
///
/// Cloning is cheap (`Arc`-backed) so async callers can clone the controller,
/// drop any outer `RwLock`, and run blocking hardware operations without
/// stalling concurrent readers or status polling.
#[derive(Clone)]
pub struct HardwareController {
    /// Detected hardware capabilities (immutable after initialization)
    pub capabilities: HardwareCapabilities,
    /// Sysfs interface for direct hardware access (lock-free with respect to `inner`)
    sysfs: Arc<SysfsInterface>,
    /// Mutex-protected mutable state and command runner
    inner: Arc<Mutex<HardwareInner>>,
}

impl HardwareController {
    /// Create a new hardware controller and detect capabilities.
    ///
    /// `use_asusctl` controls whether the controller will dispatch hardware
    /// calls through the `asusctl` CLI (when it is available) rather than
    /// writing directly to sysfs/ACPI paths.
    pub fn new_with_config(use_asusctl: bool) -> ArmouryResult<Self> {
        Self::new_with_full_config(use_asusctl, true)
    }

    /// Create a new hardware controller with full configuration.
    pub fn new_with_full_config(use_asusctl: bool, use_supergfxctl: bool) -> ArmouryResult<Self> {
        Self::new_with_deps(
            use_asusctl,
            use_supergfxctl,
            SysfsInterface::new(),
            Arc::new(SystemCommandRunner),
        )
    }

    /// Create a new hardware controller with injected sysfs and command runner dependencies.
    pub fn new_with_deps(
        use_asusctl: bool,
        use_supergfxctl: bool,
        sysfs: SysfsInterface,
        runner: Arc<dyn CommandRunner>,
    ) -> ArmouryResult<Self> {
        let capabilities = Self::detect_capabilities(&sysfs, runner.as_ref());

        // Honour the asusctl preference only when asusctl is actually present.
        let effective_asusctl = use_asusctl && asusctl::is_available(runner.as_ref());
        if use_asusctl && !effective_asusctl {
            warn!("use_asusctl is enabled in config but asusctl is not available; falling back to sysfs");
        }

        let mut initial_rgb = RgbSettings::default();
        if let Some(brightness) = sysfs.read_kbd_brightness_percent() {
            initial_rgb.brightness = brightness;
        }

        info!(
            "Hardware controller initialized (asusctl={}, supergfxctl={})",
            effective_asusctl, use_supergfxctl
        );

        Ok(Self {
            capabilities,
            sysfs: Arc::new(sysfs),
            inner: Arc::new(Mutex::new(HardwareInner {
                current_performance_mode: PerformanceMode::Balanced,
                current_gpu_mode: GpuMode::Hybrid,
                current_rgb_settings: initial_rgb,
                use_asusctl: effective_asusctl,
                use_supergfxctl,
                runner,
            })),
        })
    }

    /// Create a new hardware controller with default configuration (asusctl disabled).
    pub fn new() -> ArmouryResult<Self> {
        Self::new_with_config(false)
    }

    /// Create a dummy controller for systems without ASUS hardware
    pub fn dummy() -> Self {
        Self {
            capabilities: HardwareCapabilities::default(),
            sysfs: Arc::new(SysfsInterface::new()),
            inner: Arc::new(Mutex::new(HardwareInner {
                current_performance_mode: PerformanceMode::Balanced,
                current_gpu_mode: GpuMode::Hybrid,
                current_rgb_settings: RgbSettings::default(),
                use_asusctl: false,
                use_supergfxctl: false,
                runner: Arc::new(SystemCommandRunner),
            })),
        }
    }

    /// Whether `asusctl` is actively enabled on this controller
    pub fn uses_asusctl(&self) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .use_asusctl
    }

    /// Whether `supergfxctl` integration is enabled in config
    pub fn uses_supergfxctl(&self) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .use_supergfxctl
    }

    /// Detect hardware capabilities through `SysfsInterface` and `CommandRunner`
    fn detect_capabilities(
        sysfs: &SysfsInterface,
        runner: &dyn CommandRunner,
    ) -> HardwareCapabilities {
        let mut caps = HardwareCapabilities {
            model_name: sysfs.read_model_name(),
            ..Default::default()
        };

        // Check for ASUS WMI interface
        if sysfs.has_asus_wmi() {
            info!("ASUS WMI interface detected");

            // Check for platform_profile (performance modes)
            caps.performance_modes = sysfs.has_platform_profile();

            // Check for fan control
            caps.fan_control = sysfs.has_fan_control();

            // Check for battery charge limit
            caps.battery_limit = sysfs.has_battery_limit();

            // Check for keyboard backlight/RGB
            caps.rgb_keyboard = sysfs.has_rgb_keyboard();
        }

        // Check for supergfxd (GPU switching)
        caps.gpu_switching = runner.exists("supergfxctl");

        // Check for anime matrix
        caps.anime_matrix = sysfs.has_anime_matrix();

        caps
    }

    // ==================== Performance Mode ====================

    /// Get current performance mode.
    ///
    /// When `use_asusctl` is active the current profile is read from `asusctl`;
    /// otherwise the `platform_profile` sysfs attribute is used. Falls back to
    /// the last-known in-memory value if hardware readback fails, and preserves
    /// `PerformanceMode::Manual` when hardware reports `Balanced`.
    pub fn get_performance_mode(&self) -> PerformanceMode {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let hw_mode = if inner.use_asusctl {
            asusctl::get_profile(inner.runner.as_ref())
        } else {
            self.sysfs.read_platform_profile()
        };

        match (hw_mode, inner.current_performance_mode) {
            (Some(PerformanceMode::Balanced), PerformanceMode::Manual) => PerformanceMode::Manual,
            (Some(mode), _) => mode,
            (None, saved) => saved,
        }
    }

    /// Set performance mode.
    ///
    /// When `use_asusctl` is enabled the call is dispatched through the
    /// `asusctl` CLI; otherwise the platform_profile sysfs interface is used.
    pub fn set_performance_mode(&self, mode: PerformanceMode) -> ArmouryResult<()> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());

        if !self.capabilities.performance_modes && !inner.use_asusctl {
            return Err(ArmouryError::FeatureNotAvailable(
                "Performance modes not supported on this hardware".to_string(),
            ));
        }

        if inner.use_asusctl {
            asusctl::set_profile(inner.runner.as_ref(), mode)?;
        } else {
            self.sysfs.write_platform_profile(mode)?;
        }

        inner.current_performance_mode = mode;
        info!("Performance mode set to: {}", mode);
        Ok(())
    }

    // ==================== GPU Mode ====================

    /// Get current GPU mode.
    ///
    /// Queries `supergfxctl -g` when GPU switching and `use_supergfxctl` are
    /// enabled, falling back to the last-known in-memory mode.
    pub fn get_gpu_mode(&self) -> GpuMode {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if self.capabilities.gpu_switching && inner.use_supergfxctl {
            if let Ok(output) = inner.runner.run("supergfxctl", &["-g"]) {
                if output.success {
                    let parsed = match output.stdout.trim().to_lowercase().as_str() {
                        s if s.contains("integrated") => Some(GpuMode::Integrated),
                        s if s.contains("dedicated") => Some(GpuMode::Dedicated),
                        s if s.contains("hybrid") => Some(GpuMode::Hybrid),
                        s if s.contains("compute") => Some(GpuMode::Compute),
                        _ => None,
                    };
                    if let Some(mode) = parsed {
                        inner.current_gpu_mode = mode;
                        return mode;
                    }
                }
            }
        }
        inner.current_gpu_mode
    }

    /// Set GPU mode (requires supergfxctl)
    pub fn set_gpu_mode(&self, mode: GpuMode) -> ArmouryResult<()> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());

        if !self.capabilities.gpu_switching {
            return Err(ArmouryError::FeatureNotAvailable(
                "GPU switching not supported (supergfxctl not found)".to_string(),
            ));
        }

        if !inner.use_supergfxctl {
            return Err(ArmouryError::FeatureNotAvailable(
                "GPU switching is disabled in configuration".to_string(),
            ));
        }

        let mode_str = match mode {
            GpuMode::Integrated => "Integrated",
            GpuMode::Dedicated => "Dedicated",
            GpuMode::Hybrid => "Hybrid",
            GpuMode::Compute => "Compute",
        };

        match inner.runner.run("supergfxctl", &["-m", mode_str]) {
            Ok(out) if out.success => {
                inner.current_gpu_mode = mode;
                info!("GPU mode set to: {}", mode);
                Ok(())
            }
            Ok(out) => Err(ArmouryError::HardwareError(format!(
                "Failed to set GPU mode: {}",
                out.stderr
            ))),
            Err(e) => Err(ArmouryError::HardwareError(format!(
                "Failed to execute supergfxctl: {}",
                e
            ))),
        }
    }

    // ==================== Fan Control ====================

    /// Get current fan speeds (CPU, GPU) in RPM
    pub fn get_fan_speeds(&self) -> (u32, u32) {
        self.sysfs.read_fan_speeds()
    }

    /// Set fan curve
    pub fn set_fan_curve(&self, curve: &FanCurve) -> ArmouryResult<()> {
        curve.validate().map_err(ArmouryError::InvalidValue)?;

        let _inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if !self.capabilities.fan_control {
            return Err(ArmouryError::FeatureNotAvailable(
                "Fan control not supported on this hardware".to_string(),
            ));
        }

        self.sysfs.write_fan_curve(curve)?;
        info!("Fan curve applied: {}", curve.name);
        Ok(())
    }

    /// Reset fan control to automatic
    pub fn reset_fan_auto(&self) -> ArmouryResult<()> {
        let _inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if !self.capabilities.fan_control {
            return Err(ArmouryError::FeatureNotAvailable(
                "Fan control not supported on this hardware".to_string(),
            ));
        }

        self.sysfs.reset_fan_auto()?;
        info!("Fan control reset to automatic");
        Ok(())
    }

    // ==================== Temperature ====================

    /// Get current temperatures (CPU, GPU) in Celsius
    pub fn get_temperatures(&self) -> (f32, f32) {
        self.sysfs.read_temperatures()
    }

    // ==================== RGB Keyboard ====================

    /// Get current RGB settings
    pub fn get_rgb_settings(&self) -> RgbSettings {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .current_rgb_settings
            .clone()
    }

    /// Set RGB settings.
    ///
    /// When `use_asusctl` is enabled the call is dispatched through the
    /// `asusctl` CLI (LED mode + brightness); otherwise brightness is written
    /// directly via sysfs.
    pub fn set_rgb_settings(&self, settings: &RgbSettings) -> ArmouryResult<()> {
        settings.validate().map_err(ArmouryError::InvalidValue)?;

        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if !self.capabilities.rgb_keyboard && !inner.use_asusctl {
            return Err(ArmouryError::FeatureNotAvailable(
                "RGB keyboard not supported on this hardware".to_string(),
            ));
        }

        if inner.use_asusctl {
            asusctl::set_led_mode(inner.runner.as_ref(), settings)?;
            asusctl::set_kbd_brightness(inner.runner.as_ref(), settings.brightness)?;
        } else {
            self.sysfs.write_rgb_settings(settings)?;
        }

        inner.current_rgb_settings = settings.clone();
        info!(
            "RGB settings applied: effect={}, brightness={}",
            settings.effect, settings.brightness
        );
        Ok(())
    }

    // ==================== Battery ====================

    /// Get current battery charge limit
    pub fn get_battery_limit(&self) -> u8 {
        let _inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        self.sysfs.read_battery_limit().unwrap_or(100)
    }

    /// Set battery charge limit.
    ///
    /// Accepted values are 60, 80, and 100 (percent). When `use_asusctl` is
    /// enabled the call is dispatched through `asusctl`; otherwise the sysfs
    /// `charge_control_end_threshold` attribute is used.
    pub fn set_battery_limit(&self, limit: u8) -> ArmouryResult<()> {
        // Validate limit before locking
        let valid_limits = [60, 80, 100];
        if !valid_limits.contains(&limit) {
            return Err(ArmouryError::InvalidValue(format!(
                "Invalid battery limit: {}. Valid values: 60, 80, 100",
                limit
            )));
        }

        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if !self.capabilities.battery_limit && !inner.use_asusctl {
            return Err(ArmouryError::FeatureNotAvailable(
                "Battery charge limit not supported on this hardware".to_string(),
            ));
        }

        if inner.use_asusctl {
            asusctl::set_charge_limit(inner.runner.as_ref(), limit)?;
        } else {
            self.sysfs.write_battery_limit(limit)?;
        }

        info!("Battery charge limit set to: {}%", limit);
        Ok(())
    }

    // ==================== System Status ====================

    /// Get comprehensive system status (reads only `sysfs`, never locks `inner`)
    pub fn get_system_status(&self) -> SystemStatus {
        let (cpu_temp, gpu_temp) = self.get_temperatures();
        let (cpu_fan, gpu_fan) = self.get_fan_speeds();
        let (cpu_usage, gpu_usage) = self.sysfs.read_cpu_gpu_usage();
        let (battery_percent, ac_connected) = self.sysfs.read_battery_status();
        let power_draw = self.sysfs.read_power_draw();

        SystemStatus {
            cpu_temp,
            gpu_temp,
            cpu_usage,
            gpu_usage,
            cpu_fan_rpm: cpu_fan,
            gpu_fan_rpm: gpu_fan,
            battery_percent,
            ac_connected,
            power_draw,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use asus_armoury_common::{FanCurvePoint, RgbColor, RgbEffect};
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, Instant};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempRoot {
        root: PathBuf,
    }

    impl TempRoot {
        fn new(label: &str) -> Self {
            let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!(
                "asus_armoury_hw_test_{}_{}_{}",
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

    impl Drop for TempRoot {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn full_mock_sysfs(tmp: &TempRoot) {
        tmp.write("sys/class/dmi/id/product_name", "ROG Zephyrus G14\n");
        tmp.write("sys/devices/platform/asus-nb-wmi/fan_curve", "auto");
        tmp.write("sys/devices/platform/asus-nb-wmi/anime_matrix", "0");
        tmp.write("sys/firmware/acpi/platform_profile", "balanced\n");
        tmp.write("sys/class/leds/asus::kbd_backlight/brightness", "2\n");
        tmp.write("sys/class/leds/asus::kbd_backlight/max_brightness", "3\n");
        tmp.write("sys/class/power_supply/ACAD/type", "Mains\n");
        tmp.write("sys/class/power_supply/ACAD/online", "1\n");
        tmp.write("sys/class/power_supply/BAT1/type", "Battery\n");
        tmp.write("sys/class/power_supply/BAT1/capacity", "76\n");
        tmp.write(
            "sys/class/power_supply/BAT1/charge_control_end_threshold",
            "80\n",
        );
        tmp.write("sys/class/power_supply/BAT1/power_now", "12000000\n");
        tmp.write("sys/class/hwmon/hwmon1/name", "k10temp\n");
        tmp.write("sys/class/hwmon/hwmon1/temp1_input", "54000\n");
        tmp.write("sys/class/hwmon/hwmon2/name", "asus\n");
        tmp.write("sys/class/hwmon/hwmon2/fan1_input", "2200\n");
        tmp.write("sys/class/hwmon/hwmon2/fan2_input", "2400\n");
        tmp.write("proc/loadavg", "0.25 0.20 0.15 1/100 1\n");
    }

    #[test]
    fn capability_detection_and_initial_rgb_brightness_use_sysfs_only() {
        let tmp = TempRoot::new("caps");
        full_mock_sysfs(&tmp);

        let runner = Arc::new(MockCommandRunner::new());
        runner.set_exists("supergfxctl", true);

        let hw = HardwareController::new_with_deps(
            false,
            true,
            SysfsInterface::with_root(&tmp.root),
            runner,
        )
        .unwrap();

        assert_eq!(
            hw.capabilities.model_name.as_deref(),
            Some("ROG Zephyrus G14")
        );
        assert!(hw.capabilities.performance_modes);
        assert!(hw.capabilities.fan_control);
        assert!(hw.capabilities.battery_limit);
        assert!(hw.capabilities.rgb_keyboard);
        assert!(hw.capabilities.gpu_switching);
        assert!(hw.capabilities.anime_matrix);
        // 2 / 3 = 67%
        assert_eq!(hw.get_rgb_settings().brightness, 67);
    }

    #[test]
    fn manual_performance_mode_preserved_when_hardware_reads_balanced() {
        let tmp = TempRoot::new("manual_perf");
        full_mock_sysfs(&tmp);

        let runner = Arc::new(MockCommandRunner::new());
        let hw = HardwareController::new_with_deps(
            false,
            false,
            SysfsInterface::with_root(&tmp.root),
            runner,
        )
        .unwrap();

        hw.set_performance_mode(PerformanceMode::Manual).unwrap();
        assert_eq!(hw.get_performance_mode(), PerformanceMode::Manual);

        hw.set_performance_mode(PerformanceMode::Turbo).unwrap();
        assert_eq!(hw.get_performance_mode(), PerformanceMode::Turbo);
    }

    #[test]
    fn rgb_settings_are_tracked_and_gpu_mode_queries_supergfxctl() {
        let tmp = TempRoot::new("rgb_gpu");
        full_mock_sysfs(&tmp);

        let runner = Arc::new(MockCommandRunner::new());
        runner.set_exists("supergfxctl", true);
        runner.push_response(
            "supergfxctl",
            Ok(CommandOutput {
                success: true,
                stdout: "Dedicated\n".to_string(),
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
        runner.push_response(
            "supergfxctl",
            Ok(CommandOutput {
                success: true,
                stdout: "Integrated\n".to_string(),
                stderr: String::new(),
            }),
        );

        let hw = HardwareController::new_with_deps(
            false,
            true,
            SysfsInterface::with_root(&tmp.root),
            runner.clone(),
        )
        .unwrap();

        // Reads live state via supergfxctl -g
        assert_eq!(hw.get_gpu_mode(), GpuMode::Dedicated);

        // Set GPU mode and verify readback
        hw.set_gpu_mode(GpuMode::Integrated).unwrap();
        assert_eq!(hw.get_gpu_mode(), GpuMode::Integrated);

        // RGB settings tracked in HardwareInner
        let new_rgb = RgbSettings {
            effect: RgbEffect::Breathing,
            color: RgbColor::new(10, 20, 30),
            color_secondary: None,
            brightness: 33,
            speed: 80,
        };
        hw.set_rgb_settings(&new_rgb).unwrap();
        let readback = hw.get_rgb_settings();
        assert_eq!(readback.effect, RgbEffect::Breathing);
        assert_eq!(readback.brightness, 33);
        assert_eq!(readback.speed, 80);
    }

    #[test]
    fn use_supergfxctl_false_disables_gpu_commands() {
        let tmp = TempRoot::new("no_supergfx");
        full_mock_sysfs(&tmp);

        let runner = Arc::new(MockCommandRunner::new());
        runner.set_exists("supergfxctl", true);

        let hw = HardwareController::new_with_deps(
            false,
            false,
            SysfsInterface::with_root(&tmp.root),
            runner.clone(),
        )
        .unwrap();

        assert_eq!(hw.get_gpu_mode(), GpuMode::Hybrid);
        let err = hw.set_gpu_mode(GpuMode::Dedicated).unwrap_err();
        assert!(matches!(err, ArmouryError::FeatureNotAvailable(_)));
        assert!(runner.calls().is_empty());
    }

    #[test]
    fn set_fan_curve_validates_defense_in_depth() {
        let tmp = TempRoot::new("fan_val");
        full_mock_sysfs(&tmp);

        let runner = Arc::new(MockCommandRunner::new());
        let hw = HardwareController::new_with_deps(
            false,
            false,
            SysfsInterface::with_root(&tmp.root),
            runner,
        )
        .unwrap();

        let invalid = FanCurve {
            name: "Invalid".to_string(),
            points: vec![FanCurvePoint {
                temperature: 120,
                fan_percent: 50,
            }],
        };
        let err = hw.set_fan_curve(&invalid).unwrap_err();
        assert!(matches!(err, ArmouryError::InvalidValue(_)));
    }

    #[test]
    fn get_system_status_does_not_block_behind_slow_command() {
        let tmp = TempRoot::new("nonblocking_status");
        full_mock_sysfs(&tmp);

        let runner = Arc::new(MockCommandRunner::new());
        runner.set_exists("supergfxctl", true);
        runner.push_delayed_response(
            "supergfxctl",
            Duration::from_millis(250),
            Ok(CommandOutput {
                success: true,
                stdout: String::new(),
                stderr: String::new(),
            }),
        );

        let hw = HardwareController::new_with_deps(
            false,
            true,
            SysfsInterface::with_root(&tmp.root),
            runner,
        )
        .unwrap();

        let hw_mut = hw.clone();
        let handle = std::thread::spawn(move || hw_mut.set_gpu_mode(GpuMode::Dedicated));

        // Give the mutator thread a moment to acquire `inner` and enter the slow sleep
        std::thread::sleep(Duration::from_millis(30));

        let start = Instant::now();
        let status = hw.get_system_status();
        let elapsed = start.elapsed();

        assert!(
            elapsed < Duration::from_millis(120),
            "get_system_status blocked for {:?}",
            elapsed
        );
        assert_eq!(status.battery_percent, 76);
        assert!(status.ac_connected);
        assert_eq!(status.cpu_fan_rpm, 2200);
        assert_eq!(status.gpu_fan_rpm, 2400);

        handle.join().unwrap().unwrap();
    }
}
