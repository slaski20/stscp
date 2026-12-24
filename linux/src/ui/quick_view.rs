// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

//! The quick view panel under the file panels (Ctrl+Y; port of `QuickViewPanel.swift`): it follows
//! the selection of the active panel and shows text and logs (logs from their end) or images,
//! without an external editor. Markdown files are shown rendered (Source shows the text). Remote files are read with a bounded `head`/`tail`; remote
//! images are downloaded into a private temporary folder that is removed right after loading.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gdk, glib};

use crate::ai_preview;
use crate::background::blocking;
use crate::markdown::{self, Block, Span};
use crate::quick_view::{self, Kind, IMAGE_LIMIT, TEXT_LIMIT};
use crate::ssh::SshSession;

/// What the panel should show.
#[derive(Clone)]
pub enum Target {
    Nothing,
    Local { path: PathBuf, is_directory: bool },
    Remote { session: Arc<SshSession>, path: String, is_directory: bool, size: Option<u64> },
}

impl Target {
    /// Changes when the shown item or its listing (size, time) changes.
    fn key(&self, stamp: &str) -> String {
        match self {
            Self::Nothing => String::new(),
            Self::Local { path, .. } => format!("l:{}:{stamp}", path.display()),
            Self::Remote { session, path, .. } => format!("r:{:p}:{path}:{stamp}", Arc::as_ptr(session)),
        }
    }

    fn name(&self) -> String {
        match self {
            Self::Nothing => String::new(),
            Self::Local { path, .. } => path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            Self::Remote { path, .. } => crate::remote_path::name(path),
        }
    }
}

enum Content {
    /// Text, the note under the title, and whether to show its end (logs).
    Text(String, String, bool),
    /// Markdown text and the note.
    Markdown(String, String),
    Image(PathBuf, bool, String),
    Message(String),
}

pub struct QuickView {
    pub widget: gtk::Box,
    title: gtk::Label,
    note: gtk::Label,
    /// Shows the Markdown text instead of the rendering.
    source: gtk::ToggleButton,
    markdown: RefCell<Option<String>>,
    stack: gtk::Stack,
    text: gtk::TextView,
    text_scroll: gtk::ScrolledWindow,
    picture: gtk::Picture,
    message: gtk::Label,
    shown: RefCell<String>,
    request: Cell<u64>,
}

impl QuickView {
    pub fn new() -> Rc<Self> {
        let widget = gtk::Box::new(gtk::Orientation::Vertical, 4);
        widget.set_margin_start(8);
        widget.set_margin_end(8);
        widget.set_margin_top(4);
        widget.set_margin_bottom(4);
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let title = gtk::Label::new(Some("Quick View"));
        title.add_css_class("heading");
        title.set_xalign(0.0);
        title.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        let note = gtk::Label::new(None);
        note.add_css_class("dim-label");
        note.add_css_class("caption");
        note.set_hexpand(true);
        note.set_xalign(0.0);
        let source = gtk::ToggleButton::with_label("Source");
        source.add_css_class("flat");
        source.add_css_class("caption");
        source.set_tooltip_text(Some("Show the Markdown text instead of the rendered view"));
        source.set_visible(false);
        header.append(&title);
        header.append(&note);
        header.append(&source);
        widget.append(&header);

        let text = gtk::TextView::new();
        text.set_editable(false);
        text.set_cursor_visible(false);
        text.set_monospace(true);
        text.set_wrap_mode(gtk::WrapMode::None);
        markdown_tags(&text.buffer().tag_table());
        let text_scroll = gtk::ScrolledWindow::builder().child(&text).vexpand(true).build();
        let picture = gtk::Picture::new();
        picture.set_can_shrink(true);
        picture.set_vexpand(true);
        let message = gtk::Label::new(Some("Select a file to see it here."));
        message.add_css_class("dim-label");
        message.set_wrap(true);
        let stack = gtk::Stack::new();
        stack.add_named(&text_scroll, Some("text"));
        stack.add_named(&picture, Some("image"));
        stack.add_named(&message, Some("message"));
        stack.set_visible_child_name("message");
        stack.set_vexpand(true);
        widget.append(&stack);
        let view = Rc::new(Self {
            widget,
            title,
            note,
            source,
            markdown: RefCell::new(None),
            stack,
            text,
            text_scroll,
            picture,
            message,
            shown: RefCell::new(String::new()),
            request: Cell::new(0),
        });
        let weak = Rc::downgrade(&view);
        view.source.connect_toggled(move |_| {
            if let Some(view) = weak.upgrade() {
                view.show_markdown();
            }
        });
        view
    }

    /// Shows `target` (after a short pause, so moving through a list stays quick). `stamp`
    /// identifies the listed version, e.g. size and time, so a changed file is read again.
    pub fn show(self: &Rc<Self>, target: Target, stamp: &str) {
        if !self.widget.is_visible() {
            return;
        }
        let key = target.key(stamp);
        if *self.shown.borrow() == key {
            return;
        }
        *self.shown.borrow_mut() = key;
        let request = self.request.get() + 1;
        self.request.set(request);
        let name = target.name();
        self.title.set_text(if name.is_empty() { "Quick View" } else { &name });
        self.note.set_text("");
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            glib::timeout_future(Duration::from_millis(120)).await;
            if weak.upgrade().map_or(true, |v| v.request.get() != request) {
                return;
            }
            let content = load(target).await;
            let Some(view) = weak.upgrade() else { return };
            if view.request.get() != request {
                if let Content::Image(path, true, _) = &content {
                    remove_copy(path);
                }
                return;
            }
            view.display(content);
        });
    }

    /// Forgets the shown item, e.g. when the panel is opened again.
    pub fn reset(&self) {
        self.shown.borrow_mut().clear();
    }

    fn display(&self, content: Content) {
        if !matches!(content, Content::Markdown(..)) {
            self.markdown.borrow_mut().take();
            self.source.set_visible(false);
        }
        match content {
            Content::Markdown(text, note) => {
                *self.markdown.borrow_mut() = Some(text);
                self.note.set_text(&note);
                self.source.set_visible(true);
                self.show_markdown();
            }
            Content::Text(text, note, at_end) => {
                self.set_plain_layout(true);
                self.text.buffer().set_text(&text);
                self.note.set_text(&note);
                self.stack.set_visible_child_name("text");
                // Logs are read from their end: show the newest lines once laid out.
                let adjustment = self.text_scroll.vadjustment();
                glib::timeout_add_local_once(Duration::from_millis(80), move || {
                    let value = if at_end { adjustment.upper() - adjustment.page_size() } else { 0.0 };
                    adjustment.set_value(value);
                });
            }
            Content::Image(path, temporary, note) => {
                match gdk::Texture::from_filename(&path) {
                    Ok(texture) => {
                        self.picture.set_paintable(Some(&texture));
                        self.note.set_text(&format!("{note}, {} × {} px", texture.width(), texture.height()));
                        self.stack.set_visible_child_name("image");
                    }
                    Err(_) => self.show_message("This image format cannot be shown."),
                }
                if temporary {
                    remove_copy(&path);
                }
            }
            Content::Message(text) => self.show_message(&text),
        }
    }

    /// Plain text in a fixed-width font, or the reading layout of rendered Markdown.
    fn set_plain_layout(&self, plain: bool) {
        self.text.set_monospace(plain);
        self.text.set_wrap_mode(if plain { gtk::WrapMode::None } else { gtk::WrapMode::WordChar });
        let margin = if plain { 0 } else { 14 };
        self.text.set_left_margin(margin);
        self.text.set_right_margin(margin);
        self.text.set_top_margin(if plain { 0 } else { 8 });
        self.text.set_bottom_margin(if plain { 0 } else { 12 });
    }

    /// The stored Markdown, rendered or (Source) as text.
    fn show_markdown(&self) {
        let Some(text) = self.markdown.borrow().clone() else { return };
        let buffer = self.text.buffer();
        if self.source.is_active() {
            self.set_plain_layout(true);
            buffer.set_text(&text);
        } else {
            self.set_plain_layout(false);
            render_markdown(&buffer, &markdown::parse(&text));
        }
        self.stack.set_visible_child_name("text");
        let adjustment = self.text_scroll.vadjustment();
        glib::timeout_add_local_once(Duration::from_millis(80), move || adjustment.set_value(0.0));
    }

    fn show_message(&self, text: &str) {
        self.message.set_text(text);
        self.picture.set_paintable(gdk::Paintable::NONE);
        self.stack.set_visible_child_name("message");
    }

}

fn remove_copy(path: &std::path::Path) {
    if let Some(folder) = path.parent() {
        let _ = std::fs::remove_dir_all(folder);
    }
}

async fn load(target: Target) -> Content {
    let name = target.name();
    let from_end = quick_view::reads_from_end(&name);
    let note = |size: u64, shown: usize| quick_view::note(size, shown, from_end, |n| glib::format_size(n).to_string());
    match target {
        Target::Nothing => Content::Message("Select a file to see it here.".into()),
        Target::Local { is_directory: true, .. } | Target::Remote { is_directory: true, .. } => {
            Content::Message("A folder. Open it to see what is inside.".into())
        }
        Target::Local { path, .. } => {
            if quick_view::kind(&name) == Kind::Image {
                let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                if size > IMAGE_LIMIT {
                    return Content::Message(format!("This image is too large for the quick view ({}).", glib::format_size(size)));
                }
                return Content::Image(path, false, glib::format_size(size).to_string());
            }
            match blocking(move || ai_preview::read_local(&path, TEXT_LIMIT, from_end)).await {
                Ok((text, size)) => match quick_view::text(&text, size, from_end) {
                    Ok(shown) => text_content(&name, shown, note(size, text.len()), from_end),
                    Err(message) => Content::Message(message),
                },
                Err(error) => Content::Message(error),
            }
        }
        Target::Remote { session, path, size, .. } => {
            if quick_view::kind(&name) == Kind::Image {
                if size.is_some_and(|s| s > IMAGE_LIMIT) {
                    return Content::Message(format!(
                        "This image is too large for the quick view ({}).",
                        glib::format_size(size.unwrap_or(0))
                    ));
                }
                let label = size.map(|s| glib::format_size(s).to_string()).unwrap_or_default();
                return match blocking(move || session.download_preview_copy(&path)).await {
                    Ok(copy) => Content::Image(copy, true, label),
                    Err(error) => Content::Message(error.to_string()),
                };
            }
            match blocking(move || session.read_sample(&path, TEXT_LIMIT, from_end)).await {
                Ok((text, size)) => match quick_view::text(&text, size, from_end) {
                    Ok(shown) => text_content(&name, shown, note(size, text.len()), from_end),
                    Err(message) => Content::Message(message),
                },
                Err(error) => Content::Message(error.to_string()),
            }
        }
    }
}

fn text_content(name: &str, text: String, note: String, from_end: bool) -> Content {
    if markdown::is_markdown(name) && !from_end {
        Content::Markdown(text, note)
    } else {
        Content::Text(text, note, from_end)
    }
}

// MARK: Markdown rendering

/// Warm accent for links, list markers and inline code, darker on light themes so it keeps
/// 4.5:1 contrast on both.
fn accent() -> &'static str {
    crate::ui::themed("#b0502c", "#e8906f")
}
/// Neutral tints that work on light and dark themes.
const TINT: &str = "rgba(127,127,127,0.13)";
const DIM: &str = "rgba(127,127,127,1.0)";
const MAX_DEPTH: usize = 6;

fn rgba(spec: &str) -> gdk::RGBA {
    gdk::RGBA::parse(spec).unwrap_or(gdk::RGBA::BLACK)
}

/// The tags of the rendered view; later tags win, so `md-body` comes first.
fn markdown_tags(table: &gtk::TextTagTable) {
    let tag = |name: &str| {
        let tag = gtk::TextTag::new(Some(name));
        table.add(&tag);
        tag
    };
    let body = tag("md-body");
    body.set_family(Some("Serif"));
    body.set_scale(1.05);
    body.set_pixels_below_lines(10);
    body.set_pixels_inside_wrap(3);
    for (level, scale) in [(1, 1.55), (2, 1.32), (3, 1.15), (4, 1.05), (5, 1.0), (6, 0.95)] {
        let heading = tag(&format!("md-h{level}"));
        heading.set_weight(700);
        heading.set_scale(scale);
        heading.set_pixels_above_lines(if level <= 2 { 14 } else { 8 });
        heading.set_pixels_below_lines(if level <= 2 { 8 } else { 4 });
    }
    for depth in 0..=MAX_DEPTH {
        let indent = tag(&format!("md-indent-{depth}"));
        indent.set_left_margin(26 + 22 * depth as i32);
        indent.set_indent(-18);
        indent.set_pixels_below_lines(4);
    }
    let quote = tag("md-quote");
    quote.set_left_margin(10);
    quote.set_style(gtk::pango::Style::Italic);
    quote.set_foreground_rgba(Some(&rgba(DIM)));
    let bar = tag("md-quote-bar");
    bar.set_foreground_rgba(Some(&rgba(accent())));
    bar.set_style(gtk::pango::Style::Normal);
    let marker = tag("md-marker");
    marker.set_foreground_rgba(Some(&rgba(accent())));
    marker.set_weight(700);
    let block = |name: &str| {
        let block = tag(name);
        block.set_family(Some("Monospace"));
        block.set_scale(0.92);
        block.set_paragraph_background_rgba(Some(&rgba(TINT)));
        block.set_left_margin(12);
        block.set_right_margin(12);
        block.set_pixels_below_lines(0);
        block.set_pixels_inside_wrap(0);
        block.set_wrap_mode(gtk::WrapMode::None);
        block
    };
    block("md-codeblock");
    block("md-table");
    let language = block("md-codelang");
    language.set_family(Some("Sans"));
    language.set_scale(0.78);
    language.set_foreground_rgba(Some(&rgba(DIM)));
    language.set_pixels_above_lines(2);
    let gap = tag("md-gap");
    gap.set_scale(0.5);
    gap.set_pixels_below_lines(4);
    let rule = tag("md-rule");
    rule.set_justification(gtk::Justification::Center);
    rule.set_foreground_rgba(Some(&rgba(DIM)));
    rule.set_pixels_above_lines(4);
    rule.set_pixels_below_lines(12);
    tag("md-bold").set_weight(700);
    tag("md-italic").set_style(gtk::pango::Style::Italic);
    tag("md-strike").set_strikethrough(true);
    let link = tag("md-link");
    link.set_foreground_rgba(Some(&rgba(accent())));
    link.set_underline(gtk::pango::Underline::Single);
    let code = tag("md-code");
    code.set_family(Some("Monospace"));
    code.set_scale(0.9);
    code.set_background_rgba(Some(&rgba("rgba(127,127,127,0.18)")));
    code.set_foreground_rgba(Some(&rgba(accent())));
}

fn insert(buffer: &gtk::TextBuffer, text: &str, tags: &[&str]) {
    buffer.insert_with_tags_by_name(&mut buffer.end_iter(), text, tags);
}

fn insert_spans(buffer: &gtk::TextBuffer, spans: &[Span], block: &[&str]) {
    for span in spans {
        let mut tags = block.to_vec();
        let style = span.style;
        for (on, name) in [
            (style.bold, "md-bold"),
            (style.italic, "md-italic"),
            (style.strike, "md-strike"),
            (style.link, "md-link"),
            (style.code, "md-code"),
        ] {
            if on {
                tags.push(name);
            }
        }
        insert(buffer, &span.text, &tags);
    }
    insert(buffer, "\n", block);
}

/// Rows of a table with padded columns, the header first, then a line under it.
fn table_lines(header: &[String], rows: &[Vec<String>]) -> Vec<String> {
    let width = |s: &str| s.chars().count();
    let mut widths: Vec<usize> = header.iter().map(|h| width(h)).collect();
    for row in rows {
        for (index, cell) in row.iter().enumerate().take(widths.len()) {
            widths[index] = widths[index].max(width(cell));
        }
    }
    let line = |cells: &[String]| {
        cells
            .iter()
            .zip(&widths)
            .map(|(cell, &w)| format!("{cell}{}", " ".repeat(w - width(cell))))
            .collect::<Vec<_>>()
            .join("  │  ")
    };
    let mut lines = vec![line(header)];
    lines.push(widths.iter().map(|&w| "─".repeat(w)).collect::<Vec<_>>().join("──┼──"));
    lines.extend(rows.iter().map(|row| line(row)));
    lines
}

fn render_markdown(buffer: &gtk::TextBuffer, blocks: &[Block]) {
    buffer.set_text("");
    for block in blocks {
        match block {
            Block::Heading(level, spans) => {
                let heading = format!("md-h{level}");
                insert_spans(buffer, spans, &["md-body", &heading]);
            }
            Block::Paragraph(spans) => insert_spans(buffer, spans, &["md-body"]),
            Block::Item { depth, marker, spans } => {
                let indent = format!("md-indent-{}", (*depth).min(MAX_DEPTH));
                insert(buffer, &format!("{marker}  "), &["md-body", &indent, "md-marker"]);
                insert_spans(buffer, spans, &["md-body", &indent]);
            }
            Block::Quote(spans) => {
                insert(buffer, "▎ ", &["md-body", "md-quote", "md-quote-bar"]);
                insert_spans(buffer, spans, &["md-body", "md-quote"]);
            }
            Block::Code { language, text } => {
                insert(buffer, &format!("{language}\n"), &["md-body", "md-codelang"]);
                insert(buffer, &format!("{text}\n"), &["md-body", "md-codeblock"]);
                insert(buffer, " \n", &["md-body", "md-codeblock", "md-gap"]);
                insert(buffer, "\n", &["md-body", "md-gap"]);
            }
            Block::Table { header, rows } => {
                let lines = table_lines(header, rows);
                insert(buffer, " \n", &["md-body", "md-table", "md-gap"]);
                for (index, line) in lines.iter().enumerate() {
                    let tags: &[&str] = if index == 0 { &["md-body", "md-table", "md-bold"] } else { &["md-body", "md-table"] };
                    insert(buffer, &format!("{line}\n"), tags);
                }
                insert(buffer, " \n", &["md-body", "md-table", "md-gap"]);
                insert(buffer, "\n", &["md-body", "md-gap"]);
            }
            Block::Rule => insert(buffer, &format!("{}\n", "─".repeat(24)), &["md-body", "md-rule"]),
        }
    }
    // No empty line at the end.
    let mut end = buffer.end_iter();
    let mut last = end;
    if last.backward_char() && last.char() == '\n' {
        buffer.delete(&mut last, &mut end);
    }
}

#[cfg(test)]
mod tests {
    use super::table_lines;

    #[test]
    fn table_columns_are_padded() {
        let lines = table_lines(&["a".into(), "long".into()], &[vec!["wide cell".into(), "x".into()]]);
        assert_eq!(lines[0], "a          │  long");
        assert_eq!(lines[1], "───────────┼──────");
        assert_eq!(lines[2], "wide cell  │  x   ");
    }
}
