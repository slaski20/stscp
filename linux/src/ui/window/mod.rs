// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

//! The main window: toolbar, both panels, transfer list and function-key bar (port of
//! `CommanderView.swift`). All commands go through `CommanderWindow::perform`.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use gtk::prelude::*;
use gtk::{gio, glib};

use crate::llm::Feature;
use crate::site::{session_passwords, AiPolicy, AuthMethod, SiteProfile};
use crate::ai_exclusions::AiExclusions;
use crate::background::blocking;
use crate::claude;
use crate::command_agent::{self, ActionKind, AgentContext, LiveWorkspace, PlanItem, RemoteContext};
use crate::drag::{LocalEntry, RemoteEntry, RemotePayload};
use crate::error_help::{self, ErrorReport};
use crate::journal;
use crate::last_folders::{Folders, LastFolders};
use crate::launchers;
use crate::local_model::LocalPanelModel;
use crate::remote_model::{RemoteFileItem, RemotePanelModel};
use crate::remote_path;
use crate::settings::Settings;
use crate::site::SiteStore;
use crate::ssh::{ItemKind, SshSession};
use crate::batch_rename;
use crate::remote_edit::EditedFile;
use crate::transfer_queue::{trash_with_gio, TransferQueue, TransferState, TransferTask};
use crate::ui::dialogs::{self, ButtonStyle};
use crate::ui::panels::{LocalPanel, PanelHooks, RemotePanel};
use crate::transfer_store::TransferStore;
use crate::ui::transfer_view::TransferView;
use crate::smart_search::SearchContext;
use crate::ui::ai_preview::{self, PreviewFile};
use crate::ui::folder_sync::{SyncRun, SyncTarget};
use crate::ui::quick_view::{QuickView, Target};
use crate::ui::permissions as permissions_dialog;
use crate::ui::{batch_rename as rename_window, command_bar, explain, folder_sync as sync_window, settings_window, site_manager, smart_search};
use crate::util::name_list;

mod assistant;
mod file_tools;
mod resume;
mod secondary;
mod servers;
mod transfers;
use transfers::PanelReloads;

pub use secondary::{show_settings, show_shortcuts};

/// `Local` is the left panel, `Remote` the right one (a server, or this computer in "This
/// Computer" mode).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Side {
    Local,
    Remote,
}

impl Side {
    fn other(self) -> Side {
        match self {
            Side::Local => Side::Remote,
            Side::Remote => Side::Local,
        }
    }
}

/// What a panel shows: a local folder (the left panel, or the right one in "This Computer"
/// mode) or the server.
enum PanelKind {
    Local(Rc<LocalPanel>),
    Server,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    /// Transfers the active panel's selection to the other panel (upload or download).
    Copy,
    /// Like `Copy`, then removes the source once the copy is verified.
    Move,
    Rename,
    Delete,
    NewFolder,
    /// Creates an empty file in the active panel's folder (Shift+F4); never overwrites.
    NewFile,
    Refresh,
    /// Opens a terminal in the active panel's folder: locally, or over SSH for the remote panel.
    OpenTerminal,
    /// Opens the selected file in the editor chosen in Settings (remote files via a temporary copy).
    ViewFile,
    SiteManager,
    Disconnect,
    ToggleHidden,
    FocusLocal,
    FocusRemote,
    /// Asks Claude to plan a request in plain words (Ctrl+K); runs only what the user approves.
    CommandBar,
    /// Turns a description of files into a `find` on the server (Ctrl+Shift+F); runs it once accepted.
    SmartSearch,
    /// Summarizes, explains or compares the selected file with the model (Shift+F3).
    AiPreview,
    /// Reverses the newest change on the server: restores deleted items from the server trash,
    /// renames back, removes a new (still empty) folder, restores permissions (Ctrl+Alt+Z).
    Undo,
    /// Lists the logged changes on the server, newest first.
    OperationLog,
    /// Permanently deletes the server trash (asks first).
    EmptyTrash,
    /// Compares the local and the remote folder and synchronizes them after a preview (Ctrl+Shift+C).
    CompareFolders,
    /// Opens the selected file in the editor; a remote file is uploaded again after every save (F4).
    EditFile,
    /// Shows or hides the quick view panel for text, logs and images (Ctrl+Y).
    QuickView,
    /// Renames the selected items by a template or a regular expression, with a preview (Shift+F2).
    BatchRename,
    /// Changes the permissions (chmod) of the active panel's selection; server changes can be undone.
    ChangePermissions,
    /// Measures a server folder; the model explains it and proposes a cleanup plan.
    ServerSpace,
    /// Finds identical files, empty folders and temporary files; the model proposes a plan.
    Duplicates,
    /// Answers "what happened at that time?" from the server logs of a time window.
    LogWindow,
    /// Summarizes this window's transfers and server changes with built-in tips; the model only on request.
    ActivitySummary,
    /// Lists the saved versions of the selected server file, compares and restores them (Ctrl+Shift+V).
    Versions,
    /// Copies the remote selection straight to another server (Ctrl+Shift+X).
    CopyToServer,
    /// Sends the local selection to several servers after a preview (Ctrl+Shift+U).
    SendToServers,
    /// Shows or hides the F3–F8 button bar.
    ToggleFunctionBar,
    /// Shows this computer in the right panel instead of a server, or a server again (Ctrl+Shift+L).
    ToggleRightPanel,
    /// Turns the active panel's path into a text field (Ctrl+L).
    EditPath,
}

/// The window actions that run an `Action` on the tab in front.
pub const ACTIONS: [(&str, Action); 35] = [
    ("permissions", Action::ChangePermissions),
    ("compare-folders", Action::CompareFolders),
    ("edit", Action::EditFile),
    ("quick-view", Action::QuickView),
    ("batch-rename", Action::BatchRename),
    ("undo", Action::Undo),
    ("operation-log", Action::OperationLog),
    ("activity-summary", Action::ActivitySummary),
    ("empty-trash", Action::EmptyTrash),
    ("command-bar", Action::CommandBar),
    ("smart-search", Action::SmartSearch),
    ("ai-preview", Action::AiPreview),
    ("server-space", Action::ServerSpace),
    ("duplicates", Action::Duplicates),
    ("log-window", Action::LogWindow),
    ("copy", Action::Copy),
    ("move", Action::Move),
    ("rename", Action::Rename),
    ("delete", Action::Delete),
    ("new-folder", Action::NewFolder),
    ("new-file", Action::NewFile),
    ("refresh", Action::Refresh),
    ("terminal", Action::OpenTerminal),
    ("view", Action::ViewFile),
    ("site-manager", Action::SiteManager),
    ("disconnect", Action::Disconnect),
    ("toggle-hidden", Action::ToggleHidden),
    ("focus-local", Action::FocusLocal),
    ("focus-remote", Action::FocusRemote),
    ("versions", Action::Versions),
    ("relay", Action::CopyToServer),
    ("send-many", Action::SendToServers),
    ("toggle-function-bar", Action::ToggleFunctionBar),
    ("toggle-right-panel", Action::ToggleRightPanel),
    ("edit-path", Action::EditPath),
];

/// One upload, download or local copy, with whether its destination already exists.
/// A local copy goes from `source` to `local_path` and has no `remote_path`.
#[derive(Clone, Debug)]
struct PlannedTransfer {
    name: String,
    local_path: PathBuf,
    remote_path: String,
    is_directory: bool,
    remote_size: Option<u64>,
    exists: bool,
    /// Names skipped inside a folder (command bar only).
    exclude: Vec<String>,
    source: Option<PathBuf>,
}

/// A local item to upload to an exact remote path.
struct UploadCandidate {
    local_path: PathBuf,
    is_directory: bool,
    remote_path: String,
    exclude: Vec<String>,
}

/// A remote item to download to an exact local path.
struct DownloadCandidate {
    remote_path: String,
    is_directory: bool,
    size: Option<u64>,
    local_path: PathBuf,
    exclude: Vec<String>,
}

/// Where a plan's transfers go.
#[derive(Clone)]
enum Route {
    Upload(Arc<SshSession>),
    Download(Arc<SshSession>),
    /// Copies between two local panels, into the panel on this side.
    Local(Side),
    /// Moves within the local panel on this side, into one of its folders.
    Within(Side),
}

/// A batch of transfers waiting for overwrite confirmation, bound to the session it was checked
/// against (or, for copies between two local panels, to the panel it copies into).
#[derive(Clone)]
struct TransferPlan {
    route: Route,
    is_move: bool,
    items: Vec<PlannedTransfer>,
    mismatched: Vec<String>,
}

impl TransferPlan {
    fn conflicts(&self) -> Vec<&PlannedTransfer> {
        self.items.iter().filter(|i| i.exists).collect()
    }
}

/// A remote file open in the editor (F4).
struct RemoteEditSession {
    file: EditedFile,
    session: Arc<SshSession>,
    /// The running upload and the content hash it carries.
    upload: Option<(Rc<TransferTask>, u64)>,
    /// Checking the server or waiting for the user's answer.
    busy: bool,
    /// The connection changed: no longer watched (the copy stays until the window closes).
    stopped: bool,
}

/// One tab: a local and a remote panel with their own connection, queue and Undo log.
pub struct CommanderWindow {
    pub window: gtk::ApplicationWindow,
    /// The tab's content.
    pub root: gtk::Box,
    /// The tab's title: local folder ⇄ site.
    pub title_label: gtk::Label,
    function_bar: gtk::Box,
    function_separator: gtk::Separator,
    toolbar_labels: Vec<gtk::Label>,
    /// The tab in front; only it updates the window's actions.
    is_current: Cell<bool>,
    /// Holds this tab for the panel callbacks; emptied when the tab closes, breaking the cycle.
    holder: Rc<RefCell<Option<Rc<Self>>>>,
    host: RefCell<std::rc::Weak<crate::ui::tabs::MainWindow>>,
    /// Extra connections (Copy to Another Server, Send to Servers), closed once the queue is idle.
    temp_sessions: RefCell<Vec<Arc<SshSession>>>,
    id: u64,
    local: Rc<LocalPanel>,
    remote: Rc<RemotePanel>,
    /// The right panel in "This Computer" mode (Ctrl+Shift+L): a second local folder.
    right_local: Rc<LocalPanel>,
    right_is_local: Cell<bool>,
    right_stack: gtk::Stack,
    queue: Rc<TransferQueue>,
    settings: Rc<Settings>,
    sites: Rc<RefCell<SiteStore>>,
    transfer_store: Rc<TransferStore>,
    last_folders: LastFolders,
    /// The connection `follow_connection` has seen.
    known_connection: Cell<u64>,
    /// The saved site whose folders are remembered while connected, and what was written last.
    remembered_site: RefCell<Option<String>>,
    remembered: RefCell<Option<(String, Folders)>>,
    /// Transfers to resume once their server is connected.
    resume_when_connected: RefCell<Vec<Rc<TransferTask>>>,
    active: Cell<Side>,
    hidden: gtk::ToggleButton,
    disconnect: gtk::Button,
    copy_button: gtk::Button,
    move_button: gtk::Button,
    terminal_button: gtk::Button,
    undo_button: gtk::Button,
    quick_view: Rc<QuickView>,
    quick_toggle: gtk::ToggleButton,
    /// Remote files open in the editor (F4), uploaded again when saved.
    edits: RefCell<Vec<Rc<RefCell<RemoteEditSession>>>>,
    edit_polling: Cell<bool>,
    /// Bumped by each finished transfer; the panels reload once the transfers pause.
    reload_generation: Cell<u64>,
    /// Which panels wait for that reload: (local, remote).
    pending_reload: Cell<(bool, bool)>,
    transfers: Rc<TransferView>,
    showing_error: Cell<bool>,
    /// Overwrite questions are asked one plan at a time; later plans wait here.
    asking_overwrite: Cell<bool>,
    /// Panels waiting for one reload after a burst of finished transfers (see `reload_after_transfer`).
    pending_reloads: Cell<PanelReloads>,
    pending_plans: RefCell<VecDeque<TransferPlan>>,
}

fn local_entries(items: Vec<crate::local_model::LocalFileItem>) -> Vec<LocalEntry> {
    items
        .into_iter()
        .map(|i| LocalEntry { path: i.path.to_string_lossy().into_owned(), is_directory: i.is_directory })
        .collect()
}

/// An icon button with a label that Settings > Window can show or hide.
fn toolbar_button(icon: &str, label: &str, tooltip: &str) -> (gtk::Button, gtk::Label) {
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    content.append(&gtk::Image::from_icon_name(icon));
    let text = gtk::Label::new(Some(label));
    content.append(&text);
    let button = gtk::Button::new();
    button.set_child(Some(&content));
    button.set_tooltip_text(Some(tooltip));
    button.add_css_class("flat");
    (button, text)
}

fn function_button(icon: &str, label: &str, action: &str) -> (gtk::Button, gtk::Label) {
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    content.set_halign(gtk::Align::Center);
    content.append(&gtk::Image::from_icon_name(icon));
    let text = gtk::Label::new(Some(label));
    content.append(&text);
    let button = gtk::Button::new();
    button.set_child(Some(&content));
    button.set_hexpand(true);
    button.add_css_class("flat");
    button.set_action_name(Some(action));
    (button, text)
}

fn set_button_label(button: &gtk::Button, text: &str) {
    if let Some(label) = button.child().and_then(|c| c.last_child()).and_downcast::<gtk::Label>() {
        label.set_text(text);
    }
}

fn separator() -> gtk::Separator {
    let separator = gtk::Separator::new(gtk::Orientation::Vertical);
    separator.set_margin_top(4);
    separator.set_margin_bottom(4);
    separator
}

type WindowCallback = Box<dyn Fn(&Rc<CommanderWindow>)>;

impl CommanderWindow {
    /// One tab of `window` (see `tabs::MainWindow`); its `root` goes into the tab.
    pub fn new(
        window: &gtk::ApplicationWindow,
        settings: Rc<Settings>,
        sites: Rc<RefCell<SiteStore>>,
        transfer_store: Rc<TransferStore>,
    ) -> Rc<Self> {
        static NEXT_ID: AtomicU64 = AtomicU64::new(1);
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let window = window.clone();

        let trash: crate::transfer_queue::TrashFn = Rc::new(trash_with_gio);
        let local_model = LocalPanelModel::new(glib::home_dir(), trash.clone());
        let right_local_model = LocalPanelModel::new(glib::home_dir(), trash.clone());
        let remote_model = RemotePanelModel::new(Box::new(SshSession::new));
        let queue = TransferQueue::new(settings.get().parallel_transfers as usize, trash);

        // Toolbar: icons only (labels in Settings > Window); the rest is in the menu and All Commands.
        let toolbar = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        toolbar.add_css_class("stscp-toolbar");
        let mut labels = Vec::new();
        let mut tool = |icon: &str, label: &str, tooltip: &str| {
            let (button, text) = toolbar_button(icon, label, tooltip);
            labels.push(text);
            button
        };
        let up = tool("go-up-symbolic", "Up", "Go to parent folder (local)");
        let home = tool("go-home-symbolic", "Home", "Home folder (local)");
        let desktop = tool("user-desktop-symbolic", "Desktop", "Desktop folder (local)");
        let downloads = tool("folder-download-symbolic", "Downloads", "Downloads folder (local)");
        let sites_button = tool("network-server-symbolic", "Sites", "Site Manager (Ctrl+Shift+S)");
        sites_button.set_action_name(Some("win.site-manager"));
        let disconnect = tool("process-stop-symbolic", "Disconnect", "Disconnect (Ctrl+Shift+D)");
        disconnect.set_action_name(Some("win.disconnect"));
        let undo_button = tool("edit-undo-symbolic", "Undo", "Undo the last change on the server (Ctrl+Alt+Z)");
        undo_button.set_action_name(Some("win.undo"));
        let versions_button = tool("document-open-recent-symbolic", "Versions", "Versions of the selected server file (Ctrl+Shift+V)");
        versions_button.set_action_name(Some("win.versions"));
        let commands = tool("view-list-symbolic", "Commands", "All commands (Ctrl+Shift+P)");
        commands.set_action_name(Some("win.palette"));
        let terminal_tool = tool(
            "utilities-terminal-symbolic",
            "Terminal",
            "Open a terminal in the active panel's folder; SSH shell for the server panel (Ctrl+Shift+T)",
        );
        terminal_tool.set_action_name(Some("win.terminal"));
        let hidden = gtk::ToggleButton::new();
        {
            let content = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            content.append(&gtk::Image::from_icon_name("view-reveal-symbolic"));
            let text = gtk::Label::new(Some("Hidden"));
            content.append(&text);
            labels.push(text);
            hidden.set_child(Some(&content));
        }
        hidden.add_css_class("flat");
        hidden.set_tooltip_text(Some("Show hidden files in active panel (Ctrl+H)"));
        let compare = gtk::Button::from_icon_name("view-dual-symbolic");
        compare.add_css_class("flat");
        compare.set_tooltip_text(Some("Compare & Sync: compare the two folders and synchronize them (Ctrl+Shift+C)"));
        compare.set_action_name(Some("win.compare-folders"));
        let quick_toggle = gtk::ToggleButton::new();
        quick_toggle.set_icon_name("view-paged-symbolic");
        quick_toggle.add_css_class("flat");
        quick_toggle.set_tooltip_text(Some("Show the selected text file, log or image below the panels (Ctrl+Y)"));
        // One button for the assistant instead of three.
        let assistant = gio::Menu::new();
        assistant.append(Some("Command Bar…"), Some("win.command-bar"));
        assistant.append(Some("Smart Search…"), Some("win.smart-search"));
        assistant.append(Some("AI Preview…"), Some("win.ai-preview"));
        let server_tools = gio::Menu::new();
        server_tools.append(Some("What Takes Space on the Server?…"), Some("win.server-space"));
        server_tools.append(Some("Duplicates and Junk…"), Some("win.duplicates"));
        server_tools.append(Some("What Happened Then? (Logs)…"), Some("win.log-window"));
        let privacy = gio::Menu::new();
        privacy.append(Some("Show Next Request Before Sending"), Some("app.ai-preview-next"));
        privacy.append(Some("AI Request Log…"), Some("app.ai-requests"));
        let more = gio::Menu::new();
        more.append_submenu(Some("Server Tools"), &server_tools);
        more.append_submenu(Some("Privacy"), &privacy);
        assistant.append_section(None, &more);
        let ai_button = gtk::MenuButton::new();
        ai_button.set_label("✦ AI");
        ai_button.set_menu_model(Some(&assistant));
        ai_button.add_css_class("flat");
        ai_button.set_tooltip_text(Some("Assistant: command bar, smart search, AI preview and server tools"));
        let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        // Everyday items at the top level, the rest in submenus by what they work on.
        let menu = gio::Menu::new();
        let section = gio::Menu::new();
        section.append(Some("New Tab"), Some("win.new-tab"));
        section.append(Some("New Window"), Some("app.new-window"));
        section.append(Some("All Commands…"), Some("win.palette"));
        menu.append_section(None, &section);
        let files = gio::Menu::new();
        files.append(Some("Compare & Sync Folders…"), Some("win.compare-folders"));
        files.append(Some("Rename Items…"), Some("win.batch-rename"));
        files.append(Some("Permissions…"), Some("win.permissions"));
        let servers = gio::Menu::new();
        servers.append(Some("Copy to Another Server…"), Some("win.relay"));
        servers.append(Some("Send to Servers…"), Some("win.send-many"));
        servers.append(Some("Versions of This File…"), Some("win.versions"));
        servers.append(Some("Operation Log"), Some("win.operation-log"));
        servers.append(Some("Activity Summary…"), Some("win.activity-summary"));
        servers.append(Some("Empty Server Trash…"), Some("win.empty-trash"));
        let view = gio::Menu::new();
        view.append(Some("Right Panel: This Computer or Server"), Some("win.toggle-right-panel"));
        view.append(Some("Function Key Bar"), Some("win.toggle-function-bar"));
        let section = gio::Menu::new();
        section.append_submenu(Some("Files"), &files);
        section.append_submenu(Some("Servers"), &servers);
        section.append_submenu(Some("Window"), &view);
        menu.append_section(None, &section);
        let section = gio::Menu::new();
        section.append(Some("Settings"), Some("app.settings"));
        section.append(Some("Keyboard Shortcuts"), Some("win.shortcuts"));
        section.append(Some("About stscp"), Some("app.about"));
        section.append(Some("Quit"), Some("app.quit"));
        menu.append_section(None, &section);
        let menu_button = gtk::MenuButton::new();
        menu_button.set_icon_name("open-menu-symbolic");
        menu_button.set_menu_model(Some(&menu));
        menu_button.add_css_class("flat");
        for widget in [up.upcast_ref::<gtk::Widget>(), home.upcast_ref(), desktop.upcast_ref(), downloads.upcast_ref()] {
            toolbar.append(widget);
        }
        toolbar.append(&separator());
        toolbar.append(&sites_button);
        toolbar.append(&disconnect);
        toolbar.append(&separator());
        toolbar.append(&undo_button);
        toolbar.append(&versions_button);
        toolbar.append(&separator());
        toolbar.append(&compare);
        toolbar.append(&hidden);
        toolbar.append(&quick_toggle);
        toolbar.append(&separator());
        toolbar.append(&terminal_tool);
        toolbar.append(&spacer);
        toolbar.append(&ai_button);
        toolbar.append(&commands);
        toolbar.append(&menu_button);
        let show_labels = settings.get().toolbar_labels;
        for label in &labels {
            label.set_visible(show_labels);
        }

        // Function bar
        let function_bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        function_bar.add_css_class("stscp-function-bar");
        let (view_button, _) = function_button("document-open-symbolic", "F3 View", "win.view");
        let (edit_button, _) = function_button("accessories-text-editor-symbolic", "F4 Edit", "win.edit");
        let (copy_button, _) = function_button("edit-copy-symbolic", "F5 Copy →", "win.copy");
        let (move_button, _) = function_button("go-next-symbolic", "F6 Move →", "win.move");
        let (folder_button, _) = function_button("folder-new-symbolic", "F7 New Folder", "win.new-folder");
        let (rename_button, _) = function_button("document-edit-symbolic", "F2 Rename", "win.rename");
        let (delete_button, _) = function_button("user-trash-symbolic", "F8 Delete", "win.delete");
        let (refresh_button, _) = function_button("view-refresh-symbolic", "Refresh", "win.refresh");
        let (terminal_button, _) = function_button("utilities-terminal-symbolic", "Terminal", "win.terminal");
        for button in [&view_button, &edit_button, &copy_button, &move_button, &folder_button, &rename_button, &delete_button,
                       &refresh_button, &terminal_button] {
            function_bar.append(button);
        }

        // Placeholders until the panels exist; they need callbacks into `Self`.
        let this: Rc<RefCell<Option<Rc<Self>>>> = Rc::new(RefCell::new(None));
        let with = {
            let this = this.clone();
            move |f: WindowCallback| {
                let this = this.clone();
                move || {
                    if let Some(window) = this.borrow().as_ref() {
                        f(window);
                    }
                }
            }
        };

        let local = LocalPanel::new(
            local_model.clone(),
            PanelHooks {
                activate: Box::new(with(Box::new(|w| w.set_active(Side::Local)))),
                transfer: {
                    let this = this.clone();
                    Box::new(move |items, is_move| {
                        if let Some(w) = this.borrow().as_ref() {
                            let entries = local_entries(items);
                            if w.right_is_local.get() {
                                w.copy_local_entries(entries, Side::Remote, is_move);
                            } else {
                                w.upload_entries(entries, is_move);
                            }
                        }
                    })
                },
                move_into: {
                    let this = this.clone();
                    Box::new(move |paths, folder| {
                        if let Some(w) = this.borrow().as_ref() {
                            w.move_within(paths, folder, Side::Local);
                        }
                    })
                },
            },
            {
                let this = this.clone();
                move |payload: RemotePayload| {
                    let Some(w) = this.borrow().clone() else { return false };
                    // Remote paths are only meaningful for the connection they were dragged from.
                    if payload.window_id != w.id
                        || !w.remote.model.is_connected()
                        || payload.connection_token != w.remote.model.connection_token()
                    {
                        return false;
                    }
                    w.download_entries(payload.entries, false);
                    true
                }
            },
            "Local",
            false,
        );
        let right_local = LocalPanel::new(
            right_local_model.clone(),
            PanelHooks {
                activate: Box::new(with(Box::new(|w| w.set_active(Side::Remote)))),
                transfer: {
                    let this = this.clone();
                    Box::new(move |items, is_move| {
                        if let Some(w) = this.borrow().as_ref() {
                            w.copy_local_entries(local_entries(items), Side::Local, is_move);
                        }
                    })
                },
                move_into: {
                    let this = this.clone();
                    Box::new(move |paths, folder| {
                        if let Some(w) = this.borrow().as_ref() {
                            w.move_within(paths, folder, Side::Remote);
                        }
                    })
                },
            },
            |_| false,
            "This Computer",
            true,
        );
        {
            let this = this.clone();
            right_local.set_other_local(Some(Rc::new(move |entries| {
                if let Some(w) = this.borrow().as_ref() {
                    w.copy_local_entries(entries, Side::Remote, false);
                }
            })));
        }
        let remote = RemotePanel::new(
            remote_model.clone(),
            id,
            PanelHooks {
                activate: Box::new(with(Box::new(|w| w.set_active(Side::Remote)))),
                transfer: {
                    let this = this.clone();
                    Box::new(move |items, is_move| {
                        if let Some(w) = this.borrow().as_ref() {
                            w.download_entries(
                                items
                                    .into_iter()
                                    .map(|i| RemoteEntry { path: i.path, is_directory: i.is_directory, size: i.size })
                                    .collect(),
                                is_move,
                            );
                        }
                    })
                },
                move_into: {
                    let this = this.clone();
                    Box::new(move |paths, folder| {
                        if let Some(w) = this.borrow().as_ref() {
                            let model = w.remote.model.clone();
                            glib::spawn_future_local(async move { model.move_into(paths, folder).await });
                        }
                    })
                },
            },
            with(Box::new(|w| w.perform(Action::SiteManager))),
            {
                let this = this.clone();
                move |entries| {
                    if let Some(w) = this.borrow().as_ref() {
                        w.upload_entries(entries, false);
                    }
                }
            },
        );
        let transfers = TransferView::new(queue.clone());

        let right_stack = gtk::Stack::new();
        right_stack.add_named(&remote.widget, Some("remote"));
        right_stack.add_named(&right_local.widget, Some("local"));
        right_stack.set_visible_child_name("remote");
        let paned = gtk::Paned::new(gtk::Orientation::Horizontal);
        paned.set_start_child(Some(&local.widget));
        paned.set_end_child(Some(&right_stack));
        paned.set_resize_start_child(true);
        paned.set_resize_end_child(true);
        paned.set_shrink_start_child(false);
        paned.set_shrink_end_child(false);
        paned.set_vexpand(true);
        paned.set_position(590);
        let quick_view = QuickView::new();
        quick_view.widget.set_visible(false);
        let split = gtk::Paned::new(gtk::Orientation::Vertical);
        split.set_start_child(Some(&paned));
        split.set_end_child(Some(&quick_view.widget));
        split.set_resize_end_child(false);
        split.set_shrink_end_child(false);
        split.set_vexpand(true);
        quick_view.widget.set_size_request(-1, 200);

        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.append(&toolbar);
        root.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        root.append(&split);
        root.append(&transfers.widget);
        let function_separator = gtk::Separator::new(gtk::Orientation::Horizontal);
        root.append(&function_separator);
        root.append(&function_bar);
        let show_function_bar = settings.get().show_function_bar;
        function_bar.set_visible(show_function_bar);
        function_separator.set_visible(show_function_bar);
        let title_label = gtk::Label::new(Some("Home"));
        title_label.set_max_width_chars(28);
        title_label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);

        let commander = Rc::new(Self {
            window,
            root,
            title_label,
            id,
            local,
            remote,
            right_local,
            right_is_local: Cell::new(false),
            right_stack,
            queue,
            settings: settings.clone(),
            sites,
            transfer_store,
            last_folders: LastFolders::new(None),
            known_connection: Cell::new(0),
            remembered_site: RefCell::new(None),
            remembered: RefCell::new(None),
            resume_when_connected: RefCell::new(Vec::new()),
            active: Cell::new(Side::Local),
            hidden,
            disconnect,
            copy_button,
            move_button,
            terminal_button,
            undo_button,
            function_bar,
            function_separator,
            toolbar_labels: labels,
            quick_view,
            quick_toggle,
            edits: RefCell::new(Vec::new()),
            edit_polling: Cell::new(false),
            reload_generation: Cell::new(0),
            pending_reload: Cell::new((false, false)),
            transfers: transfers.clone(),
            showing_error: Cell::new(false),
            asking_overwrite: Cell::new(false),
            pending_reloads: Cell::new(PanelReloads::default()),
            pending_plans: RefCell::new(VecDeque::new()),
            is_current: Cell::new(false),
            holder: this.clone(),
            host: RefCell::new(std::rc::Weak::new()),
            temp_sessions: RefCell::new(Vec::new()),
        });
        *this.borrow_mut() = Some(commander.clone());

        {
            let model = local_model.clone();
            up.connect_clicked(move |_| model.go_parent());
        }
        {
            let model = local_model.clone();
            home.connect_clicked(move |_| model.go_home());
        }
        {
            let model = local_model.clone();
            desktop.connect_clicked(move |_| model.go_special(glib::UserDirectory::Desktop, "Desktop"));
        }
        {
            let model = local_model.clone();
            downloads.connect_clicked(move |_| model.go_special(glib::UserDirectory::Downloads, "Downloads"));
        }
        {
            let weak = Rc::downgrade(&commander);
            commander.hidden.connect_toggled(move |button| {
                let Some(w) = weak.upgrade() else { return };
                let show = button.is_active();
                match w.panel(w.active.get()) {
                    PanelKind::Local(panel) if panel.model.show_hidden.get() != show => {
                        panel.model.show_hidden.set(show);
                        panel.model.reload();
                    }
                    PanelKind::Server if w.remote.model.show_hidden.get() != show => {
                        w.remote.model.show_hidden.set(show);
                        let model = w.remote.model.clone();
                        glib::spawn_future_local(async move {
                            model.reload().await;
                        });
                    }
                    _ => {}
                }
            });
        }
        for model in [&local_model, &right_local_model] {
            let weak = Rc::downgrade(&commander);
            model.connect_changed(move || {
                if let Some(w) = weak.upgrade() {
                    w.update_quick_view();
                    w.update_title();
                    w.remember_folders();
                    w.show_pending_errors();
                }
            });
        }
        {
            let weak = Rc::downgrade(&commander);
            remote_model.connect_changed(move || {
                if let Some(w) = weak.upgrade() {
                    w.update_chrome();
                    w.update_quick_view();
                    w.show_pending_errors();
                    w.ask_host_key();
                    w.follow_connection();
                }
            });
        }
        {
            let weak = Rc::downgrade(&commander);
            settings.connect_changed(move |prefs| {
                if let Some(w) = weak.upgrade() {
                    w.queue.set_max_concurrent(prefs.parallel_transfers as usize);
                    w.apply_preferences(prefs);
                }
            });
        }
        commander.apply_preferences(&settings.get());
        // Saved versions go into the Undo log of the site they were saved on.
        {
            let model = Rc::downgrade(&remote_model);
            commander.queue.set_overwrite_handler(move |session, path, version| {
                if let Some(model) = model.upgrade() {
                    model.record_overwrite(session, path, version);
                }
            });
        }
        // Extra connections end once their transfers are done.
        {
            let weak = Rc::downgrade(&commander);
            commander.queue.connect_changed(move || {
                if let Some(w) = weak.upgrade() {
                    w.release_idle_sessions();
                }
            });
        }

        {
            let weak = Rc::downgrade(&commander);
            commander.remote.set_explain_handler(move |message| {
                if let Some(w) = weak.upgrade() {
                    w.explain("Connection failed", message, || {});
                }
            });
        }
        {
            let weak = Rc::downgrade(&commander);
            commander.transfers.set_explain_handler(move |message| {
                if let Some(w) = weak.upgrade() {
                    w.explain("Transfer failed", message, || {});
                }
            });
        }

        {
            let weak = Rc::downgrade(&commander);
            commander.transfers.set_resume_handler(move |tasks| {
                if let Some(w) = weak.upgrade() {
                    w.resume_transfers(tasks);
                }
            });
        }
        // Transfers an earlier run or a closed tab left unfinished.
        commander.queue.set_store(commander.transfer_store.clone());
        commander.queue.restore(commander.transfer_store.claim());

        {
            let weak = Rc::downgrade(&commander);
            commander.quick_toggle.connect_toggled(move |button| {
                let Some(w) = weak.upgrade() else { return };
                w.quick_view.widget.set_visible(button.is_active());
                w.quick_view.reset();
                w.update_quick_view();
            });
        }

        commander.set_active(Side::Local);
        commander.update_chrome();
        commander
    }

    /// Ends the tab: its transfers (kept for the next tab or run), its connections, the edited copies (private temporary folders), and the
    /// reference cycle through the panel callbacks. Used when the tab or the window closes.
    pub fn shutdown(&self) {
        self.transfer_store.give_back(self.queue.suspend());
        self.remote.model.disconnect_now();
        for session in self.temp_sessions.borrow_mut().drain(..) {
            session.disconnect();
        }
        for edit in self.edits.borrow_mut().drain(..) {
            edit.borrow().file.remove_copy();
        }
        self.holder.borrow_mut().take();
    }

    pub fn set_host(&self, host: std::rc::Weak<crate::ui::tabs::MainWindow>) {
        *self.host.borrow_mut() = host;
    }

    pub fn set_current(&self, current: bool) {
        self.is_current.set(current);
    }

    /// Window-wide state that follows the tab in front (the Undo action).
    pub fn refresh_window_state(&self) {
        self.update_chrome();
    }

    pub fn focus_active_panel(&self) {
        match self.panel(self.active.get()) {
            PanelKind::Local(panel) => panel.focus_list(),
            PanelKind::Server => self.remote.focus_list(),
        }
    }

    /// The panel on `side`: the left one is always local, the right one in "This Computer" mode.
    fn panel(&self, side: Side) -> PanelKind {
        match side {
            Side::Local => PanelKind::Local(self.local.clone()),
            Side::Remote if self.right_is_local.get() => PanelKind::Local(self.right_local.clone()),
            Side::Remote => PanelKind::Server,
        }
    }

    fn local_panel(&self, side: Side) -> Option<Rc<LocalPanel>> {
        match self.panel(side) {
            PanelKind::Local(panel) => Some(panel),
            PanelKind::Server => None,
        }
    }

    fn active_local(&self) -> Option<Rc<LocalPanel>> {
        self.local_panel(self.active.get())
    }

    /// An error shown for a local panel.
    fn panel_error(panel: &LocalPanel, message: String) {
        *panel.model.error.borrow_mut() = Some(message);
        panel.model.notify();
    }

    /// Switches the right panel between a server and a second local folder. Showing this
    /// computer closes the connection, like Disconnect.
    fn toggle_right_panel(self: &Rc<Self>) {
        let local = !self.right_is_local.get();
        if local {
            let model = self.remote.model.clone();
            glib::spawn_future_local(async move { model.disconnect().await });
            self.right_local.model.reload();
        }
        self.show_right(local);
        self.set_active(Side::Remote);
        self.focus_active_panel();
    }

    fn show_right(self: &Rc<Self>, local: bool) {
        self.right_is_local.set(local);
        self.right_stack.set_visible_child_name(if local { "local" } else { "remote" });
        let on_drop: Option<crate::ui::panels::LocalDropFn> = local.then(|| {
            let weak = Rc::downgrade(self);
            Rc::new(move |entries| {
                if let Some(w) = weak.upgrade() {
                    w.copy_local_entries(entries, Side::Local, false);
                }
            }) as crate::ui::panels::LocalDropFn
        });
        self.local.set_other_local(on_drop);
        self.update_chrome();
    }

    /// Copies (or moves) local items into the folder of the local panel on `side`, through the
    /// queue and its overwrite question, like uploads and downloads.
    fn copy_local_entries(self: &Rc<Self>, entries: Vec<LocalEntry>, side: Side, is_move: bool) {
        let Some(target) = self.local_panel(side) else { return };
        let folder = target.model.current();
        self.plan_local(entries, &target, folder, Route::Local(side), is_move);
    }

    /// Rows of a local panel dropped on one of its folders move there. On one disk that is a
    /// rename; a folder on another disk gets a verified copy, like a move between two panels.
    fn move_within(self: &Rc<Self>, paths: Vec<String>, folder: String, side: Side) {
        let Some(panel) = self.local_panel(side) else { return };
        let entries = paths
            .into_iter()
            .map(|path| LocalEntry { is_directory: std::path::Path::new(&path).is_dir(), path })
            .collect();
        self.plan_local(entries, &panel, PathBuf::from(folder), Route::Within(side), true);
    }

    /// Checks local items against `folder` and proposes their transfer; errors show in `target`.
    fn plan_local(
        self: &Rc<Self>,
        entries: Vec<LocalEntry>,
        target: &LocalPanel,
        folder: PathBuf,
        route: Route,
        is_move: bool,
    ) {
        if entries.is_empty() {
            return;
        }
        let mut items = Vec::new();
        let mut mismatched = Vec::new();
        let mut refused = Vec::new();
        for entry in entries {
            let source = PathBuf::from(&entry.path);
            let name = source.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let destination = folder.join(&name);
            if let Some(problem) = crate::local_copy::problem(&source, &destination, entry.is_directory) {
                refused.push(problem);
                continue;
            }
            let existing = std::fs::metadata(&destination).ok().map(|m| m.is_dir());
            if existing.is_some_and(|is_dir| is_dir != entry.is_directory) {
                mismatched.push(name);
                continue;
            }
            items.push(PlannedTransfer {
                name,
                local_path: destination,
                remote_path: String::new(),
                is_directory: entry.is_directory,
                remote_size: None,
                exists: existing.is_some(),
                exclude: Vec::new(),
                source: Some(source),
            });
        }
        if !refused.is_empty() {
            let what = if is_move { "Not moved" } else { "Not copied" };
            Self::panel_error(target, format!("{what}: {}.", refused.join("; ")));
        }
        if items.is_empty() && mismatched.is_empty() {
            return;
        }
        self.propose(TransferPlan { route, is_move, items, mismatched });
    }

    fn connect_to(self: &Rc<Self>, profile: SiteProfile, password: Option<String>) {
        if self.right_is_local.get() {
            self.show_right(false);
        }
        self.set_active(Side::Remote);
        self.prepare_last_folder(&profile);
        let model = self.remote.model.clone();
        glib::spawn_future_local(async move { model.connect(profile, password).await });
    }

    /// Connects to a site from the command line (see `launch`); asks for a password that is
    /// not known in this session.
    pub fn open_site(self: &Rc<Self>, profile: SiteProfile) {
        if profile.auth_method != AuthMethod::Password {
            return self.connect_to(profile, None);
        }
        if let Some(password) = session_passwords::get(&profile.id) {
            return self.connect_to(profile, Some(password));
        }
        let weak = Rc::downgrade(self);
        let message = format!("Password for {}. It is kept only in memory until you quit stscp.", profile.subtitle());
        dialogs::password_input(&self.window, &format!("Connect to {}", profile.name), &message, "Connect", move |password| {
            if let Some(w) = weak.upgrade() {
                w.connect_to(profile.clone(), Some(password));
            }
        });
    }

    /// This tab's connection, for Copy to Another Server in other tabs.
    pub fn connection(&self) -> Option<(String, Arc<SshSession>)> {
        if !self.remote.model.is_connected() {
            return None;
        }
        let profile = self.remote.model.profile.borrow().clone()?;
        Some((format!("{} — {}", profile.name, profile.subtitle()), self.remote.model.session()))
    }

    fn apply_preferences(&self, prefs: &crate::settings::Preferences) {
        self.queue.set_safety(prefs.keep_versions, prefs.verify_transfers);
        self.function_bar.set_visible(prefs.show_function_bar);
        self.function_separator.set_visible(prefs.show_function_bar);
        for label in &self.toolbar_labels {
            label.set_visible(prefs.toolbar_labels);
        }
    }

    /// Closes the extra connections when no transfer is waiting or running.
    fn release_idle_sessions(&self) {
        let busy = self.queue.tasks().iter().any(|t| t.state().is_active());
        if busy || self.temp_sessions.borrow().is_empty() {
            return;
        }
        let sessions: Vec<Arc<SshSession>> = self.temp_sessions.borrow_mut().drain(..).collect();
        glib::spawn_future_local(async move {
            blocking(move || sessions.iter().for_each(|s| s.disconnect())).await;
        });
    }

    /// The tab title: the local folder and the connected site.
    fn update_title(&self) {
        let local = self.local.model.current();
        let folder = local.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into());
        if self.right_is_local.get() {
            let right = self.right_local.model.current();
            let right_folder = right.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into());
            self.title_label.set_text(&format!("{folder} ⇄ {right_folder}"));
            self.title_label.set_tooltip_text(Some(&format!("{} ⇄ {}", local.display(), right.display())));
            return;
        }
        let title = match self.remote.model.profile.borrow().as_ref() {
            Some(profile) if self.remote.model.is_connected() => format!("{folder} ⇄ {}", profile.name),
            Some(profile) => format!("{folder} ⇄ {} (offline)", profile.name),
            None => folder,
        };
        self.title_label.set_text(&title);
        self.title_label.set_tooltip_text(Some(&format!("{} ⇄ {}", local.display(), self.remote.model.current_path())));
    }

    fn set_active(&self, side: Side) {
        self.active.set(side);
        self.local.set_active(side == Side::Local);
        self.remote.set_active(side == Side::Remote);
        self.right_local.set_active(side == Side::Remote);
        self.update_chrome();
        self.update_quick_view();
    }

    /// Labels and buttons that follow the active panel and the connection.
    fn update_chrome(&self) {
        let left = self.active.get() == Side::Local;
        set_button_label(&self.copy_button, if left { "F5 Copy →" } else { "F5 ← Copy" });
        set_button_label(&self.move_button, if left { "F6 Move →" } else { "F6 ← Move" });
        let active_local = self.active_local();
        set_button_label(&self.terminal_button, if active_local.is_some() { "Terminal" } else { "SSH Terminal" });
        self.disconnect.set_visible(self.remote.model.is_connected());
        self.update_undo_button();
        self.update_title();
        let show_hidden = match active_local {
            Some(panel) => panel.model.show_hidden.get(),
            None => self.remote.model.show_hidden.get(),
        };
        if self.hidden.is_active() != show_hidden {
            self.hidden.set_active(show_hidden);
        }
    }

    /// Undo is available while connected and the log has an entry; the tooltip names it.
    fn update_undo_button(&self) {
        let model = &self.remote.model;
        let enabled = model.can_undo();
        // The action belongs to the window, shared by the tabs: the tab in front sets it.
        if self.is_current.get() {
            if let Some(action) = self.window.lookup_action("undo").and_downcast::<gio::SimpleAction>() {
                action.set_enabled(enabled);
            }
        }
        let tooltip = match model.journal.borrow().last() {
            Some(entry) if enabled => format!("Undo “{}” (Ctrl+Alt+Z)", entry.title),
            _ => "Undo the last change on the server (Ctrl+Alt+Z)".to_string(),
        };
        self.undo_button.set_tooltip_text(Some(&tooltip));
    }

    /// The assistant for `feature`, through `llm::Guarded`. `server`: the feature uses data from
    /// the connected server, so that site's AI setting (Site Manager > AI) applies.
    fn ai_model(&self, feature: Feature, server: bool) -> Result<Arc<dyn crate::llm::Model>, String> {
        let policy = if server {
            self.remote.model.profile.borrow().as_ref().map(|p| p.ai_policy).unwrap_or_default()
        } else {
            AiPolicy::Any
        };
        crate::llm::for_feature(&self.settings.get(), feature, policy)
    }

    /// Settings > Never send to the AI.
    fn ai_exclusions(&self) -> AiExclusions {
        AiExclusions::new(&self.settings.get().ai_exclusions)
    }

    fn local_error(&self, message: String) {
        *self.local.model.error.borrow_mut() = Some(message);
        self.local.model.notify();
    }

    fn remote_error(&self, message: String) {
        *self.remote.model.error.borrow_mut() = Some(message);
        self.remote.model.notify();
    }

    pub fn perform(self: &Rc<Self>, action: Action) {
        match action {
            Action::Copy | Action::Move => {
                let is_move = action == Action::Move;
                let side = self.active.get();
                if let (Some(source), Some(_)) = (self.local_panel(side), self.local_panel(side.other())) {
                    self.copy_local_entries(local_entries(source.model.selected_items()), side.other(), is_move);
                    return;
                }
                match side {
                    Side::Local => {
                        let entries = self
                            .local
                            .model
                            .selected_items()
                            .into_iter()
                            .map(|i| LocalEntry { path: i.path.to_string_lossy().into_owned(), is_directory: i.is_directory })
                            .collect();
                        self.upload_entries(entries, is_move);
                    }
                    Side::Remote => {
                        let entries = self
                            .remote
                            .model
                            .selected_items()
                            .into_iter()
                            .map(|i| RemoteEntry { path: i.path, is_directory: i.is_directory, size: i.size })
                            .collect();
                        self.download_entries(entries, is_move);
                    }
                }
            }
            Action::Rename => self.rename_active_selection(),
            Action::Delete => self.confirm_delete(),
            Action::NewFolder => self.new_folder_in_active_panel(),
            Action::NewFile => self.new_file_in_active_panel(),
            Action::Refresh => match self.panel(self.active.get()) {
                PanelKind::Local(panel) => {
                    panel.model.reload();
                }
                PanelKind::Server => {
                    let model = self.remote.model.clone();
                    glib::spawn_future_local(async move {
                        model.refresh().await;
                    });
                }
            },
            Action::OpenTerminal => self.open_terminal_for_active_panel(),
            Action::ViewFile => self.view_selected_file(),
            Action::SiteManager => {
                let weak = Rc::downgrade(self);
                site_manager::show(&self.window, self.sites.clone(), move |profile, password| {
                    if let Some(w) = weak.upgrade() {
                        w.connect_to(profile, password);
                    }
                });
            }
            Action::Disconnect => {
                let model = self.remote.model.clone();
                glib::spawn_future_local(async move { model.disconnect().await });
            }
            Action::ToggleHidden => self.hidden.set_active(!self.hidden.is_active()),
            Action::FocusLocal => {
                self.set_active(Side::Local);
                self.local.focus_list();
            }
            Action::FocusRemote => {
                self.set_active(Side::Remote);
                self.focus_active_panel();
            }
            Action::CommandBar => self.show_command_bar(),
            Action::SmartSearch => self.show_smart_search(),
            Action::AiPreview => self.show_ai_preview(),
            Action::Undo => {
                let model = self.remote.model.clone();
                glib::spawn_future_local(async move { model.undo_last().await });
            }
            Action::OperationLog => self.show_operation_log(),
            Action::ActivitySummary => self.show_activity_summary(),
            Action::EmptyTrash => self.confirm_empty_trash(),
            Action::CompareFolders => self.show_compare_folders(),
            Action::EditFile => self.edit_selected_file(),
            Action::QuickView => self.quick_toggle.set_active(!self.quick_toggle.is_active()),
            Action::BatchRename => self.show_batch_rename(),
            Action::ChangePermissions => self.show_permissions(),
            Action::ServerSpace => self.show_cleanup(crate::cleanup::Mode::Space),
            Action::Duplicates => self.show_cleanup(crate::cleanup::Mode::Duplicates),
            Action::LogWindow => self.show_log_window(),
            Action::Versions => self.show_versions(),
            Action::CopyToServer => self.copy_to_server(),
            Action::SendToServers => self.send_to_servers(),
            Action::ToggleFunctionBar => {
                let show = !self.settings.get().show_function_bar;
                self.settings.update(|p| p.show_function_bar = show);
            }
            Action::ToggleRightPanel => self.toggle_right_panel(),
            Action::EditPath => match self.panel(self.active.get()) {
                PanelKind::Local(panel) => panel.edit_path(),
                PanelKind::Server if self.remote.model.is_connected() => self.remote.edit_path(),
                PanelKind::Server => {}
            },
        }
    }

    // MARK: - Versions and other servers

}
