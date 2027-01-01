// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

//! stscp for Ubuntu: a two-pane SFTP client on GTK 4 that drives the system OpenSSH client.

mod ai_exclusions;
mod activity;
mod ai_log;
mod ai_preview;
mod background;
mod batch_rename;
mod breadcrumbs;
mod claude;
mod cleanup;
mod command_agent;
mod disk_usage;
mod drag;
mod duplicates;
mod file_kind;
mod error_help;
mod folder_sync;
mod http;
mod journal;
mod last_folders;
mod launch;
mod launchers;
mod llm;
mod local_copy;
mod local_model;
mod multi_server;
mod panel_status;
mod log_window;
mod markdown;
mod permissions;
mod process;
mod quick_view;
mod remote_edit;
mod remote_model;
mod remote_path;
mod settings;
mod sha256;
mod secrets;
mod site;
mod smart_search;
mod sorting;
mod ssh;
mod ssh_config;
mod transfer_queue;
mod transfer_store;
mod ui;
mod untrusted;
mod util;
mod versions;

use std::cell::RefCell;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, gio, glib};

use settings::Settings;
use site::SiteStore;
use transfer_store::TransferStore;
use ui::tabs::MainWindow;

pub const APP_ID: &str = "io.github.slaski20.stscp";

const CSS: &str = r#"
/* Toolbar and function bar: flat strips with hover feedback. */
.stscp-toolbar { padding: 4px 6px; }
.stscp-toolbar button.flat, .stscp-function-bar button.flat { border-radius: 6px; padding: 4px 8px; }
.stscp-toolbar separator { background-color: alpha(@theme_fg_color, 0.10); margin-left: 4px; margin-right: 4px; }
.stscp-function-bar { padding: 6px 8px; background-color: alpha(@theme_fg_color, 0.03); }
.stscp-function-bar button.flat:hover { background-color: alpha(@theme_selected_bg_color, 0.12); }

/* Panels: a header strip; the active panel shows an accent line under it. */
.stscp-panel-header {
    padding: 10px 10px 9px 10px;
    background-color: alpha(@theme_fg_color, 0.025);
    border-bottom: 2px solid transparent;
}
.stscp-panel.active .stscp-panel-header {
    background-color: alpha(@theme_selected_bg_color, 0.08);
    border-bottom-color: @theme_selected_bg_color;
}
.stscp-panel.active { background-color: alpha(@theme_selected_bg_color, 0.02); }
.stscp-panel.drop-target {
    background-color: alpha(@theme_selected_bg_color, 0.12);
    box-shadow: inset 0 0 0 2px @theme_selected_bg_color;
}
/* The folder that rows dragged within the panel would move into. */
.stscp-panel columnview.data-table > listview > row.drop-into {
    background-color: alpha(@theme_selected_bg_color, 0.25);
    box-shadow: inset 0 0 0 2px @theme_selected_bg_color;
}
.stscp-panel image.accent { color: @theme_selected_bg_color; }
.stscp-panel-header .heading { font-weight: 700; }
entry.stscp-path { font-family: monospace; font-size: 0.92em; min-height: 26px; }
.stscp-crumbs button { min-height: 20px; min-width: 12px; padding: 2px 5px; border-radius: 6px; font-weight: normal; }
.stscp-crumbs button:hover { background-color: alpha(@theme_selected_bg_color, 0.15); }
.stscp-crumbs .current { font-weight: 600; padding: 0 5px; }

/* Folders in the Site Manager list. */
.stscp-site-folder { font-size: 0.9em; font-weight: 600; color: alpha(@theme_fg_color, 0.72); }
.stscp-site-folder button { min-height: 20px; min-width: 20px; padding: 2px; opacity: 0.5; }
.stscp-site-folder button:hover, .stscp-site-folder button:focus { opacity: 1; }
.stscp-panel-header entry.search { border-radius: 8px; }

/* File lists: roomier rows, quieter column titles. */
columnview.data-table > listview > row > cell { padding-top: 5px; padding-bottom: 5px; }
columnview.data-table > header > button { font-size: 0.88em; font-weight: 600; color: alpha(@theme_fg_color, 0.65); }
columnview.data-table > listview > row:hover:not(:selected) { background-color: alpha(@theme_fg_color, 0.04); }

/* All Commands. */
.stscp-groups button { min-height: 24px; padding: 2px 10px; border-radius: 999px; font-weight: normal; }
.stscp-groups button:checked { background-color: alpha(@theme_selected_bg_color, 0.22); font-weight: 600; }
.stscp-group-title { font-size: 0.88em; font-weight: 700; color: alpha(@theme_fg_color, 0.72); padding: 12px 6px 4px 6px; }

/* Transfer list. */
.stscp-transfers { background-color: alpha(@theme_fg_color, 0.02); }

image.success { color: @success_color; }
image.error { color: @error_color; }
image.warning { color: @warning_color; }

/* Status line under each panel. */
.stscp-status {
    padding: 3px 10px;
    font-size: 0.86em;
    color: alpha(@theme_fg_color, 0.72);
    background-color: alpha(@theme_fg_color, 0.025);
    border-top: 1px solid alpha(@theme_fg_color, 0.08);
}
image.accent { color: @theme_selected_bg_color; }
.stscp-tile { border-radius: 6px; color: white; }
.stscp-tile.blue { background-color: #2563eb; }
.stscp-tile.green { background-color: #059669; }
.stscp-tile.pink { background-color: #db2777; }
.stscp-tile.violet { background-color: #7c3aed; }
.stscp-tile.amber { background-color: #d97706; }
.stscp-tile.red { background-color: #dc2626; }
.stscp-tile.slate { background-color: #64748b; }
.stscp-card {
    background-color: alpha(@theme_fg_color, 0.03);
    border: 1px solid alpha(@theme_fg_color, 0.12);
    border-radius: 8px;
    padding: 12px;
}
.stscp-page-title { font-size: 17px; font-weight: bold; }
.stscp-settings-title { font-size: 18px; font-weight: bold; }
.stscp-settings-nav { background: none; padding: 6px; }
.stscp-settings-nav row { border-radius: 6px; padding: 5px 8px; margin-bottom: 2px; }
"#;

fn install_style() {
    let Some(display) = gdk::Display::default() else { return };
    let provider = gtk::CssProvider::new();
    provider.load_from_data(CSS);
    gtk::style_context_add_provider_for_display(&display, &provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    ui::follow_color_scheme();
    // Running from the source tree: find the icon next to the crate.
    let icons = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/icons");
    if icons.is_dir() {
        gtk::IconTheme::for_display(&display).add_search_path(icons);
    }
    gtk::Window::set_default_icon_name(APP_ID);
}

fn main() -> glib::ExitCode {
    // Checked here, so a wrong option is reported in the terminal it was typed in, also when
    // another stscp process is running and opens the window.
    let args: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    match launch::parse(&args) {
        Ok(launch::Launch::Help) => {
            println!("{}", launch::USAGE);
            return glib::ExitCode::SUCCESS;
        }
        Ok(_) => {}
        Err(error) => {
            eprintln!("stscp: {error}\n\n{}", launch::USAGE);
            return glib::ExitCode::from(2);
        }
    }
    let app = gtk::Application::builder()
        .application_id(APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();
    let settings: Rc<RefCell<Option<Rc<Settings>>>> = Rc::new(RefCell::new(None));
    let sites: Rc<RefCell<Option<Rc<RefCell<SiteStore>>>>> = Rc::new(RefCell::new(None));
    let transfers: Rc<RefCell<Option<Rc<TransferStore>>>> = Rc::new(RefCell::new(None));

    {
        let (settings, sites, transfers) = (settings.clone(), sites.clone(), transfers.clone());
        app.connect_startup(move |app| {
            glib::set_application_name("stscp");
            install_style();
            let prefs = Settings::load(None);
            let store = Rc::new(RefCell::new(SiteStore::new(None)));
            *settings.borrow_mut() = Some(prefs.clone());
            *sites.borrow_mut() = Some(store.clone());
            let unfinished = TransferStore::new(None);
            *transfers.borrow_mut() = Some(unfinished.clone());

            let new_window = gio::SimpleAction::new("new-window", None);
            {
                let (app, prefs, store, unfinished) = (app.clone(), prefs.clone(), store.clone(), unfinished.clone());
                new_window.connect_activate(move |_, _| {
                    MainWindow::new(&app, prefs.clone(), store.clone(), unfinished.clone());
                });
            }
            app.add_action(&new_window);

            let open_settings = gio::SimpleAction::new("settings", None);
            {
                let (app, prefs) = (app.clone(), prefs.clone());
                open_settings.connect_activate(move |_, _| {
                    if let Some(window) = app.active_window() {
                        ui::window::show_settings(&window, prefs.clone());
                    }
                });
            }
            app.add_action(&open_settings);
            ui::ai_requests::install(app, prefs.clone());

            let about = gio::SimpleAction::new("about", None);
            {
                let app = app.clone();
                about.connect_activate(move |_, _| {
                    let dialog = gtk::AboutDialog::builder()
                        .program_name("stscp")
                        .logo_icon_name(APP_ID)
                        .version(env!("CARGO_PKG_VERSION"))
                        .comments("A lightweight two-pane SFTP client that uses the system OpenSSH client.")
                        .license_type(gtk::License::Apache20)
                        .modal(true)
                        .build();
                    if let Some(window) = app.active_window() {
                        dialog.set_transient_for(Some(&window));
                    }
                    dialog.present();
                });
            }
            app.add_action(&about);

            let quit = gio::SimpleAction::new("quit", None);
            {
                let app = app.clone();
                quit.connect_activate(move |_, _| {
                    // Closing each window ends its SSH master (see the close-request handler).
                    for window in app.windows() {
                        window.close();
                    }
                });
            }
            app.add_action(&quit);

            for (action, accels) in [
                ("app.new-window", &["<Ctrl>n"][..]),
                ("app.settings", &["<Ctrl>comma"]),
                ("app.quit", &["<Ctrl>q"]),
                ("win.view", &["F3"]),
                ("win.ai-preview", &["<Shift>F3"]),
                ("win.copy", &["F5"]),
                ("win.move", &["F6"]),
                ("win.rename", &["F2", "<Ctrl>Return"]),
                ("win.new-folder", &["F7", "<Ctrl><Shift>n"]),
                ("win.new-file", &["<Shift>F4", "<Ctrl><Alt>n"]),
                ("win.delete", &["F8"]),
                ("win.refresh", &["<Ctrl>r"]),
                ("win.toggle-hidden", &["<Ctrl>h"]),
                ("win.terminal", &["<Ctrl><Shift>t"]),
                ("win.site-manager", &["<Ctrl><Shift>s"]),
                ("win.disconnect", &["<Ctrl><Shift>d"]),
                ("win.toggle-right-panel", &["<Ctrl><Shift>l"]),
                ("win.edit-path", &["<Ctrl>l"]),
                ("win.focus-local", &["<Ctrl>1"]),
                ("win.focus-remote", &["<Ctrl>2"]),
                ("win.shortcuts", &["<Ctrl>question"]),
                ("win.command-bar", &["<Ctrl>k"]),
                ("win.smart-search", &["<Ctrl><Shift>f"]),
                ("win.undo", &["<Ctrl><Alt>z"]),
                ("win.edit", &["F4"]),
                ("win.quick-view", &["<Ctrl>y"]),
                ("win.batch-rename", &["<Shift>F2"]),
                ("win.compare-folders", &["<Ctrl><Shift>c"]),
                ("win.palette", &["<Ctrl><Shift>p"]),
                ("win.versions", &["<Ctrl><Shift>v"]),
                ("win.relay", &["<Ctrl><Shift>x"]),
                ("win.send-many", &["<Ctrl><Shift>u"]),
                ("win.new-tab", &["<Ctrl>t"]),
                ("win.close-tab", &["<Ctrl>w"]),
                ("win.next-tab", &["<Ctrl>Page_Down", "<Ctrl>Tab"]),
                ("win.previous-tab", &["<Ctrl>Page_Up", "<Ctrl><Shift>Tab"]),
            ] {
                app.set_accels_for_action(action, accels);
            }
        });
    }
    {
        let (settings, sites, transfers) = (settings.clone(), sites.clone(), transfers.clone());
        app.connect_activate(move |app| {
            // Every launch opens a window, like the macOS WindowGroup.
            let (Some(prefs), Some(store), Some(unfinished)) =
                (settings.borrow().clone(), sites.borrow().clone(), transfers.borrow().clone())
            else {
                return;
            };
            MainWindow::new(app, prefs, store, unfinished);
        });
    }
    {
        let (settings, sites, transfers) = (settings.clone(), sites.clone(), transfers.clone());
        app.connect_command_line(move |app, command| {
            let args: Vec<String> =
                command.arguments().iter().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
            match launch::parse(&args) {
                Ok(launch::Launch::Site(site)) => {
                    let (Some(prefs), Some(store), Some(unfinished)) =
                        (settings.borrow().clone(), sites.borrow().clone(), transfers.borrow().clone())
                    else {
                        return 1;
                    };
                    let profile = site.resolve(&store.borrow().sites);
                    if let Some(tab) = MainWindow::new(app, prefs, store, unfinished).current() {
                        tab.open_site(profile);
                    }
                }
                Ok(_) => app.activate(),
                Err(_) => return 2,
            }
            0
        });
    }
    app.run()
}
