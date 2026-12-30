//! Integration with asusctl for enhanced functionality
//!
//! This module provides integration with the asusctl tool when available,
//! offering additional features and better hardware support.

use asus_armoury_common::{ArmouryError, ArmouryResult, PerformanceMode, RgbEffect, RgbSettings};
use std::path::Path;
use std::process::Command;

/// Output captured from running an external command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutput {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

/// Abstraction over external command execution for testability.
pub trait CommandRunner: Send + Sync {
    fn run(&self, program: &str, args: &[&str]) -> std::io::Result<CommandOutput>;
    fn exists(&self, program: &str) -> bool;
}

/// Production command runner backed by `std::process::Command`.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemCommandRunner;

impl CommandRunner for SystemCommandRunner {
    fn run(&self, program: &str, args: &[&str]) -> std::io::Result<CommandOutput> {
        let output = Command::new(program).args(args).output()?;
        Ok(CommandOutput {
            success: output.status.success(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    }

    fn exists(&self, program: &str) -> bool {
        let candidate = Path::new(program);
        if candidate.is_absolute() || program.contains('/') {
            return candidate.is_file();
        }
        if let Some(path_var) = std::env::var_os("PATH") {
            for dir in std::env::split_paths(&path_var) {
                if dir.join(program).is_file() {
                    return true;
                }
            }
        }
        for fallback in ["/usr/bin", "/usr/local/bin", "/bin"] {
            if Path::new(fallback).join(program).is_file() {
                return true;
            }
        }
        false
    }
}

#[cfg(test)]
type QueuedResponses = std::collections::HashMap<
    String,
    std::collections::VecDeque<(std::time::Duration, std::io::Result<CommandOutput>)>,
>;

#[cfg(test)]
#[derive(Default)]
pub struct MockCommandRunner {
    calls: std::sync::Mutex<Vec<(String, Vec<String>)>>,
    existing: std::sync::Mutex<std::collections::HashMap<String, bool>>,
    responses: std::sync::Mutex<QueuedResponses>,
    default_responses:
        std::sync::Mutex<std::collections::HashMap<String, (std::time::Duration, CommandOutput)>>,
}

#[cfg(test)]
impl MockCommandRunner {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_exists(&self, program: impl Into<String>, exists: bool) {
        self.existing
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(program.into(), exists);
    }

    pub fn push_response(
        &self,
        program: impl Into<String>,
        output: std::io::Result<CommandOutput>,
    ) {
        self.push_delayed_response(program, std::time::Duration::ZERO, output);
    }

    pub fn push_delayed_response(
        &self,
        program: impl Into<String>,
        delay: std::time::Duration,
        output: std::io::Result<CommandOutput>,
    ) {
        self.responses
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(program.into())
            .or_default()
            .push_back((delay, output));
    }

    pub fn set_default_response(
        &self,
        program: impl Into<String>,
        delay: std::time::Duration,
        output: CommandOutput,
    ) {
        self.default_responses
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(program.into(), (delay, output));
    }

    pub fn calls(&self) -> Vec<(String, Vec<String>)> {
        self.calls.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

#[cfg(test)]
impl CommandRunner for MockCommandRunner {
    fn run(&self, program: &str, args: &[&str]) -> std::io::Result<CommandOutput> {
        self.calls.lock().unwrap_or_else(|e| e.into_inner()).push((
            program.to_string(),
            args.iter().map(|s| (*s).to_string()).collect(),
        ));

        let queued = self
            .responses
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_mut(program)
            .and_then(|q| q.pop_front());

        if let Some((delay, result)) = queued {
            if !delay.is_zero() {
                std::thread::sleep(delay);
            }
            return result;
        }

        let default = self
            .default_responses
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(program)
            .cloned();

        if let Some((delay, output)) = default {
            if !delay.is_zero() {
                std::thread::sleep(delay);
            }
            return Ok(output);
        }

        Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("MockCommandRunner: no response queued for {}", program),
        ))
    }

    fn exists(&self, program: &str) -> bool {
        self.existing
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(program)
            .copied()
            .unwrap_or(false)
    }
}

/// Check if asusctl is available on the system.
pub fn is_available(runner: &dyn CommandRunner) -> bool {
    runner
        .run("asusctl", &["--version"])
        .map(|o| o.success)
        .unwrap_or(false)
}

/// Set performance profile using asusctl.
pub fn set_profile(runner: &dyn CommandRunner, mode: PerformanceMode) -> ArmouryResult<()> {
    let profile = match mode {
        PerformanceMode::Silent => "Quiet",
        PerformanceMode::Balanced => "Balanced",
        PerformanceMode::Turbo => "Performance",
        PerformanceMode::Manual => "Balanced",
    };

    let output = runner
        .run("asusctl", &["profile", "-P", profile])
        .map_err(|e| ArmouryError::HardwareError(format!("Failed to run asusctl: {}", e)))?;

    if output.success {
        Ok(())
    } else {
        Err(ArmouryError::HardwareError(format!(
            "asusctl failed: {}",
            output.stderr
        )))
    }
}

/// Get current performance profile using asusctl.
pub fn get_profile(runner: &dyn CommandRunner) -> Option<PerformanceMode> {
    let output = runner.run("asusctl", &["profile", "-p"]).ok()?;

    if output.success {
        let profile = output.stdout.trim().to_lowercase();

        match profile.as_str() {
            s if s.contains("quiet") => Some(PerformanceMode::Silent),
            s if s.contains("balanced") => Some(PerformanceMode::Balanced),
            s if s.contains("performance") => Some(PerformanceMode::Turbo),
            _ => None,
        }
    } else {
        None
    }
}

/// Set keyboard LED mode using asusctl.
pub fn set_led_mode(runner: &dyn CommandRunner, settings: &RgbSettings) -> ArmouryResult<()> {
    let mode = match settings.effect {
        RgbEffect::Static => "static",
        RgbEffect::Breathing => "breathe",
        RgbEffect::Rainbow => "rainbow",
        RgbEffect::Wave => "comet",
        RgbEffect::Spectrum => "rainbow",
        RgbEffect::Reactive => "pulse",
        RgbEffect::Off => "off",
    };

    let mut args = vec!["led-mode", "-s", mode];

    // Add color if applicable
    let color_hex = settings.color.to_hex();
    if matches!(
        settings.effect,
        RgbEffect::Static | RgbEffect::Breathing | RgbEffect::Reactive
    ) {
        args.extend(["-c", &color_hex]);
    }

    let output = runner
        .run("asusctl", &args)
        .map_err(|e| ArmouryError::HardwareError(format!("Failed to run asusctl: {}", e)))?;

    if output.success {
        Ok(())
    } else {
        Err(ArmouryError::HardwareError(format!(
            "asusctl led-mode failed: {}",
            output.stderr
        )))
    }
}

/// Set keyboard brightness using asusctl.
pub fn set_kbd_brightness(runner: &dyn CommandRunner, brightness: u8) -> ArmouryResult<()> {
    // asusctl uses brightness levels 0-3
    let level = (brightness.min(100) as u32 * 3 / 100).min(3);
    let level_str = level.to_string();

    let output = runner
        .run("asusctl", &["led-mode", "-b", &level_str])
        .map_err(|e| ArmouryError::HardwareError(format!("Failed to run asusctl: {}", e)))?;

    if output.success {
        Ok(())
    } else {
        Err(ArmouryError::HardwareError(format!(
            "asusctl brightness failed: {}",
            output.stderr
        )))
    }
}

/// Set charge limit using asusctl.
pub fn set_charge_limit(runner: &dyn CommandRunner, limit: u8) -> ArmouryResult<()> {
    let limit_str = limit.to_string();
    let output = runner
        .run("asusctl", &["bios", "-c", &limit_str])
        .map_err(|e| ArmouryError::HardwareError(format!("Failed to run asusctl: {}", e)))?;

    if output.success {
        Ok(())
    } else {
        Err(ArmouryError::HardwareError(format!(
            "asusctl charge limit failed: {}",
            output.stderr
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use asus_armoury_common::RgbColor;

    fn ok_out(stdout: &str) -> CommandOutput {
        CommandOutput {
            success: true,
            stdout: stdout.to_string(),
            stderr: String::new(),
        }
    }

    fn err_out(stderr: &str) -> CommandOutput {
        CommandOutput {
            success: false,
            stdout: String::new(),
            stderr: stderr.to_string(),
        }
    }

    #[test]
    fn is_available_checks_version_success() {
        let runner = MockCommandRunner::new();
        runner.push_response("asusctl", Ok(ok_out("asusctl 6.0.0")));
        assert!(is_available(&runner));

        runner.push_response("asusctl", Ok(err_out("not found")));
        assert!(!is_available(&runner));

        assert_eq!(
            runner.calls(),
            vec![
                ("asusctl".to_string(), vec!["--version".to_string()]),
                ("asusctl".to_string(), vec!["--version".to_string()]),
            ]
        );
    }

    #[test]
    fn set_and_get_profile_map_modes() {
        let runner = MockCommandRunner::new();
        runner.push_response("asusctl", Ok(ok_out("")));
        runner.push_response("asusctl", Ok(ok_out("")));
        runner.push_response("asusctl", Ok(ok_out("Active profile is Performance\n")));
        runner.push_response("asusctl", Ok(ok_out("Active profile is Quiet\n")));
        runner.push_response("asusctl", Ok(ok_out("Active profile is Balanced\n")));

        set_profile(&runner, PerformanceMode::Turbo).unwrap();
        set_profile(&runner, PerformanceMode::Manual).unwrap();
        assert_eq!(get_profile(&runner), Some(PerformanceMode::Turbo));
        assert_eq!(get_profile(&runner), Some(PerformanceMode::Silent));
        assert_eq!(get_profile(&runner), Some(PerformanceMode::Balanced));

        let calls = runner.calls();
        assert_eq!(calls[0].1, vec!["profile", "-P", "Performance"]);
        assert_eq!(calls[1].1, vec!["profile", "-P", "Balanced"]);
    }

    #[test]
    fn set_led_mode_and_brightness_clamping() {
        let runner = MockCommandRunner::new();
        runner.push_response("asusctl", Ok(ok_out("")));
        runner.push_response("asusctl", Ok(ok_out("")));
        runner.push_response("asusctl", Ok(ok_out("")));

        let static_settings = RgbSettings {
            effect: RgbEffect::Static,
            color: RgbColor::new(0x12, 0xAB, 0x34),
            color_secondary: None,
            brightness: 100,
            speed: 50,
        };
        set_led_mode(&runner, &static_settings).unwrap();

        let off_settings = RgbSettings {
            effect: RgbEffect::Off,
            ..static_settings
        };
        set_led_mode(&runner, &off_settings).unwrap();

        set_kbd_brightness(&runner, 255).unwrap();

        let calls = runner.calls();
        assert_eq!(
            calls[0].1,
            vec!["led-mode", "-s", "static", "-c", "#12AB34"]
        );
        assert_eq!(calls[1].1, vec!["led-mode", "-s", "off"]);
        assert_eq!(calls[2].1, vec!["led-mode", "-b", "3"]);
    }

    #[test]
    fn set_charge_limit_propagates_failure() {
        let runner = MockCommandRunner::new();
        runner.push_response("asusctl", Ok(ok_out("")));
        runner.push_response("asusctl", Ok(err_out("permission denied")));

        assert!(set_charge_limit(&runner, 80).is_ok());
        assert!(set_charge_limit(&runner, 80).is_err());
    }
}
