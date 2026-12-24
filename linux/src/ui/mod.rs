// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

pub mod activity;
pub mod ai_requests;
pub mod ai_preview;
pub mod batch_rename;
pub mod cleanup;
pub mod command_bar;
pub mod dialogs;
pub mod explain;
pub mod file_list;
pub mod folder_sync;
pub mod log_window;
pub mod panels;
pub mod permissions;
pub mod quick_view;
pub mod settings_window;
pub mod site_manager;
pub mod smart_search;
pub mod palette;
pub mod path_bar;
pub mod relay;
pub mod send_many;
pub mod tabs;
pub mod transfer_view;
pub mod versions;
pub mod window;

/// Follows the desktop's light/dark choice (`org.gnome.desktop.interface color-scheme`, which
/// plain GTK 4 ignores) while the app runs. Themes that are dark by name (`Yaru-dark`) stay dark.
pub fn follow_color_scheme() {
    use gtk::gio;
    use gtk::prelude::*;
    const SCHEMA: &str = "org.gnome.desktop.interface";
    let Some(schema) = gio::SettingsSchemaSource::default().and_then(|source| source.lookup(SCHEMA, true)) else { return };
    if !schema.has_key("color-scheme") {
        return;
    }
    let interface = gio::Settings::new(SCHEMA);
    let apply = |interface: &gio::Settings| {
        if let Some(settings) = gtk::Settings::default() {
            settings.set_gtk_application_prefer_dark_theme(interface.string("color-scheme") == "prefer-dark");
        }
    };
    apply(&interface);
    interface.connect_changed(Some("color-scheme"), move |interface, _| apply(interface));
    // The settings object must live as long as the app for the signal to fire.
    std::mem::forget(interface);
}

/// Whether the current theme is dark, for the few colors stscp sets itself.
pub fn is_dark() -> bool {
    gtk::Settings::default().is_some_and(|settings| {
        settings.is_gtk_application_prefer_dark_theme()
            || settings.gtk_theme_name().is_some_and(|name| name.to_lowercase().ends_with("-dark"))
    })
}

/// `light` on light themes, `dark` on dark ones; both chosen for at least 4.5:1 contrast.
pub fn themed(light: &'static str, dark: &'static str) -> &'static str {
    if is_dark() { dark } else { light }
}

/// Opens Explain for an error message.
pub type ExplainHandler = std::rc::Rc<dyn Fn(String)>;
