// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

//! The local and remote panels (port of `LocalPanelView.swift` and `RemotePanelView.swift`).

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::{Rc, Weak};

use gtk::prelude::*;
use gtk::{gdk, gio, glib};

use crate::drag::{self, LocalEntry, RemoteEntry, RemotePayload};
use crate::launchers;
use crate::local_model::{LocalFileItem, LocalPanelModel};
use crate::remote_model::{ConnectionState, RemoteFileItem, RemotePanelModel};
use crate::sorting::SortKey;
use crate::file_kind::FileKind;
use crate::panel_status;
use crate::ui::path_bar::PathBar;
use crate::ui::file_list::{Column, DragToken, FileList, Row};

impl Row for LocalFileItem {
    fn id(&self) -> String {
        LocalFileItem::id(self)
    }
    fn is_parent(&self) -> bool {
        self.is_parent
    }
}

impl Row for RemoteFileItem {
    fn id(&self) -> String {
        RemoteFileItem::id(self)
    }
    fn is_parent(&self) -> bool {
        self.is_parent
    }
}

fn format_size(size: Option<u64>) -> String {
    size.map(|s| glib::format_size(s).to_string()).unwrap_or_default()
}

fn format_time(time: Option<std::time::SystemTime>) -> String {
    time.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .and_then(|d| glib::DateTime::from_unix_local(d.as_secs() as i64).ok())
        .and_then(|d| d.format("%x %H:%M").ok())
        .map(|s| s.to_string())
        .unwrap_or_default()
}

/// Callbacks into the window, which owns command dispatch (`CommanderWindow::perform`).
pub struct PanelHooks<T> {
    pub activate: Box<dyn Fn()>,
    /// Items to transfer to the other panel; `true` moves instead of copying.
    pub transfer: Box<dyn Fn(Vec<T>, bool)>,
    /// Paths of this panel dropped on one of its folders: moves them into that folder.
    pub move_into: Box<dyn Fn(Vec<String>, String)>,
}

fn header_row(icon: &str, title: &str) -> (gtk::Box, gtk::Image) {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let image = gtk::Image::from_icon_name(icon);
    let label = gtk::Label::new(Some(title));
    label.add_css_class("heading");
    row.append(&image);
    row.append(&label);
    (row, image)
}

/// The strip above a file list (title, path, filter); padding and background come from the CSS.
fn panel_header() -> gtk::Box {
    let header = gtk::Box::new(gtk::Orientation::Vertical, 8);
    header.add_css_class("stscp-panel-header");
    header
}

fn icon_button(icon: &str, tooltip: &str) -> gtk::Button {
    let button = gtk::Button::from_icon_name(icon);
    button.add_css_class("flat");
    button.set_tooltip_text(Some(tooltip));
    button
}

/// The status line under a panel's list (see `panel_status`).
fn status_label() -> gtk::Label {
    let label = gtk::Label::new(None);
    label.set_xalign(0.0);
    label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    label.add_css_class("stscp-status");
    label
}

/// Bytes of the selected files (folders add nothing) and how many rows are selected.
fn selection_totals<'a>(sizes: impl Iterator<Item = (bool, Option<u64>)> + 'a) -> (usize, u64) {
    sizes.fold((0, 0), |(count, bytes), (is_directory, size)| {
        (count + 1, bytes + if is_directory { 0 } else { size.unwrap_or(0) })
    })
}

fn panel_box() -> gtk::Box {
    let panel = gtk::Box::new(gtk::Orientation::Vertical, 0);
    panel.add_css_class("stscp-panel");
    panel
}

/// Clicking anywhere in the panel (or focusing it) makes it the active one.
fn track_activation(panel: &gtk::Box, activate: Rc<dyn Fn()>) {
    let click = gtk::GestureClick::new();
    click.set_button(0);
    click.set_propagation_phase(gtk::PropagationPhase::Capture);
    let on_click = activate.clone();
    click.connect_pressed(move |_, _, _, _| on_click());
    panel.add_controller(click);
    let focus = gtk::EventControllerFocus::new();
    focus.connect_enter(move |_| activate());
    panel.add_controller(focus);
}

/// Highlights the panel while something is dragged over it. The panel's own rows are left to
/// its list, which moves them into the folder row they are dropped on.
fn drop_target<T: Row>(
    panel: &gtk::Box,
    list: &Rc<FileList<T>>,
    types: &[glib::Type],
    on_drop: impl Fn(&glib::Value) -> bool + 'static,
) {
    let target = gtk::DropTarget::new(glib::Type::INVALID, gdk::DragAction::COPY);
    target.set_types(types);
    {
        let (panel, list) = (panel.clone(), Rc::downgrade(list));
        target.connect_enter(move |target, _, _| {
            if list.upgrade().is_some_and(|list| list.own_drag(target).is_some()) {
                return gdk::DragAction::empty();
            }
            panel.add_css_class("drop-target");
            gdk::DragAction::COPY
        });
    }
    {
        let list = Rc::downgrade(list);
        target.connect_motion(move |target, _, _| {
            if list.upgrade().is_some_and(|list| list.own_drag(target).is_some()) {
                gdk::DragAction::empty()
            } else {
                gdk::DragAction::COPY
            }
        });
    }
    {
        let panel = panel.clone();
        target.connect_leave(move |_| panel.remove_css_class("drop-target"));
    }
    {
        let (panel, list) = (panel.clone(), Rc::downgrade(list));
        target.connect_drop(move |target, value, _, _| {
            panel.remove_css_class("drop-target");
            let own = list.upgrade().is_some_and(|list| list.own_drag(target).is_some());
            !own && on_drop(value)
        });
    }
    panel.add_controller(target);
}

fn list_shortcuts(view: &gtk::ColumnView, panel_action_prefix: &str) {
    let controller = gtk::ShortcutController::new();
    for (trigger, action) in [
        ("Delete", "win.delete".to_string()),
        ("KP_Delete", "win.delete".to_string()),
        ("BackSpace", format!("{panel_action_prefix}.parent")),
    ] {
        controller.add_shortcut(gtk::Shortcut::new(
            gtk::ShortcutTrigger::parse_string(trigger),
            Some(gtk::NamedAction::new(&action)),
        ));
    }
    view.add_controller(controller);
}

fn add_action(group: &gio::SimpleActionGroup, name: &str, handler: impl Fn() + 'static) {
    let action = gio::SimpleAction::new(name, None);
    action.connect_activate(move |_, _| handler());
    group.add_action(&action);
}

// MARK: - Local panel

pub struct LocalPanel {
    pub widget: gtk::Box,
    pub model: Rc<LocalPanelModel>,
    pub list: Rc<FileList<LocalFileItem>>,
    icon: gtk::Image,
    path: Rc<PathBar>,
    search: gtk::SearchEntry,
    shown_path: RefCell<PathBuf>,
    status: gtk::Label,
    /// Free bytes on the disk of `shown_path`, once known.
    free: Cell<Option<u64>>,
    this: RefCell<Weak<Self>>,
    menu: gio::Menu,
    /// Rows dropped from the other local panel ("This Computer" on the right); `None` while the
    /// other panel shows a server.
    on_drop_local: RefCell<Option<LocalDropFn>>,
}

pub type LocalDropFn = Rc<dyn Fn(Vec<LocalEntry>)>;

impl LocalPanel {
    /// `title` is "Local" for the left panel and "This Computer" for the right one; `server_button`
    /// adds a button that shows a server in this panel again (right panel only).
    pub fn new(
        model: Rc<LocalPanelModel>,
        hooks: PanelHooks<LocalFileItem>,
        on_drop_download: impl Fn(RemotePayload) -> bool + 'static,
        title: &str,
        server_button: bool,
    ) -> Rc<Self> {
        let widget = panel_box();
        let header = panel_header();
        let (top, icon) = header_row("computer-symbolic", title);
        let path = {
            let model = model.clone();
            PathBar::new(move |text| {
                let expanded = if text == "~" {
                    glib::home_dir()
                } else if let Some(rest) = text.strip_prefix("~/") {
                    glib::home_dir().join(rest)
                } else {
                    PathBuf::from(text)
                };
                model.navigate(&expanded);
            })
        };
        let refresh = icon_button("view-refresh-symbolic", "Refresh");
        top.append(&path.widget);
        top.append(&refresh);
        if server_button {
            let server = icon_button("network-server-symbolic", "Show a server in this panel again (Ctrl+Shift+L)");
            server.set_action_name(Some("win.toggle-right-panel"));
            top.append(&server);
        }
        let search = gtk::SearchEntry::new();
        search.set_placeholder_text(Some("Filter files"));
        header.append(&top);
        header.append(&search);
        widget.append(&header);
        widget.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

        let menu = gio::Menu::new();
        menu.append(Some("Open"), Some("local.open"));
        menu.append(Some("Copy to Remote"), Some("local.copy"));
        menu.append(Some("Move to Remote"), Some("local.move"));
        menu.append(Some("Show in File Manager"), Some("local.reveal"));
        menu.append(Some("Copy Path"), Some("local.copy-path"));
        menu.append(Some("Rename…"), Some("win.rename"));
        menu.append(Some("Permissions…"), Some("win.permissions"));
        menu.append(Some("Send to Servers…"), Some("win.send-many"));
        let create = gio::Menu::new();
        create.append(Some("New Folder…"), Some("win.new-folder"));
        create.append(Some("New File…"), Some("win.new-file"));
        menu.append_section(None, &create);
        let section = gio::Menu::new();
        section.append(Some("Go to Parent"), Some("local.parent"));
        menu.append_section(None, &section);

        let list = FileList::new(
            vec![
                Column {
                    title: "Name",
                    width: None,
                    align_end: false,
                    monospace: false,
                    text: |i: &LocalFileItem| i.name.clone(),
                    icon: Some(|i: &LocalFileItem| {
                        if i.is_parent {
                            "go-up-symbolic"
                        } else if i.is_directory {
                            "folder-symbolic"
                        } else {
                            FileKind::of(&i.name).icon_name()
                        }
                    }),
                    sort: Some(SortKey::Name),
                },
                Column {
                    title: "Size",
                    width: Some(90),
                    align_end: true,
                    monospace: false,
                    text: |i| if i.is_directory { String::new() } else { format_size(i.size) },
                    icon: None,
                    sort: Some(SortKey::Size),
                },
                Column { title: "Modified", width: Some(160), align_end: false, monospace: false,
                         text: |i| format_time(i.modified), icon: None, sort: Some(SortKey::Modified) },
                Column { title: "Kind", width: Some(140), align_end: false, monospace: false,
                         text: |i| i.kind.clone(), icon: None, sort: Some(SortKey::Kind) },
            ],
            &menu,
        );
        widget.append(&list.scrolled);
        let status = status_label();
        widget.append(&status);
        list_shortcuts(&list.view, "local");
        {
            let model = model.clone();
            list.connect_sort_changed(move |order| model.set_sort(order));
        }

        let panel = Rc::new(Self {
            widget,
            model,
            list,
            icon,
            path,
            search,
            shown_path: RefCell::new(PathBuf::new()),
            status,
            free: Cell::new(None),
            this: RefCell::new(Weak::new()),
            menu: menu.clone(),
            on_drop_local: RefCell::new(None),
        });
        *panel.this.borrow_mut() = Rc::downgrade(&panel);
        panel.path.set_after_edit(&panel.list.view);
        let hooks = Rc::new(hooks);
        let activate: Rc<dyn Fn()> = {
            let hooks = hooks.clone();
            Rc::new(move || (hooks.activate)())
        };
        track_activation(&panel.widget, activate.clone());

        {
            let model = panel.model.clone();
            refresh.connect_clicked(move |_| {
                model.reload();
            });
        }
        {
            let model = panel.model.clone();
            panel.search.connect_search_changed(move |entry| {
                *model.query.borrow_mut() = entry.text().to_string();
                model.notify();
            });
        }
        {
            let (model, activate) = (panel.model.clone(), activate.clone());
            let weak = Rc::downgrade(&panel);
            panel.list.connect_selection_changed(move |ids| {
                *model.selection.borrow_mut() = ids;
                activate();
                if let Some(panel) = weak.upgrade() {
                    panel.update_status();
                }
            });
        }
        {
            let (model, activate) = (panel.model.clone(), activate.clone());
            panel.list.connect_activate(move |item| {
                activate();
                open_local(&model, &item);
            });
        }
        {
            let model = panel.model.clone();
            panel.list.set_drag_token(move |item| {
                // Dragging a row that's part of a multi-selection carries the whole selection.
                let selected = model.selected_items();
                let source = if selected.len() > 1 && selected.iter().any(|s| s.id() == item.id()) {
                    selected
                } else {
                    vec![item.clone()]
                };
                Some(drag::start_local(
                    source
                        .into_iter()
                        .map(|i| LocalEntry { path: i.path.to_string_lossy().into_owned(), is_directory: i.is_directory })
                        .collect(),
                ))
            });
        }
        {
            let moved = |item: &LocalFileItem, token: &str| -> Vec<String> {
                let Some(entries) = drag::local_payload(token).filter(|_| item.is_directory) else { return Vec::new() };
                let paths: Vec<String> = entries.into_iter().map(|e| e.path).collect();
                drag::moves_into(&paths, &item.path.to_string_lossy())
            };
            let hooks = hooks.clone();
            panel.list.set_row_drop(
                move |item, token| !moved(item, token).is_empty(),
                move |item, token| (hooks.move_into)(moved(item, token), item.path.to_string_lossy().into_owned()),
            );
        }
        {
            let weak = Rc::downgrade(&panel);
            drop_target(&panel.widget, &panel.list, &[DragToken::static_type()], move |value| {
                let Ok(token) = value.get::<DragToken>() else { return false };
                if let Some(entries) = drag::local_payload(&token.0) {
                    let Some(panel) = weak.upgrade() else { return false };
                    let Some(handler) = panel.on_drop_local.borrow().clone() else { return false };
                    // Rows dropped back onto their own folder stay where they are.
                    let folder = panel.model.current();
                    let entries: Vec<LocalEntry> = entries
                        .into_iter()
                        .filter(|e| std::path::Path::new(&e.path).parent() != Some(folder.as_path()))
                        .collect();
                    if entries.is_empty() {
                        return false;
                    }
                    handler(entries);
                    return true;
                }
                drag::remote_payload(&token.0).map(&on_drop_download).unwrap_or(false)
            });
        }

        let group = gio::SimpleActionGroup::new();
        {
            let model = panel.model.clone();
            add_action(&group, "open", move || {
                if let Some(item) = model.selected_items().into_iter().next() {
                    open_local(&model, &item);
                }
            });
        }
        for (name, is_move) in [("copy", false), ("move", true)] {
            let (model, hooks) = (panel.model.clone(), hooks.clone());
            add_action(&group, name, move || {
                let items = model.selected_items();
                if !items.is_empty() {
                    (hooks.transfer)(items, is_move);
                }
            });
        }
        {
            let model = panel.model.clone();
            add_action(&group, "reveal", move || {
                if let Some(item) = model.selected_items().into_iter().next() {
                    launchers::reveal_in_file_manager(&item.path);
                }
            });
        }
        {
            let (model, widget) = (panel.model.clone(), panel.widget.clone());
            add_action(&group, "copy-path", move || {
                if let Some(item) = model.selected_items().into_iter().next() {
                    widget.clipboard().set_text(&item.path.to_string_lossy());
                }
            });
        }
        {
            let model = panel.model.clone();
            add_action(&group, "parent", move || model.go_parent());
        }
        panel.widget.insert_action_group("local", Some(&group));

        {
            let weak = Rc::downgrade(&panel);
            panel.model.connect_changed(move || {
                if let Some(panel) = weak.upgrade() {
                    panel.refresh();
                }
            });
        }
        panel.refresh();
        panel
    }

    pub fn refresh(&self) {
        let current = self.model.current();
        if *self.shown_path.borrow() != current {
            self.path.set_path(&current.to_string_lossy());
            *self.shown_path.borrow_mut() = current.clone();
            self.free.set(None);
            self.load_free_space(current);
        }
        let query = self.model.query.borrow().clone();
        if self.search.text() != query {
            self.search.set_text(&query);
        }
        let selection: HashSet<String> = self.model.selection.borrow().clone();
        self.list.set_items(self.model.visible_items(), &selection);
        self.update_status();
    }

    fn update_status(&self) {
        let total = self.model.visible_items().iter().filter(|i| !i.is_parent).count();
        let selected = self.model.selected_items();
        let (count, bytes) = selection_totals(selected.iter().filter(|i| !i.is_parent).map(|i| (i.is_directory, i.size)));
        self.status.set_text(&panel_status::summary(total, count, bytes, self.free.get(), |b| glib::format_size(b).to_string()));
    }

    /// Asks the file system (without blocking) how much room the folder's disk has left.
    fn load_free_space(&self, folder: PathBuf) {
        let weak = self.this.borrow().clone();
        glib::spawn_future_local(async move {
            let info = gio::File::for_path(&folder)
                .query_filesystem_info_future(gio::FILE_ATTRIBUTE_FILESYSTEM_FREE, glib::Priority::DEFAULT_IDLE)
                .await;
            let Some(panel) = weak.upgrade() else { return };
            if *panel.shown_path.borrow() != folder {
                return;
            }
            let free = info.ok().filter(|i| i.has_attribute(gio::FILE_ATTRIBUTE_FILESYSTEM_FREE))
                .map(|i| i.attribute_uint64(gio::FILE_ATTRIBUTE_FILESYSTEM_FREE));
            panel.free.set(free);
            panel.update_status();
        });
    }

    pub fn set_active(&self, active: bool) {
        set_active_style(&self.widget, &self.icon, active);
    }

    pub fn focus_list(&self) {
        self.list.view.grab_focus();
    }

    /// Ctrl+L: type a path instead of clicking.
    pub fn edit_path(&self) {
        self.path.edit();
    }

    /// The other panel is local too ("This Computer" on the right): Copy and Move go to it, and
    /// rows dragged from it are copied here through `on_drop`.
    pub fn set_other_local(&self, on_drop: Option<LocalDropFn>) {
        let (copy, moving) = if on_drop.is_some() {
            ("Copy to Other Panel", "Move to Other Panel")
        } else {
            ("Copy to Remote", "Move to Remote")
        };
        self.menu.remove(1);
        self.menu.insert(1, Some(copy), Some("local.copy"));
        self.menu.remove(2);
        self.menu.insert(2, Some(moving), Some("local.move"));
        *self.on_drop_local.borrow_mut() = on_drop;
    }
}

fn open_local(model: &LocalPanelModel, item: &LocalFileItem) {
    if item.is_parent {
        model.go_parent();
    } else if item.is_directory {
        model.navigate(&item.path);
    } else if let Err(error) = launchers::open_with_default_app(&item.path) {
        *model.error.borrow_mut() = Some(format!("Cannot open {}: {error}", item.name));
        model.notify();
    }
}

fn set_active_style(widget: &gtk::Box, icon: &gtk::Image, active: bool) {
    if active {
        widget.add_css_class("active");
        icon.add_css_class("accent");
    } else {
        widget.remove_css_class("active");
        icon.remove_css_class("accent");
    }
}

// MARK: - Remote panel

pub struct RemotePanel {
    pub widget: gtk::Box,
    pub model: Rc<RemotePanelModel>,
    pub list: Rc<FileList<RemoteFileItem>>,
    icon: gtk::Image,
    path: Rc<PathBar>,
    subtitle: gtk::Label,
    spinner: gtk::Spinner,
    refresh: gtk::Button,
    search: gtk::SearchEntry,
    stack: gtk::Stack,
    placeholder_icon: gtk::Image,
    placeholder_title: gtk::Label,
    placeholder_message: gtk::Label,
    placeholder_button: gtk::Button,
    local_button: gtk::Button,
    explain_button: gtk::Button,
    on_explain: RefCell<Option<super::ExplainHandler>>,
    shown_path: RefCell<String>,
    status: gtk::Label,
    connection: gtk::Label,
    status_bar: gtk::Box,
    /// Free bytes and the command's round trip, for the connection and folder in `measured`.
    free: Cell<Option<u64>>,
    round_trip: Cell<Option<u64>>,
    measured: RefCell<Option<(u64, String)>>,
    this: RefCell<Weak<Self>>,
    results_bar: gtk::Box,
    results_label: gtk::Label,
}

impl RemotePanel {
    pub fn new(
        model: Rc<RemotePanelModel>,
        window_id: u64,
        hooks: PanelHooks<RemoteFileItem>,
        on_open_site_manager: impl Fn() + 'static,
        on_drop_upload: impl Fn(Vec<LocalEntry>) + 'static,
    ) -> Rc<Self> {
        let widget = panel_box();
        let header = panel_header();
        let (top, icon) = header_row("network-offline-symbolic", "Remote");
        let path = {
            let model = model.clone();
            PathBar::new(move |text| {
                if !model.is_connected() {
                    return;
                }
                let (model, text) = (model.clone(), text.to_string());
                glib::spawn_future_local(async move { model.navigate(&text).await });
            })
        };
        let subtitle = gtk::Label::new(None);
        subtitle.add_css_class("dim-label");
        subtitle.set_hexpand(true);
        subtitle.set_xalign(0.0);
        let spinner = gtk::Spinner::new();
        let refresh = icon_button("view-refresh-symbolic", "Refresh");
        top.append(&path.widget);
        top.append(&subtitle);
        top.append(&spinner);
        top.append(&refresh);
        let search = gtk::SearchEntry::new();
        search.set_placeholder_text(Some("Filter files"));
        header.append(&top);
        header.append(&search);
        // Shown instead of the folder name while smart search results fill the list.
        let results_bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let results_icon = gtk::Image::from_icon_name("system-search-symbolic");
        let results_label = gtk::Label::new(None);
        results_label.set_xalign(0.0);
        results_label.set_hexpand(true);
        results_label.set_wrap(true);
        results_label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        let results_back = gtk::Button::with_label("Back to Folder");
        results_back.add_css_class("flat");
        results_bar.append(&results_icon);
        results_bar.append(&results_label);
        results_bar.append(&results_back);
        results_bar.set_visible(false);
        header.append(&results_bar);
        widget.append(&header);
        widget.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        {
            let model = model.clone();
            results_back.connect_clicked(move |_| model.clear_search());
        }

        let menu = gio::Menu::new();
        menu.append(Some("Open"), Some("remote.open"));
        menu.append(Some("Copy to Local"), Some("remote.copy"));
        menu.append(Some("Move to Local"), Some("remote.move"));
        menu.append(Some("Copy Path"), Some("remote.copy-path"));
        menu.append(Some("Rename…"), Some("win.rename"));
        menu.append(Some("Permissions…"), Some("win.permissions"));
        menu.append(Some("Versions…"), Some("win.versions"));
        menu.append(Some("Copy to Another Server…"), Some("win.relay"));
        let create = gio::Menu::new();
        create.append(Some("New Folder…"), Some("win.new-folder"));
        create.append(Some("New File…"), Some("win.new-file"));
        menu.append_section(None, &create);
        let section = gio::Menu::new();
        section.append(Some("Go to Parent"), Some("remote.parent"));
        menu.append_section(None, &section);

        let list = FileList::new(
            vec![
                Column {
                    title: "Name",
                    width: None,
                    align_end: false,
                    monospace: false,
                    text: |i: &RemoteFileItem| i.name.clone(),
                    icon: Some(|i: &RemoteFileItem| {
                        if i.is_parent {
                            "go-up-symbolic"
                        } else if i.is_symlink {
                            "emblem-symbolic-link"
                        } else if i.is_directory {
                            "folder-remote-symbolic"
                        } else {
                            FileKind::of(&i.name).icon_name()
                        }
                    }),
                    sort: Some(SortKey::Name),
                },
                Column {
                    title: "Size",
                    width: Some(90),
                    align_end: true,
                    monospace: false,
                    text: |i| if i.is_directory { String::new() } else { format_size(i.size) },
                    icon: None,
                    sort: Some(SortKey::Size),
                },
                Column { title: "Modified", width: Some(110), align_end: false, monospace: false,
                         text: |i| i.modified_raw.clone(), icon: None, sort: Some(SortKey::Modified) },
                Column { title: "Permissions", width: Some(100), align_end: false, monospace: true,
                         text: |i| i.permissions.clone(), icon: None, sort: Some(SortKey::Kind) },
            ],
            &menu,
        );
        list_shortcuts(&list.view, "remote");
        {
            let model = model.clone();
            list.connect_sort_changed(move |order| model.set_sort(order));
        }

        let placeholder = gtk::Box::new(gtk::Orientation::Vertical, 12);
        placeholder.set_valign(gtk::Align::Center);
        placeholder.set_halign(gtk::Align::Center);
        placeholder.set_margin_start(24);
        placeholder.set_margin_end(24);
        let placeholder_icon = gtk::Image::new();
        placeholder_icon.set_pixel_size(48);
        placeholder_icon.add_css_class("dim-label");
        let placeholder_title = gtk::Label::new(None);
        placeholder_title.add_css_class("title-3");
        let placeholder_message = gtk::Label::new(None);
        placeholder_message.add_css_class("dim-label");
        placeholder_message.set_wrap(true);
        placeholder_message.set_justify(gtk::Justification::Center);
        placeholder_message.set_max_width_chars(50);
        let placeholder_button = gtk::Button::with_label("Site Manager…");
        placeholder_button.add_css_class("pill");
        placeholder_button.add_css_class("suggested-action");
        placeholder_button.set_halign(gtk::Align::Center);
        placeholder.append(&placeholder_icon);
        placeholder.append(&placeholder_title);
        placeholder.append(&placeholder_message);
        let explain_button = gtk::Button::with_label("Explain");
        explain_button.add_css_class("pill");
        explain_button.set_tooltip_text(Some("What went wrong and how to fix it"));
        let local_button = gtk::Button::with_label("This Computer");
        local_button.add_css_class("pill");
        local_button.set_tooltip_text(Some(
            "Show a folder of this computer in this panel, to copy between two local folders (Ctrl+Shift+L)",
        ));
        local_button.set_action_name(Some("win.toggle-right-panel"));
        let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        buttons.set_halign(gtk::Align::Center);
        buttons.append(&placeholder_button);
        buttons.append(&local_button);
        buttons.append(&explain_button);
        placeholder.append(&buttons);
        placeholder_button.connect_clicked(move |_| on_open_site_manager());

        let stack = gtk::Stack::new();
        stack.set_vexpand(true);
        stack.add_named(&placeholder, Some("placeholder"));
        stack.add_named(&list.scrolled, Some("list"));
        widget.append(&stack);
        let status_bar = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        status_bar.add_css_class("stscp-status");
        let status = gtk::Label::new(None);
        status.set_xalign(0.0);
        status.set_hexpand(true);
        status.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let connection = gtk::Label::new(None);
        connection.set_xalign(1.0);
        connection.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        connection.set_tooltip_text(Some("The server and how long the last status check took over the connection"));
        status_bar.append(&status);
        status_bar.append(&connection);
        widget.append(&status_bar);

        let panel = Rc::new(Self {
            widget,
            model,
            list,
            icon,
            path,
            subtitle,
            spinner,
            refresh,
            search,
            stack,
            placeholder_icon,
            placeholder_title,
            placeholder_message,
            placeholder_button,
            local_button,
            explain_button,
            on_explain: RefCell::new(None),
            shown_path: RefCell::new(String::new()),
            status,
            connection,
            status_bar,
            free: Cell::new(None),
            round_trip: Cell::new(None),
            measured: RefCell::new(None),
            this: RefCell::new(Weak::new()),
            results_bar,
            results_label,
        });
        *panel.this.borrow_mut() = Rc::downgrade(&panel);
        panel.path.set_after_edit(&panel.list.view);
        let hooks = Rc::new(hooks);
        let activate: Rc<dyn Fn()> = {
            let hooks = hooks.clone();
            Rc::new(move || (hooks.activate)())
        };
        track_activation(&panel.widget, activate.clone());

        {
            let weak = Rc::downgrade(&panel);
            panel.explain_button.connect_clicked(move |_| {
                let Some(panel) = weak.upgrade() else { return };
                let handler = panel.on_explain.borrow().clone();
                let state = panel.model.state.borrow().clone();
                if let (Some(handler), ConnectionState::Failed(message)) = (handler, state) {
                    handler(message);
                }
            });
        }
        {
            let model = panel.model.clone();
            panel.refresh.connect_clicked(move |_| {
                let model = model.clone();
                glib::spawn_future_local(async move {
                    model.refresh().await;
                });
            });
        }
        {
            let model = panel.model.clone();
            panel.search.connect_search_changed(move |entry| {
                *model.query.borrow_mut() = entry.text().to_string();
                model.notify();
            });
        }
        {
            let (model, activate) = (panel.model.clone(), activate.clone());
            let weak = Rc::downgrade(&panel);
            panel.list.connect_selection_changed(move |ids| {
                *model.selection.borrow_mut() = ids;
                activate();
                if let Some(panel) = weak.upgrade() {
                    panel.update_status();
                }
            });
        }
        {
            let (model, activate) = (panel.model.clone(), activate.clone());
            panel.list.connect_activate(move |item| {
                activate();
                let model = model.clone();
                glib::spawn_future_local(async move { model.open(&item).await });
            });
        }
        {
            let model = panel.model.clone();
            panel.list.set_drag_token(move |item| {
                let selected = model.selected_items();
                let source = if selected.len() > 1 && selected.iter().any(|s| s.id() == item.id()) {
                    selected
                } else {
                    vec![item.clone()]
                };
                Some(drag::start_remote(RemotePayload {
                    entries: source
                        .into_iter()
                        .map(|i| RemoteEntry { path: i.path, is_directory: i.is_directory, size: i.size })
                        .collect(),
                    connection_token: model.connection_token(),
                    window_id,
                }))
            });
        }
        {
            let model = panel.model.clone();
            let moved = move |item: &RemoteFileItem, token: &str| -> Vec<String> {
                // While search results are shown, ".." is the way back, not a folder to move into.
                if !item.is_directory || (item.is_parent && model.is_showing_search()) {
                    return Vec::new();
                }
                let payload = drag::remote_payload(token)
                    .filter(|p| p.window_id == window_id && p.connection_token == model.connection_token());
                let Some(payload) = payload.filter(|_| model.is_connected()) else { return Vec::new() };
                let paths: Vec<String> = payload.entries.into_iter().map(|e| e.path).collect();
                drag::moves_into(&paths, &item.path)
            };
            let (accepts, hooks) = (moved.clone(), hooks.clone());
            panel.list.set_row_drop(
                move |item, token| !accepts(item, token).is_empty(),
                move |item, token| (hooks.move_into)(moved(item, token), item.path.clone()),
            );
        }
        {
            let model = panel.model.clone();
            drop_target(&panel.widget, &panel.list, &[DragToken::static_type(), gdk::FileList::static_type()], move |value| {
                if !model.is_connected() {
                    return false;
                }
                if let Ok(token) = value.get::<DragToken>() {
                    return match drag::local_payload(&token.0) {
                        Some(entries) => {
                            on_drop_upload(entries);
                            true
                        }
                        None => false,
                    };
                }
                // Drags from outside the app, e.g. straight from the file manager.
                let Ok(files) = value.get::<gdk::FileList>() else { return false };
                let entries: Vec<LocalEntry> = files
                    .files()
                    .into_iter()
                    .filter_map(|f| f.path())
                    .map(|p| LocalEntry { is_directory: p.is_dir(), path: p.to_string_lossy().into_owned() })
                    .collect();
                if entries.is_empty() {
                    return false;
                }
                on_drop_upload(entries);
                true
            });
        }

        let group = gio::SimpleActionGroup::new();
        {
            let model = panel.model.clone();
            add_action(&group, "open", move || {
                if let Some(item) = model.selected_items().into_iter().next() {
                    let model = model.clone();
                    glib::spawn_future_local(async move { model.open(&item).await });
                }
            });
        }
        for (name, is_move) in [("copy", false), ("move", true)] {
            let (model, hooks) = (panel.model.clone(), hooks.clone());
            add_action(&group, name, move || {
                let items = model.selected_items();
                if !items.is_empty() {
                    (hooks.transfer)(items, is_move);
                }
            });
        }
        {
            let (model, widget) = (panel.model.clone(), panel.widget.clone());
            add_action(&group, "copy-path", move || {
                if let Some(item) = model.selected_items().into_iter().next() {
                    widget.clipboard().set_text(&item.path);
                }
            });
        }
        {
            let model = panel.model.clone();
            add_action(&group, "parent", move || {
                let model = model.clone();
                glib::spawn_future_local(async move { model.go_parent().await });
            });
        }
        panel.widget.insert_action_group("remote", Some(&group));

        {
            let weak = Rc::downgrade(&panel);
            panel.model.connect_changed(move || {
                if let Some(panel) = weak.upgrade() {
                    panel.refresh();
                }
            });
        }
        panel.refresh();
        panel
    }

    pub fn refresh(&self) {
        let state = self.model.state.borrow().clone();
        let connected = state == ConnectionState::Connected;
        let profile = self.model.profile.borrow().clone();
        self.icon.set_icon_name(Some(if connected { "network-server-symbolic" } else { "network-offline-symbolic" }));
        if connected {
            self.icon.add_css_class("success");
        } else {
            self.icon.remove_css_class("success");
        }
        self.path.widget.set_visible(connected);
        self.search.set_visible(connected);
        self.refresh.set_visible(connected);
        self.subtitle.set_visible(!connected);
        self.subtitle.set_text(&profile.as_ref().map(|p| p.subtitle()).unwrap_or_default());
        if self.model.busy.get() {
            self.spinner.start();
            self.spinner.set_visible(true);
        } else {
            self.spinner.stop();
            self.spinner.set_visible(false);
        }

        let (icon, title, message, button) = match &state {
            ConnectionState::Disconnected => (
                "network-offline-symbolic",
                "Not connected",
                "Open the Site Manager to connect to an SFTP server, or show a second folder of this computer here."
                    .to_string(),
                true,
            ),
            ConnectionState::Connecting => (
                "network-transmit-receive-symbolic",
                "Connecting…",
                profile.map(|p| p.subtitle()).unwrap_or_default(),
                false,
            ),
            ConnectionState::Failed(message) => ("dialog-warning-symbolic", "Connection failed", message.clone(), true),
            ConnectionState::Connected => ("", "", String::new(), false),
        };
        if connected {
            self.stack.set_visible_child_name("list");
        } else {
            self.placeholder_icon.set_icon_name(Some(icon));
            self.placeholder_title.set_text(title);
            self.placeholder_message.set_text(&message);
            self.placeholder_message.set_visible(!message.is_empty());
            self.placeholder_button.set_visible(button);
            self.local_button.set_visible(matches!(state, ConnectionState::Disconnected));
            self.explain_button.set_visible(matches!(state, ConnectionState::Failed(_)));
            self.stack.set_visible_child_name("placeholder");
        }

        let current = self.model.current_path();
        if *self.shown_path.borrow() != current {
            self.path.set_path(&current);
            *self.shown_path.borrow_mut() = current;
        }
        let query = self.model.query.borrow().clone();
        if self.search.text() != query {
            self.search.set_text(&query);
        }
        let results = self.model.search.borrow().as_ref().map(|s| {
            let count = match (s.items.len(), s.truncated) {
                (n, true) => format!("first {n} matches"),
                (1, false) => "1 match".to_string(),
                (n, false) => format!("{n} matches"),
            };
            format!("{} — {count} in {}", s.title, s.root)
        });
        self.results_bar.set_visible(connected && results.is_some());
        self.results_label.set_text(&results.unwrap_or_default());
        let selection: HashSet<String> = self.model.selection.borrow().clone();
        self.list.set_items(self.model.visible_items(), &selection);

        self.status_bar.set_visible(connected);
        if connected {
            let key = (self.model.connection_token(), self.model.current_path());
            if self.measured.borrow().as_ref() != Some(&key) {
                *self.measured.borrow_mut() = Some(key.clone());
                self.free.set(None);
                self.load_free_space(key);
            }
        } else {
            *self.measured.borrow_mut() = None;
            self.round_trip.set(None);
        }
        self.update_status();
    }

    fn update_status(&self) {
        let total = self.model.visible_items().iter().filter(|i| !i.is_parent).count();
        let selected = self.model.selected_items();
        let (count, bytes) = selection_totals(selected.iter().filter(|i| !i.is_parent).map(|i| (i.is_directory, i.size)));
        // Search results span many folders and disks, so no free space there.
        let free = if self.model.is_showing_search() { None } else { self.free.get() };
        self.status.set_text(&panel_status::summary(total, count, bytes, free, |b| glib::format_size(b).to_string()));
        let site = self.model.profile.borrow().as_ref().map(|p| p.subtitle()).unwrap_or_default();
        self.connection.set_text(&panel_status::connection(&site, self.round_trip.get()));
    }

    /// Runs `df` for the folder on the server; its answer and the time it took fill the status.
    fn load_free_space(&self, key: (u64, String)) {
        let weak = self.this.borrow().clone();
        let session = self.model.session();
        glib::spawn_future_local(async move {
            let path = key.1.clone();
            let answer = crate::background::blocking(move || session.free_space(&path)).await;
            let Some(panel) = weak.upgrade() else { return };
            if panel.measured.borrow().as_ref() != Some(&key) {
                return;
            }
            if let Ok((free, took)) = answer {
                panel.free.set(free);
                panel.round_trip.set(Some(took.as_millis().min(u64::MAX as u128) as u64));
            }
            panel.update_status();
        });
    }

    pub fn set_active(&self, active: bool) {
        set_active_style(&self.widget, &self.icon, active);
    }

    pub fn focus_list(&self) {
        self.list.view.grab_focus();
    }

    /// Ctrl+L: type a path instead of clicking.
    pub fn edit_path(&self) {
        self.path.edit();
    }

    /// Called with the message when "Explain" is pressed on a failed connection.
    pub fn set_explain_handler(&self, handler: impl Fn(String) + 'static) {
        *self.on_explain.borrow_mut() = Some(Rc::new(handler));
    }
}
