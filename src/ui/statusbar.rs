//! Status bar: item count, selection and loading feedback.

use gtk::prelude::*;

/// Bottom bar with the entry count and current selection size.
#[derive(Clone)]
pub struct StatusBar {
    root: gtk::Box,
    items: gtk::Label,
    selection: gtk::Label,
    spinner: gtk::Spinner,
}

impl StatusBar {
    pub fn new() -> Self {
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        root.set_margin_start(8);
        root.set_margin_end(8);
        root.set_margin_top(4);
        root.set_margin_bottom(4);

        let spinner = gtk::Spinner::new();
        spinner.set_visible(false);

        let items = gtk::Label::new(None);

        let selection = gtk::Label::new(None);
        selection.set_hexpand(true);
        selection.set_halign(gtk::Align::End);
        selection.add_css_class("dim-label");

        root.append(&spinner);
        root.append(&items);
        root.append(&selection);

        Self {
            root,
            items,
            selection,
            spinner,
        }
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    pub fn set_counts(&self, total: u32, selected: u64) {
        let noun = if total == 1 { "item" } else { "items" };
        self.items.set_label(&format!("{total} {noun}"));

        if selected > 0 {
            self.selection.set_label(&format!("{selected} selected"));
        } else {
            self.selection.set_label("");
        }
    }

    pub fn set_loading(&self, loading: bool) {
        self.spinner.set_visible(loading);
        if loading {
            self.spinner.start();
        } else {
            self.spinner.stop();
        }
    }
}

impl Default for StatusBar {
    fn default() -> Self {
        Self::new()
    }
}
