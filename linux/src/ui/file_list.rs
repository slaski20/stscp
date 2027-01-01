// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

//! The file table shared by both panels: a multi-selection `ColumnView` with a context menu,
//! drag source and activation (double-click / Enter), fed from a panel model's items.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::{Rc, Weak};

use gtk::prelude::*;
use gtk::{gdk, gio, glib, pango};

use crate::sorting::{SortKey, SortOrder};

/// Carries a drag token between stscp's panels. Values of this type are only transferred
/// inside the process, so other applications never receive (or accept) the drag.
#[derive(Clone, Debug, glib::Boxed)]
#[boxed_type(name = "stscpDragToken")]
pub struct DragToken(pub String);

pub trait Row: Clone + 'static {
    fn id(&self) -> String;
    fn is_parent(&self) -> bool;
}

pub struct Column<T> {
    pub title: &'static str,
    /// `None` makes the column take the remaining width.
    pub width: Option<i32>,
    pub align_end: bool,
    pub monospace: bool,
    pub text: fn(&T) -> String,
    pub icon: Option<fn(&T) -> &'static str>,
    /// Clicking the header sorts by this key; `None` leaves the column unsortable.
    pub sort: Option<SortKey>,
}

type Callback<A> = RefCell<Option<Box<dyn Fn(A)>>>;

/// Turns a row into the token a drag carries.
type MakeDragToken<T> = Box<dyn Fn(&T) -> Option<String>>;

pub struct FileList<T: Row> {
    pub view: gtk::ColumnView,
    pub scrolled: gtk::ScrolledWindow,
    store: gio::ListStore,
    selection: gtk::MultiSelection,
    items: RefCell<Vec<T>>,
    suppress: Cell<bool>,
    popover: gtk::PopoverMenu,
    on_selection: Callback<HashSet<String>>,
    on_activate: Callback<T>,
    on_sort: Callback<SortOrder>,
    /// Set by the sorter of the column GTK consults first; see `sort_order`.
    sort_probe: Rc<Cell<Option<SortKey>>>,
    drag_token: RefCell<Option<MakeDragToken<T>>>,
    /// The token of the drag that started in this list, until it ends.
    dragging: RefCell<Option<String>>,
    row_drop: RefCell<Option<RowDrop<T>>>,
    /// The first cell of every row widget, to find the row under the pointer.
    cells: RefCell<Vec<glib::WeakRef<gtk::ListItem>>>,
    /// The folder row lit up as the drop target.
    highlighted: RefCell<Option<gtk::Widget>>,
}

type AcceptsDrop<T> = Box<dyn Fn(&T, &str) -> bool>;
type PerformDrop<T> = Rc<dyn Fn(&T, &str)>;

/// Rows of this list dropped on one of its own rows (a move into that folder).
struct RowDrop<T> {
    accepts: AcceptsDrop<T>,
    perform: PerformDrop<T>,
}

impl<T: Row> FileList<T> {
    pub fn new(columns: Vec<Column<T>>, menu: &gio::Menu) -> Rc<Self> {
        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let selection = gtk::MultiSelection::new(Some(store.clone()));
        let view = gtk::ColumnView::new(Some(selection.clone()));
        view.add_css_class("data-table");
        view.set_reorderable(false);
        let scrolled = gtk::ScrolledWindow::builder()
            .child(&view)
            .vexpand(true)
            .hexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Automatic)
            .build();
        let popover = gtk::PopoverMenu::from_model(Some(menu));
        popover.set_parent(&view);
        popover.set_has_arrow(false);
        popover.set_halign(gtk::Align::Start);

        let list = Rc::new(Self {
            view,
            scrolled,
            store,
            selection,
            items: RefCell::new(Vec::new()),
            suppress: Cell::new(false),
            popover,
            on_selection: RefCell::new(None),
            on_activate: RefCell::new(None),
            drag_token: RefCell::new(None),
            dragging: RefCell::new(None),
            row_drop: RefCell::new(None),
            cells: RefCell::new(Vec::new()),
            highlighted: RefCell::new(None),
            on_sort: RefCell::new(None),
            sort_probe: Rc::new(Cell::new(None)),
        });
        let mut first_sortable = None;
        for column in columns {
            let sortable = column.sort.is_some();
            let view_column = list.add_column(column);
            if sortable && first_sortable.is_none() {
                first_sortable = Some(view_column);
            }
        }
        list.view.sort_by_column(first_sortable.as_ref(), gtk::SortType::Ascending);
        if let Some(sorter) = list.view.sorter() {
            let weak = Rc::downgrade(&list);
            sorter.connect_changed(move |sorter, _| {
                let Some(list) = weak.upgrade() else { return };
                let Some(order) = list.sort_order(sorter) else { return };
                let callback = list.on_sort.borrow();
                if let Some(callback) = callback.as_ref() {
                    callback(order);
                }
            });
        }
        {
            let weak = Rc::downgrade(&list);
            list.selection.connect_selection_changed(move |_, _, _| {
                if let Some(list) = weak.upgrade() {
                    if !list.suppress.get() {
                        let ids = list.selected_ids();
                        if let Some(callback) = list.on_selection.borrow().as_ref() {
                            callback(ids);
                        }
                    }
                }
            });
        }
        {
            let weak = Rc::downgrade(&list);
            list.view.connect_activate(move |_, position| {
                let Some(list) = weak.upgrade() else { return };
                let item = list.items.borrow().get(position as usize).cloned();
                let callback = list.on_activate.borrow();
                if let (Some(item), Some(callback)) = (item, callback.as_ref()) {
                    callback(item);
                }
            });
        }
        list
    }

    pub fn connect_selection_changed(&self, callback: impl Fn(HashSet<String>) + 'static) {
        *self.on_selection.borrow_mut() = Some(Box::new(callback));
    }

    pub fn connect_sort_changed(&self, callback: impl Fn(SortOrder) + 'static) {
        *self.on_sort.borrow_mut() = Some(Box::new(callback));
    }

    /// The view sorter asks its primary column first and inverts that answer when the column
    /// is descending, so one probe comparison reveals both the column and its direction.
    fn sort_order(&self, sorter: &gtk::Sorter) -> Option<SortOrder> {
        self.sort_probe.set(None);
        let (a, b) = (glib::BoxedAnyObject::new(()), glib::BoxedAnyObject::new(()));
        let ascending = sorter.compare(&a, &b) == gtk::Ordering::Smaller;
        self.sort_probe.take().map(|key| SortOrder { key, ascending })
    }

    pub fn connect_activate(&self, callback: impl Fn(T) + 'static) {
        *self.on_activate.borrow_mut() = Some(Box::new(callback));
    }

    /// `token` returns the drag token for a row the user starts dragging, or `None` to refuse.
    pub fn set_drag_token(&self, token: impl Fn(&T) -> Option<String> + 'static) {
        *self.drag_token.borrow_mut() = Some(Box::new(token));
    }

    /// Lets rows of this list be dropped on its other rows. `accepts` gets the row under the
    /// pointer and the drag token; `perform` runs for an accepted row once dropped.
    pub fn set_row_drop(
        self: &Rc<Self>,
        accepts: impl Fn(&T, &str) -> bool + 'static,
        perform: impl Fn(&T, &str) + 'static,
    ) {
        *self.row_drop.borrow_mut() = Some(RowDrop { accepts: Box::new(accepts), perform: Rc::new(perform) });
        let target = gtk::DropTarget::new(DragToken::static_type(), gdk::DragAction::MOVE);
        let hover = |list: Weak<Self>| {
            move |target: &gtk::DropTarget, x: f64, y: f64| {
                let Some(list) = list.upgrade() else { return gdk::DragAction::empty() };
                let row = list.own_drag(target).and_then(|token| list.drop_row(&token, x, y));
                let accepted = row.is_some();
                list.highlight(row.map(|(widget, _)| widget));
                if accepted {
                    gdk::DragAction::MOVE
                } else {
                    gdk::DragAction::empty()
                }
            }
        };
        {
            // Other drags must not be accepted here: this target would take their drop from the panel.
            let weak = Rc::downgrade(self);
            target.connect_accept(move |_, drop| weak.upgrade().is_some_and(|list| list.own_token(drop).is_some()));
        }
        target.connect_enter(hover(Rc::downgrade(self)));
        target.connect_motion(hover(Rc::downgrade(self)));
        {
            let weak = Rc::downgrade(self);
            target.connect_leave(move |_| {
                if let Some(list) = weak.upgrade() {
                    list.highlight(None);
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            target.connect_drop(move |target, _, x, y| {
                let Some(list) = weak.upgrade() else { return false };
                list.highlight(None);
                let Some(token) = list.own_drag(target) else { return false };
                let Some((_, item)) = list.drop_row(&token, x, y) else { return false };
                let perform = list.row_drop.borrow().as_ref().map(|d| d.perform.clone());
                if let Some(perform) = perform {
                    perform(&item, &token);
                }
                true
            });
        }
        self.view.add_controller(target);
    }

    /// The token of the drag over `target` when it started in this list.
    pub fn own_drag(&self, target: &gtk::DropTarget) -> Option<String> {
        self.own_token(&target.current_drop()?)
    }

    fn own_token(&self, drop: &gdk::Drop) -> Option<String> {
        let token = self.dragging.borrow().clone().filter(|token| crate::drag::is_current(token))?;
        // A drag from another application carries no token.
        drop.formats().contains_type(DragToken::static_type()).then_some(token)
    }

    /// The row at a point of the view, if the drag can be dropped on it.
    fn drop_row(&self, token: &str, x: f64, y: f64) -> Option<(gtk::Widget, T)> {
        let mut widget = self.view.pick(x, y, gtk::PickFlags::DEFAULT)?;
        while widget.css_name() != "row" {
            widget = widget.parent()?;
        }
        let position = self
            .cells
            .borrow()
            .iter()
            .filter_map(glib::WeakRef::upgrade)
            .find(|item| item.child().is_some_and(|child| child.is_ancestor(&widget)))?
            .position();
        let item = self.items.borrow().get(position as usize).cloned()?;
        let accepted = self.row_drop.borrow().as_ref().is_some_and(|d| (d.accepts)(&item, token));
        accepted.then_some((widget, item))
    }

    fn highlight(&self, row: Option<gtk::Widget>) {
        let previous = self.highlighted.replace(row.clone());
        if previous == row {
            return;
        }
        if let Some(previous) = previous {
            previous.remove_css_class("drop-into");
        }
        if let Some(row) = row {
            row.add_css_class("drop-into");
        }
    }

    fn selected_ids(&self) -> HashSet<String> {
        let items = self.items.borrow();
        (0..items.len() as u32)
            .filter(|i| self.selection.is_selected(*i))
            .filter_map(|i| items.get(i as usize).map(Row::id))
            .collect()
    }

    /// Replaces the rows, keeping the model's selection; does not report a selection change.
    pub fn set_items(&self, items: Vec<T>, selected: &HashSet<String>) {
        self.suppress.set(true);
        let unchanged = {
            let current = self.items.borrow();
            current.len() == items.len() && current.iter().zip(&items).all(|(a, b)| a.id() == b.id())
        };
        if !unchanged {
            let objects: Vec<glib::BoxedAnyObject> = items.iter().cloned().map(glib::BoxedAnyObject::new).collect();
            self.store.splice(0, self.store.n_items(), &objects);
        } else {
            // Same rows, maybe new sizes or dates: rebind them in place.
            for (index, item) in items.iter().enumerate() {
                let object = glib::BoxedAnyObject::new(item.clone());
                self.store.splice(index as u32, 1, &[object]);
            }
        }
        *self.items.borrow_mut() = items;
        self.selection.unselect_all();
        let items = self.items.borrow();
        for (index, item) in items.iter().enumerate() {
            if selected.contains(&item.id()) {
                self.selection.select_item(index as u32, false);
            }
        }
        self.suppress.set(false);
    }

    fn add_column(self: &Rc<Self>, column: Column<T>) -> gtk::ColumnViewColumn {
        let factory = gtk::SignalListItemFactory::new();
        let weak: Weak<Self> = Rc::downgrade(self);
        let (align_end, monospace, has_icon) = (column.align_end, column.monospace, column.icon.is_some());
        factory.connect_setup(move |_, object| {
            let Some(list_item) = object.downcast_ref::<gtk::ListItem>() else { return };
            let cell = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            if has_icon {
                cell.append(&gtk::Image::new());
            }
            let label = gtk::Label::new(None);
            label.set_xalign(if align_end { 1.0 } else { 0.0 });
            label.set_hexpand(true);
            label.set_ellipsize(if has_icon { pango::EllipsizeMode::Middle } else { pango::EllipsizeMode::End });
            if monospace {
                label.add_css_class("monospace");
            }
            if !has_icon {
                label.add_css_class("dim-label");
            }
            cell.append(&label);
            list_item.set_child(Some(&cell));
            if let (true, Some(list)) = (has_icon, weak.upgrade()) {
                let mut cells = list.cells.borrow_mut();
                cells.retain(|c| c.upgrade().is_some());
                cells.push(list_item.downgrade());
            }
            attach_row_controllers(&weak, &cell, list_item);
        });
        let (text, icon) = (column.text, column.icon);
        factory.connect_bind(move |_, object| {
            let Some(list_item) = object.downcast_ref::<gtk::ListItem>() else { return };
            let Some(cell) = list_item.child().and_downcast::<gtk::Box>() else { return };
            let Some(boxed) = list_item.item().and_downcast::<glib::BoxedAnyObject>() else { return };
            let row = boxed.borrow::<T>();
            let mut child = cell.first_child();
            if let (Some(icon), Some(image)) = (icon, child.clone().and_downcast::<gtk::Image>()) {
                image.set_icon_name(Some(icon(&row)));
                child = image.next_sibling();
            }
            if let Some(label) = child.and_downcast::<gtk::Label>() {
                label.set_text(&text(&row));
            }
        });
        let view_column = gtk::ColumnViewColumn::new(Some(column.title), Some(factory));
        view_column.set_resizable(true);
        match column.width {
            Some(width) => view_column.set_fixed_width(width),
            None => view_column.set_expand(true),
        }
        if let Some(key) = column.sort {
            // The rows are ordered by the panel model, not by GTK: this sorter only reports
            // which header the user picked (GTK 4.6 has no API for reading that back).
            let probe = self.sort_probe.clone();
            view_column.set_sorter(Some(&gtk::CustomSorter::new(move |_, _| {
                probe.set(Some(key));
                gtk::Ordering::Smaller
            })));
        }
        self.view.append_column(&view_column);
        view_column
    }

    fn show_menu_at(&self, cell: &gtk::Widget, position: u32, x: f64, y: f64) {
        if !self.selection.is_selected(position) {
            self.selection.select_item(position, true);
        }
        let (vx, vy) = cell.translate_coordinates(&self.view, x, y).unwrap_or((x, y));
        self.popover.set_pointing_to(Some(&gdk::Rectangle::new(vx as i32, vy as i32, 1, 1)));
        self.popover.popup();
    }
}

/// Right-click menu and drag source for one cell; both find their row through the list item,
/// since cells are recycled while scrolling.
fn attach_row_controllers<T: Row>(list: &Weak<FileList<T>>, cell: &gtk::Box, list_item: &gtk::ListItem) {
    let click = gtk::GestureClick::new();
    click.set_button(gdk::BUTTON_SECONDARY);
    {
        let (list, item, cell) = (list.clone(), list_item.downgrade(), cell.downgrade());
        click.connect_pressed(move |gesture, _, x, y| {
            let (Some(list), Some(item), Some(cell)) = (list.upgrade(), item.upgrade(), cell.upgrade()) else { return };
            gesture.set_state(gtk::EventSequenceState::Claimed);
            list.show_menu_at(cell.upcast_ref(), item.position(), x, y);
        });
    }
    cell.add_controller(click);

    let drag = gtk::DragSource::new();
    // Copy to the other panel, or move into a folder of this one.
    drag.set_actions(gdk::DragAction::COPY | gdk::DragAction::MOVE);
    {
        let (list, item) = (list.clone(), list_item.downgrade());
        drag.connect_prepare(move |_, _, _| {
            let (list, item) = (list.upgrade()?, item.upgrade()?);
            let row = list.items.borrow().get(item.position() as usize).cloned()?;
            if row.is_parent() {
                return None;
            }
            let token = list.drag_token.borrow().as_ref().and_then(|f| f(&row))?;
            *list.dragging.borrow_mut() = Some(token.clone());
            Some(gdk::ContentProvider::for_value(&DragToken(token).to_value()))
        });
    }
    {
        let list = list.clone();
        drag.connect_drag_end(move |_, _, _| {
            if let Some(list) = list.upgrade() {
                list.dragging.borrow_mut().take();
                list.highlight(None);
            }
        });
    }
    cell.add_controller(drag);
}
