//! Breadcrumb path bar and the Ctrl+L location entry.
//!
//! The bar is self-contained: crumbs and the entry trigger the `win.navigate`
//! action instead of calling into application state directly.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk::prelude::*;

/// Breadcrumb path bar with a toggleable text entry.
#[derive(Clone)]
pub struct PathBar {
    root: gtk::Stack,
    breadcrumbs: gtk::Box,
    entry: gtk::Entry,
    current: Rc<RefCell<PathBuf>>,
}

impl PathBar {
    pub fn new() -> Self {
        let root = gtk::Stack::new();
        root.set_hexpand(true);
        root.set_transition_type(gtk::StackTransitionType::None);

        let breadcrumbs = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        breadcrumbs.set_valign(gtk::Align::Center);

        let entry = gtk::Entry::new();
        entry.set_hexpand(true);
        entry.set_placeholder_text(Some("Location"));

        root.add_named(&breadcrumbs, Some("crumbs"));
        root.add_named(&entry, Some("entry"));
        root.set_visible_child_name("crumbs");

        let this = Self {
            root,
            breadcrumbs,
            entry,
            current: Rc::new(RefCell::new(PathBuf::new())),
        };

        let handle = this.clone();
        this.entry.connect_activate(move |entry| {
            let text = entry.text();
            if !text.trim().is_empty() {
                let _ = handle
                    .root
                    .activate_action("win.navigate", Some(&text.as_str().to_variant()));
            }
            handle.root.set_visible_child_name("crumbs");
        });

        let key = gtk::EventControllerKey::new();
        let root = this.root.clone();
        key.connect_key_pressed(move |_, keyval, _, _| {
            if keyval == gtk::gdk::Key::Escape {
                root.set_visible_child_name("crumbs");
                gtk::glib::Propagation::Stop
            } else {
                gtk::glib::Propagation::Proceed
            }
        });
        this.entry.add_controller(key);

        this
    }

    pub fn widget(&self) -> &gtk::Stack {
        &self.root
    }

    /// Rebuilds the breadcrumb for `path`.
    pub fn set_path(&self, path: &Path) {
        *self.current.borrow_mut() = path.to_path_buf();

        while let Some(child) = self.breadcrumbs.first_child() {
            self.breadcrumbs.remove(&child);
        }

        let mut accumulated = PathBuf::from("/");
        self.push_crumb("/", accumulated.clone());

        for component in path.components() {
            match component {
                std::path::Component::RootDir => continue,
                std::path::Component::Normal(name) => {
                    accumulated.push(name);
                    self.push_crumb(&name.to_string_lossy(), accumulated.clone());
                }
                std::path::Component::ParentDir => {
                    accumulated.pop();
                }
                std::path::Component::CurDir | std::path::Component::Prefix(_) => {}
            }
        }
    }

    fn push_crumb(&self, label: &str, target: PathBuf) {
        if self.breadcrumbs.first_child().is_some() {
            let separator = gtk::Label::new(Some("›"));
            separator.add_css_class("dim-label");
            separator.set_margin_start(2);
            separator.set_margin_end(2);
            self.breadcrumbs.append(&separator);
        }

        let button = gtk::Button::with_label(label);
        button.add_css_class("flat");
        button.set_valign(gtk::Align::Center);
        button.set_action_name(Some("win.navigate"));
        let target = target.to_string_lossy().to_string().to_variant();
        button.set_action_target_value(Some(&target));
        self.breadcrumbs.append(&button);
    }

    /// Shows the location entry with the current path selected.
    pub fn show_entry(&self) {
        self.entry
            .set_text(&self.current.borrow().to_string_lossy());
        self.root.set_visible_child_name("entry");
        self.entry.grab_focus();
        self.entry.select_region(0, -1);
    }
}

impl Default for PathBar {
    fn default() -> Self {
        Self::new()
    }
}
