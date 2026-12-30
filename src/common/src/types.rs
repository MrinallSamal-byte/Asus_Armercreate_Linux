//! Common data types for ASUS Armoury Crate Linux

use serde::{Deserialize, Serialize};

/// CPU Performance modes available on ASUS laptops
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum PerformanceMode {
    /// Silent mode - prioritizes low noise and temperatures
    Silent,
    /// Balanced mode - default mode balancing performance and thermals
    #[default]
    Balanced,
    /// Turbo/Performance mode - maximum performance
    Turbo,
    /// Manual mode - user-defined settings
    Manual,
}

impl std::fmt::Display for PerformanceMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Silent => write!(f, "Silent"),
            Self::Balanced => write!(f, "Balanced"),
            Self::Turbo => write!(f, "Turbo"),
            Self::Manual => write!(f, "Manual"),
        }
    }
}

/// GPU operation modes
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum GpuMode {
    /// Use integrated graphics only
    Integrated,
    /// Use dedicated GPU only
    Dedicated,
    /// Hybrid mode - automatic switching
    #[default]
    Hybrid,
    /// Compute mode - GPU available but no display output
    Compute,
}

impl std::fmt::Display for GpuMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Integrated => write!(f, "Integrated"),
            Self::Dedicated => write!(f, "Dedicated"),
            Self::Hybrid => write!(f, "Hybrid"),
            Self::Compute => write!(f, "Compute"),
        }
    }
}

/// Fan control mode
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum FanMode {
    /// Automatic fan control based on temperature
    #[default]
    Auto,
    /// Manual fan curve
    Manual,
}

/// A point in a fan curve (temperature -> fan percentage)
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct FanCurvePoint {
    /// Temperature in Celsius
    pub temperature: u8,
    /// Fan speed percentage (0-100)
    pub fan_percent: u8,
}

/// Fan curve definition with multiple temperature/speed points
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FanCurve {
    /// Name of the fan curve profile
    pub name: String,
    /// Points defining the fan curve
    pub points: Vec<FanCurvePoint>,
}

impl Default for FanCurve {
    fn default() -> Self {
        Self {
            name: "Default".to_string(),
            points: vec![
                FanCurvePoint {
                    temperature: 30,
                    fan_percent: 0,
                },
                FanCurvePoint {
                    temperature: 40,
                    fan_percent: 20,
                },
                FanCurvePoint {
                    temperature: 50,
                    fan_percent: 35,
                },
                FanCurvePoint {
                    temperature: 60,
                    fan_percent: 50,
                },
                FanCurvePoint {
                    temperature: 70,
                    fan_percent: 70,
                },
                FanCurvePoint {
                    temperature: 80,
                    fan_percent: 85,
                },
                FanCurvePoint {
                    temperature: 90,
                    fan_percent: 100,
                },
            ],
        }
    }
}

impl FanCurve {
    /// Validate the fan curve, returning an error string if invalid.
    ///
    /// Rules enforced:
    /// - At least one point must be present.
    /// - Temperature must be in the range 0–100 °C.
    /// - Fan speed must be in the range 0–100 %.
    /// - Points must be sorted in strictly ascending temperature order
    ///   (duplicates are not permitted).
    pub fn validate(&self) -> Result<(), String> {
        if self.points.is_empty() {
            return Err("Fan curve must have at least one point".to_string());
        }

        let mut prev_temp: Option<u8> = None;
        for (i, point) in self.points.iter().enumerate() {
            if point.temperature > 100 {
                return Err(format!(
                    "Point {}: temperature {} exceeds maximum of 100 °C",
                    i, point.temperature
                ));
            }
            if point.fan_percent > 100 {
                return Err(format!(
                    "Point {}: fan_percent {} exceeds maximum of 100%",
                    i, point.fan_percent
                ));
            }
            if let Some(prev) = prev_temp {
                if point.temperature <= prev {
                    return Err(format!(
                        "Point {}: temperature {} is not strictly greater than previous temperature {}",
                        i, point.temperature, prev
                    ));
                }
            }
            prev_temp = Some(point.temperature);
        }

        Ok(())
    }

    /// Compute the inclusive `(min_temp, max_temp)` bounds for the point at `index`
    /// while keeping temperatures strictly ascending within `0..=100` °C.
    ///
    /// Returns `None` if `index` is out of bounds or neighbor constraints leave
    /// no valid temperature (`min_temp > max_temp`).
    pub fn temperature_bounds(&self, index: usize) -> Option<(u8, u8)> {
        if index >= self.points.len() {
            return None;
        }
        let min_t = if index > 0 {
            let prev = self.points[index - 1].temperature;
            if prev >= 100 {
                return None;
            }
            prev + 1
        } else {
            0
        };
        let max_t = if index + 1 < self.points.len() {
            let next = self.points[index + 1].temperature;
            if next == 0 {
                return None;
            }
            (next - 1).min(100)
        } else {
            100
        };
        if min_t > max_t {
            None
        } else {
            Some((min_t, max_t))
        }
    }

    /// Map widget `(x, y)` coordinates onto a constrained `FanCurvePoint` for `index`.
    ///
    /// Returns `None` if the drawable graph dimensions are non-positive, any input
    /// coordinate/dimension is non-finite, or [`Self::temperature_bounds`] is empty.
    pub fn map_graph_coords_to_point(
        &self,
        index: usize,
        x: f64,
        y: f64,
        padding: f64,
        width: f64,
        height: f64,
    ) -> Option<FanCurvePoint> {
        if !x.is_finite()
            || !y.is_finite()
            || !padding.is_finite()
            || !width.is_finite()
            || !height.is_finite()
        {
            return None;
        }
        let graph_width = width - 2.0 * padding;
        let graph_height = height - 2.0 * padding;
        if graph_width <= 0.0 || graph_height <= 0.0 {
            return None;
        }
        let (min_t, max_t) = self.temperature_bounds(index)?;
        let new_t = (((x - padding) / graph_width) * 100.0)
            .round()
            .clamp(min_t as f64, max_t as f64) as u8;
        let new_p = (100.0 - ((y - padding) / graph_height) * 100.0)
            .round()
            .clamp(0.0, 100.0) as u8;
        Some(FanCurvePoint {
            temperature: new_t,
            fan_percent: new_p,
        })
    }
}

/// RGB lighting effects
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum RgbEffect {
    /// Static single color
    #[default]
    Static,
    /// Breathing/pulsing effect
    Breathing,
    /// Rainbow color cycling
    Rainbow,
    /// Color wave effect
    Wave,
    /// Spectrum cycling
    Spectrum,
    /// Reactive/keypress effect
    Reactive,
    /// Off
    Off,
}

impl std::fmt::Display for RgbEffect {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Static => write!(f, "Static"),
            Self::Breathing => write!(f, "Breathing"),
            Self::Rainbow => write!(f, "Rainbow"),
            Self::Wave => write!(f, "Wave"),
            Self::Spectrum => write!(f, "Spectrum"),
            Self::Reactive => write!(f, "Reactive"),
            Self::Off => write!(f, "Off"),
        }
    }
}

/// RGB color value (24-bit, one byte per channel).
///
/// Each channel is in the range 0–255.  The struct derives `Default` which
/// yields black (`#000000`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default)]
pub struct RgbColor {
    /// Red channel (0–255).
    pub r: u8,
    /// Green channel (0–255).
    pub g: u8,
    /// Blue channel (0–255).
    pub b: u8,
}

impl RgbColor {
    /// Create a new `RgbColor` from individual channel values (0–255).
    pub fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// Parse an RGB color from a CSS-style hex string (with or without a single leading `#`).
    ///
    /// Returns `None` if the string is not a valid 6-digit ASCII hex color.
    pub fn from_hex(hex: &str) -> Option<Self> {
        let hex = hex.strip_prefix('#').unwrap_or(hex);
        if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
        let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
        let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
        Some(Self { r, g, b })
    }

    /// Construct an `RgbColor` from normalized `[0.0, 1.0]` channel values,
    /// rounding to the nearest byte and clamping out-of-range/NaN inputs safely.
    pub fn from_normalized(r: f32, g: f32, b: f32) -> Self {
        fn channel_from_f32(value: f32) -> u8 {
            if value.is_nan() {
                0
            } else {
                (value * 255.0).round().clamp(0.0, 255.0) as u8
            }
        }
        Self {
            r: channel_from_f32(r),
            g: channel_from_f32(g),
            b: channel_from_f32(b),
        }
    }

    /// Format the color as an uppercase CSS hex string (e.g. `"#FF8000"`).
    pub fn to_hex(&self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }
}

impl RgbSettings {
    /// Validate the RGB settings.
    ///
    /// Currently checks that brightness and speed are in the range 0–100.
    /// Individual channel values of `RgbColor` are always valid because they
    /// are stored as `u8` (0–255).
    pub fn validate(&self) -> Result<(), String> {
        if self.brightness > 100 {
            return Err(format!(
                "Brightness {} is out of range (0–100)",
                self.brightness
            ));
        }
        if self.speed > 100 {
            return Err(format!("Speed {} is out of range (0–100)", self.speed));
        }
        Ok(())
    }
}

/// RGB keyboard settings
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RgbSettings {
    /// Current effect
    pub effect: RgbEffect,
    /// Primary color
    pub color: RgbColor,
    /// Secondary color (for effects that use two colors)
    pub color_secondary: Option<RgbColor>,
    /// Brightness (0-100)
    pub brightness: u8,
    /// Effect speed (0-100)
    pub speed: u8,
}

impl Default for RgbSettings {
    fn default() -> Self {
        Self {
            effect: RgbEffect::Static,
            color: RgbColor::new(255, 0, 0),
            color_secondary: None,
            brightness: 100,
            speed: 50,
        }
    }
}

/// Battery charge limit settings
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct BatterySettings {
    /// Maximum charge limit percentage (60, 80, or 100)
    pub charge_limit: u8,
}

impl Default for BatterySettings {
    fn default() -> Self {
        Self { charge_limit: 100 }
    }
}

impl BatterySettings {
    /// Validate the battery settings.
    pub fn validate(&self) -> Result<(), String> {
        match self.charge_limit {
            60 | 80 | 100 => Ok(()),
            other => Err(format!(
                "Invalid battery charge limit: {}% (must be 60, 80, or 100)",
                other
            )),
        }
    }
}

/// System status information
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SystemStatus {
    /// CPU temperature in Celsius
    pub cpu_temp: f32,
    /// GPU temperature in Celsius
    pub gpu_temp: f32,
    /// CPU usage percentage
    pub cpu_usage: f32,
    /// GPU usage percentage
    pub gpu_usage: f32,
    /// CPU fan speed (RPM)
    pub cpu_fan_rpm: u32,
    /// GPU fan speed (RPM)
    pub gpu_fan_rpm: u32,
    /// Battery percentage
    pub battery_percent: u8,
    /// Whether AC is connected
    pub ac_connected: bool,
    /// Current power draw in watts
    pub power_draw: f32,
}

/// User profile containing all settings
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Profile {
    /// Profile name
    pub name: String,
    /// Performance mode
    pub performance_mode: PerformanceMode,
    /// GPU mode
    pub gpu_mode: GpuMode,
    /// Fan settings
    pub fan_mode: FanMode,
    /// Custom fan curve (if fan_mode is Manual)
    pub fan_curve: Option<FanCurve>,
    /// RGB keyboard settings
    pub rgb_settings: RgbSettings,
    /// Battery settings
    pub battery_settings: BatterySettings,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            name: "Default".to_string(),
            performance_mode: PerformanceMode::Balanced,
            gpu_mode: GpuMode::Hybrid,
            fan_mode: FanMode::Auto,
            fan_curve: None,
            rgb_settings: RgbSettings::default(),
            battery_settings: BatterySettings::default(),
        }
    }
}

impl Profile {
    /// Validate all settings in this profile.
    pub fn validate(&self) -> Result<(), String> {
        if self.name.trim().is_empty()
            || self.name.trim() != self.name
            || !self
                .name
                .chars()
                .all(|c| c.is_alphanumeric() || c == '_' || c == '-' || c == ' ')
        {
            return Err(format!("Invalid profile name: {}", self.name));
        }
        if self.fan_mode == FanMode::Manual {
            if let Some(ref curve) = self.fan_curve {
                curve.validate()?;
            } else {
                return Err("Manual fan mode selected, but no fan curve provided".to_string());
            }
        }
        self.rgb_settings.validate()?;
        self.battery_settings.validate()?;
        Ok(())
    }
}

/// Supported ASUS laptop features
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct HardwareCapabilities {
    /// Whether performance mode switching is supported
    pub performance_modes: bool,
    /// Whether GPU mode switching is supported
    pub gpu_switching: bool,
    /// Whether fan control is supported
    pub fan_control: bool,
    /// Whether RGB keyboard control is supported
    pub rgb_keyboard: bool,
    /// Whether per-key RGB is supported
    pub per_key_rgb: bool,
    /// Whether battery charge limit is supported
    pub battery_limit: bool,
    /// Whether panel overdrive is supported
    pub panel_overdrive: bool,
    /// Whether Anime Matrix display is supported
    pub anime_matrix: bool,
    /// Model name if detected
    pub model_name: Option<String>,
}
