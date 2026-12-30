//! D-Bus server for exposing hardware control to GUI and other applications

use asus_armoury_common::{
    dbus_interface::{DBUS_NAME, DBUS_PATH},
    FanCurve, FanMode, GpuMode, PerformanceMode, Profile, RgbSettings,
};
use log::{error, info, warn};
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use tokio::sync::RwLock;
use zbus::zvariant::Value;
use zbus::{interface, ConnectionBuilder};

use crate::AppState;

/// Authorization abstraction for D-Bus mutating methods.
pub trait Authorizer: Send + Sync {
    fn check<'a, 'm: 'a>(
        &'a self,
        connection: &'a zbus::Connection,
        header: &'a zbus::message::Header<'m>,
        action_id: &'a str,
    ) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>>;
}

/// Production Polkit authorizer querying `org.freedesktop.PolicyKit1.Authority`.
#[derive(Debug, Default, Clone, Copy)]
pub struct PolkitAuthorizer;

impl Authorizer for PolkitAuthorizer {
    fn check<'a, 'm: 'a>(
        &'a self,
        connection: &'a zbus::Connection,
        header: &'a zbus::message::Header<'m>,
        action_id: &'a str,
    ) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(check_polkit(connection, header, action_id))
    }
}

async fn check_polkit(
    connection: &zbus::Connection,
    header: &zbus::message::Header<'_>,
    action_id: &str,
) -> bool {
    let Some(sender) = header.sender() else {
        return false;
    };

    let polkit_proxy: zbus::Proxy<'_> =
        match zbus::proxy::Builder::<zbus::Proxy<'_>>::new(connection)
            .destination("org.freedesktop.PolicyKit1")
            .and_then(|b| b.path("/org/freedesktop/PolicyKit1/Authority"))
            .and_then(|b| b.interface("org.freedesktop.PolicyKit1.Authority"))
            .map(|b| b.cache_properties(zbus::proxy::CacheProperties::No))
        {
            Ok(builder) => match builder.build().await {
                Ok(p) => p,
                Err(e) => {
                    error!("Failed to create PolkitProxy: {}", e);
                    return false;
                }
            },
            Err(e) => {
                error!("Failed to configure PolkitProxy: {}", e);
                return false;
            }
        };

    let mut subject_details = HashMap::new();
    subject_details.insert("name".to_string(), Value::from(sender.as_str()));
    let subject = ("system-bus-name".to_string(), subject_details);

    let details: HashMap<String, String> = HashMap::new();
    let flags: u32 = 1; // AllowUserInteraction
    let cancellation_id = "";

    type CheckResult = (bool, bool, HashMap<String, String>);
    match polkit_proxy
        .call::<_, _, CheckResult>(
            "CheckAuthorization",
            &(subject, action_id, details, flags, cancellation_id),
        )
        .await
    {
        Ok(result) => {
            let is_authorized = result.0;
            info!(
                "Polkit check for {} -> authorized={}",
                action_id, is_authorized
            );
            is_authorized
        }
        Err(e) => {
            error!("Polkit CheckAuthorization failed: {}", e);
            false
        }
    }
}

/// Main D-Bus interface for ASUS Armoury
pub struct ArmouryInterface {
    state: Arc<RwLock<AppState>>,
    authorizer: Arc<dyn Authorizer>,
    tokio_handle: tokio::runtime::Handle,
}

impl ArmouryInterface {
    pub fn new(state: Arc<RwLock<AppState>>) -> Self {
        Self::with_authorizer(state, Arc::new(PolkitAuthorizer))
    }

    pub fn with_authorizer(state: Arc<RwLock<AppState>>, authorizer: Arc<dyn Authorizer>) -> Self {
        Self {
            state,
            authorizer,
            tokio_handle: tokio::runtime::Handle::current(),
        }
    }
}

#[interface(name = "org.asuslinux.Armoury")]
impl ArmouryInterface {
    /// Get the daemon version
    async fn version(&self) -> String {
        env!("CARGO_PKG_VERSION").to_string()
    }

    /// Get hardware capabilities as JSON
    async fn get_capabilities(&self) -> String {
        let caps = {
            let state = self.state.read().await;
            state.hardware.capabilities.clone()
        };
        serde_json::to_string(&caps).unwrap_or_default()
    }

    /// Get system status as JSON (served from background monitoring cache)
    async fn get_system_status(&self) -> String {
        let cache = {
            let state = self.state.read().await;
            state.cached_status.clone()
        };
        let status = cache.read().await.clone();
        serde_json::to_string(&status).unwrap_or_default()
    }

    // ==================== Performance Mode ====================

    /// Get current performance mode
    async fn get_performance_mode(&self) -> String {
        let hw = {
            let state = self.state.read().await;
            state.hardware.clone()
        };
        match self
            .tokio_handle
            .spawn_blocking(move || hw.get_performance_mode())
            .await
        {
            Ok(mode) => mode.to_string(),
            Err(e) => {
                error!("Failed to join get_performance_mode task: {}", e);
                PerformanceMode::default().to_string()
            }
        }
    }

    /// Set performance mode
    async fn set_performance_mode(
        &self,
        #[zbus(header)] header: zbus::message::Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
        mode: &str,
    ) -> bool {
        if !self
            .authorizer
            .check(
                connection,
                &header,
                "org.asuslinux.armoury.set-performance-mode",
            )
            .await
        {
            return false;
        }

        let mode = match mode.to_lowercase().as_str() {
            "silent" => PerformanceMode::Silent,
            "balanced" => PerformanceMode::Balanced,
            "turbo" | "performance" => PerformanceMode::Turbo,
            "manual" => PerformanceMode::Manual,
            _ => return false,
        };

        let hw = {
            let state = self.state.read().await;
            state.hardware.clone()
        };

        match self
            .tokio_handle
            .spawn_blocking(move || hw.set_performance_mode(mode))
            .await
        {
            Ok(Ok(())) => true,
            Ok(Err(e)) => {
                error!("Failed to set performance mode: {}", e);
                false
            }
            Err(e) => {
                error!("Failed to join set_performance_mode task: {}", e);
                false
            }
        }
    }

    // ==================== GPU Mode ====================

    /// Get current GPU mode
    async fn get_gpu_mode(&self) -> String {
        let hw = {
            let state = self.state.read().await;
            state.hardware.clone()
        };
        match self
            .tokio_handle
            .spawn_blocking(move || hw.get_gpu_mode())
            .await
        {
            Ok(mode) => mode.to_string(),
            Err(e) => {
                error!("Failed to join get_gpu_mode task: {}", e);
                GpuMode::default().to_string()
            }
        }
    }

    /// Set GPU mode
    async fn set_gpu_mode(
        &self,
        #[zbus(header)] header: zbus::message::Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
        mode: &str,
    ) -> bool {
        if !self
            .authorizer
            .check(connection, &header, "org.asuslinux.armoury.set-gpu-mode")
            .await
        {
            return false;
        }

        let mode = match mode.to_lowercase().as_str() {
            "integrated" => GpuMode::Integrated,
            "dedicated" => GpuMode::Dedicated,
            "hybrid" => GpuMode::Hybrid,
            "compute" => GpuMode::Compute,
            _ => return false,
        };

        let hw = {
            let state = self.state.read().await;
            state.hardware.clone()
        };

        match self
            .tokio_handle
            .spawn_blocking(move || hw.set_gpu_mode(mode))
            .await
        {
            Ok(Ok(())) => true,
            Ok(Err(e)) => {
                error!("Failed to set GPU mode: {}", e);
                false
            }
            Err(e) => {
                error!("Failed to join set_gpu_mode task: {}", e);
                false
            }
        }
    }

    // ==================== Fan Control ====================

    /// Get fan speeds as JSON { "cpu": rpm, "gpu": rpm }
    async fn get_fan_speeds(&self) -> String {
        let hw = {
            let state = self.state.read().await;
            state.hardware.clone()
        };
        let (cpu, gpu) = match self
            .tokio_handle
            .spawn_blocking(move || hw.get_fan_speeds())
            .await
        {
            Ok(speeds) => speeds,
            Err(e) => {
                error!("Failed to join get_fan_speeds task: {}", e);
                (0, 0)
            }
        };
        serde_json::json!({ "cpu": cpu, "gpu": gpu }).to_string()
    }

    /// Set fan curve from JSON
    async fn set_fan_curve(
        &self,
        #[zbus(header)] header: zbus::message::Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
        curve_json: &str,
    ) -> bool {
        if !self
            .authorizer
            .check(connection, &header, "org.asuslinux.armoury.set-fan-curve")
            .await
        {
            return false;
        }

        let curve: FanCurve = match serde_json::from_str(curve_json) {
            Ok(c) => c,
            Err(e) => {
                error!("Invalid fan curve JSON: {}", e);
                return false;
            }
        };

        // Validate the curve before sending it to hardware.
        if let Err(reason) = curve.validate() {
            error!("Fan curve validation failed: {}", reason);
            return false;
        }

        let hw = {
            let state = self.state.read().await;
            state.hardware.clone()
        };

        match self
            .tokio_handle
            .spawn_blocking(move || hw.set_fan_curve(&curve))
            .await
        {
            Ok(Ok(())) => true,
            Ok(Err(e)) => {
                error!("Failed to set fan curve: {}", e);
                false
            }
            Err(e) => {
                error!("Failed to join set_fan_curve task: {}", e);
                false
            }
        }
    }

    /// Reset fan control to automatic
    async fn reset_fan_auto(
        &self,
        #[zbus(header)] header: zbus::message::Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> bool {
        if !self
            .authorizer
            .check(connection, &header, "org.asuslinux.armoury.set-fan-curve")
            .await
        {
            return false;
        }

        let hw = {
            let state = self.state.read().await;
            state.hardware.clone()
        };

        match self
            .tokio_handle
            .spawn_blocking(move || hw.reset_fan_auto())
            .await
        {
            Ok(Ok(())) => true,
            Ok(Err(e)) => {
                error!("Failed to reset fan control: {}", e);
                false
            }
            Err(e) => {
                error!("Failed to join reset_fan_auto task: {}", e);
                false
            }
        }
    }

    // ==================== Temperature ====================

    /// Get temperatures as JSON { "cpu": temp, "gpu": temp }
    async fn get_temperatures(&self) -> String {
        let hw = {
            let state = self.state.read().await;
            state.hardware.clone()
        };
        let (cpu, gpu) = match self
            .tokio_handle
            .spawn_blocking(move || hw.get_temperatures())
            .await
        {
            Ok(temps) => temps,
            Err(e) => {
                error!("Failed to join get_temperatures task: {}", e);
                (0.0, 0.0)
            }
        };
        serde_json::json!({ "cpu": cpu, "gpu": gpu }).to_string()
    }

    // ==================== RGB Keyboard ====================

    /// Get RGB settings as JSON
    async fn get_rgb_settings(&self) -> String {
        let hw = {
            let state = self.state.read().await;
            state.hardware.clone()
        };
        match self
            .tokio_handle
            .spawn_blocking(move || hw.get_rgb_settings())
            .await
        {
            Ok(settings) => serde_json::to_string(&settings).unwrap_or_default(),
            Err(e) => {
                error!("Failed to join get_rgb_settings task: {}", e);
                String::new()
            }
        }
    }

    /// Set RGB settings from JSON
    async fn set_rgb_settings(
        &self,
        #[zbus(header)] header: zbus::message::Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
        settings_json: &str,
    ) -> bool {
        if !self
            .authorizer
            .check(connection, &header, "org.asuslinux.armoury.set-rgb")
            .await
        {
            return false;
        }

        let settings: RgbSettings = match serde_json::from_str(settings_json) {
            Ok(s) => s,
            Err(e) => {
                error!("Invalid RGB settings JSON: {}", e);
                return false;
            }
        };

        // Validate brightness/speed ranges before touching hardware.
        if let Err(reason) = settings.validate() {
            error!("RGB settings validation failed: {}", reason);
            return false;
        }

        let hw = {
            let state = self.state.read().await;
            state.hardware.clone()
        };

        match self
            .tokio_handle
            .spawn_blocking(move || hw.set_rgb_settings(&settings))
            .await
        {
            Ok(Ok(())) => true,
            Ok(Err(e)) => {
                error!("Failed to set RGB settings: {}", e);
                false
            }
            Err(e) => {
                error!("Failed to join set_rgb_settings task: {}", e);
                false
            }
        }
    }

    // ==================== Battery ====================

    /// Get battery charge limit
    async fn get_battery_limit(&self) -> u8 {
        let hw = {
            let state = self.state.read().await;
            state.hardware.clone()
        };
        match self
            .tokio_handle
            .spawn_blocking(move || hw.get_battery_limit())
            .await
        {
            Ok(limit) => limit,
            Err(e) => {
                error!("Failed to join get_battery_limit task: {}", e);
                100
            }
        }
    }

    /// Set battery charge limit
    async fn set_battery_limit(
        &self,
        #[zbus(header)] header: zbus::message::Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
        limit: u8,
    ) -> bool {
        if !self
            .authorizer
            .check(
                connection,
                &header,
                "org.asuslinux.armoury.set-battery-limit",
            )
            .await
        {
            return false;
        }

        let hw = {
            let state = self.state.read().await;
            state.hardware.clone()
        };

        match self
            .tokio_handle
            .spawn_blocking(move || hw.set_battery_limit(limit))
            .await
        {
            Ok(Ok(())) => true,
            Ok(Err(e)) => {
                error!("Failed to set battery limit: {}", e);
                false
            }
            Err(e) => {
                error!("Failed to join set_battery_limit task: {}", e);
                false
            }
        }
    }

    // ==================== Profiles ====================

    /// List available profiles
    async fn list_profiles(&self) -> String {
        let profiles: Vec<String> = {
            let state = self.state.read().await;
            state
                .profiles
                .list_profiles()
                .iter()
                .map(|p| p.name.clone())
                .collect()
        };
        serde_json::to_string(&profiles).unwrap_or_default()
    }

    /// Get current profile name
    async fn get_current_profile(&self) -> String {
        let state = self.state.read().await;
        state.profiles.current_profile_name().to_string()
    }

    /// Get profile by name as JSON
    async fn get_profile(&self, name: &str) -> String {
        let state = self.state.read().await;
        match state.profiles.get_profile(name) {
            Some(profile) => serde_json::to_string(profile).unwrap_or_default(),
            None => String::new(),
        }
    }

    /// Apply profile by name
    async fn apply_profile(
        &self,
        #[zbus(header)] header: zbus::message::Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
        name: &str,
    ) -> bool {
        // 1) Require performance-mode authorization first.
        if !self
            .authorizer
            .check(
                connection,
                &header,
                "org.asuslinux.armoury.set-performance-mode",
            )
            .await
        {
            return false;
        }

        // 2) Look up profile and clone hardware handle without holding RwLock across I/O.
        let (profile, hw) = {
            let state = self.state.read().await;
            let Some(profile) = state.profiles.get_profile(name).cloned() else {
                error!("Profile not found: {}", name);
                return false;
            };
            (profile, state.hardware.clone())
        };

        if let Err(e) = profile.validate() {
            error!("Profile '{}' validation failed: {}", profile.name, e);
            return false;
        }

        // 3) If GPU mode would change, authorize `set-gpu-mode` BEFORE mutating any hardware.
        let mut switch_gpu = false;
        if hw.capabilities.gpu_switching && hw.uses_supergfxctl() {
            let hw_for_gpu = hw.clone();
            let current_gpu_mode = match self
                .tokio_handle
                .spawn_blocking(move || hw_for_gpu.get_gpu_mode())
                .await
            {
                Ok(mode) => mode,
                Err(e) => {
                    error!("Failed to join get_gpu_mode task: {}", e);
                    return false;
                }
            };

            if profile.gpu_mode != current_gpu_mode {
                if !self
                    .authorizer
                    .check(connection, &header, "org.asuslinux.armoury.set-gpu-mode")
                    .await
                {
                    return false;
                }
                switch_gpu = true;
            }
        }

        // 4) Apply capability-aware hardware settings inside spawn_blocking.
        let profile_name = profile.name.clone();
        let hw_result = self.tokio_handle.spawn_blocking(move || {
            let mut success = true;

            if hw.capabilities.performance_modes || hw.uses_asusctl() {
                if let Err(e) = hw.set_performance_mode(profile.performance_mode) {
                    error!("Failed to set performance mode: {}", e);
                    success = false;
                }
            } else {
                warn!(
                    "Performance modes not supported; skipping performance mode for profile '{}'",
                    profile.name
                );
            }

            if hw.capabilities.fan_control {
                match profile.fan_mode {
                    FanMode::Auto => {
                        if let Err(e) = hw.reset_fan_auto() {
                            error!("Failed to reset fan control to automatic: {}", e);
                            success = false;
                        }
                    }
                    FanMode::Manual => {
                        if let Some(ref curve) = profile.fan_curve {
                            if let Err(e) = hw.set_fan_curve(curve) {
                                error!("Failed to set fan curve: {}", e);
                                success = false;
                            }
                        }
                    }
                }
            } else {
                warn!(
                    "Fan control not supported; skipping fan settings for profile '{}'",
                    profile.name
                );
            }

            if hw.capabilities.rgb_keyboard || hw.uses_asusctl() {
                if let Err(e) = hw.set_rgb_settings(&profile.rgb_settings) {
                    error!("Failed to set RGB settings: {}", e);
                    success = false;
                }
            } else {
                warn!(
                    "RGB keyboard not supported; skipping RGB settings for profile '{}'",
                    profile.name
                );
            }

            if hw.capabilities.battery_limit || hw.uses_asusctl() {
                if let Err(e) = hw.set_battery_limit(profile.battery_settings.charge_limit) {
                    error!("Failed to set battery limit: {}", e);
                    success = false;
                }
            } else {
                warn!(
                    "Battery charge limit not supported; skipping battery settings for profile '{}'",
                    profile.name
                );
            }

            // GPU mode switching is performed on a best-effort basis.
            if switch_gpu {
                if let Err(e) = hw.set_gpu_mode(profile.gpu_mode) {
                    error!("Failed to set GPU mode: {}", e);
                }
            }

            success
        })
        .await;

        let success = match hw_result {
            Ok(s) => s,
            Err(e) => {
                error!("Failed to join apply_profile task: {}", e);
                false
            }
        };

        // 5) Update active profile on success.
        if success {
            let mut state = self.state.write().await;
            state.profiles.set_current_profile(&profile_name);
        }

        success
    }

    /// Save profile from JSON
    async fn save_profile(
        &self,
        #[zbus(header)] header: zbus::message::Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
        profile_json: &str,
    ) -> bool {
        if !self
            .authorizer
            .check(
                connection,
                &header,
                "org.asuslinux.armoury.set-performance-mode",
            )
            .await
        {
            return false;
        }

        let profile: Profile = match serde_json::from_str(profile_json) {
            Ok(p) => p,
            Err(e) => {
                error!("Invalid profile JSON: {}", e);
                return false;
            }
        };

        // Validate the profile contents before writing to disk
        if let Err(e) = profile.validate() {
            error!("Profile validation failed: {}", e);
            return false;
        }

        let mut state = self.state.write().await;
        match state.profiles.save_profile(profile) {
            Ok(()) => true,
            Err(e) => {
                error!("Failed to save profile: {}", e);
                false
            }
        }
    }

    /// Delete profile by name
    async fn delete_profile(
        &self,
        #[zbus(header)] header: zbus::message::Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
        name: &str,
    ) -> bool {
        if !self
            .authorizer
            .check(
                connection,
                &header,
                "org.asuslinux.armoury.set-performance-mode",
            )
            .await
        {
            return false;
        }

        let mut state = self.state.write().await;
        match state.profiles.delete_profile(name) {
            Ok(()) => true,
            Err(e) => {
                error!("Failed to delete profile: {}", e);
                false
            }
        }
    }
}

/// Serve `ArmouryInterface` on an existing D-Bus connection and claim `DBUS_NAME`.
pub async fn serve_on_connection(
    connection: &zbus::Connection,
    interface: ArmouryInterface,
) -> anyhow::Result<()> {
    connection.object_server().at(DBUS_PATH, interface).await?;
    connection.request_name(DBUS_NAME).await?;
    Ok(())
}

/// Run the D-Bus server on the system bus
pub async fn run_server(state: Arc<RwLock<AppState>>) -> anyhow::Result<()> {
    let _connection = ConnectionBuilder::system()?.build().await?;
    serve_on_connection(&_connection, ArmouryInterface::new(state)).await?;

    info!("D-Bus server running at {} ({})", DBUS_NAME, DBUS_PATH);

    // Keep the server running indefinitely without polling sleep
    std::future::pending::<()>().await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::DaemonConfig;
    use crate::hardware::{CommandOutput, HardwareController, MockCommandRunner, SysfsInterface};
    use asus_armoury_common::{BatterySettings, FanCurvePoint, HardwareCapabilities, SystemStatus};
    use std::fs;
    use std::io::{BufRead, BufReader};
    use std::path::PathBuf;
    use std::process::{Child, Command, Stdio};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    use tokio::sync::watch;

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempDir {
        root: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!(
                "asus_armoury_dbus_test_{}_{}_{}",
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

        fn read(&self, rel: &str) -> String {
            fs::read_to_string(self.root.join(rel.trim_start_matches('/'))).unwrap()
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    struct TestDbusDaemon {
        child: Child,
        address: String,
    }

    impl TestDbusDaemon {
        fn start() -> Self {
            let mut child = Command::new("/usr/bin/dbus-daemon")
                .args(["--session", "--nofork", "--print-address"])
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .expect("failed to spawn /usr/bin/dbus-daemon");

            let stdout = child.stdout.take().expect("dbus-daemon stdout");
            let mut reader = BufReader::new(stdout);
            let mut address = String::new();
            reader
                .read_line(&mut address)
                .expect("failed to read dbus-daemon address");
            let address = address.trim().to_string();
            assert!(!address.is_empty(), "dbus-daemon returned empty address");

            Self { child, address }
        }

        async fn connect(&self) -> zbus::Connection {
            ConnectionBuilder::address(self.address.as_str())
                .unwrap()
                .build()
                .await
                .unwrap()
        }
    }

    impl Drop for TestDbusDaemon {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    type RecordedPolkitCall = (String, String, String, u32);

    #[derive(Clone, Default)]
    struct MockPolkitState {
        decisions: Arc<Mutex<HashMap<String, bool>>>,
        default_allow: Arc<Mutex<bool>>,
        recorded_calls: Arc<Mutex<Vec<RecordedPolkitCall>>>,
    }

    impl MockPolkitState {
        fn set_decision(&self, action_id: &str, allow: bool) {
            self.decisions
                .lock()
                .unwrap()
                .insert(action_id.to_string(), allow);
        }

        fn calls(&self) -> Vec<RecordedPolkitCall> {
            self.recorded_calls.lock().unwrap().clone()
        }
    }

    struct MockPolkitAuthority {
        state: MockPolkitState,
    }

    #[interface(name = "org.freedesktop.PolicyKit1.Authority")]
    impl MockPolkitAuthority {
        async fn check_authorization(
            &self,
            subject: (String, HashMap<String, zbus::zvariant::OwnedValue>),
            action_id: String,
            _details: HashMap<String, String>,
            flags: u32,
            _cancellation_id: String,
        ) -> ((bool, bool, HashMap<String, String>),) {
            let sender_name = subject
                .1
                .get("name")
                .and_then(|v| v.downcast_ref::<zbus::zvariant::Str<'_>>().ok())
                .map(|s| s.to_string())
                .unwrap_or_default();

            self.state.recorded_calls.lock().unwrap().push((
                subject.0,
                sender_name,
                action_id.clone(),
                flags,
            ));

            let allowed = self
                .state
                .decisions
                .lock()
                .unwrap()
                .get(&action_id)
                .copied()
                .unwrap_or_else(|| *self.state.default_allow.lock().unwrap());

            ((allowed, false, HashMap::new()),)
        }
    }

    struct StaticAuthorizer(bool);

    impl Authorizer for StaticAuthorizer {
        fn check<'a, 'm: 'a>(
            &'a self,
            _connection: &'a zbus::Connection,
            _header: &'a zbus::message::Header<'m>,
            _action_id: &'a str,
        ) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
            let allowed = self.0;
            Box::pin(async move { allowed })
        }
    }

    #[zbus::proxy(
        interface = "org.asuslinux.Armoury",
        default_service = "org.asuslinux.Armoury",
        default_path = "/org/asuslinux/Armoury"
    )]
    trait TestArmouryClient {
        fn get_capabilities(&self) -> zbus::Result<String>;
        fn get_system_status(&self) -> zbus::Result<String>;
        fn get_performance_mode(&self) -> zbus::Result<String>;
        fn set_performance_mode(&self, mode: &str) -> zbus::Result<bool>;
        fn get_gpu_mode(&self) -> zbus::Result<String>;
        fn set_gpu_mode(&self, mode: &str) -> zbus::Result<bool>;
        fn get_battery_limit(&self) -> zbus::Result<u8>;
        fn list_profiles(&self) -> zbus::Result<String>;
        fn get_current_profile(&self) -> zbus::Result<String>;
        fn apply_profile(&self, name: &str) -> zbus::Result<bool>;
        fn save_profile(&self, profile_json: &str) -> zbus::Result<bool>;
    }

    fn write_full_sysfs(tmp: &TempDir, subdir: &str) -> PathBuf {
        let root = tmp.root.join(subdir);
        let write_rel = |rel: &str, content: &str| {
            let p = root.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, content).unwrap();
        };
        write_rel("sys/class/dmi/id/product_name", "ROG Zephyrus G14\n");
        write_rel("sys/devices/platform/asus-nb-wmi/fan_curve", "auto");
        write_rel("sys/firmware/acpi/platform_profile", "balanced\n");
        write_rel("sys/class/leds/asus::kbd_backlight/brightness", "3\n");
        write_rel("sys/class/leds/asus::kbd_backlight/max_brightness", "3\n");
        write_rel("sys/class/power_supply/ACAD/type", "Mains\n");
        write_rel("sys/class/power_supply/ACAD/online", "1\n");
        write_rel("sys/class/power_supply/BAT1/type", "Battery\n");
        write_rel("sys/class/power_supply/BAT1/capacity", "80\n");
        write_rel(
            "sys/class/power_supply/BAT1/charge_control_end_threshold",
            "100\n",
        );
        write_rel("sys/class/power_supply/BAT1/power_now", "14000000\n");
        write_rel("sys/class/hwmon/hwmon1/name", "k10temp\n");
        write_rel("sys/class/hwmon/hwmon1/temp1_input", "51000\n");
        write_rel("sys/class/hwmon/hwmon2/name", "asus\n");
        write_rel("sys/class/hwmon/hwmon2/fan1_input", "2100\n");
        write_rel("sys/class/hwmon/hwmon2/fan2_input", "2200\n");
        write_rel("proc/loadavg", "0.30 0.25 0.20 1/120 1\n");
        root
    }

    fn test_config(tmp: &TempDir) -> DaemonConfig {
        DaemonConfig {
            profiles_dir: tmp.root.join("profiles"),
            default_profile: "Balanced".to_string(),
            debug: false,
            poll_interval_ms: 100,
            use_asusctl: false,
            use_supergfxctl: true,
        }
    }

    #[tokio::test]
    async fn polkit_authorizer_wire_call_and_apply_profile_gpu_ordering() {
        tokio::time::timeout(Duration::from_secs(10), async {
            let bus = TestDbusDaemon::start();
            let tmp = TempDir::new("polkit_wire");
            let sys_root = write_full_sysfs(&tmp, "sysroot");

            let runner = Arc::new(MockCommandRunner::new());
            runner.set_exists("supergfxctl", true);
            // Default response for supergfxctl -g / -m
            runner.set_default_response(
                "supergfxctl",
                Duration::ZERO,
                CommandOutput {
                    success: true,
                    stdout: "Hybrid\n".to_string(),
                    stderr: String::new(),
                },
            );

            let hw = HardwareController::new_with_deps(
                false,
                true,
                SysfsInterface::with_root(&sys_root),
                runner.clone(),
            )
            .unwrap();
            let app_state = Arc::new(RwLock::new(AppState::new_with_parts(test_config(&tmp), hw)));

            // Host mock org.freedesktop.PolicyKit1.Authority on private bus
            let polkit_state = MockPolkitState::default();
            let polkit_conn = bus.connect().await;
            polkit_conn
                .object_server()
                .at(
                    "/org/freedesktop/PolicyKit1/Authority",
                    MockPolkitAuthority {
                        state: polkit_state.clone(),
                    },
                )
                .await
                .unwrap();
            polkit_conn
                .request_name("org.freedesktop.PolicyKit1")
                .await
                .unwrap();

            // Host ArmouryInterface with REAL PolkitAuthorizer on private bus
            let server_conn = bus.connect().await;
            serve_on_connection(&server_conn, ArmouryInterface::new(app_state.clone()))
                .await
                .unwrap();

            let client_conn = bus.connect().await;
            let client_unique = client_conn.unique_name().unwrap().to_string();
            let proxy = TestArmouryClientProxy::new(&client_conn).await.unwrap();

            // 1) Denied by Polkit -> SetPerformanceMode returns false and hardware stays Balanced
            polkit_state.set_decision("org.asuslinux.armoury.set-performance-mode", false);
            assert!(!proxy.set_performance_mode("Turbo").await.unwrap());
            assert_eq!(proxy.get_performance_mode().await.unwrap(), "Balanced");

            let calls = polkit_state.calls();
            assert_eq!(calls.len(), 1);
            assert_eq!(calls[0].0, "system-bus-name");
            assert_eq!(calls[0].1, client_unique);
            assert_eq!(calls[0].2, "org.asuslinux.armoury.set-performance-mode");
            assert_eq!(calls[0].3, 1);

            // 2) Allow performance mode, DENY gpu mode -> ApplyProfile("Gaming") must abort before
            //    mutating performance mode, RGB, battery, or GPU!
            polkit_state.set_decision("org.asuslinux.armoury.set-performance-mode", true);
            polkit_state.set_decision("org.asuslinux.armoury.set-gpu-mode", false);
            assert!(!proxy.apply_profile("Gaming").await.unwrap());
            assert_eq!(proxy.get_performance_mode().await.unwrap(), "Balanced");
            assert_eq!(proxy.get_current_profile().await.unwrap(), "Balanced");

            let calls = polkit_state.calls();
            assert_eq!(calls.len(), 3);
            assert_eq!(calls[1].2, "org.asuslinux.armoury.set-performance-mode");
            assert_eq!(calls[2].2, "org.asuslinux.armoury.set-gpu-mode");

            // 3) Allow both -> ApplyProfile("Gaming") succeeds and switches GPU to Dedicated
            polkit_state.set_decision("org.asuslinux.armoury.set-gpu-mode", true);
            assert!(proxy.apply_profile("Gaming").await.unwrap());
            assert_eq!(proxy.get_performance_mode().await.unwrap(), "Turbo");
            assert_eq!(proxy.get_current_profile().await.unwrap(), "Gaming");

            assert!(runner
                .calls()
                .iter()
                .any(|(prog, args)| prog == "supergfxctl" && args == &["-m", "Dedicated"]));
        })
        .await
        .expect("polkit wire test timed out");
    }

    #[tokio::test]
    async fn apply_profile_handles_fan_modes_and_partial_capabilities() {
        tokio::time::timeout(Duration::from_secs(10), async {
            let bus = TestDbusDaemon::start();
            let tmp = TempDir::new("apply_fan_caps");
            let sys_root = write_full_sysfs(&tmp, "sysroot");

            let runner = Arc::new(MockCommandRunner::new());
            let hw = HardwareController::new_with_deps(
                false,
                false,
                SysfsInterface::with_root(&sys_root),
                runner,
            )
            .unwrap();
            let app_state = Arc::new(RwLock::new(AppState::new_with_parts(test_config(&tmp), hw)));

            let server_conn = bus.connect().await;
            serve_on_connection(
                &server_conn,
                ArmouryInterface::with_authorizer(
                    app_state.clone(),
                    Arc::new(StaticAuthorizer(true)),
                ),
            )
            .await
            .unwrap();

            let client_conn = bus.connect().await;
            let proxy = TestArmouryClientProxy::new(&client_conn).await.unwrap();

            // Save a Manual fan profile and apply it
            let manual_curve = FanCurve {
                name: "CustomCurve".to_string(),
                points: vec![
                    FanCurvePoint {
                        temperature: 40,
                        fan_percent: 25,
                    },
                    FanCurvePoint {
                        temperature: 75,
                        fan_percent: 90,
                    },
                ],
            };
            let manual_profile = Profile {
                name: "ManualTest".to_string(),
                performance_mode: PerformanceMode::Manual,
                gpu_mode: GpuMode::Hybrid,
                fan_mode: FanMode::Manual,
                fan_curve: Some(manual_curve),
                rgb_settings: RgbSettings::default(),
                battery_settings: BatterySettings { charge_limit: 80 },
            };
            assert!(proxy
                .save_profile(&serde_json::to_string(&manual_profile).unwrap())
                .await
                .unwrap());
            assert!(proxy.apply_profile("ManualTest").await.unwrap());
            assert_eq!(
                tmp.read("sysroot/sys/devices/platform/asus-nb-wmi/fan_curve"),
                "40:25,75:90"
            );
            assert_eq!(proxy.get_current_profile().await.unwrap(), "ManualTest");

            // Switch from Manual -> Auto ("Balanced"): must reset fan_curve to "auto"
            assert!(proxy.apply_profile("Balanced").await.unwrap());
            assert_eq!(
                tmp.read("sysroot/sys/devices/platform/asus-nb-wmi/fan_curve"),
                "auto"
            );
            assert_eq!(proxy.get_current_profile().await.unwrap(), "Balanced");

            // Profile with FanMode::Auto and a leftover fan_curve: Some(...) must STILL reset to "auto"
            let auto_with_curve = Profile {
                name: "AutoWithCurve".to_string(),
                performance_mode: PerformanceMode::Silent,
                gpu_mode: GpuMode::Hybrid,
                fan_mode: FanMode::Auto,
                fan_curve: Some(FanCurve::default()),
                rgb_settings: RgbSettings::default(),
                battery_settings: BatterySettings { charge_limit: 60 },
            };
            assert!(proxy
                .save_profile(&serde_json::to_string(&auto_with_curve).unwrap())
                .await
                .unwrap());
            // Write something non-auto to confirm apply_profile resets it
            tmp.write(
                "sysroot/sys/devices/platform/asus-nb-wmi/fan_curve",
                "50:50",
            );
            assert!(proxy.apply_profile("AutoWithCurve").await.unwrap());
            assert_eq!(
                tmp.read("sysroot/sys/devices/platform/asus-nb-wmi/fan_curve"),
                "auto"
            );

            // Partial capabilities: only battery_limit supported; performance/fan/rgb unsupported
            let partial_tmp = TempDir::new("partial_caps");
            partial_tmp.write("sys/devices/platform/asus-nb-wmi/keep", "");
            partial_tmp.write("sys/class/power_supply/BAT0/type", "Battery\n");
            partial_tmp.write(
                "sys/class/power_supply/BAT0/charge_control_end_threshold",
                "100\n",
            );

            let partial_runner = Arc::new(MockCommandRunner::new());
            let partial_hw = HardwareController::new_with_deps(
                false,
                false,
                SysfsInterface::with_root(&partial_tmp.root),
                partial_runner,
            )
            .unwrap();
            assert!(!partial_hw.capabilities.performance_modes);
            assert!(!partial_hw.capabilities.fan_control);
            assert!(!partial_hw.capabilities.rgb_keyboard);
            assert!(partial_hw.capabilities.battery_limit);

            let partial_state = Arc::new(RwLock::new(AppState::new_with_parts(
                test_config(&partial_tmp),
                partial_hw,
            )));

            let bus2 = TestDbusDaemon::start();
            let s2 = bus2.connect().await;
            serve_on_connection(
                &s2,
                ArmouryInterface::with_authorizer(partial_state, Arc::new(StaticAuthorizer(true))),
            )
            .await
            .unwrap();
            let c2 = bus2.connect().await;
            let p2 = TestArmouryClientProxy::new(&c2).await.unwrap();

            assert!(p2.apply_profile("Silent").await.unwrap());
            assert_eq!(p2.get_current_profile().await.unwrap(), "Silent");
            assert_eq!(p2.get_battery_limit().await.unwrap(), 60);
        })
        .await
        .expect("apply_profile fan/capabilities test timed out");
    }

    #[tokio::test]
    async fn concurrent_dbus_status_and_profiles_do_not_stall_behind_slow_gpu_command() {
        tokio::time::timeout(Duration::from_secs(10), async {
            let bus = TestDbusDaemon::start();
            let tmp = TempDir::new("concurrency");
            let sys_root = write_full_sysfs(&tmp, "sysroot");

            let runner = Arc::new(MockCommandRunner::new());
            runner.set_exists("supergfxctl", true);
            // First call: startup profile's `supergfxctl -g` check
            runner.push_response(
                "supergfxctl",
                Ok(CommandOutput {
                    success: true,
                    stdout: "Hybrid\n".to_string(),
                    stderr: String::new(),
                }),
            );
            // Second call: slow 250ms SetGpuMode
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
                SysfsInterface::with_root(&sys_root),
                runner,
            )
            .unwrap();

            let app_state = Arc::new(RwLock::new(AppState::new_with_parts(test_config(&tmp), hw)));

            let (shutdown_tx, shutdown_rx) = watch::channel(false);
            let monitor_handle =
                tokio::spawn(crate::run_monitoring_loop(app_state.clone(), shutdown_rx));

            let server_conn = bus.connect().await;
            serve_on_connection(
                &server_conn,
                ArmouryInterface::with_authorizer(
                    app_state.clone(),
                    Arc::new(StaticAuthorizer(true)),
                ),
            )
            .await
            .unwrap();

            let client_conn = bus.connect().await;
            let proxy_slow = TestArmouryClientProxy::new(&client_conn).await.unwrap();
            let proxy_fast = TestArmouryClientProxy::new(&client_conn).await.unwrap();

            let gpu_task =
                tokio::spawn(async move { proxy_slow.set_gpu_mode("Dedicated").await.unwrap() });

            // Wait until set_gpu_mode has entered the 250ms mock command sleep
            tokio::time::sleep(Duration::from_millis(30)).await;

            let start = Instant::now();
            let (status_json, profiles_json, caps_json) = tokio::join!(
                proxy_fast.get_system_status(),
                proxy_fast.list_profiles(),
                proxy_fast.get_capabilities(),
            );
            let fast_elapsed = start.elapsed();

            assert!(
                fast_elapsed < Duration::from_millis(120),
                "D-Bus queries stalled behind slow command for {:?}",
                fast_elapsed
            );

            let status: SystemStatus = serde_json::from_str(&status_json.unwrap()).unwrap();
            assert_eq!(status.battery_percent, 80);
            assert_eq!(status.cpu_fan_rpm, 2100);
            let profiles: Vec<String> = serde_json::from_str(&profiles_json.unwrap()).unwrap();
            assert!(profiles.contains(&"Balanced".to_string()));
            let caps: HardwareCapabilities = serde_json::from_str(&caps_json.unwrap()).unwrap();
            assert!(caps.gpu_switching);

            assert!(gpu_task.await.unwrap());

            // Update sysfs dynamically and verify D-Bus GetSystemStatus reflects live polling updates
            tmp.write("sysroot/sys/class/hwmon/hwmon1/temp1_input", "79000\n");
            tmp.write("sysroot/sys/class/hwmon/hwmon2/fan1_input", "4500\n");

            let mut saw_live_update = false;
            let deadline = tokio::time::Instant::now() + Duration::from_millis(600);
            while tokio::time::Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(50)).await;
                let live_json = proxy_fast.get_system_status().await.unwrap();
                let live: SystemStatus = serde_json::from_str(&live_json).unwrap();
                if (live.cpu_temp - 79.0).abs() < 0.01 && live.cpu_fan_rpm == 4500 {
                    saw_live_update = true;
                    break;
                }
            }

            let _ = shutdown_tx.send(true);
            monitor_handle.await.unwrap();
            assert!(
                saw_live_update,
                "D-Bus GetSystemStatus did not reflect live sysfs updates within 600ms"
            );
        })
        .await
        .expect("concurrency test timed out");
    }
}
