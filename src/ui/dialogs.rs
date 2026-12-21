//! Dialogs: confirmations, text prompts, conflicts, progress and results.

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gio, glib};

use crate::filesystem::entry::{format_date, format_permissions, format_size};
use crate::filesystem::ops::{ConflictChoice, Summary};

/// Shows a modal error dialog attached to `parent`.
pub fn show_error(parent: &impl IsA<gtk::Window>, message: &str, detail: Option<&str>) {
    let dialog = gtk::AlertDialog::builder()
        .message(message)
        .modal(true)
        .build();
    if let Some(detail) = detail {
        dialog.set_detail(detail);
    }
    dialog.show(Some(parent));
}

/// Asks for confirmation before running `on_confirm`.
pub fn confirm<F>(
    parent: &impl IsA<gtk::Window>,
    message: &str,
    detail: &str,
    action_label: &str,
    on_confirm: F,
) where
    F: FnOnce() + 'static,
{
    let dialog = gtk::AlertDialog::builder()
        .message(message)
        .detail(detail)
        .modal(true)
        .build();
    dialog.set_buttons(&["Cancel", action_label]);
    dialog.set_cancel_button(0);
    dialog.set_default_button(0);

    dialog.choose(Some(parent), None::<&gio::Cancellable>, move |result| {
        if matches!(result, Ok(1)) {
            on_confirm();
        }
    });
}

/// Asks what to do about existing destinations.
pub fn choose_conflict<F>(parent: &impl IsA<gtk::Window>, count: usize, on_choice: F)
where
    F: FnOnce(ConflictChoice) + 'static,
{
    let message = if count == 1 {
        "1 item already exists".to_string()
    } else {
        format!("{count} items already exist")
    };

    let dialog = gtk::AlertDialog::builder()
        .message(message)
        .detail("Choose what to do with the existing items.")
        .modal(true)
        .build();
    dialog.set_buttons(&["Cancel", "Skip", "Keep Both", "Replace"]);
    dialog.set_cancel_button(0);
    dialog.set_default_button(0);

    dialog.choose(Some(parent), None::<&gio::Cancellable>, move |result| {
        let choice = match result {
            Ok(1) => ConflictChoice::Skip,
            Ok(2) => ConflictChoice::KeepBoth,
            Ok(3) => ConflictChoice::Replace,
            _ => ConflictChoice::Cancel,
        };
        on_choice(choice);
    });
}

/// Shows the outcome of an operation that failed or was cancelled.
pub fn show_operation_result(parent: &impl IsA<gtk::Window>, summary: &Summary) {
    let message = if summary.cancelled {
        "Operation cancelled"
    } else {
        "Operation finished with errors"
    };

    let mut detail = format!("{} item(s) processed.", summary.succeeded);
    for (path, error) in summary.errors.iter().take(8) {
        detail.push_str(&format!("\n{}: {error}", path.display()));
    }
    if summary.errors.len() > 8 {
        detail.push_str("\n…");
    }

    let dialog = gtk::AlertDialog::builder()
        .message(message)
        .detail(detail)
        .modal(true)
        .build();
    dialog.show(Some(parent));
}

/// Small modal text prompt. The window is destroyed after submit or cancel.
pub fn text_prompt<F>(
    parent: &impl IsA<gtk::Window>,
    title: &str,
    initial: &str,
    action_label: &str,
    on_submit: F,
) where
    F: FnOnce(String) + 'static,
{
    let window = gtk::Window::builder()
        .title(title)
        .transient_for(parent)
        .modal(true)
        .destroy_with_parent(true)
        .resizable(false)
        .default_width(380)
        .build();

    let header = gtk::HeaderBar::new();
    header.set_title_widget(Some(&gtk::Label::new(Some(title))));
    window.set_titlebar(Some(&header));

    let entry = gtk::Entry::new();
    entry.set_text(initial);
    entry.select_region(0, -1);

    let cancel = gtk::Button::with_label("Cancel");
    let submit = gtk::Button::with_label(action_label);
    submit.add_css_class("suggested-action");

    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    buttons.set_halign(gtk::Align::End);
    buttons.append(&cancel);
    buttons.append(&submit);

    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    content.set_margin_top(12);
    content.set_margin_bottom(12);
    content.set_margin_start(12);
    content.set_margin_end(12);
    content.append(&entry);
    content.append(&buttons);
    window.set_child(Some(&content));

    let callback: Rc<RefCell<Option<F>>> = Rc::new(RefCell::new(Some(on_submit)));

    let submit_action: Rc<dyn Fn()> = {
        let entry = entry.clone();
        let window = window.clone();
        let callback = Rc::clone(&callback);
        Rc::new(move || {
            let text = entry.text().to_string();
            window.destroy();
            if let Some(callback) = callback.borrow_mut().take() {
                callback(text);
            }
        })
    };

    let handler = Rc::clone(&submit_action);
    submit.connect_clicked(move |_| handler());

    let handler = Rc::clone(&submit_action);
    entry.connect_activate(move |_| handler());

    let window_handle = window.clone();
    cancel.connect_clicked(move |_| window_handle.destroy());

    window.present();
    entry.grab_focus();
}

/// Modal progress window that only appears if the operation takes longer
/// than 150 ms.
pub struct ProgressDialog {
    window: gtk::Window,
    bar: gtk::ProgressBar,
    label: gtk::Label,
    cancel: gtk::Button,
    finished: Cell<bool>,
}

impl ProgressDialog {
    pub fn new(parent: &impl IsA<gtk::Window>, title: &str) -> Rc<Self> {
        let window = gtk::Window::builder()
            .title(title)
            .transient_for(parent)
            .modal(true)
            .resizable(false)
            .default_width(380)
            .build();

        let header = gtk::HeaderBar::new();
        header.set_title_widget(Some(&gtk::Label::new(Some(title))));
        window.set_titlebar(Some(&header));

        let label = gtk::Label::new(None);
        label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        label.set_halign(gtk::Align::Start);

        let bar = gtk::ProgressBar::new();
        bar.set_show_text(false);

        let cancel = gtk::Button::with_label("Cancel");
        let cancel_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        cancel_box.set_halign(gtk::Align::End);
        cancel_box.append(&cancel);

        let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
        content.set_margin_top(16);
        content.set_margin_bottom(16);
        content.set_margin_start(16);
        content.set_margin_end(16);
        content.append(&label);
        content.append(&bar);
        content.append(&cancel_box);
        window.set_child(Some(&content));

        let dialog = Rc::new(Self {
            window,
            bar,
            label,
            cancel,
            finished: Cell::new(false),
        });

        let handle = Rc::clone(&dialog);
        glib::timeout_add_local_once(Duration::from_millis(150), move || {
            if !handle.finished.get() {
                handle.window.present();
            }
        });

        dialog
    }

    pub fn set_progress(&self, fraction: Option<f64>, text: &str) {
        match fraction {
            Some(fraction) => self.bar.set_fraction(fraction.clamp(0.0, 1.0)),
            None => self.bar.pulse(),
        }
        self.label.set_label(text);
    }

    pub fn connect_cancel<F: Fn() + 'static>(&self, on_cancel: F) {
        self.cancel.connect_clicked(move |_| on_cancel());
    }

    pub fn finish(&self) {
        self.finished.set(true);
        self.window.close();
    }
}

/// Reads `path` asynchronously and shows its basic properties.
pub fn show_properties<P: IsA<gtk::Window>>(parent: &P, path: &Path) {
    let parent = parent.clone().upcast::<gtk::Window>();
    let file = gio::File::for_path(path);
    let path = path.to_path_buf();

    file.query_info_async(
        "standard::name,standard::display-name,standard::type,standard::size,\
standard::content-type,time::modified,unix::mode",
        gio::FileQueryInfoFlags::NONE,
        glib::Priority::DEFAULT,
        None::<&gio::Cancellable>,
        move |result| match result {
            Ok(info) => build_properties(&parent, &path, &info),
            Err(error) => show_error(&parent, "Cannot read properties", Some(&error.to_string())),
        },
    );
}

fn build_properties(parent: &gtk::Window, path: &Path, info: &gio::FileInfo) {
    let window = gtk::Window::builder()
        .title("Properties")
        .transient_for(parent)
        .modal(true)
        .resizable(false)
        .destroy_with_parent(true)
        .build();

    let header = gtk::HeaderBar::new();
    header.set_title_widget(Some(&gtk::Label::new(Some("Properties"))));
    window.set_titlebar(Some(&header));

    let grid = gtk::Grid::builder()
        .row_spacing(6)
        .column_spacing(12)
        .margin_top(16)
        .margin_bottom(16)
        .margin_start(16)
        .margin_end(16)
        .build();

    let mut row = 0;
    let mut add_row = |label: &str, value: &str| {
        let name = gtk::Label::new(Some(label));
        name.add_css_class("dim-label");
        name.set_halign(gtk::Align::Start);

        let value = gtk::Label::new(Some(value));
        value.set_halign(gtk::Align::Start);
        value.set_xalign(0.0);
        value.set_hexpand(true);
        value.set_wrap(true);
        value.set_selectable(true);

        grid.attach(&name, 0, row, 1, 1);
        grid.attach(&value, 1, row, 1, 1);
        row += 1;
    };

    add_row("Name", &info.display_name());
    add_row("Path", &path.display().to_string());

    let kind = if info.file_type() == gio::FileType::Directory {
        "Folder".to_string()
    } else {
        info.content_type()
            .map(|kind| kind.to_string())
            .unwrap_or_else(|| "File".to_string())
    };
    add_row("Type", &kind);

    let size = info.size();
    let size = if info.file_type() == gio::FileType::Directory {
        "—".to_string()
    } else {
        format!("{} ({size} bytes)", format_size(size as u64))
    };
    add_row("Size", &size);

    add_row("Modified", &format_date(info.modification_date_time()));

    let permissions = if info.has_attribute("unix::mode") {
        let mode = info.attribute_uint32("unix::mode");
        format!("{} ({:03o})", format_permissions(mode), mode & 0o777)
    } else {
        "—".to_string()
    };
    add_row("Permissions", &permissions);

    let close = gtk::Button::with_label("Close");
    close.set_halign(gtk::Align::End);
    close.set_margin_start(16);
    close.set_margin_end(16);
    close.set_margin_bottom(16);

    let window_handle = window.clone();
    close.connect_clicked(move |_| window_handle.close());

    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.append(&grid);
    content.append(&close);
    window.set_child(Some(&content));

    window.present();
}
