//! Main application window

use adw::prelude::*;
use asus_armoury_common::RgbEffect;
use gtk4::{glib, prelude::*, Application, Box, Label, Orientation};
use libadwaita as adw;
use log::{info, warn};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::dbus_client::DaemonClient;
use crate::widgets::{FanCurveWidget, RgbPicker};

/// Status labels that are updated by the periodic polling task.
struct StatusLabels {
    cpu_temp: Label,
    gpu_temp: Label,
    cpu_fan: Label,
    gpu_fan: Label,
    battery: Label,
    performance: Label,
}

/// Quick-action row widgets returned so state sync can update them safely.
struct QuickActionRows {
    perf_row: adw::ComboRow,
    gpu_row: adw::ComboRow,
    battery_row: adw::ComboRow,
    rgb_row: adw::SwitchRow,
}

/// Controls synchronized with daemon state under a `syncing` guard.
struct SyncControls {
    profile_dropdown: gtk4::DropDown,
    perf_row: adw::ComboRow,
    gpu_row: adw::ComboRow,
    battery_row: adw::ComboRow,
    rgb_row: adw::SwitchRow,
    rgb_picker: Rc<RgbPicker>,
    current_rgb_effect: Rc<Cell<RgbEffect>>,
    syncing: Rc<Cell<bool>>,
}

/// Main application window
pub struct MainWindow {
    window: adw::ApplicationWindow,
    client: Rc<RefCell<DaemonClient>>,
}

impl MainWindow {
    pub fn new(app: &Application) -> Self {
        // Initialize D-Bus client holder and UI sync guards
        let client = Rc::new(RefCell::new(DaemonClient::default()));
        let syncing = Rc::new(Cell::new(false));
        let current_rgb_effect = Rc::new(Cell::new(RgbEffect::Static));
        let connecting = Rc::new(Cell::new(false));

        // Create the main window
        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title("ASUS Armoury Crate")
            .default_width(900)
            .default_height(700)
            .build();

        // Create header bar
        let header = adw::HeaderBar::new();

        // Add profile selector to header
        let profile_dropdown =
            gtk4::DropDown::from_strings(&["Gaming", "Work", "Silent", "Balanced"]);
        profile_dropdown.set_tooltip_text(Some("Select Profile"));
        header.pack_start(&profile_dropdown);

        // Create main content with sidebar navigation
        let split_view = adw::NavigationSplitView::new();

        // Create sidebar
        let sidebar_list_box = Self::create_sidebar();
        let sidebar_scroll = gtk4::ScrolledWindow::new();
        sidebar_scroll.set_child(Some(&sidebar_list_box));

        let sidebar_page = adw::NavigationPage::builder()
            .title("Menu")
            .child(&sidebar_scroll)
            .build();
        split_view.set_sidebar(Some(&sidebar_page));

        // Create main view stack
        let stack = gtk4::Stack::new();
        stack.set_transition_type(gtk4::StackTransitionType::SlideLeftRight);

        // Page 3 widget created early so Quick Actions RGB toggle can preserve picker settings
        let rgb_picker = Rc::new(RgbPicker::new());

        // Page 0: Dashboard (Dashboard Content scroll)
        let (dashboard_widget, status_labels, quick_rows) = Self::create_content(
            client.clone(),
            syncing.clone(),
            rgb_picker.clone(),
            current_rgb_effect.clone(),
        );
        stack.add_titled(&dashboard_widget, Some("dashboard"), "Dashboard");

        // Page 1: Performance Placeholder
        let perf_page = adw::StatusPage::builder()
            .title("Performance Profile Settings")
            .description(
                "Adjust advanced CPU and system performance limits in Dashboard Quick Actions",
            )
            .icon_name("speedometer-symbolic")
            .build();
        stack.add_titled(&perf_page, Some("performance"), "Performance");

        // Page 2: Fans (Fan Curve Editor)
        let fan_widget = FanCurveWidget::new();
        let client_fans = client.clone();
        fan_widget.connect_changed(move |curve| {
            let client = client_fans.borrow().clone();
            glib::MainContext::default().spawn_local(async move {
                if let Ok(json) = serde_json::to_string(&curve) {
                    client.set_fan_curve(&json).await;
                }
            });
        });

        let fan_box = Box::new(Orientation::Vertical, 12);
        fan_box.set_margin_top(24);
        fan_box.set_margin_bottom(24);
        fan_box.set_margin_start(24);
        fan_box.set_margin_end(24);
        let fan_title = Label::new(Some("Fan Curve Editor"));
        fan_title.add_css_class("title-1");
        fan_title.set_halign(gtk4::Align::Start);
        fan_box.append(&fan_title);
        fan_box.append(fan_widget.get_widget());

        let fan_scroll = gtk4::ScrolledWindow::new();
        fan_scroll.set_child(Some(&fan_box));
        stack.add_titled(&fan_scroll, Some("fans"), "Fans");

        // Page 3: RGB Lighting
        let client_rgb = client.clone();
        let syncing_rgb_picker = syncing.clone();
        let rgb_picker_changed = rgb_picker.clone();
        let rgb_effect_changed = current_rgb_effect.clone();
        let rgb_row_changed = quick_rows.rgb_row.clone();
        rgb_picker.connect_changed(move || {
            if syncing_rgb_picker.get() {
                return;
            }
            let settings = rgb_picker_changed.get_settings(rgb_effect_changed.get());
            let should_be_active = settings.brightness > 0 && settings.effect != RgbEffect::Off;
            if rgb_row_changed.is_active() != should_be_active {
                syncing_rgb_picker.set(true);
                rgb_row_changed.set_active(should_be_active);
                syncing_rgb_picker.set(false);
            }
            let client = client_rgb.borrow().clone();
            glib::MainContext::default().spawn_local(async move {
                client.set_rgb_settings(&settings).await;
            });
        });

        let rgb_box = Box::new(Orientation::Vertical, 12);
        rgb_box.set_margin_top(24);
        rgb_box.set_margin_bottom(24);
        rgb_box.set_margin_start(24);
        rgb_box.set_margin_end(24);
        let rgb_title = Label::new(Some("RGB Keyboard Settings"));
        rgb_title.add_css_class("title-1");
        rgb_title.set_halign(gtk4::Align::Start);
        rgb_box.append(&rgb_title);
        rgb_box.append(rgb_picker.get_widget());

        let rgb_scroll = gtk4::ScrolledWindow::new();
        rgb_scroll.set_child(Some(&rgb_box));
        stack.add_titled(&rgb_scroll, Some("rgb"), "RGB Lighting");

        // Page 4: Battery Limit Placeholder
        let battery_page = adw::StatusPage::builder()
            .title("Battery Management")
            .description("Configure dynamic charge thresholds in Dashboard Quick Actions")
            .icon_name("battery-symbolic")
            .build();
        stack.add_titled(&battery_page, Some("battery"), "Battery");

        // Page 5: Settings Placeholder
        let settings_page = adw::StatusPage::builder()
            .title("Settings")
            .description("Global Asus Armoury Crate configuration")
            .icon_name("preferences-system-symbolic")
            .build();
        stack.add_titled(&settings_page, Some("settings"), "Settings");

        // Connect sidebar selection to stack visibility
        let stack_clone = stack.clone();
        sidebar_list_box.connect_row_selected(move |_, row| {
            if let Some(row) = row {
                let idx = row.index();
                let page_name = match idx {
                    0 => "dashboard",
                    1 => "performance",
                    2 => "fans",
                    3 => "rgb",
                    4 => "battery",
                    _ => "settings",
                };
                stack_clone.set_visible_child_name(page_name);
            }
        });

        let content_page = adw::NavigationPage::builder()
            .title("Dashboard")
            .child(&stack)
            .build();
        split_view.set_content(Some(&content_page));

        // Main layout with header
        let main_box = Box::new(Orientation::Vertical, 0);
        main_box.append(&header);
        main_box.append(&split_view);

        window.set_content(Some(&main_box));

        let sync_controls = Rc::new(SyncControls {
            profile_dropdown: profile_dropdown.clone(),
            perf_row: quick_rows.perf_row,
            gpu_row: quick_rows.gpu_row,
            battery_row: quick_rows.battery_row,
            rgb_row: quick_rows.rgb_row,
            rgb_picker,
            current_rgb_effect,
            syncing: syncing.clone(),
        });

        let client_profile = client.clone();
        let syncing_profile = syncing;
        let sync_controls_profile = sync_controls.clone();
        profile_dropdown.connect_selected_item_notify(move |dropdown| {
            if syncing_profile.get() {
                return;
            }
            let Some(item) = dropdown
                .selected_item()
                .and_downcast::<gtk4::StringObject>()
            else {
                return;
            };
            let name = item.string().to_string();
            let client = client_profile.borrow().clone();
            let sync_controls = sync_controls_profile.clone();
            glib::MainContext::default().spawn_local(async move {
                if client.apply_profile(&name).await {
                    Self::sync_from_daemon(&client, &sync_controls).await;
                }
            });
        });

        let window_obj = Self {
            window: window.clone(),
            client: client.clone(),
        };

        // Connect to daemon asynchronously and sync initial UI state
        let client_clone = client.clone();
        let sync_controls_init = sync_controls.clone();
        let connecting_init = connecting.clone();
        glib::MainContext::default().spawn_local(async move {
            connecting_init.set(true);
            let new_client = DaemonClient::new().await;
            connecting_init.set(false);
            *client_clone.borrow_mut() = new_client.clone();

            if new_client.is_connected() {
                Self::sync_from_daemon(&new_client, &sync_controls_init).await;
            } else {
                warn!("Could not connect to daemon. Some features may not work.");
            }
        });

        // Start periodic status updates, passing live label references and reconnect sync target
        Self::start_status_updates(client, status_labels, sync_controls, connecting);

        window_obj
    }

    fn create_sidebar() -> gtk4::ListBox {
        let list_box = gtk4::ListBox::new();
        list_box.set_selection_mode(gtk4::SelectionMode::Single);
        list_box.add_css_class("navigation-sidebar");

        // Navigation items
        let items = [
            ("view-dashboard-symbolic", "Dashboard"),
            ("speedometer-symbolic", "Performance"),
            ("weather-windy-symbolic", "Fans"),
            ("keyboard-symbolic", "RGB Lighting"),
            ("battery-symbolic", "Battery"),
            ("preferences-system-symbolic", "Settings"),
        ];

        for (icon, label) in items {
            let row = Self::create_nav_row(icon, label);
            list_box.append(&row);
        }

        // Select first row by default
        if let Some(first_row) = list_box.row_at_index(0) {
            list_box.select_row(Some(&first_row));
        }

        list_box
    }

    fn create_nav_row(icon_name: &str, label_text: &str) -> gtk4::ListBoxRow {
        let row = gtk4::ListBoxRow::new();

        let hbox = Box::new(Orientation::Horizontal, 12);
        hbox.set_margin_top(8);
        hbox.set_margin_bottom(8);
        hbox.set_margin_start(12);
        hbox.set_margin_end(12);

        let icon = gtk4::Image::from_icon_name(icon_name);
        let label = Label::new(Some(label_text));

        hbox.append(&icon);
        hbox.append(&label);

        row.set_child(Some(&hbox));
        row
    }

    /// Build the main content area and return the widget, live status labels,
    /// and quick-action rows so initial sync and polling can update them cleanly.
    fn create_content(
        client: Rc<RefCell<DaemonClient>>,
        syncing: Rc<Cell<bool>>,
        rgb_picker: Rc<RgbPicker>,
        current_rgb_effect: Rc<Cell<RgbEffect>>,
    ) -> (gtk4::Widget, StatusLabels, QuickActionRows) {
        let scroll = gtk4::ScrolledWindow::new();
        scroll.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);

        let content_box = Box::new(Orientation::Vertical, 24);
        content_box.set_margin_top(24);
        content_box.set_margin_bottom(24);
        content_box.set_margin_start(24);
        content_box.set_margin_end(24);

        // Dashboard title
        let title = Label::new(Some("Dashboard"));
        title.add_css_class("title-1");
        title.set_halign(gtk4::Align::Start);
        content_box.append(&title);

        // System status cards
        let (status_widget, status_labels) = Self::create_status_section();
        content_box.append(&status_widget);

        // Quick actions
        let (quick_widget, quick_rows) =
            Self::create_quick_actions(client, syncing, rgb_picker, current_rgb_effect);
        content_box.append(&quick_widget);

        scroll.set_child(Some(&content_box));
        (scroll.upcast(), status_labels, quick_rows)
    }

    /// Build the status card grid and return it together with mutable `Label`
    /// handles so the polling task can push live data into them.
    fn create_status_section() -> (gtk4::Widget, StatusLabels) {
        let flow_box = gtk4::FlowBox::new();
        flow_box.set_selection_mode(gtk4::SelectionMode::None);
        flow_box.set_homogeneous(true);
        flow_box.set_max_children_per_line(4);
        flow_box.set_min_children_per_line(2);
        flow_box.set_row_spacing(12);
        flow_box.set_column_spacing(12);

        let (cpu_temp_widget, cpu_temp_label) =
            Self::create_status_card("CPU Temperature", "—", "temperature-symbolic");
        flow_box.append(&cpu_temp_widget);

        let (gpu_temp_widget, gpu_temp_label) =
            Self::create_status_card("GPU Temperature", "—", "temperature-symbolic");
        flow_box.append(&gpu_temp_widget);

        let (cpu_fan_widget, cpu_fan_label) =
            Self::create_status_card("CPU Fan", "—", "weather-windy-symbolic");
        flow_box.append(&cpu_fan_widget);

        let (gpu_fan_widget, gpu_fan_label) =
            Self::create_status_card("GPU Fan", "—", "weather-windy-symbolic");
        flow_box.append(&gpu_fan_widget);

        let (battery_widget, battery_label) =
            Self::create_status_card("Battery", "—", "battery-symbolic");
        flow_box.append(&battery_widget);

        let (perf_widget, perf_label) =
            Self::create_status_card("Performance", "—", "speedometer-symbolic");
        flow_box.append(&perf_widget);

        let labels = StatusLabels {
            cpu_temp: cpu_temp_label,
            gpu_temp: gpu_temp_label,
            cpu_fan: cpu_fan_label,
            gpu_fan: gpu_fan_label,
            battery: battery_label,
            performance: perf_label,
        };

        (flow_box.upcast(), labels)
    }

    /// Create a single status card.  Returns the card widget and a handle to
    /// the value `Label` so callers can update the displayed value.
    fn create_status_card(title: &str, initial_value: &str, icon: &str) -> (gtk4::Widget, Label) {
        let card = Box::new(Orientation::Vertical, 8);
        card.add_css_class("card");
        card.set_margin_top(12);
        card.set_margin_bottom(12);
        card.set_margin_start(12);
        card.set_margin_end(12);

        let icon_widget = gtk4::Image::from_icon_name(icon);
        icon_widget.set_pixel_size(32);
        icon_widget.add_css_class("dim-label");

        let title_label = Label::new(Some(title));
        title_label.add_css_class("caption");
        title_label.add_css_class("dim-label");

        let value_label = Label::new(Some(initial_value));
        value_label.add_css_class("title-2");

        card.append(&icon_widget);
        card.append(&title_label);
        card.append(&value_label);

        (card.upcast(), value_label)
    }

    fn create_quick_actions(
        client: Rc<RefCell<DaemonClient>>,
        syncing: Rc<Cell<bool>>,
        rgb_picker: Rc<RgbPicker>,
        current_rgb_effect: Rc<Cell<RgbEffect>>,
    ) -> (gtk4::Widget, QuickActionRows) {
        let group = adw::PreferencesGroup::new();
        group.set_title("Quick Actions");

        // Performance mode row
        let perf_row = adw::ComboRow::new();
        perf_row.set_title("Performance Mode");
        perf_row.set_subtitle("CPU and system performance profile");
        perf_row.set_model(Some(&gtk4::StringList::new(&[
            "Silent", "Balanced", "Turbo", "Manual",
        ])));
        perf_row.set_selected(1); // Balanced

        let client_perf = client.clone();
        let syncing_perf = syncing.clone();
        perf_row.connect_selected_item_notify(move |row| {
            if syncing_perf.get() {
                return;
            }
            let selected = row.selected();
            let mode = match selected {
                0 => "silent",
                1 => "balanced",
                2 => "turbo",
                3 => "manual",
                _ => return,
            };
            let client = client_perf.borrow().clone();
            glib::MainContext::default().spawn_local(async move {
                client.set_performance_mode(mode).await;
            });
        });
        group.add(&perf_row);

        // GPU mode row
        let gpu_row = adw::ComboRow::new();
        gpu_row.set_title("GPU Mode");
        gpu_row.set_subtitle("Graphics switching mode (session restart may be required)");
        gpu_row.set_model(Some(&gtk4::StringList::new(&[
            "Integrated",
            "Hybrid",
            "Dedicated",
            "Compute",
        ])));
        gpu_row.set_selected(1); // Hybrid

        let client_gpu = client.clone();
        let syncing_gpu = syncing.clone();
        gpu_row.connect_selected_item_notify(move |row| {
            if syncing_gpu.get() {
                return;
            }
            let selected = row.selected();
            let mode = match selected {
                0 => "integrated",
                1 => "hybrid",
                2 => "dedicated",
                3 => "compute",
                _ => return,
            };
            let client = client_gpu.borrow().clone();
            glib::MainContext::default().spawn_local(async move {
                client.set_gpu_mode(mode).await;
            });
        });
        group.add(&gpu_row);

        // Battery limit row
        let battery_row = adw::ComboRow::new();
        battery_row.set_title("Battery Charge Limit");
        battery_row.set_subtitle("Maximum battery charge percentage");
        battery_row.set_model(Some(&gtk4::StringList::new(&["60%", "80%", "100%"])));
        battery_row.set_selected(2); // 100%

        let client_bat = client.clone();
        let syncing_bat = syncing.clone();
        battery_row.connect_selected_item_notify(move |row| {
            if syncing_bat.get() {
                return;
            }
            let selected = row.selected();
            let limit = match selected {
                0 => 60,
                1 => 80,
                2 => 100,
                _ => return,
            };
            let client = client_bat.borrow().clone();
            glib::MainContext::default().spawn_local(async move {
                client.set_battery_limit(limit).await;
            });
        });
        group.add(&battery_row);

        // RGB toggle
        let rgb_row = adw::SwitchRow::new();
        rgb_row.set_title("RGB Lighting");
        rgb_row.set_subtitle("Keyboard backlight");
        rgb_row.set_active(true);

        let client_rgb = client;
        let syncing_rgb = syncing;
        rgb_row.connect_active_notify(move |row| {
            if syncing_rgb.get() {
                return;
            }
            let active = row.is_active();
            let settings = if active {
                let mut settings = rgb_picker.get_settings(current_rgb_effect.get());
                if settings.brightness == 0 {
                    settings.brightness = 100;
                    syncing_rgb.set(true);
                    rgb_picker.set_brightness(100);
                    syncing_rgb.set(false);
                }
                settings
            } else {
                asus_armoury_common::RgbSettings {
                    effect: RgbEffect::Off,
                    color: asus_armoury_common::RgbColor::new(0, 0, 0),
                    color_secondary: None,
                    brightness: 0,
                    speed: 0,
                }
            };
            let client = client_rgb.borrow().clone();
            glib::MainContext::default().spawn_local(async move {
                client.set_rgb_settings(&settings).await;
            });
        });
        group.add(&rgb_row);

        let rows = QuickActionRows {
            perf_row,
            gpu_row,
            battery_row,
            rgb_row,
        };

        (group.upcast(), rows)
    }

    /// Query current daemon state and synchronize UI widgets under the `syncing` guard.
    async fn sync_from_daemon(client: &DaemonClient, controls: &SyncControls) {
        if !client.is_connected() {
            return;
        }

        let caps = client.get_capabilities().await;
        let profiles = client.list_profiles().await;
        let current_profile = client.get_current_profile().await;
        let perf_mode = client.get_performance_mode().await;
        let gpu_mode = client.get_gpu_mode().await;
        let battery_limit = client.get_battery_limit().await;
        let rgb_settings = client.get_rgb_settings().await;

        if let Some(caps) = caps {
            info!(
                "Daemon capabilities synced (model={:?}, perf={}, gpu={}, fan={}, rgb={}, battery={})",
                caps.model_name,
                caps.performance_modes,
                caps.gpu_switching,
                caps.fan_control,
                caps.rgb_keyboard,
                caps.battery_limit
            );
        }

        // Guard all synchronous widget mutations so notify handlers do not echo writes back to D-Bus.
        controls.syncing.set(true);

        if !profiles.is_empty() {
            let matches_existing = controls
                .profile_dropdown
                .model()
                .map(|model| {
                    model.n_items() as usize == profiles.len()
                        && profiles.iter().enumerate().all(|(idx, name)| {
                            model
                                .item(idx as u32)
                                .and_downcast::<gtk4::StringObject>()
                                .map(|obj| obj.string() == name.as_str())
                                .unwrap_or(false)
                        })
                })
                .unwrap_or(false);

            if !matches_existing {
                let refs: Vec<&str> = profiles.iter().map(String::as_str).collect();
                let model = gtk4::StringList::new(&refs);
                controls.profile_dropdown.set_model(Some(&model));
            }
        }

        if let Some(ref current_name) = current_profile {
            if let Some(model) = controls.profile_dropdown.model() {
                let mut found_idx = None;
                for idx in 0..model.n_items() {
                    if let Some(item) = model.item(idx).and_downcast::<gtk4::StringObject>() {
                        if item.string() == current_name.as_str() {
                            found_idx = Some(idx);
                            break;
                        }
                        if found_idx.is_none() && item.string().eq_ignore_ascii_case(current_name) {
                            found_idx = Some(idx);
                        }
                    }
                }
                if let Some(idx) = found_idx {
                    if controls.profile_dropdown.selected() != idx {
                        controls.profile_dropdown.set_selected(idx);
                    }
                }
            }
        }

        if let Some(mode) = perf_mode {
            let idx = match mode.to_lowercase().as_str() {
                "silent" => Some(0),
                "balanced" => Some(1),
                "turbo" | "performance" => Some(2),
                "manual" => Some(3),
                _ => None,
            };
            if let Some(idx) = idx {
                if controls.perf_row.selected() != idx {
                    controls.perf_row.set_selected(idx);
                }
            }
        }

        if let Some(mode) = gpu_mode {
            let idx = match mode.to_lowercase().as_str() {
                "integrated" => Some(0),
                "hybrid" => Some(1),
                "dedicated" => Some(2),
                "compute" => Some(3),
                _ => None,
            };
            if let Some(idx) = idx {
                if controls.gpu_row.selected() != idx {
                    controls.gpu_row.set_selected(idx);
                }
            }
        }

        if let Some(limit) = battery_limit {
            let idx = match limit {
                60 => Some(0),
                80 => Some(1),
                100 => Some(2),
                _ => None,
            };
            if let Some(idx) = idx {
                if controls.battery_row.selected() != idx {
                    controls.battery_row.set_selected(idx);
                }
            }
        }

        if let Some(settings) = rgb_settings {
            let is_active = settings.effect != RgbEffect::Off;
            if controls.rgb_row.is_active() != is_active {
                controls.rgb_row.set_active(is_active);
            }
            if is_active {
                controls.current_rgb_effect.set(settings.effect);
            }
            controls.rgb_picker.set_settings(&settings);
        }

        controls.syncing.set(false);
    }

    /// Schedule a 2-second polling timer that reconnects if needed and pushes
    /// live hardware data from the daemon into the status card labels.
    fn start_status_updates(
        client: Rc<RefCell<DaemonClient>>,
        labels: StatusLabels,
        sync_controls: Rc<SyncControls>,
        connecting: Rc<Cell<bool>>,
    ) {
        let labels = Rc::new(labels);

        glib::timeout_add_seconds_local(2, move || {
            let client_holder = client.clone();
            let labels = labels.clone();
            let sync_controls = sync_controls.clone();
            let connecting = connecting.clone();

            glib::MainContext::default().spawn_local(async move {
                let mut active_client = client_holder.borrow().clone();
                if !active_client.is_connected() {
                    if connecting.get() {
                        return;
                    }
                    connecting.set(true);
                    let new_client = DaemonClient::new().await;
                    connecting.set(false);
                    if !new_client.is_connected() {
                        return;
                    }
                    *client_holder.borrow_mut() = new_client.clone();
                    Self::sync_from_daemon(&new_client, &sync_controls).await;
                    active_client = new_client;
                }

                if let Some(status) = active_client.get_system_status().await {
                    labels
                        .cpu_temp
                        .set_text(&format!("{:.0}°C", status.cpu_temp));
                    labels
                        .gpu_temp
                        .set_text(&format!("{:.0}°C", status.gpu_temp));
                    labels
                        .cpu_fan
                        .set_text(&format!("{} RPM", status.cpu_fan_rpm));
                    labels
                        .gpu_fan
                        .set_text(&format!("{} RPM", status.gpu_fan_rpm));
                    labels
                        .battery
                        .set_text(&format!("{}%", status.battery_percent));
                }

                if let Some(mode) = active_client.get_performance_mode().await {
                    labels.performance.set_text(&mode);
                }
            });

            glib::ControlFlow::Continue
        });
    }

    pub fn present(&self) {
        self.window.present();
    }
}
