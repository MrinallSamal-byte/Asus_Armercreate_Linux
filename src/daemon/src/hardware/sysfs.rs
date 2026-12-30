//! Sysfs interface for direct hardware access
//!
//! This module provides low-level access to ASUS hardware through the Linux sysfs interface.

use asus_armoury_common::{
    ArmouryError, ArmouryResult, FanCurve, PerformanceMode, RgbEffect, RgbSettings,
};
use log::warn;
use std::fs;
use std::path::{Path, PathBuf};

// Relative sysfs/procfs paths (resolved against SysfsInterface::root)
const PLATFORM_PROFILE_REL: &str = "sys/firmware/acpi/platform_profile";
const ASUS_WMI_REL: &str = "sys/devices/platform/asus-nb-wmi";
const DMI_PRODUCT_NAME_REL: &str = "sys/class/dmi/id/product_name";
const POWER_SUPPLY_REL: &str = "sys/class/power_supply";
const THERMAL_DIR_REL: &str = "sys/class/thermal";
const HWMON_REL: &str = "sys/class/hwmon";
const DRM_REL: &str = "sys/class/drm";
const PROC_LOADAVG_REL: &str = "proc/loadavg";

const KBD_BRIGHTNESS_PATHS: &[&str] = &[
    "sys/class/leds/asus::kbd_backlight/brightness",
    "sys/devices/platform/asus-nb-wmi/leds/asus::kbd_backlight/brightness",
];

/// Interface for reading/writing sysfs values
pub struct SysfsInterface {
    root: PathBuf,
    /// Cached battery limit path (e.g. BAT0 or BAT1 charge_control_end_threshold)
    battery_limit_path: Option<PathBuf>,
}

impl Default for SysfsInterface {
    fn default() -> Self {
        Self::new()
    }
}

impl SysfsInterface {
    pub fn new() -> Self {
        Self::with_root("/")
    }

    pub fn with_root(root: impl AsRef<Path>) -> Self {
        let root = root.as_ref().to_path_buf();
        let mut iface = Self {
            root,
            battery_limit_path: None,
        };
        iface.battery_limit_path = iface.discover_battery_limit_path();
        iface
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.root.join(relative.trim_start_matches('/'))
    }

    fn power_supply_entries(&self) -> Vec<(String, PathBuf)> {
        let dir = self.path(POWER_SUPPLY_REL);
        let Ok(entries) = fs::read_dir(&dir) else {
            return Vec::new();
        };
        let mut items: Vec<(String, PathBuf)> = entries
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_str()?.to_string();
                Some((name, e.path()))
            })
            .collect();
        items.sort_by(|a, b| a.0.cmp(&b.0));
        items
    }

    fn battery_dirs(&self) -> Vec<PathBuf> {
        let entries = self.power_supply_entries();
        let mut typed_bats: Vec<(String, PathBuf)> = entries
            .iter()
            .filter(|(_, p)| {
                fs::read_to_string(p.join("type"))
                    .map(|t| t.trim().eq_ignore_ascii_case("Battery"))
                    .unwrap_or(false)
            })
            .cloned()
            .collect();

        if typed_bats.is_empty() {
            // Fallback for minimal sysfs fixtures without a `type` file
            for candidate in ["BAT0", "BAT1"] {
                let p = self.path(POWER_SUPPLY_REL).join(candidate);
                if p.exists() {
                    typed_bats.push((candidate.to_string(), p));
                }
            }
        }

        // Prefer BAT0 then BAT1, then remaining entries in sorted order
        typed_bats.sort_by(|a, b| {
            let rank = |name: &str| match name {
                "BAT0" => 0,
                "BAT1" => 1,
                _ => 2,
            };
            rank(&a.0).cmp(&rank(&b.0)).then_with(|| a.0.cmp(&b.0))
        });

        typed_bats.into_iter().map(|(_, p)| p).collect()
    }

    fn discover_battery_limit_path(&self) -> Option<PathBuf> {
        for dir in self.battery_dirs() {
            let threshold = dir.join("charge_control_end_threshold");
            if threshold.exists() {
                return Some(threshold);
            }
        }
        None
    }

    fn kbd_brightness_path(&self) -> Option<PathBuf> {
        KBD_BRIGHTNESS_PATHS
            .iter()
            .map(|rel| self.path(rel))
            .find(|p| p.exists())
    }

    fn kbd_max_brightness(&self, brightness_path: &Path) -> u32 {
        brightness_path
            .parent()
            .and_then(|parent| fs::read_to_string(parent.join("max_brightness")).ok())
            .and_then(|s| s.trim().parse::<u32>().ok())
            .filter(|&v| v > 0)
            .unwrap_or(3)
    }

    // ==================== Model Detection ====================

    /// Read the laptop model name
    pub fn read_model_name(&self) -> Option<String> {
        // Try DMI product name
        if let Ok(name) = fs::read_to_string(self.path(DMI_PRODUCT_NAME_REL)) {
            let name = name.trim().to_string();
            if !name.is_empty() {
                return Some(name);
            }
        }

        // Try ASUS WMI
        let wmi_path = self.path(ASUS_WMI_REL).join("product_name");
        if let Ok(name) = fs::read_to_string(&wmi_path) {
            let name = name.trim().to_string();
            if !name.is_empty() {
                return Some(name);
            }
        }

        None
    }

    // ==================== Capability Detection ====================

    /// Check if ASUS WMI platform directory exists
    pub fn has_asus_wmi(&self) -> bool {
        self.path(ASUS_WMI_REL).exists()
    }

    /// Check if ACPI platform_profile is available
    pub fn has_platform_profile(&self) -> bool {
        self.path(PLATFORM_PROFILE_REL).exists()
    }

    /// Check if Anime Matrix sysfs attribute is available
    pub fn has_anime_matrix(&self) -> bool {
        self.path(ASUS_WMI_REL).join("anime_matrix").exists()
    }

    /// Check if fan curve control is available
    pub fn has_fan_control(&self) -> bool {
        self.path(ASUS_WMI_REL).join("fan_curve").exists()
    }

    /// Check if battery limit control is available
    pub fn has_battery_limit(&self) -> bool {
        self.battery_limit_path.is_some()
    }

    /// Check if RGB keyboard brightness control is available
    pub fn has_rgb_keyboard(&self) -> bool {
        self.kbd_brightness_path().is_some()
    }

    // ==================== Platform Profile ====================

    /// Read current platform profile (performance mode)
    pub fn read_platform_profile(&self) -> Option<PerformanceMode> {
        let content = fs::read_to_string(self.path(PLATFORM_PROFILE_REL)).ok()?;
        let profile = content.trim();

        match profile {
            "quiet" | "silent" => Some(PerformanceMode::Silent),
            "balanced" | "balanced-performance" => Some(PerformanceMode::Balanced),
            "performance" | "turbo" => Some(PerformanceMode::Turbo),
            _ => {
                warn!("Unknown platform profile: {}", profile);
                None
            }
        }
    }

    /// Write platform profile (performance mode)
    pub fn write_platform_profile(&self, mode: PerformanceMode) -> ArmouryResult<()> {
        let profile = match mode {
            PerformanceMode::Silent => "quiet",
            PerformanceMode::Balanced => "balanced",
            PerformanceMode::Turbo => "performance",
            PerformanceMode::Manual => "balanced", // Manual uses balanced as base
        };

        fs::write(self.path(PLATFORM_PROFILE_REL), profile).map_err(|e| {
            if e.kind() == std::io::ErrorKind::PermissionDenied {
                ArmouryError::PermissionDenied(
                    "Cannot write platform profile (root required)".to_string(),
                )
            } else {
                ArmouryError::IoError(e)
            }
        })
    }

    // ==================== Temperature Reading ====================

    /// Read CPU and GPU temperatures
    pub fn read_temperatures(&self) -> (f32, f32) {
        let cpu_temp = self.read_cpu_temperature().unwrap_or(0.0);
        let gpu_temp = self.read_gpu_temperature().unwrap_or(0.0);
        (cpu_temp, gpu_temp)
    }

    fn thermal_zone_dirs(&self) -> Vec<PathBuf> {
        let dir = self.path(THERMAL_DIR_REL);
        let Ok(entries) = fs::read_dir(&dir) else {
            return Vec::new();
        };
        let mut zones: Vec<(u32, String, PathBuf)> = entries
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_str()?.to_string();
                let suffix = name.strip_prefix("thermal_zone")?;
                let index = suffix.parse::<u32>().unwrap_or(u32::MAX);
                Some((index, name, e.path()))
            })
            .collect();
        zones.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        zones.into_iter().map(|(_, _, p)| p).collect()
    }

    fn read_cpu_temperature(&self) -> Option<f32> {
        // Prefer dedicated CPU hwmon drivers (coretemp / k10temp / zenpower) over acpitz
        if let Some(hwmon) = self.find_hwmon_by_name(&["coretemp", "k10temp", "zenpower"]) {
            if let Ok(temp_str) = fs::read_to_string(hwmon.join("temp1_input")) {
                if let Ok(temp) = temp_str.trim().parse::<f32>() {
                    return Some(temp / 1000.0);
                }
            }
        }

        let zones = self.thermal_zone_dirs();

        // Next check dedicated CPU thermal zones (excluding acpitz)
        for zone in &zones {
            if let Ok(zone_type) = fs::read_to_string(zone.join("type")) {
                let zone_type = zone_type.trim().to_lowercase();
                if zone_type.contains("cpu") || zone_type.contains("x86_pkg") {
                    if let Ok(temp_str) = fs::read_to_string(zone.join("temp")) {
                        if let Ok(temp) = temp_str.trim().parse::<f32>() {
                            return Some(temp / 1000.0);
                        }
                    }
                }
            }
        }

        // Fallback to acpitz via hwmon or thermal_zone
        if let Some(hwmon) = self.find_hwmon_by_name(&["acpitz"]) {
            if let Ok(temp_str) = fs::read_to_string(hwmon.join("temp1_input")) {
                if let Ok(temp) = temp_str.trim().parse::<f32>() {
                    return Some(temp / 1000.0);
                }
            }
        }

        for zone in &zones {
            if let Ok(zone_type) = fs::read_to_string(zone.join("type")) {
                if zone_type.trim().eq_ignore_ascii_case("acpitz") {
                    if let Ok(temp_str) = fs::read_to_string(zone.join("temp")) {
                        if let Ok(temp) = temp_str.trim().parse::<f32>() {
                            return Some(temp / 1000.0);
                        }
                    }
                }
            }
        }

        None
    }

    fn read_gpu_temperature(&self) -> Option<f32> {
        // Try GPU hwmon (nvidia, amdgpu, nouveau, radeon)
        if let Some(hwmon) = self.find_hwmon_gpu() {
            if let Ok(temp_str) = fs::read_to_string(hwmon.join("temp1_input")) {
                if let Ok(temp) = temp_str.trim().parse::<f32>() {
                    return Some(temp / 1000.0);
                }
            }
        }

        // Fallback to GPU thermal zone
        for zone in self.thermal_zone_dirs() {
            if let Ok(zone_type) = fs::read_to_string(zone.join("type")) {
                let zone_type = zone_type.trim().to_lowercase();
                if zone_type.contains("gpu") || zone_type.contains("amdgpu") {
                    if let Ok(temp_str) = fs::read_to_string(zone.join("temp")) {
                        if let Ok(temp) = temp_str.trim().parse::<f32>() {
                            return Some(temp / 1000.0);
                        }
                    }
                }
            }
        }

        None
    }

    // ==================== Fan Control ====================

    /// Read fan speeds (CPU, GPU) in RPM
    pub fn read_fan_speeds(&self) -> (u32, u32) {
        let cpu_fan = self.read_fan_rpm(1).unwrap_or(0);
        let gpu_fan = self.read_fan_rpm(2).unwrap_or(0);
        (cpu_fan, gpu_fan)
    }

    fn read_fan_rpm(&self, fan_num: u8) -> Option<u32> {
        let hwmon = self.find_hwmon_fan()?;
        let path = hwmon.join(format!("fan{}_input", fan_num));
        let rpm_str = fs::read_to_string(&path).ok()?;
        rpm_str.trim().parse::<u32>().ok()
    }

    /// Write fan curve to hardware
    pub fn write_fan_curve(&self, curve: &FanCurve) -> ArmouryResult<()> {
        curve.validate().map_err(ArmouryError::InvalidValue)?;

        let fan_curve_path = self.path(ASUS_WMI_REL).join("fan_curve");

        if !fan_curve_path.exists() {
            return Err(ArmouryError::FeatureNotAvailable(
                "Fan curve control not available".to_string(),
            ));
        }

        // Format fan curve for ASUS WMI: temp1:speed1,temp2:speed2,...
        let curve_str: String = curve
            .points
            .iter()
            .map(|p| format!("{}:{}", p.temperature, p.fan_percent))
            .collect::<Vec<_>>()
            .join(",");

        fs::write(&fan_curve_path, &curve_str).map_err(|e| {
            if e.kind() == std::io::ErrorKind::PermissionDenied {
                ArmouryError::PermissionDenied("Cannot write fan curve (root required)".to_string())
            } else {
                ArmouryError::IoError(e)
            }
        })
    }

    /// Reset fan to automatic control
    pub fn reset_fan_auto(&self) -> ArmouryResult<()> {
        let fan_curve_path = self.path(ASUS_WMI_REL).join("fan_curve");

        if fan_curve_path.exists() {
            fs::write(&fan_curve_path, "auto").map_err(|e| {
                if e.kind() == std::io::ErrorKind::PermissionDenied {
                    ArmouryError::PermissionDenied(
                        "Cannot reset fan control (root required)".to_string(),
                    )
                } else {
                    ArmouryError::IoError(e)
                }
            })
        } else {
            Ok(()) // No fan curve support, nothing to reset
        }
    }

    // ==================== RGB Keyboard ====================

    /// Read current keyboard backlight brightness as a percentage (0–100)
    pub fn read_kbd_brightness_percent(&self) -> Option<u8> {
        let brightness_path = self.kbd_brightness_path()?;
        let val = fs::read_to_string(&brightness_path)
            .ok()?
            .trim()
            .parse::<u32>()
            .ok()?;
        let max = self.kbd_max_brightness(&brightness_path);
        let pct = ((val.min(max) as f32 / max as f32) * 100.0)
            .round()
            .clamp(0.0, 100.0) as u8;
        Some(pct)
    }

    /// Write RGB settings to hardware
    pub fn write_rgb_settings(&self, settings: &RgbSettings) -> ArmouryResult<()> {
        let kbd_backlight = self.kbd_brightness_path().ok_or_else(|| {
            ArmouryError::FeatureNotAvailable(
                "RGB keyboard brightness control not available".to_string(),
            )
        })?;

        let brightness_value = if settings.effect == RgbEffect::Off {
            0
        } else {
            let max_brightness = self.kbd_max_brightness(&kbd_backlight);
            let clamped = settings.brightness.min(100) as u32;
            ((clamped * max_brightness + 50) / 100).min(max_brightness)
        };

        fs::write(&kbd_backlight, brightness_value.to_string()).map_err(|e| {
            if e.kind() == std::io::ErrorKind::PermissionDenied {
                ArmouryError::PermissionDenied(
                    "Cannot write keyboard brightness (root required)".to_string(),
                )
            } else {
                ArmouryError::IoError(e)
            }
        })?;

        Ok(())
    }

    // ==================== Battery ====================

    /// Read battery charge limit
    pub fn read_battery_limit(&self) -> Option<u8> {
        let path = self.battery_limit_path.as_ref()?;
        let content = fs::read_to_string(path).ok()?;
        content.trim().parse::<u8>().ok()
    }

    /// Write battery charge limit
    pub fn write_battery_limit(&self, limit: u8) -> ArmouryResult<()> {
        let path = self.battery_limit_path.as_ref().ok_or_else(|| {
            ArmouryError::FeatureNotAvailable("Battery charge limit not available".to_string())
        })?;

        fs::write(path, limit.to_string()).map_err(|e| {
            if e.kind() == std::io::ErrorKind::PermissionDenied {
                ArmouryError::PermissionDenied(
                    "Cannot write battery limit (root required)".to_string(),
                )
            } else {
                ArmouryError::IoError(e)
            }
        })
    }

    /// Read battery status (percentage, AC connected)
    pub fn read_battery_status(&self) -> (u8, bool) {
        let capacity = self
            .battery_dirs()
            .into_iter()
            .find_map(|dir| {
                fs::read_to_string(dir.join("capacity"))
                    .ok()
                    .and_then(|s| s.trim().parse::<u8>().ok())
            })
            .unwrap_or(0);

        let entries = self.power_supply_entries();
        let mut saw_mains_type = false;
        let mut ac_online = false;

        for (_, dir) in &entries {
            let is_mains = fs::read_to_string(dir.join("type"))
                .map(|t| t.trim().eq_ignore_ascii_case("Mains"))
                .unwrap_or(false);
            if is_mains {
                saw_mains_type = true;
                if fs::read_to_string(dir.join("online"))
                    .map(|s| s.trim() == "1")
                    .unwrap_or(false)
                {
                    ac_online = true;
                    break;
                }
            }
        }

        if !saw_mains_type {
            let ps_root = self.path(POWER_SUPPLY_REL);
            ac_online = ["AC0", "ACAD", "ADP0", "ADP1"].iter().any(|name| {
                fs::read_to_string(ps_root.join(name).join("online"))
                    .map(|s| s.trim() == "1")
                    .unwrap_or(false)
            });
        }

        (capacity, ac_online)
    }

    // ==================== System Usage ====================

    /// Read CPU and GPU usage percentages
    pub fn read_cpu_gpu_usage(&self) -> (f32, f32) {
        let cpu_usage = self.read_cpu_usage_simple().unwrap_or(0.0);
        let gpu_usage = self.read_gpu_usage().unwrap_or(0.0);
        (cpu_usage, gpu_usage)
    }

    fn read_cpu_usage_simple(&self) -> Option<f32> {
        let loadavg = fs::read_to_string(self.path(PROC_LOADAVG_REL)).ok()?;
        let load: f32 = loadavg.split_whitespace().next()?.parse().ok()?;

        let cpus = std::thread::available_parallelism()
            .map(|n| n.get() as f32)
            .unwrap_or(1.0);

        Some((load / cpus * 100.0).min(100.0))
    }

    fn read_gpu_usage(&self) -> Option<f32> {
        // Scan DRM cards in sorted order (card0, card1, ...)
        let drm_dir = self.path(DRM_REL);
        if let Ok(entries) = fs::read_dir(&drm_dir) {
            let mut cards: Vec<(String, PathBuf)> = entries
                .flatten()
                .filter_map(|e| {
                    let name = e.file_name().to_str()?.to_string();
                    if name.starts_with("card") && !name.contains('-') {
                        Some((name, e.path()))
                    } else {
                        None
                    }
                })
                .collect();
            cards.sort_by(|a, b| a.0.cmp(&b.0));

            for (_, card_path) in cards {
                let util_path = card_path.join("device/gpu_busy_percent");
                if let Ok(util_str) = fs::read_to_string(&util_path) {
                    if let Ok(util) = util_str.trim().parse::<f32>() {
                        return Some(util);
                    }
                }
            }
        }

        // Fallback to GPU hwmon paths
        if let Some(hwmon) = self.find_hwmon_gpu() {
            for rel in ["device/gpu_busy_percent", "gpu_busy_percent"] {
                if let Ok(util_str) = fs::read_to_string(hwmon.join(rel)) {
                    if let Ok(util) = util_str.trim().parse::<f32>() {
                        return Some(util);
                    }
                }
            }
        }

        None
    }

    /// Read power draw in watts
    pub fn read_power_draw(&self) -> f32 {
        for bat_dir in self.battery_dirs() {
            // Read power_now (in microwatts)
            if let Ok(power_str) = fs::read_to_string(bat_dir.join("power_now")) {
                if let Ok(power) = power_str.trim().parse::<f64>() {
                    return (power.abs() / 1_000_000.0) as f32;
                }
            }

            // Fallback: current_now (microamps) * voltage_now (microvolts) / 1e12 = watts
            if let (Ok(current_str), Ok(voltage_str)) = (
                fs::read_to_string(bat_dir.join("current_now")),
                fs::read_to_string(bat_dir.join("voltage_now")),
            ) {
                if let (Ok(current), Ok(voltage)) = (
                    current_str.trim().parse::<f64>(),
                    voltage_str.trim().parse::<f64>(),
                ) {
                    return ((current.abs() * voltage) / 1e12) as f32;
                }
            }
        }

        0.0
    }

    // ==================== Helper Functions ====================

    fn sorted_hwmon_entries(&self) -> Vec<(String, PathBuf)> {
        let hwmon_dir = self.path(HWMON_REL);
        let Ok(entries) = fs::read_dir(&hwmon_dir) else {
            return Vec::new();
        };
        let mut items: Vec<(u32, String, PathBuf)> = entries
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_str()?.to_string();
                let idx = name
                    .strip_prefix("hwmon")
                    .and_then(|s| s.parse::<u32>().ok())
                    .unwrap_or(u32::MAX);
                Some((idx, name, e.path()))
            })
            .collect();
        items.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        items.into_iter().map(|(_, n, p)| (n, p)).collect()
    }

    fn find_hwmon_gpu(&self) -> Option<PathBuf> {
        self.find_hwmon_by_name(&["nvidia", "amdgpu", "nouveau", "radeon"])
    }

    fn find_hwmon_fan(&self) -> Option<PathBuf> {
        let entries = self.sorted_hwmon_entries();
        let names = ["asus", "asus-nb-wmi", "asus_fan", "thinkpad"];
        for target in names {
            for (_, path) in &entries {
                if let Ok(name) = fs::read_to_string(path.join("name")) {
                    let name = name.trim().to_lowercase();
                    if name.contains(target)
                        && (path.join("fan1_input").exists() || path.join("fan2_input").exists())
                    {
                        return Some(path.clone());
                    }
                }
            }
        }
        None
    }

    fn find_hwmon_by_name(&self, names: &[&str]) -> Option<PathBuf> {
        let entries = self.sorted_hwmon_entries();
        for target in names {
            for (_, path) in &entries {
                if let Ok(name) = fs::read_to_string(path.join("name")) {
                    let name = name.trim().to_lowercase();
                    if name.contains(target) {
                        return Some(path.clone());
                    }
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use asus_armoury_common::{FanCurvePoint, RgbColor};
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempSysfs {
        root: PathBuf,
    }

    impl TempSysfs {
        fn new(label: &str) -> Self {
            let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!(
                "asus_armoury_sysfs_test_{}_{}_{}",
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

    impl Drop for TempSysfs {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn battery_and_ac_detection_supports_acad_and_bat1_power_draw() {
        let tmp = TempSysfs::new("power");
        tmp.write("sys/class/power_supply/ACAD/type", "Mains\n");
        tmp.write("sys/class/power_supply/ACAD/online", "1\n");
        tmp.write("sys/class/power_supply/BAT1/type", "Battery\n");
        tmp.write("sys/class/power_supply/BAT1/capacity", "82\n");
        tmp.write(
            "sys/class/power_supply/BAT1/charge_control_end_threshold",
            "80\n",
        );
        // 1_500_000 uA * 15_000_000 uV / 1e12 = 22.5 W
        tmp.write("sys/class/power_supply/BAT1/current_now", "-1500000\n");
        tmp.write("sys/class/power_supply/BAT1/voltage_now", "15000000\n");
        // Deliberately present energy_now to prove it is NOT multiplied by voltage_now
        tmp.write("sys/class/power_supply/BAT1/energy_now", "50000000\n");

        let sysfs = SysfsInterface::with_root(&tmp.root);
        assert!(sysfs.has_battery_limit());
        assert_eq!(sysfs.read_battery_limit(), Some(80));
        assert_eq!(sysfs.read_battery_status(), (82, true));
        let draw = sysfs.read_power_draw();
        assert!((draw - 22.5).abs() < 0.01, "expected 22.5W, got {}", draw);

        sysfs.write_battery_limit(60).unwrap();
        assert_eq!(sysfs.read_battery_limit(), Some(60));
    }

    #[test]
    fn power_now_takes_precedence_over_current_times_voltage() {
        let tmp = TempSysfs::new("power_now");
        tmp.write("sys/class/power_supply/BAT0/type", "Battery\n");
        tmp.write("sys/class/power_supply/BAT0/power_now", "18500000\n");
        tmp.write("sys/class/power_supply/BAT0/current_now", "1000000\n");
        tmp.write("sys/class/power_supply/BAT0/voltage_now", "10000000\n");

        let sysfs = SysfsInterface::with_root(&tmp.root);
        let draw = sysfs.read_power_draw();
        assert!((draw - 18.5).abs() < 0.01, "expected 18.5W, got {}", draw);
    }

    #[test]
    fn hwmon_fan_reads_asus_and_cpu_temp_prefers_k10temp_over_acpitz() {
        let tmp = TempSysfs::new("hwmon");
        // acpitz appears first in thermal_zone0 and hwmon0
        tmp.write("sys/class/thermal/thermal_zone0/type", "acpitz\n");
        tmp.write("sys/class/thermal/thermal_zone0/temp", "41000\n");
        tmp.write("sys/class/hwmon/hwmon0/name", "acpitz\n");
        tmp.write("sys/class/hwmon/hwmon0/temp1_input", "42000\n");
        tmp.write("sys/class/hwmon/hwmon6/name", "k10temp\n");
        tmp.write("sys/class/hwmon/hwmon6/temp1_input", "67500\n");
        tmp.write("sys/class/hwmon/hwmon7/name", "asus\n");
        tmp.write("sys/class/hwmon/hwmon7/fan1_input", "2900\n");
        tmp.write("sys/class/hwmon/hwmon7/fan2_input", "3100\n");
        tmp.write("sys/class/hwmon/hwmon9/name", "amdgpu\n");
        tmp.write("sys/class/hwmon/hwmon9/temp1_input", "55000\n");
        tmp.write("sys/class/drm/card1/device/gpu_busy_percent", "47\n");
        tmp.write("proc/loadavg", "0.50 0.40 0.30 1/200 1234\n");

        let sysfs = SysfsInterface::with_root(&tmp.root);
        // No asus-nb-wmi/fan_curve file -> has_fan_control must be false, yet fan RPMs still work
        assert!(!sysfs.has_fan_control());
        assert_eq!(sysfs.read_fan_speeds(), (2900, 3100));

        let (cpu_t, gpu_t) = sysfs.read_temperatures();
        assert!((cpu_t - 67.5).abs() < 0.01);
        assert!((gpu_t - 55.0).abs() < 0.01);

        let (_, gpu_usage) = sysfs.read_cpu_gpu_usage();
        assert!((gpu_usage - 47.0).abs() < 0.01);
    }

    #[test]
    fn rgb_keyboard_aligns_paths_handles_off_and_scales_max_brightness() {
        let tmp = TempSysfs::new("rgb");
        // Only asus-nb-wmi/leds exists without brightness -> has_rgb_keyboard must be false
        tmp.write("sys/devices/platform/asus-nb-wmi/leds/keep", "");
        let sysfs = SysfsInterface::with_root(&tmp.root);
        assert!(!sysfs.has_rgb_keyboard());

        // Now add brightness under asus-nb-wmi path with max_brightness = 255
        tmp.write(
            "sys/devices/platform/asus-nb-wmi/leds/asus::kbd_backlight/brightness",
            "0\n",
        );
        tmp.write(
            "sys/devices/platform/asus-nb-wmi/leds/asus::kbd_backlight/max_brightness",
            "255\n",
        );
        let sysfs = SysfsInterface::with_root(&tmp.root);
        assert!(sysfs.has_rgb_keyboard());

        // Brightness 50% of 255 -> 128
        let on = RgbSettings {
            effect: RgbEffect::Static,
            color: RgbColor::new(255, 0, 0),
            color_secondary: None,
            brightness: 50,
            speed: 50,
        };
        sysfs.write_rgb_settings(&on).unwrap();
        let written = fs::read_to_string(
            tmp.root
                .join("sys/devices/platform/asus-nb-wmi/leds/asus::kbd_backlight/brightness"),
        )
        .unwrap();
        assert_eq!(written.trim(), "128");
        assert_eq!(sysfs.read_kbd_brightness_percent(), Some(50));

        // RgbEffect::Off must write 0 even when brightness > 0
        let off = RgbSettings {
            effect: RgbEffect::Off,
            brightness: 90,
            ..on
        };
        sysfs.write_rgb_settings(&off).unwrap();
        let written = fs::read_to_string(
            tmp.root
                .join("sys/devices/platform/asus-nb-wmi/leds/asus::kbd_backlight/brightness"),
        )
        .unwrap();
        assert_eq!(written.trim(), "0");
    }

    #[test]
    fn fan_curve_validates_before_sysfs_write() {
        let tmp = TempSysfs::new("fan_curve");
        tmp.write("sys/devices/platform/asus-nb-wmi/fan_curve", "auto");
        let sysfs = SysfsInterface::with_root(&tmp.root);
        assert!(sysfs.has_fan_control());

        let invalid = FanCurve {
            name: "Bad".to_string(),
            points: vec![
                FanCurvePoint {
                    temperature: 60,
                    fan_percent: 50,
                },
                FanCurvePoint {
                    temperature: 50,
                    fan_percent: 70,
                },
            ],
        };
        let err = sysfs.write_fan_curve(&invalid).unwrap_err();
        assert!(matches!(err, ArmouryError::InvalidValue(_)));

        let valid = FanCurve::default();
        sysfs.write_fan_curve(&valid).unwrap();
        let content =
            fs::read_to_string(tmp.root.join("sys/devices/platform/asus-nb-wmi/fan_curve"))
                .unwrap();
        assert_eq!(content, "30:0,40:20,50:35,60:50,70:70,80:85,90:100");

        sysfs.reset_fan_auto().unwrap();
        let content =
            fs::read_to_string(tmp.root.join("sys/devices/platform/asus-nb-wmi/fan_curve"))
                .unwrap();
        assert_eq!(content, "auto");
    }
}
