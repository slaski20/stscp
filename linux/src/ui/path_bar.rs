// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

//! The path in a panel's header (port of `PathBarView.swift`): every folder in it is a button.
//! A click beside them, the pencil or Ctrl+L turns it into a text field for typing a path.

use std::cell::RefCell;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::glib;

use crate::breadcrumbs::{self, Crumb};

type NavigateFn = Rc<dyn Fn(&str)>;

pub struct PathBar {
    pub widget: gtk::Stack,
    crumbs: gtk::Box,
    entry: gtk::Entry,
    path: RefCell<String>,
    navigate: NavigateFn,
    /// Gets the keyboard back when typing ends: the panel's file list.
    after_edit: RefCell<Option<gtk::Widget>>,
}

fn separator() -> gtk::Label {
    let label = gtk::Label::new(Some("›"));
    label.add_css_class("dim-label");
    label
}

impl PathBar {
    /// `navigate` gets the path of a clicked folder, or what was typed.
    pub fn new(navigate: impl Fn(&str) + 'static) -> Rc<Self> {
        let crumbs = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        // A path wider than the panel shows its end; the wheel scrolls to the rest.
        let scroll = gtk::ScrolledWindow::builder()
            .child(&crumbs)
            .hscrollbar_policy(gtk::PolicyType::External)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .hexpand(true)
            .build();
        scroll.hadjustment().connect_changed(|a| a.set_value(a.upper() - a.page_size()));
        let pencil = gtk::Button::from_icon_name("document-edit-symbolic");
        pencil.add_css_class("flat");
        pencil.set_tooltip_text(Some("Type a path (Ctrl+L)"));
        let shown = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        shown.add_css_class("stscp-crumbs");
        shown.append(&scroll);
        shown.append(&pencil);
        let entry = gtk::Entry::new();
        entry.set_placeholder_text(Some("Path"));
        entry.add_css_class("stscp-path");
        let widget = gtk::Stack::new();
        widget.set_hexpand(true);
        widget.add_named(&shown, Some("crumbs"));
        widget.add_named(&entry, Some("entry"));

        let bar = Rc::new(Self { widget, crumbs, entry, path: RefCell::new(String::new()), navigate: Rc::new(navigate),
                                 after_edit: RefCell::new(None) });
        {
            let weak = Rc::downgrade(&bar);
            pencil.connect_clicked(move |_| {
                if let Some(bar) = weak.upgrade() {
                    bar.edit();
                }
            });
        }
        {
            let weak = Rc::downgrade(&bar);
            let click = gtk::GestureClick::new();
            click.connect_released(move |_, _, _, _| {
                if let Some(bar) = weak.upgrade() {
                    bar.edit();
                }
            });
            scroll.add_controller(click);
        }
        {
            let weak = Rc::downgrade(&bar);
            bar.entry.connect_activate(move |entry| {
                let Some(bar) = weak.upgrade() else { return };
                let text = entry.text().trim().to_string();
                bar.finish_edit();
                if !text.is_empty() {
                    (bar.navigate)(&text);
                }
            });
        }
        {
            let weak = Rc::downgrade(&bar);
            let keys = gtk::EventControllerKey::new();
            keys.set_propagation_phase(gtk::PropagationPhase::Capture);
            keys.connect_key_pressed(move |_, key, _, _| {
                if key != gtk::gdk::Key::Escape {
                    return glib::Propagation::Proceed;
                }
                if let Some(bar) = weak.upgrade() {
                    bar.finish_edit();
                }
                glib::Propagation::Stop
            });
            bar.entry.add_controller(keys);
        }
        {
            let weak = Rc::downgrade(&bar);
            let focus = gtk::EventControllerFocus::new();
            focus.connect_leave(move |_| {
                if let Some(bar) = weak.upgrade() {
                    bar.show_crumbs();
                }
            });
            bar.entry.add_controller(focus);
        }
        bar
    }

    fn show_crumbs(&self) {
        self.widget.set_visible_child_name("crumbs");
    }

    pub fn set_after_edit(&self, widget: &impl IsA<gtk::Widget>) {
        *self.after_edit.borrow_mut() = Some(widget.clone().upcast());
    }

    /// Before the text field hides: GTK would pass the keyboard to the first folder button.
    fn finish_edit(&self) {
        let next = self.after_edit.borrow().clone();
        if let Some(next) = next {
            next.grab_focus();
        }
        self.show_crumbs();
    }

    /// Shows the text field with the whole path selected.
    pub fn edit(&self) {
        self.entry.set_text(&self.path.borrow());
        self.widget.set_visible_child_name("entry");
        self.entry.grab_focus();
        self.entry.select_region(0, -1);
    }

    fn button(&self, crumb: &Crumb) -> gtk::Button {
        let label = gtk::Label::new(Some(&crumb.name));
        // An ellipsized label asks for no room of its own, so only long names get a fixed width.
        if crumb.name.chars().count() > 24 {
            label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
            label.set_width_chars(20);
        }
        let button = gtk::Button::new();
        button.set_child(Some(&label));
        // It goes away with the click; the keyboard stays with the file list.
        button.set_focus_on_click(false);
        button.add_css_class("flat");
        button.set_tooltip_text(Some(&crumb.path));
        let (navigate, path) = (self.navigate.clone(), crumb.path.clone());
        button.connect_clicked(move |_| navigate(&path));
        button
    }

    /// The "…" button with the folders in the middle of a deep path.
    fn hidden_menu(&self, hidden: &[Crumb]) -> gtk::MenuButton {
        let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let popover = gtk::Popover::new();
        for crumb in hidden {
            let content = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            content.append(&gtk::Image::from_icon_name("folder-symbolic"));
            content.append(&gtk::Label::new(Some(&crumb.name)));
            let button = gtk::Button::new();
            button.set_child(Some(&content));
            button.add_css_class("flat");
            button.set_tooltip_text(Some(&crumb.path));
            let (navigate, path, popover) = (self.navigate.clone(), crumb.path.clone(), popover.downgrade());
            button.connect_clicked(move |_| {
                if let Some(popover) = popover.upgrade() {
                    popover.popdown();
                }
                navigate(&path);
            });
            list.append(&button);
        }
        popover.set_child(Some(&list));
        let menu = gtk::MenuButton::new();
        menu.set_icon_name("view-more-horizontal-symbolic");
        menu.set_has_frame(false);
        menu.set_popover(Some(&popover));
        menu.set_tooltip_text(Some("Folders in between"));
        menu
    }

    pub fn set_path(&self, path: &str) {
        *self.path.borrow_mut() = path.to_string();
        while let Some(child) = self.crumbs.first_child() {
            self.crumbs.remove(&child);
        }
        let parts = breadcrumbs::split(path);
        if let Some(root) = &parts.root {
            self.crumbs.append(&self.button(root));
        }
        if !parts.hidden.is_empty() {
            self.crumbs.append(&self.hidden_menu(&parts.hidden));
            self.crumbs.append(&separator());
        }
        for (index, crumb) in parts.tail.iter().enumerate() {
            if index > 0 {
                self.crumbs.append(&separator());
            }
            if index + 1 < parts.tail.len() {
                self.crumbs.append(&self.button(crumb));
            } else {
                // The folder shown now; a click on it edits the path.
                let label = gtk::Label::new(Some(&crumb.name));
                label.add_css_class("current");
                label.set_tooltip_text(Some(&crumb.path));
                self.crumbs.append(&label);
            }
        }
    }
}
