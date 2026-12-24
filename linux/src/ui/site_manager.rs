// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

//! Editing saved sites and connecting (port of `SiteManagerView.swift`). Edits are saved as
//! they are typed; the password is kept outside the profile, so it can never reach `sites.json`.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;

use crate::last_folders::LastFolders;
use crate::site::{grouped, session_passwords, AiPolicy, AuthMethod, SiteProfile, SiteStore};
use crate::ssh_config;
use crate::ui::dialogs;

struct Fields {
    name: gtk::Entry,
    folder: gtk::Entry,
    host: gtk::Entry,
    port: gtk::SpinButton,
    username: gtk::Entry,
    jump: gtk::Entry,
    key_method: gtk::ToggleButton,
    password_method: gtk::ToggleButton,
    key_box: gtk::Box,
    identity: gtk::Entry,
    password_box: gtk::Box,
    password: gtk::PasswordEntry,
    remote_path: gtk::Entry,
    reopen_folders: gtk::CheckButton,
    strict_host_key: gtk::CheckButton,
    ai_policy: gtk::DropDown,
}

thread_local! {
    /// Folders closed in the list, until stscp quits.
    static COLLAPSED: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
}

fn is_collapsed(folder: &str) -> bool {
    COLLAPSED.with(|c| c.borrow().contains(folder))
}

/// Folder rows of the list are named `folder:<name>`, site rows by the site's id.
const FOLDER_ROW: &str = "folder:";

struct SiteManager {
    window: gtk::Window,
    store: Rc<RefCell<SiteStore>>,
    search: gtk::SearchEntry,
    sidebar: gtk::ListBox,
    sidebar_scroll: gtk::ScrolledWindow,
    remove: gtk::Button,
    connect: gtk::Button,
    fields: Fields,
    draft: RefCell<SiteProfile>,
    /// An untouched blank form shown when no site exists; it is not saved until edited.
    placeholder: RefCell<Option<SiteProfile>>,
    /// Set while fields are filled from a profile, so that does not count as an edit.
    loading: Cell<bool>,
}

fn section_title(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.add_css_class("heading");
    label.set_xalign(0.0);
    label.set_margin_top(8);
    label
}

fn caption(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.add_css_class("dim-label");
    label.add_css_class("caption");
    label.set_wrap(true);
    label.set_xalign(0.0);
    label.set_max_width_chars(48);
    label
}

fn labeled(grid: &gtk::Grid, row: i32, title: &str, widget: &impl IsA<gtk::Widget>) {
    let label = gtk::Label::new(Some(title));
    label.set_xalign(1.0);
    label.add_css_class("dim-label");
    grid.attach(&label, 0, row, 1, 1);
    widget.set_hexpand(true);
    grid.attach(widget, 1, row, 1, 1);
}

/// `on_connect` gets the password only for password sites; it is never stored in the profile.
pub fn show(
    parent: &impl IsA<gtk::Window>,
    store: Rc<RefCell<SiteStore>>,
    on_connect: impl Fn(SiteProfile, Option<String>) + 'static,
) {
    let window = gtk::Window::builder()
        .title("Site Manager")
        .modal(true)
        .transient_for(parent)
        .destroy_with_parent(true)
        .default_width(740)
        .default_height(560)
        .build();

    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let body = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    body.set_vexpand(true);

    let side = gtk::Box::new(gtk::Orientation::Vertical, 0);
    side.set_size_request(240, -1);
    let search = gtk::SearchEntry::new();
    search.set_placeholder_text(Some("Search sites"));
    search.set_tooltip_text(Some("Name, folder, user, host or jump host. Enter connects, ↑ and ↓ move through the list."));
    search.set_margin_top(6);
    search.set_margin_bottom(6);
    search.set_margin_start(6);
    search.set_margin_end(6);
    side.append(&search);
    let sidebar = gtk::ListBox::new();
    let no_matches = gtk::Label::new(Some("No sites found"));
    no_matches.add_css_class("dim-label");
    no_matches.set_margin_top(12);
    no_matches.set_valign(gtk::Align::Start);
    sidebar.set_placeholder(Some(&no_matches));
    sidebar.add_css_class("navigation-sidebar");
    let sidebar_scroll = gtk::ScrolledWindow::builder().child(&sidebar).vexpand(true).build();
    side.append(&sidebar_scroll);
    let side_buttons = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    side_buttons.set_margin_top(6);
    side_buttons.set_margin_bottom(6);
    side_buttons.set_margin_start(6);
    let add = gtk::Button::from_icon_name("list-add-symbolic");
    add.add_css_class("flat");
    add.set_tooltip_text(Some("Add site"));
    let remove = gtk::Button::from_icon_name("list-remove-symbolic");
    remove.add_css_class("flat");
    remove.set_tooltip_text(Some("Remove site"));
    let import = gtk::Button::from_icon_name("document-open-symbolic");
    import.add_css_class("flat");
    import.set_tooltip_text(Some("Import hosts from ~/.ssh/config"));
    side_buttons.append(&add);
    side_buttons.append(&remove);
    side_buttons.append(&import);
    side.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    side.append(&side_buttons);
    body.append(&side);
    body.append(&gtk::Separator::new(gtk::Orientation::Vertical));

    let form = gtk::Box::new(gtk::Orientation::Vertical, 6);
    form.set_margin_top(12);
    form.set_margin_bottom(12);
    form.set_margin_start(16);
    form.set_margin_end(16);

    form.append(&section_title("Site"));
    let site_grid = gtk::Grid::builder().row_spacing(6).column_spacing(12).build();
    let name = gtk::Entry::new();
    let host = gtk::Entry::new();
    let port = gtk::SpinButton::with_range(1.0, 65535.0, 1.0);
    port.set_numeric(true);
    let username = gtk::Entry::new();
    labeled(&site_grid, 0, "Name", &name);
    let folder = gtk::Entry::new();
    folder.set_placeholder_text(Some("Optional: group sites, e.g. Work"));
    folder.set_hexpand(true);
    let folders = gtk::MenuButton::new();
    folders.set_icon_name("folder-symbolic");
    folders.set_tooltip_text(Some("Choose one of your folders"));
    let folder_row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    folder_row.add_css_class("linked");
    folder_row.append(&folder);
    folder_row.append(&folders);
    labeled(&site_grid, 1, "Folder", &folder_row);
    labeled(&site_grid, 2, "Host", &host);
    labeled(&site_grid, 3, "Port", &port);
    let jump = gtk::Entry::new();
    jump.set_placeholder_text(Some("Optional: user@bastion.example.com:22"));
    jump.set_tooltip_text(Some("ProxyJump: connect through this server first. Several jump hosts are separated by commas."));
    labeled(&site_grid, 4, "Username", &username);
    labeled(&site_grid, 5, "Jump host", &jump);
    form.append(&site_grid);

    form.append(&section_title("Authentication"));
    let methods = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    methods.add_css_class("linked");
    let key_method = gtk::ToggleButton::with_label("SSH key / agent");
    let password_method = gtk::ToggleButton::with_label("Password");
    password_method.set_group(Some(&key_method));
    key_method.set_hexpand(true);
    password_method.set_hexpand(true);
    methods.append(&key_method);
    methods.append(&password_method);
    form.append(&methods);

    let key_box = gtk::Box::new(gtk::Orientation::Vertical, 6);
    key_box.append(&caption("Uses SSH keys or ssh-agent. Leave the identity file empty to rely on your default keys / agent."));
    let identity_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let identity = gtk::Entry::new();
    identity.set_placeholder_text(Some("Identity file (optional)"));
    identity.set_hexpand(true);
    let choose = gtk::Button::with_label("Choose…");
    identity_row.append(&identity);
    identity_row.append(&choose);
    key_box.append(&identity_row);
    form.append(&key_box);

    let password_box = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let password = gtk::PasswordEntry::new();
    password.set_show_peek_icon(true);
    password.set_placeholder_text(Some("Password"));
    password_box.append(&password);
    password_box.append(&caption("Kept in memory only until stscp quits. It is never saved to disk or a keyring."));
    form.append(&password_box);

    form.append(&section_title("Folders to Open"));
    let remote_path = gtk::Entry::new();
    remote_path.set_placeholder_text(Some("Initial directory (. for home)"));
    form.append(&remote_path);
    let reopen_folders = gtk::CheckButton::with_label("Reopen the folders used last time");
    form.append(&reopen_folders);
    form.append(&caption(
        "Connecting shows both panels where you left them on this site. The initial directory is used the first time, \
         and when the last folder is gone.",
    ));

    form.append(&section_title("Security"));
    let strict_host_key = gtk::CheckButton::with_label("Strict host key checking");
    form.append(&strict_host_key);
    form.append(&caption(
        "stscp shows the fingerprint of a new server key and asks before trusting it. With strict checking, ssh also \
         refuses to connect whenever the key is not already in known_hosts, instead of accepting it silently.",
    ));
    let policy_labels: Vec<&str> = AiPolicy::ALL.iter().map(|p| p.label()).collect();
    let ai_policy = gtk::DropDown::from_strings(&policy_labels);
    let policy_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let policy_label = gtk::Label::new(Some("Assistant (AI)"));
    policy_label.set_xalign(0.0);
    ai_policy.set_hexpand(true);
    policy_row.append(&policy_label);
    policy_row.append(&ai_policy);
    form.append(&policy_row);
    form.append(&caption(
        "Which model may get data from this server: paths, listings, file samples and logs. For production servers \
         choose a local model or turn the assistant off.",
    ));

    let form_scroll = gtk::ScrolledWindow::builder()
        .child(&form)
        .hexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();
    body.append(&form_scroll);
    root.append(&body);
    root.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

    let footer = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    footer.set_margin_top(10);
    footer.set_margin_bottom(10);
    footer.set_margin_start(12);
    footer.set_margin_end(12);
    let close = gtk::Button::with_label("Close");
    let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    let connect = gtk::Button::with_label("Connect");
    connect.add_css_class("suggested-action");
    footer.append(&close);
    footer.append(&spacer);
    footer.append(&connect);
    root.append(&footer);
    window.set_child(Some(&root));
    window.set_default_widget(Some(&connect));

    let escape = gtk::ShortcutController::new();
    escape.add_shortcut(gtk::Shortcut::new(
        gtk::ShortcutTrigger::parse_string("Escape"),
        Some(gtk::NamedAction::new("window.close")),
    ));
    window.add_controller(escape);

    let manager = Rc::new(SiteManager {
        window: window.clone(),
        store,
        search: search.clone(),
        sidebar,
        sidebar_scroll,
        remove,
        connect: connect.clone(),
        fields: Fields {
            name,
            folder,
            host,
            port,
            username,
            jump,
            key_method,
            password_method,
            key_box,
            identity,
            password_box,
            password,
            remote_path,
            reopen_folders,
            strict_host_key,
            ai_policy,
        },
        draft: RefCell::new(SiteProfile::default()),
        placeholder: RefCell::new(None),
        loading: Cell::new(false),
    });

    let first = manager.first_site("");
    match first {
        Some(site) => manager.load(site),
        None => {
            let blank = SiteProfile::default();
            *manager.placeholder.borrow_mut() = Some(blank.clone());
            manager.load(blank);
        }
    }
    {
        let weak = Rc::downgrade(&manager);
        manager.sidebar.set_filter_func(move |row| {
            weak.upgrade().map_or(true, |manager| manager.row_matches(row))
        });
    }
    manager.rebuild_sidebar();
    {
        let weak = Rc::downgrade(&manager);
        manager.sidebar.connect_row_activated(move |_, row| {
            let (Some(manager), Some(folder)) = (weak.upgrade(), folder_of(row)) else { return };
            COLLAPSED.with(|c| {
                let mut collapsed = c.borrow_mut();
                if !collapsed.remove(&folder) {
                    collapsed.insert(folder);
                }
            });
            // After the click: the list, with the clicked row, is built again.
            glib::idle_add_local_once(move || manager.rebuild_sidebar());
        });
        let weak = Rc::downgrade(&manager);
        folders.set_create_popup_func(move |button| {
            if let Some(manager) = weak.upgrade() {
                button.set_popover(Some(&manager.folder_popover()));
            }
        });
    }
    {
        let weak = Rc::downgrade(&manager);
        // "changed", not the delayed "search-changed": Enter must never connect to the site that
        // was selected before the last typed letters.
        search.connect_changed(move |_| {
            if let Some(manager) = weak.upgrade() {
                manager.sidebar.invalidate_filter();
                manager.select_match();
            }
        });
        let weak = Rc::downgrade(&manager);
        search.connect_activate(move |_| {
            let Some(manager) = weak.upgrade() else { return };
            if manager.can_connect() {
                manager.connect.emit_clicked();
            } else if manager.has_selection() && manager.fields.password_box.is_visible() {
                manager.fields.password.grab_focus();
            }
        });
        let window = window.clone();
        search.connect_stop_search(move |entry| {
            if entry.text().is_empty() {
                window.close();
            } else {
                entry.set_text("");
            }
        });
        // Up and Down move through the list while typing.
        let weak = Rc::downgrade(&manager);
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(move |_, key, _, _| {
            let step = match key {
                gtk::gdk::Key::Down => 1,
                gtk::gdk::Key::Up => -1,
                _ => return glib::Propagation::Proceed,
            };
            if let Some(manager) = weak.upgrade() {
                manager.move_selection(step);
            }
            glib::Propagation::Stop
        });
        search.add_controller(keys);
    }

    {
        let window = window.clone();
        close.connect_clicked(move |_| window.close());
    }
    {
        let manager = manager.clone();
        let on_connect = Rc::new(on_connect);
        connect.connect_clicked(move |_| {
            if !manager.can_connect() {
                return;
            }
            let draft = manager.draft.borrow().clone();
            manager.store.borrow_mut().upsert(&draft);
            let password = (draft.auth_method == AuthMethod::Password).then(|| manager.fields.password.text().to_string());
            manager.window.close();
            on_connect(draft, password);
        });
    }
    {
        let manager = manager.clone();
        manager.clone().sidebar.connect_row_selected(move |_, row| {
            if manager.loading.get() {
                return;
            }
            let Some(row) = row else { return };
            let id = row.widget_name().to_string();
            // Already in the form: filling it again would move the cursor and drop a typed password.
            if id == manager.draft.borrow().id {
                return;
            }
            let site = manager.store.borrow().sites.iter().find(|s| s.id == id).cloned();
            if let Some(site) = site {
                manager.load(site);
                manager.update_buttons();
            }
        });
    }
    {
        let manager = manager.clone();
        add.connect_clicked(move |_| {
            // Next to the selected site.
            let folder = if manager.has_selection() { manager.draft.borrow().folder.clone() } else { String::new() };
            let site = SiteProfile { folder, ..Default::default() };
            manager.store.borrow_mut().upsert(&site);
            *manager.placeholder.borrow_mut() = None;
            manager.search.set_text("");
            manager.load(site);
            manager.rebuild_sidebar();
            manager.fields.name.grab_focus();
        });
    }
    {
        let manager = manager.clone();
        manager.clone().remove.connect_clicked(move |_| {
            let id = manager.draft.borrow().id.clone();
            if !manager.store.borrow().sites.iter().any(|s| s.id == id) {
                return;
            }
            manager.store.borrow_mut().delete(&id);
            session_passwords::remove(&id);
            LastFolders::new(None).remove(&id);
            let next = manager.first_site(&manager.search.text()).or_else(|| {
                manager.search.set_text("");
                manager.first_site("")
            });
            match next {
                Some(site) => manager.load(site),
                None => {
                    // Without this the autosave would immediately recreate a "New Site".
                    let blank = SiteProfile::default();
                    *manager.placeholder.borrow_mut() = Some(blank.clone());
                    manager.load(blank);
                }
            }
            manager.rebuild_sidebar();
        });
    }
    {
        let manager = manager.clone();
        import.connect_clicked(move |_| manager.show_import());
    }
    {
        let manager = manager.clone();
        choose.connect_clicked(move |_| {
            let weak = Rc::downgrade(&manager);
            dialogs::choose_file(&manager.window, "Choose SSH Private Key", Some(&glib::home_dir().join(".ssh")),
                move |path| {
                    if let Some(manager) = weak.upgrade() {
                        manager.fields.identity.set_text(&path.to_string_lossy());
                    }
                });
        });
    }

    {
        let weak = Rc::downgrade(&manager);
        manager.fields.reopen_folders.connect_toggled(move |_| {
            if let Some(manager) = weak.upgrade() {
                manager.edited();
            }
        });
        let weak = Rc::downgrade(&manager);
        manager.fields.strict_host_key.connect_toggled(move |_| {
            if let Some(manager) = weak.upgrade() {
                manager.edited();
            }
        });
        let weak = Rc::downgrade(&manager);
        manager.fields.ai_policy.connect_selected_notify(move |_| {
            if let Some(manager) = weak.upgrade() {
                manager.edited();
            }
        });
    }
    for entry in [
        &manager.fields.name,
        &manager.fields.folder,
        &manager.fields.host,
        &manager.fields.username,
        &manager.fields.jump,
        &manager.fields.identity,
        &manager.fields.remote_path,
    ] {
        let weak = Rc::downgrade(&manager);
        entry.connect_changed(move |_| {
            if let Some(manager) = weak.upgrade() {
                manager.edited();
            }
        });
        entry.set_activates_default(true);
    }
    {
        let weak = Rc::downgrade(&manager);
        manager.fields.port.connect_value_changed(move |_| {
            if let Some(manager) = weak.upgrade() {
                manager.edited();
            }
        });
    }
    // GTK deactivates the previously active button of a group before activating the new one,
    // so the old button's "toggled" fires while the new one is still inactive: listen to both.
    for method in [&manager.fields.key_method, &manager.fields.password_method] {
        let weak = Rc::downgrade(&manager);
        method.connect_toggled(move |_| {
            if let Some(manager) = weak.upgrade() {
                manager.edited();
            }
        });
    }
    {
        let weak = Rc::downgrade(&manager);
        manager.fields.password.connect_changed(move |_| {
            if let Some(manager) = weak.upgrade() {
                manager.update_buttons();
            }
        });
        manager.fields.password.set_activates_default(true);
    }
    manager.update_buttons();
    window.present();
    if !manager.store.borrow().sites.is_empty() {
        search.grab_focus();
    }
}

/// The folder a list row stands for; `None` for a site.
fn folder_of(row: &gtk::ListBoxRow) -> Option<String> {
    row.widget_name().strip_prefix(FOLDER_ROW).map(str::to_string)
}

impl SiteManager {
    /// Lists the named hosts of `~/.ssh/config`; the checked ones become sites.
    fn show_import(self: &Rc<Self>) {
        let home = glib::home_dir();
        let path = home.join(".ssh/config");
        let hosts = match ssh_config::load(&path, &home) {
            Ok(hosts) => hosts,
            Err(error) => {
                dialogs::message(&self.window, "Nothing to import", &error);
                return;
            }
        };
        if hosts.is_empty() {
            dialogs::message(&self.window, "Nothing to import", "~/.ssh/config names no hosts (only patterns such as Host *).");
            return;
        }
        let user = std::env::var("USER").unwrap_or_else(|_| glib::user_name().to_string_lossy().into_owned());
        let (window, content) = crate::ui::command_bar::assistant_window(&self.window, "Import from ~/.ssh/config", 560, 480);
        let title = gtk::Label::new(Some("Import hosts from ~/.ssh/config"));
        title.add_css_class("title-3");
        title.set_xalign(0.0);
        content.append(&title);
        content.append(&caption(
            "Each checked host becomes a site with its host name, user, port, identity file and jump host \
             (ProxyJump). Hosts that are already saved are unchecked.",
        ));
        let list = gtk::ListBox::new();
        list.set_selection_mode(gtk::SelectionMode::None);
        let mut checks = Vec::new();
        for host in &hosts {
            let profile = host.profile(&user);
            let saved = host.is_saved(&self.store.borrow().sites, &user);
            let mut subtitle = profile.subtitle();
            if let Some(jump) = profile.jump() {
                subtitle.push_str(&format!(" through {jump}"));
            }
            if saved {
                subtitle.push_str(" · already saved");
            }
            for note in &host.notes {
                subtitle.push_str(&format!(" · {note}"));
            }
            let check = gtk::CheckButton::new();
            check.set_active(!saved && profile.is_valid());
            check.set_sensitive(profile.is_valid());
            let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
            let name = gtk::Label::new(Some(&host.alias));
            name.set_xalign(0.0);
            let detail = caption(&subtitle);
            text.append(&name);
            text.append(&detail);
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            row.set_margin_top(4);
            row.set_margin_bottom(4);
            row.set_margin_start(6);
            row.append(&check);
            row.append(&text);
            list.append(&row);
            checks.push((check, profile));
        }
        let scroll = gtk::ScrolledWindow::builder().child(&list).vexpand(true).hscrollbar_policy(gtk::PolicyType::Never).build();
        scroll.set_has_frame(true);
        content.append(&scroll);
        let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        buttons.set_halign(gtk::Align::End);
        let cancel = gtk::Button::with_label("Cancel");
        let import = gtk::Button::with_label("Import");
        import.add_css_class("suggested-action");
        buttons.append(&cancel);
        buttons.append(&import);
        content.append(&buttons);
        window.set_child(Some(&content));
        {
            let window = window.clone();
            cancel.connect_clicked(move |_| window.close());
        }
        {
            let (manager, window) = (self.clone(), window.clone());
            import.connect_clicked(move |_| {
                let chosen: Vec<SiteProfile> =
                    checks.iter().filter(|(c, _)| c.is_active()).map(|(_, p)| p.clone()).collect();
                window.close();
                if chosen.is_empty() {
                    return;
                }
                for profile in &chosen {
                    manager.store.borrow_mut().upsert(profile);
                }
                *manager.placeholder.borrow_mut() = None;
                manager.search.set_text("");
                manager.load(chosen[0].clone());
                manager.rebuild_sidebar();
            });
        }
        window.present();
    }

    fn load(&self, site: SiteProfile) {
        self.loading.set(true);
        let f = &self.fields;
        f.name.set_text(&site.name);
        f.folder.set_text(site.folder());
        f.host.set_text(&site.host);
        f.port.set_value(site.port.clamp(1, 65535) as f64);
        f.username.set_text(&site.username);
        f.jump.set_text(&site.proxy_jump);
        f.key_method.set_active(site.auth_method == AuthMethod::Key);
        f.password_method.set_active(site.auth_method == AuthMethod::Password);
        f.identity.set_text(&site.identity_file);
        f.remote_path.set_text(&site.remote_path);
        f.reopen_folders.set_active(site.reopen_folders);
        f.strict_host_key.set_active(site.strict_host_key);
        f.ai_policy.set_selected(AiPolicy::ALL.iter().position(|p| *p == site.ai_policy).unwrap_or(0) as u32);
        f.password.set_text(&session_passwords::get(&site.id).unwrap_or_default());
        *self.draft.borrow_mut() = site;
        self.loading.set(false);
        self.update_buttons();
    }

    fn edited(self: &Rc<Self>) {
        if self.loading.get() {
            return;
        }
        let f = &self.fields;
        let folder_before = self.draft.borrow().folder().to_string();
        let updated = {
            let mut draft = self.draft.borrow_mut();
            draft.folder = f.folder.text().trim().to_string();
            draft.reopen_folders = f.reopen_folders.is_active();
            draft.name = f.name.text().to_string();
            draft.host = f.host.text().trim().to_string();
            draft.port = f.port.value_as_int() as i64;
            draft.username = f.username.text().trim().to_string();
            draft.proxy_jump = f.jump.text().trim().to_string();
            draft.auth_method = if f.password_method.is_active() { AuthMethod::Password } else { AuthMethod::Key };
            draft.identity_file = f.identity.text().to_string();
            draft.remote_path = f.remote_path.text().to_string();
            draft.strict_host_key = f.strict_host_key.is_active();
            draft.ai_policy = AiPolicy::ALL.get(f.ai_policy.selected() as usize).copied().unwrap_or_default();
            draft.clone()
        };
        if self.placeholder.borrow().as_ref() == Some(&updated) {
            self.update_buttons();
            return;
        }
        *self.placeholder.borrow_mut() = None;
        let is_new = !self.store.borrow().sites.iter().any(|s| s.id == updated.id);
        self.store.borrow_mut().upsert(&updated);
        if is_new || folder_before != updated.folder {
            self.rebuild_sidebar();
            self.scroll_to_selection();
        } else {
            self.update_sidebar_row(&updated);
            if !self.has_selection() {
                // The edited site was hidden by a search without matches: show it again.
                self.search.set_text("");
            }
        }
        self.update_buttons();
    }

    /// False when the search matches nothing: the form then shows a site that is not in the list,
    /// so Connect and Remove stay off. Without saved sites the form is the blank one.
    fn has_selection(&self) -> bool {
        self.store.borrow().sites.is_empty() || self.sidebar.selected_row().is_some()
    }

    /// The first site of the list that matches, one in an open folder if possible.
    fn first_site(&self, query: &str) -> Option<SiteProfile> {
        let sites: Vec<SiteProfile> =
            grouped(&self.store.borrow().sites).into_iter().flat_map(|(_, sites)| sites).filter(|s| s.matches(query)).collect();
        sites.iter().find(|s| !is_collapsed(s.folder())).or(sites.first()).cloned()
    }

    /// A closed folder hides its sites, except while searching.
    fn row_matches(&self, row: &gtk::ListBoxRow) -> bool {
        let query = self.search.text();
        let store = self.store.borrow();
        if let Some(folder) = folder_of(row) {
            return store.sites.iter().any(|s| s.folder() == folder && s.matches(&query));
        }
        let id = row.widget_name();
        let site = store.sites.iter().find(|s| s.id == id.as_str());
        site.map_or(true, |s| s.matches(&query) && (!query.trim().is_empty() || !is_collapsed(s.folder())))
    }

    fn matching_rows(&self) -> Vec<gtk::ListBoxRow> {
        let mut rows = Vec::new();
        while let Some(row) = self.sidebar.row_at_index(rows.len() as i32) {
            rows.push(row);
        }
        rows.retain(|row| folder_of(row).is_none() && self.row_matches(row));
        rows
    }

    /// After a change of the search: keeps the site in the form when it matches, otherwise takes
    /// the first match, or none.
    fn select_match(&self) {
        let rows = self.matching_rows();
        let id = self.draft.borrow().id.clone();
        let row = rows.iter().find(|r| r.widget_name() == id.as_str()).or(rows.first());
        self.sidebar.select_row(row);
        self.update_buttons();
        self.scroll_to_selection();
    }

    fn move_selection(&self, step: i32) {
        let rows = self.matching_rows();
        let selected = self.sidebar.selected_row();
        if rows.is_empty() {
            return;
        }
        // The selected site may be hidden in a closed folder.
        let next = match rows.iter().position(|r| Some(r) == selected.as_ref()) {
            Some(current) => (current as i32 + step).clamp(0, rows.len() as i32 - 1) as usize,
            None => 0,
        };
        self.sidebar.select_row(Some(&rows[next]));
        self.scroll_to_selection();
    }

    /// Scrolls without moving the keyboard focus out of the search field.
    fn scroll_to_selection(&self) {
        let (sidebar, scroll) = (self.sidebar.clone(), self.sidebar_scroll.clone());
        // After the layout, which follows the changed filter.
        glib::idle_add_local_once(move || {
            let Some(row) = sidebar.selected_row() else { return };
            if let Some((_, top)) = row.translate_coordinates(&sidebar, 0.0, 0.0) {
                scroll.vadjustment().clamp_page(top, top + row.height() as f64);
            }
        });
    }

    fn can_connect(&self) -> bool {
        if !self.has_selection() {
            return false;
        }
        let draft = self.draft.borrow();
        draft.is_valid() && (draft.auth_method == AuthMethod::Key || !self.fields.password.text().is_empty())
    }

    fn update_buttons(&self) {
        let password_auth = self.draft.borrow().auth_method == AuthMethod::Password;
        self.fields.key_box.set_visible(!password_auth);
        self.fields.password_box.set_visible(password_auth);
        self.connect.set_sensitive(self.can_connect());
        let id = self.draft.borrow().id.clone();
        self.remove.set_sensitive(self.has_selection() && self.store.borrow().sites.iter().any(|s| s.id == id));
    }

    /// The folders in use, to put the site into one of them.
    fn folder_popover(self: &Rc<Self>) -> gtk::Popover {
        let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let popover = gtk::Popover::new();
        let folders: Vec<String> =
            grouped(&self.store.borrow().sites).into_iter().map(|(f, _)| f).filter(|f| !f.is_empty()).collect();
        if folders.is_empty() {
            list.append(&caption("No folders yet. Type a name to make one."));
        }
        let none = (!folders.is_empty()).then_some(("No folder", ""));
        for (label, folder) in folders.iter().map(|f| (f.as_str(), f.as_str())).chain(none) {
            let content = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            content.append(&gtk::Image::from_icon_name(if folder.is_empty() { "edit-clear-symbolic" } else { "folder-symbolic" }));
            content.append(&gtk::Label::new(Some(label)));
            let button = gtk::Button::new();
            button.set_child(Some(&content));
            button.add_css_class("flat");
            let (weak, popover, folder) = (Rc::downgrade(self), popover.downgrade(), folder.to_string());
            button.connect_clicked(move |_| {
                if let Some(popover) = popover.upgrade() {
                    popover.popdown();
                }
                if let Some(manager) = weak.upgrade() {
                    manager.fields.folder.set_text(&folder);
                }
            });
            list.append(&button);
        }
        popover.set_child(Some(&list));
        popover
    }

    fn rename_folder(self: &Rc<Self>, folder: &str) {
        let (weak, from) = (Rc::downgrade(self), folder.to_string());
        let message = "Leave the name empty to take the sites out of the folder.";
        dialogs::text_input(&self.window, "Rename Folder", message, folder, "Rename", move |to| {
            let Some(manager) = weak.upgrade() else { return };
            manager.store.borrow_mut().rename_folder(&from, &to);
            let id = manager.draft.borrow().id.clone();
            let folder = manager.store.borrow().sites.iter().find(|s| s.id == id).map(|s| s.folder.clone());
            if let Some(folder) = folder {
                manager.draft.borrow_mut().folder = folder.clone();
                manager.loading.set(true);
                manager.fields.folder.set_text(&folder);
                manager.loading.set(false);
            }
            manager.rebuild_sidebar();
        });
    }

    fn folder_row(self: &Rc<Self>, folder: &str, count: usize) -> gtk::ListBoxRow {
        let content = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        content.add_css_class("stscp-site-folder");
        let arrow = if is_collapsed(folder) { "pan-end-symbolic" } else { "pan-down-symbolic" };
        content.append(&gtk::Image::from_icon_name(arrow));
        content.append(&gtk::Image::from_icon_name("folder-symbolic"));
        let name = gtk::Label::new(Some(folder));
        name.set_xalign(0.0);
        name.set_hexpand(true);
        name.set_ellipsize(gtk::pango::EllipsizeMode::End);
        content.append(&name);
        let number = gtk::Label::new(Some(&count.to_string()));
        number.add_css_class("dim-label");
        content.append(&number);
        let rename = gtk::Button::from_icon_name("document-edit-symbolic");
        rename.add_css_class("flat");
        rename.set_tooltip_text(Some("Rename folder"));
        let (weak, name) = (Rc::downgrade(self), folder.to_string());
        rename.connect_clicked(move |_| {
            if let Some(manager) = weak.upgrade() {
                manager.rename_folder(&name);
            }
        });
        content.append(&rename);
        let row = gtk::ListBoxRow::new();
        row.set_child(Some(&content));
        row.set_selectable(false);
        row.set_widget_name(&format!("{FOLDER_ROW}{folder}"));
        row
    }

    fn row_for(site: &SiteProfile) -> gtk::ListBoxRow {
        let content = gtk::Box::new(gtk::Orientation::Vertical, 2);
        content.set_margin_top(4);
        content.set_margin_bottom(4);
        let title = gtk::Label::new(Some(&site.name));
        title.set_xalign(0.0);
        title.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let subtitle = gtk::Label::new(Some(&site.subtitle()));
        subtitle.set_xalign(0.0);
        subtitle.add_css_class("dim-label");
        subtitle.add_css_class("caption");
        subtitle.set_ellipsize(gtk::pango::EllipsizeMode::End);
        content.append(&title);
        content.append(&subtitle);
        let icon = gtk::Image::from_icon_name("network-server-symbolic");
        icon.add_css_class("dim-label");
        let outer = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        if !site.folder().is_empty() {
            outer.set_margin_start(20);
        }
        outer.append(&icon);
        outer.append(&content);
        let row = gtk::ListBoxRow::new();
        row.set_child(Some(&outer));
        row.set_widget_name(&site.id);
        row
    }

    fn rebuild_sidebar(self: &Rc<Self>) {
        self.loading.set(true);
        while let Some(child) = self.sidebar.first_child() {
            self.sidebar.remove(&child);
        }
        let current = self.draft.borrow().id.clone();
        let groups = grouped(&self.store.borrow().sites);
        for (folder, sites) in groups {
            if !folder.is_empty() {
                self.sidebar.append(&self.folder_row(&folder, sites.len()));
            }
            for site in sites {
                let row = Self::row_for(&site);
                self.sidebar.append(&row);
                if site.id == current {
                    self.sidebar.select_row(Some(&row));
                }
            }
        }
        self.loading.set(false);
        self.update_buttons();
    }

    fn update_sidebar_row(&self, site: &SiteProfile) {
        let mut child = self.sidebar.first_child();
        while let Some(widget) = child {
            if widget.widget_name() == site.id.as_str() {
                if let Some(content) = widget.downcast_ref::<gtk::ListBoxRow>().and_then(|r| r.child()?.last_child()) {
                    if let Some(title) = content.first_child().and_downcast::<gtk::Label>() {
                        title.set_text(&site.name);
                        if let Some(subtitle) = title.next_sibling().and_downcast::<gtk::Label>() {
                            subtitle.set_text(&site.subtitle());
                        }
                    }
                }
                return;
            }
            child = widget.next_sibling();
        }
    }
}
