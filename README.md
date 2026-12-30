# ASUS Armoury Crate Linux

A Linux desktop application providing ASUS Armoury Crate functionality for ASUS laptops (TUF / ROG series). Control hardware performance, fans, RGB lighting, and more directly from Linux.

![License](https://img.shields.io/badge/license-GPL--3.0--or--later-blue.svg)
![Platform](https://img.shields.io/badge/platform-Linux-green.svg)

## Table of Contents

- [Features](#features)
- [Supported Models](#supported-models)
- [Project Structure](#project-structure)
- [Installation](#installation)
- [Usage](#usage)
- [Configuration](#configuration)
- [D-Bus Interface & Polkit](#d-bus-interface--polkit)
- [Architecture](#architecture)
- [Development & Testing](#development--testing)
- [Troubleshooting](#troubleshooting)
- [Documentation](#documentation)
- [Related Projects](#related-projects)
- [License](#license)
- [Acknowledgments](#acknowledgments)

## Features

### Hardware & Performance Control
- **CPU Performance Modes**: `Silent` / `Balanced` / `Turbo` / `Manual` (via `asusctl` when enabled/available or ACPI `platform_profile` sysfs)
- **GPU Mode Switching**: `Integrated` / `Hybrid` / `Dedicated` / `Compute` (via `supergfxctl` when enabled/available)
- **Fan Control**: Automatic mode reset and custom temperature-to-percentage fan curves (validated before applying; curve writes require `asus-nb-wmi/fan_curve`)
- **System Monitoring**: Cached background polling for CPU/GPU temperatures, CPU/GPU fan RPMs, CPU/GPU usage, battery percentage, AC status, and power draw
- **Battery Management**: Charge limit control (`60%` / `80%` / `100%`) across `BAT0`/`BAT1` `charge_control_end_threshold`

### RGB Keyboard Control
- Effect variants: `Static`, `Breathing`, `Rainbow`, `Wave`, `Spectrum`, `Reactive`, and `Off`
- Custom 24-bit RGB color selection (plus optional `color_secondary` field in JSON)
- Brightness (`0–100`) and effect speed (`0–100`) adjustment
- GUI toggle turns lighting off or restores the active non-`Off` effect and picker settings

### User Profiles
- Built-in protected profiles: `Gaming`, `Work`, `Silent`, `Balanced`
- Custom profile creation, listing, loading, applying, and deletion via D-Bus
- Atomic JSON persistence with strict validation and stale-file cleanup

### Modern GUI (`asus-armoury-gui`)
- GTK4 (`>= 4.10`) / libadwaita (`>= 1.4`) desktop interface
- Dashboard with live status cards (updated every 2 seconds) and Quick Actions (`Performance Mode`, `GPU Mode`, `Battery Charge Limit`, `RGB Lighting` toggle)
- Interactive drag-and-drop Fan Curve Editor (writes curve on drag release) and RGB Lighting controls
- Performance, Battery, and Settings sidebar pages are currently placeholders pointing to Dashboard Quick Actions
- Automatic daemon state synchronization on initial connect and reconnect
- System tray integration (planned, not yet implemented)

## Screenshots

*Coming soon*

## Supported Models

This application is designed to work with ASUS laptops that have the `asus-nb-wmi` kernel module. This includes:

### ROG Series
- ROG Zephyrus G14/G15/G16
- ROG Strix G15/G17
- ROG Flow X13/X16/Z13

### TUF Gaming Series
- TUF Gaming A15/A17
- TUF Gaming F15/F17
- TUF Dash F15

### Other ASUS Laptops
- Zenbook Pro
- VivoBook Pro
- ProArt StudioBook

> **Note**: Feature availability depends on your specific hardware model and kernel sysfs exposure. See [docs/SUPPORTED_MODELS.md](docs/SUPPORTED_MODELS.md) for model-level notes.

## Project Structure

```text
Asus_Armercreate_Linux/
├── Cargo.toml                          # Workspace manifest (edition 2021, GPL-3.0-or-later)
├── src/
│   ├── common/                         # Shared types, validation, errors, D-Bus constants
│   │   ├── src/{lib,types,error,dbus_interface}.rs
│   │   └── tests/integration_test.rs
│   ├── daemon/                         # Privileged background service (`asus-armoury-daemon`)
│   │   └── src/
│   │       ├── {main,config,profiles,dbus_server}.rs
│   │       └── hardware/{mod,sysfs,asusctl}.rs
│   └── gui/                            # GTK4/libadwaita app (`asus-armoury-gui`)
│       └── src/
│           ├── {main,dbus_client,window}.rs
│           └── widgets/{mod,fan_curve,rgb_picker}.rs
├── scripts/
│   ├── build-test.sh                   # Build, clippy, test, and format check script
│   ├── install.sh                      # Installs binaries, service, polkit, udev, D-Bus, desktop entry
│   └── uninstall.sh                    # Removes installed files while preserving config/profiles
├── systemd/asus-armoury-daemon.service # Systemd unit (`Type=dbus`, hardened with State/Config dirs)
├── polkit/org.asuslinux.armoury.policy # Polkit authorization policy
├── udev/99-asus-armoury.rules          # udev `uaccess` rules for ASUS sysfs/hwmon/HID devices
├── data/
│   ├── org.asuslinux.Armoury.conf      # System D-Bus policy
│   └── org.asuslinux.armoury.desktop   # Desktop launcher entry
└── docs/                               # CONTRIBUTING, DEVELOPER, SUPPORTED_MODELS, TROUBLESHOOTING
```

## Installation

### Prerequisites

- Linux kernel with `asus-nb-wmi` module
- Rust toolchain (`cargo` and `rustc`, edition 2021)
- D-Bus and Polkit (system bus & authorization for mutating daemon calls)
- GTK4 (`>= 4.10`), libadwaita (`>= 1.4`), and `pkg-config` development libraries (required to build `asus-armoury-gui`)
- Optional: [`asusctl`](https://gitlab.com/asus-linux/asusctl) (enhanced ASUS hardware integration) and [`supergfxctl`](https://gitlab.com/asus-linux/supergfxctl) (GPU mode switching)

### Ubuntu/Debian

```bash
# Install dependencies
sudo apt install build-essential pkg-config libgtk-4-dev libadwaita-1-dev

# Clone and build
git clone https://github.com/MrinallSamal-byte/Asus_Armercreate_Linux.git
cd Asus_Armercreate_Linux
cargo build --release

# Install
sudo ./scripts/install.sh
```

### Fedora

```bash
# Install dependencies
sudo dnf install gcc pkg-config gtk4-devel libadwaita-devel

# Clone and build
git clone https://github.com/MrinallSamal-byte/Asus_Armercreate_Linux.git
cd Asus_Armercreate_Linux
cargo build --release

# Install
sudo ./scripts/install.sh
```

### Arch Linux

```bash
# Install dependencies
sudo pacman -S base-devel gtk4 libadwaita

# Clone and build
git clone https://github.com/MrinallSamal-byte/Asus_Armercreate_Linux.git
cd Asus_Armercreate_Linux
cargo build --release

# Install
sudo ./scripts/install.sh
```

### Daemon-Only / Headless Build

If GTK4/libadwaita development libraries are not installed, you can still build and test the shared library and daemon crates:

```bash
cargo build --release -p asus-armoury-common -p asus-armoury-daemon
cargo test -p asus-armoury-common -p asus-armoury-daemon
```

### What `install.sh` and `uninstall.sh` Manage

`sudo ./scripts/install.sh` requires both `target/release/asus-armoury-daemon` and `target/release/asus-armoury-gui` to be built first, respects `PREFIX` (defaults to `/usr`), installs the following files, and reloads `systemd` and `udev`:

| Source | Installed Path |
|---|---|
| `target/release/asus-armoury-daemon` | `$PREFIX/bin/asus-armoury-daemon` |
| `target/release/asus-armoury-gui` | `$PREFIX/bin/asus-armoury-gui` |
| `systemd/asus-armoury-daemon.service` | `/etc/systemd/system/asus-armoury-daemon.service` |
| `polkit/org.asuslinux.armoury.policy` | `/usr/share/polkit-1/actions/org.asuslinux.armoury.policy` |
| `udev/99-asus-armoury.rules` | `/etc/udev/rules.d/99-asus-armoury.rules` |
| `data/org.asuslinux.Armoury.conf` | `/etc/dbus-1/system.d/org.asuslinux.Armoury.conf` |
| `data/org.asuslinux.armoury.desktop` | `/usr/share/applications/org.asuslinux.armoury.desktop` |

To remove installed files while preserving configuration and profiles:

```bash
sudo ./scripts/uninstall.sh
```

Configuration and profile directories (`/etc/asus-armoury/`, `/var/lib/asus-armoury/`, `~/.config/armoury/`, `~/.local/share/armoury/`) are kept unless you delete them manually.

### Using with `asusctl` and `supergfxctl`

This application can work alongside [`asusctl`](https://gitlab.com/asus-linux/asusctl) and [`supergfxctl`](https://gitlab.com/asus-linux/supergfxctl). When enabled in `daemon.json` (`use_asusctl` / `use_supergfxctl`) and present on the system, the daemon delegates supported calls to them; otherwise it falls back to direct sysfs access where available.

```bash
# Arch Linux
sudo pacman -S asusctl supergfxctl

# Other distros - see asusctl/supergfxctl documentation
```

## Usage

### Managing the Daemon Service

```bash
# Start the daemon service
sudo systemctl start asus-armoury-daemon

# Enable on boot
sudo systemctl enable asus-armoury-daemon

# Check status and follow logs
sudo systemctl status asus-armoury-daemon
sudo journalctl -u asus-armoury-daemon -f
```

### Using the GUI

```bash
# Launch the GUI application
asus-armoury-gui
```

Or find "ASUS Armoury Crate" in your application menu.

### Command Line Interface (not yet implemented)

A CLI binary (`asus-armoury-cli`) is planned but not yet part of this codebase.
In the meantime, you can query and control the daemon directly via D-Bus using
`gdbus` or any D-Bus client tool on the `org.asuslinux.Armoury` service.

## Configuration

Path resolution follows this precedence order:
1. **Systemd environment variables** (first non-empty colon-separated entry):
   - Config file: `$CONFIGURATION_DIRECTORY/daemon.json`
   - Profiles directory: `$STATE_DIRECTORY/profiles/`
   - The shipped unit sets `ConfigurationDirectory=asus-armoury` and `StateDirectory=asus-armoury`.
2. **Root (effective UID `0` via `/proc/self/status`)**:
   - Config file: `/etc/asus-armoury/daemon.json`
   - Profiles directory: `/var/lib/asus-armoury/profiles/`
3. **User session (non-root, via `directories::ProjectDirs::from("org", "asuslinux", "armoury")`)**:
   - Config file: `~/.config/armoury/daemon.json`
   - Profiles directory: `~/.local/share/armoury/profiles/`

Saves are written atomically via a temporary file and rename. If the config file is missing it is created with defaults; if it is unreadable or malformed, the daemon logs a warning and starts with defaults rather than exiting. If initializing the profiles directory fails, the daemon logs a warning and keeps the detected `HardwareController` and `DaemonConfig` using in-memory default profiles.

### Daemon config (`daemon.json`) — all fields

```json
{
  "profiles_dir": "/var/lib/asus-armoury/profiles",
  "default_profile": "Balanced",
  "debug": false,
  "poll_interval_ms": 1000,
  "use_asusctl": true,
  "use_supergfxctl": true
}
```

| Field | Type | Default | Notes |
|---|---|---|---|
| `profiles_dir` | path | `/var/lib/asus-armoury/profiles` (systemd/root) or `~/.local/share/armoury/profiles` (user) | Directory where profile JSON files are stored |
| `default_profile` | string | `"Balanced"` | Profile applied on daemon startup; empty/whitespace falls back to `"Balanced"` |
| `debug` | bool | `false` | Sets default log level to `debug` instead of `info` (overridden by `RUST_LOG`) |
| `poll_interval_ms` | u64 | `1000` | Background status poll interval in milliseconds; values `< 100` are clamped to `100` |
| `use_asusctl` | bool | `true` | Route supported hardware calls through `asusctl` CLI when available |
| `use_supergfxctl` | bool | `true` | Use `supergfxctl` for GPU mode queries and switching |

### Example Profile (stored in `profiles/Gaming.json`)

```json
{
  "name": "Gaming",
  "performance_mode": "Turbo",
  "gpu_mode": "Dedicated",
  "fan_mode": "Auto",
  "fan_curve": null,
  "rgb_settings": {
    "effect": "Rainbow",
    "color": {"r": 255, "g": 0, "b": 0},
    "color_secondary": null,
    "brightness": 100,
    "speed": 75
  },
  "battery_settings": {
    "charge_limit": 100
  }
}
```

#### Fan curve format (used when `fan_mode` is `"Manual"`)

```json
"fan_curve": {
  "name": "Custom",
  "points": [
    {"temperature": 30, "fan_percent": 0},
    {"temperature": 50, "fan_percent": 30},
    {"temperature": 70, "fan_percent": 70},
    {"temperature": 90, "fan_percent": 100}
  ]
}
```

### Validation Constraints

- **Profile names**: Must be non-empty, have no leading or trailing whitespace, and contain only alphanumeric characters, `_`, `-`, or spaces. Built-in profiles (`Gaming`, `Work`, `Silent`, `Balanced`) cannot be deleted.
- **Manual fan mode**: When `fan_mode` is `"Manual"`, `fan_curve` must be present and valid.
- **Fan curves**:
  - At least one point required.
  - `temperature` must be `0–100` °C; `fan_percent` must be `0–100` %.
  - Points must be in strictly ascending temperature order (duplicates are rejected).
- **RGB settings**: `brightness` and `speed` must be `0–100`. Color channels are `u8` (`0–255`).
- **Battery settings**: `charge_limit` must be `60`, `80`, or `100`.

## D-Bus Interface & Polkit

The daemon registers a single D-Bus interface on the **system bus** (owned by `root`; any user may send messages subject to Polkit checks in `polkit/org.asuslinux.armoury.policy`):

| Property | Value |
|---|---|
| Service name | `org.asuslinux.Armoury` |
| Object path  | `/org/asuslinux/Armoury` |
| Interface    | `org.asuslinux.Armoury` |

> **Note**: `src/common/src/dbus_interface.rs` also defines reserved `DBUS_INTERFACE_*` sub-interface constants for a potential future split; they are not registered on the bus today.

### Methods

| Method | Signature | Polkit Action | Notes |
|---|---|---|---|
| `version` | `() → String` | — | Returns daemon crate version |
| `get_capabilities` | `() → String` | — | JSON-encoded `HardwareCapabilities` |
| `get_system_status` | `() → String` | — | JSON-encoded `SystemStatus` served from background polling cache |
| `get_performance_mode` | `() → String` | — | `Silent`, `Balanced`, `Turbo`, or `Manual` |
| `set_performance_mode` | `(mode: String) → bool` | `set-performance-mode` | Case-insensitive: `silent`, `balanced`, `turbo` (or `performance`), `manual` |
| `get_gpu_mode` | `() → String` | — | `Integrated`, `Hybrid`, `Dedicated`, or `Compute` |
| `set_gpu_mode` | `(mode: String) → bool` | `set-gpu-mode` | Case-insensitive: `integrated`, `hybrid`, `dedicated`, `compute` |
| `get_fan_speeds` | `() → String` | — | JSON `{"cpu": rpm, "gpu": rpm}` |
| `set_fan_curve` | `(curve_json: String) → bool` | `set-fan-curve` | JSON-encoded `FanCurve` (validated before applying) |
| `reset_fan_auto` | `() → bool` | `set-fan-curve` | Return fan control to automatic |
| `get_temperatures` | `() → String` | — | JSON `{"cpu": °C, "gpu": °C}` |
| `get_rgb_settings` | `() → String` | — | JSON-encoded `RgbSettings` |
| `set_rgb_settings` | `(settings_json: String) → bool` | `set-rgb` | JSON-encoded `RgbSettings` (validated before applying) |
| `get_battery_limit` | `() → u8` | — | Current charge limit (`60`, `80`, or `100`) |
| `set_battery_limit` | `(limit: u8) → bool` | `set-battery-limit` | Only `60`, `80`, and `100` are accepted |
| `list_profiles` | `() → String` | — | JSON array of profile names (sorted) |
| `get_current_profile` | `() → String` | — | Name of the active profile |
| `get_profile` | `(name: String) → String` | — | JSON-encoded `Profile` or empty string |
| `apply_profile` | `(name: String) → bool` | `set-performance-mode` (+ `set-gpu-mode` if changing GPU) | Authorizes before mutating hardware; skips unsupported capabilities with warnings; GPU switch is best-effort |
| `save_profile` | `(profile_json: String) → bool` | `set-performance-mode` | Validates and atomically writes profile JSON |
| `delete_profile` | `(name: String) → bool` | `set-performance-mode` | Deletes custom profile (built-in profiles are protected) |

### Polkit Action Defaults (`org.asuslinux.armoury.*`)

| Action ID | Any | Inactive | Active |
|---|---|---|---|
| `org.asuslinux.armoury.set-performance-mode` | `auth_admin` | `auth_admin` | `yes` |
| `org.asuslinux.armoury.set-fan-curve` | `auth_admin` | `auth_admin` | `yes` |
| `org.asuslinux.armoury.set-battery-limit` | `auth_admin` | `auth_admin` | `yes` |
| `org.asuslinux.armoury.set-rgb` | `auth_admin` | `auth_admin` | `yes` |
| `org.asuslinux.armoury.set-gpu-mode` | `auth_admin` | `auth_admin` | `auth_admin_keep` |

You can inspect and query the interface with `gdbus`:
```bash
gdbus introspect --system --dest org.asuslinux.Armoury --object-path /org/asuslinux/Armoury
gdbus call --system --dest org.asuslinux.Armoury --object-path /org/asuslinux/Armoury \
    --method org.asuslinux.Armoury.get_system_status
```

## Architecture

```text
┌─────────────────────────────────────────────────────────┐
│                      GUI Application                      │
│             (GTK4 / libadwaita, D-Bus client)             │
└─────────────────────────┬───────────────────────────────┘
                          │ System D-Bus (org.asuslinux.Armoury)
                          │ + Polkit authorization checks
┌─────────────────────────▼───────────────────────────────┐
│                    Daemon Service                         │
│        (Rust + Tokio + zbus, background poll cache)       │
├─────────────────────────────────────────────────────────┤
│   HardwareController   │  ProfileManager │ DaemonConfig │
│  (Arc-backed, blocking │  (atomic JSON   │ (systemd /   │
│   ops off async lock)  │   persistence)  │  root / XDG) │
└───────┬────────────────┴─────────────────┴──────────────┘
        │
┌───────▼─────────────────────────────────────────────────┐
│              Hardware & Kernel Interfaces                 │
├──────────────┬──────────────┬──────────────┬────────────┤
│  asusctl /   │  asus-nb-wmi │   hwmon /    │ power /    │
│ supergfxctl  │  & sysfs     │ thermal /    │ LEDs /     │
│  (optional)  │  profiles    │    drm       │ /proc      │
└──────────────┴──────────────┴──────────────┴────────────┘
```

### Hardware Detection Notes (`src/daemon/src/hardware/sysfs.rs`)
- **Power supply**: Scans `power_supply/*/type` for `Mains` (`ACAD`, `AC0`, `ADP*`) and `Battery` (`BAT0`, `BAT1`, prioritizing `BAT0` then `BAT1`). Power draw reads `power_now / 1e6` when present, falling back to `|current_now| * voltage_now / 1e12`.
- **Temperatures & fans**: Prefers dedicated CPU hwmon drivers (`coretemp`, `k10temp`, `zenpower`) and CPU thermal zones over `acpitz`; reads GPU temp from GPU hwmon and GPU usage from sorted `drm/card*/device/gpu_busy_percent`; reads fan RPMs from `asus` / `asus-nb-wmi` / `asus_fan` hwmon entries. Fan curve writes require `asus-nb-wmi/fan_curve`.
- **Keyboard backlight**: Checks `/sys/class/leds/asus::kbd_backlight/brightness` and `/sys/devices/platform/asus-nb-wmi/leds/asus::kbd_backlight/brightness`, scaling brightness by `max_brightness` and writing `0` for `RgbEffect::Off`.

## Development & Testing

Contributions are welcome — see [docs/CONTRIBUTING.md](docs/CONTRIBUTING.md) and [docs/DEVELOPER.md](docs/DEVELOPER.md).

### Recommended Verification Script

```bash
./scripts/build-test.sh
```

`scripts/build-test.sh` runs `cargo check`, `cargo clippy -- -D warnings`, and `cargo test` for `asus-armoury-common` and `asus-armoury-daemon`, runs GUI checks and `cargo test --workspace` automatically when `gtk4 >= 4.10` and `libadwaita-1 >= 1.4` are available via `pkg-config`, and runs `cargo fmt -- --check`.

### Manual Commands

```bash
# Build and test common + daemon (works without GTK4 dev libs)
cargo build -p asus-armoury-common -p asus-armoury-daemon
cargo test -p asus-armoury-common -p asus-armoury-daemon
cargo clippy -p asus-armoury-common -p asus-armoury-daemon --tests -- -D warnings

# Build and test the full workspace (requires GTK4 >= 4.10 and libadwaita >= 1.4)
cargo build --workspace
cargo test --workspace

# Check formatting
cargo fmt -- --check

# Run the daemon (requires root) and GUI (in another terminal)
sudo cargo run --bin asus-armoury-daemon
cargo run --bin asus-armoury-gui
```

The automated tests cover common type/validation/boundary logic, `DaemonConfig` path precedence and clamping, `ProfileManager` validation and stale-file cleanup, mocked sysfs/hwmon/power-supply trees, mocked `asusctl`/`supergfxctl` command execution, live private `dbus-daemon` + mock Polkit `CheckAuthorization` wire calls, startup default profile application, background monitoring loop polling, and concurrent D-Bus calls under slow hardware commands.

## Troubleshooting

See [docs/TROUBLESHOOTING.md](docs/TROUBLESHOOTING.md) for common issues and solutions.

### Quick Checks

1. **Check if `asus-nb-wmi` module is loaded:**
   ```bash
   lsmod | grep asus
   ```

2. **Check hardware capabilities and hwmon/power sensors:**
   ```bash
   ls -la /sys/devices/platform/asus-nb-wmi/
   ls -la /sys/class/power_supply/
   grep . /sys/class/hwmon/hwmon*/name
   ```

3. **Check daemon status and logs:**
   ```bash
   systemctl status asus-armoury-daemon
   sudo journalctl -u asus-armoury-daemon -n 50 --no-pager
   ```

## Documentation

- [docs/SUPPORTED_MODELS.md](docs/SUPPORTED_MODELS.md) — Hardware compatibility notes
- [docs/DEVELOPER.md](docs/DEVELOPER.md) — Developer guide
- [docs/CONTRIBUTING.md](docs/CONTRIBUTING.md) — Contribution guidelines
- [docs/TROUBLESHOOTING.md](docs/TROUBLESHOOTING.md) — Common issues and fixes

## Related Projects

- [asusctl](https://gitlab.com/asus-linux/asusctl) - CLI tool for ASUS laptops
- [supergfxctl](https://gitlab.com/asus-linux/supergfxctl) - GPU switching utility
- [asus-linux](https://asus-linux.org/) - ASUS Linux community

## License

This project is licensed under the GPL-3.0-or-later License — see the [LICENSE](LICENSE) file for details.

## Acknowledgments

- The [asus-linux](https://asus-linux.org/) community for their excellent work on Linux support for ASUS laptops
- The GTK and GNOME teams for libadwaita
- All contributors to this project
