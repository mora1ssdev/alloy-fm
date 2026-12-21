//! Application lifecycle, shared state and the actions that tie widgets to
//! file-system behaviour.

use std::cell::{Cell, RefCell};
use std::fs::OpenOptions;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, atomic::Ordering};
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gio, glib};

use crate::config::{Config, DeleteMode, SortField, ThemeMode, ViewMode};
use crate::filesystem::clipboard::{Clipboard, ClipboardMode};
use crate::filesystem::entry::{self, SortKey};
use crate::filesystem::ops::{self, OpEvent, OpKind};
use crate::navigation::History;
use crate::preview::{ImageEntry, Viewer};
use crate::thumbnails::{self, Priority, Service, Thumbnail, ThumbnailKey};
use crate::ui::Debounce;
use crate::ui::dialogs;
use crate::ui::file_view::FileView;
use crate::ui::pathbar::PathBar;
use crate::ui::preview::PreviewPane;
use crate::ui::statusbar::StatusBar;

const PREVIEW_WIDTH: i32 = 280;

/// Everything the main window needs. Lives as long as the application: the
/// action handlers hold a strong reference to it.
pub struct App {
    pub window: gtk::ApplicationWindow,
    pathbar: PathBar,
    file_view: FileView,
    statusbar: StatusBar,
    search_bar: gtk::SearchBar,
    search_entry: gtk::SearchEntry,
    content_stack: gtk::Stack,
    empty_icon: gtk::Image,
    empty_label: gtk::Label,
    preview: PreviewPane,
    thumbnails: Rc<Service>,
    preview_key: RefCell<Option<ThumbnailKey>>,
    preview_visible: Cell<bool>,
    preview_debounce: Debounce,
    viewer: RefCell<Option<Rc<Viewer>>>,
    history: RefCell<History>,
    current: RefCell<PathBuf>,
    clipboard: RefCell<Clipboard>,
    search_debounce: Debounce,
    navigate_debounce: Debounce,
    config: Rc<RefCell<Config>>,
    config_valid: Cell<bool>,
}

#[derive(Clone, Copy)]
enum HistoryMode {
    /// Record this location in the back/forward history.
    Record,
    /// The history cursor already points here.
    Keep,
}

/// Called when the application is launched or activated again.
pub fn activate(app: &gtk::Application) {
    if let Some(window) = app.active_window() {
        window.present();
        return;
    }

    let browser = App::new(app, None);
    browser.window.present();
    crate::mark("window presented");
}

/// Called when files or directories are passed on the command line.
pub fn open(app: &gtk::Application, files: &[gio::File], _hint: &str) {
    let target = files
        .iter()
        .find_map(|file| file.path())
        .unwrap_or_else(glib::home_dir);

    if let Some(window) = app.active_window() {
        let target = target.to_string_lossy().to_string();
        let _ = window.activate_action("win.navigate", Some(&target.to_variant()));
        window.present();
    } else {
        let browser = App::new(app, Some(target));
        browser.window.present();
        crate::mark("window presented");
    }
}

impl App {
    fn new(application: &gtk::Application, requested: Option<PathBuf>) -> Rc<Self> {
        let (config, warning) = Config::load();
        let config = Rc::new(RefCell::new(config));

        let cache_dir = glib::user_cache_dir().join("alloy").join("thumbnails");
        let (memory_mb, disk_mb) = {
            let config = config.borrow();
            (
                config.thumbnails.memory_cache_mb,
                config.thumbnails.disk_cache_mb,
            )
        };
        let thumbnails = Service::with_cache_dir(
            cache_dir,
            memory_mb as usize * 1024 * 1024,
            disk_mb * 1024 * 1024,
        );

        let view_options = {
            let config = config.borrow();
            crate::ui::file_view::ViewOptions {
                icon_size: config.view.icon_size,
                thumbnails_enabled: config.thumbnails.enabled,
                thumbnail_max_px: config.thumbnails.max_px,
            }
        };
        let widgets = crate::ui::window::build(application, Rc::clone(&thumbnails), view_options);

        let browser = Rc::new(Self {
            window: widgets.window,
            pathbar: widgets.pathbar,
            file_view: widgets.file_view,
            statusbar: widgets.statusbar,
            search_bar: widgets.search_bar,
            search_entry: widgets.search_entry,
            content_stack: widgets.content_stack,
            empty_icon: widgets.empty_icon,
            empty_label: widgets.empty_label,
            preview: widgets.preview,
            thumbnails,
            preview_key: RefCell::new(None),
            preview_visible: Cell::new(true),
            preview_debounce: Debounce::default(),
            viewer: RefCell::new(None),
            history: RefCell::new(History::default()),
            current: RefCell::new(PathBuf::new()),
            clipboard: RefCell::new(Clipboard::default()),
            search_debounce: Debounce::default(),
            navigate_debounce: Debounce::default(),
            config,
            config_valid: Cell::new(warning.is_none()),
        });

        browser.apply_config();
        browser.register_actions();
        browser.connect_signals();
        browser.start_thumbnail_consumer();

        let start = requested.unwrap_or_else(|| {
            let start_dir = browser.config.borrow().general.start_dir.clone();
            crate::navigation::expand_path(&start_dir)
        });
        browser.navigate(start, HistoryMode::Record);

        if let Some(warning) = warning {
            let window = browser.window.clone();
            glib::timeout_add_local_once(Duration::ZERO, move || {
                dialogs::show_error(&window, "Invalid configuration", Some(&warning));
            });
        }

        browser
    }

    /// Applies settings that only affect startup.
    fn apply_config(&self) {
        let (show_hidden, grid, preview, sort, theme) = {
            let config = self.config.borrow();
            (
                config.general.show_hidden,
                config.view.mode == ViewMode::Grid,
                config.view.preview,
                config.view.sort_state(),
                config.theme.mode,
            )
        };
        self.file_view.set_show_hidden(show_hidden);
        self.file_view.set_mode(grid);
        self.file_view.apply_sort(sort);
        self.preview.widget().set_visible(preview);
        self.preview_visible.set(preview);
        apply_theme(theme);
    }

    fn save_config(&self) {
        if !self.config_valid.get() {
            return;
        }
        if let Err(error) = self.config.borrow().save() {
            eprintln!("alloy: cannot save configuration: {error}");
        }
    }

    fn register_actions(self: &Rc<Self>) {
        self.install_action("back", |browser| browser.go_back());
        self.install_action("forward", |browser| browser.go_forward());
        self.install_action("up", |browser| browser.go_up());
        self.install_action("refresh", |browser| browser.refresh());
        self.install_action("location", |browser| browser.pathbar.show_entry());
        self.install_action("search", |browser| browser.show_search());
        self.install_action("properties", |browser| browser.show_properties());
        self.install_action("toggle-preview", |browser| browser.toggle_preview());
        self.install_action("open", |browser| browser.open_selected());
        self.install_action("select-all", |browser| {
            let _ = browser.file_view.selection.select_all();
        });
        self.install_action("copy", |browser| {
            browser.stage_selection(ClipboardMode::Copy);
        });
        self.install_action("cut", |browser| {
            browser.stage_selection(ClipboardMode::Cut);
        });
        self.install_action("paste", |browser| browser.paste());
        self.install_action("rename", |browser| browser.rename_selected());
        self.install_action("delete", |browser| {
            let permanent = browser.config.borrow().general.delete_mode == DeleteMode::Permanent;
            browser.delete_selection(permanent);
        });
        self.install_action("delete-permanent", |browser| {
            browser.delete_selection(true);
        });
        self.install_action("new-folder", |browser| browser.create_new(true));
        self.install_action("new-file", |browser| browser.create_new(false));

        for (name, key) in [
            ("sort-name", SortKey::Name),
            ("sort-size", SortKey::Size),
            ("sort-type", SortKey::Type),
            ("sort-date", SortKey::Date),
        ] {
            self.install_action(name, move |browser| {
                browser.file_view.cycle_sort(key);
                let state = browser.file_view.sort_state();
                {
                    let mut config = browser.config.borrow_mut();
                    config.view.sort_by = SortField::from(state.key);
                    config.view.sort_desc = state.descending;
                }
                browser.save_config();
            });
        }

        let initial_hidden = self.config.borrow().general.show_hidden;
        let show_hidden =
            gio::SimpleAction::new_stateful("show-hidden", None, &initial_hidden.to_variant());
        let browser = Rc::clone(self);
        show_hidden.connect_activate(move |action, _| {
            let current = action
                .state()
                .and_then(|state| state.get::<bool>())
                .unwrap_or(false);
            let next = !current;
            action.set_state(&next.to_variant());
            browser.file_view.set_show_hidden(next);
            browser.update_status();
            browser.config.borrow_mut().general.show_hidden = next;
            browser.save_config();
        });
        self.window.add_action(&show_hidden);

        let initial_grid = self.config.borrow().view.mode == ViewMode::Grid;
        let grid_view =
            gio::SimpleAction::new_stateful("grid-view", None, &initial_grid.to_variant());
        let browser = Rc::clone(self);
        grid_view.connect_activate(move |action, _| {
            let current = action
                .state()
                .and_then(|state| state.get::<bool>())
                .unwrap_or(false);
            let next = !current;
            action.set_state(&next.to_variant());
            browser.file_view.set_mode(next);
            browser.config.borrow_mut().view.mode =
                if next { ViewMode::Grid } else { ViewMode::List };
            browser.save_config();
        });
        self.window.add_action(&grid_view);

        let navigate = gio::SimpleAction::new("navigate", Some(glib::VariantTy::STRING));
        let browser = Rc::clone(self);
        navigate.connect_activate(move |_, target| {
            if let Some(text) = target.and_then(|value| value.str()) {
                browser.navigate_text(text);
            }
        });
        self.window.add_action(&navigate);
    }

    /// Registers a parameterless action whose handler receives the app state.
    fn install_action<F>(self: &Rc<Self>, name: &str, handler: F)
    where
        F: Fn(&Rc<Self>) + 'static,
    {
        let action = gio::SimpleAction::new(name, None);
        let browser = Rc::clone(self);
        action.connect_activate(move |_, _| handler(&browser));
        self.window.add_action(&action);
    }

    fn connect_signals(self: &Rc<Self>) {
        {
            let browser = Rc::clone(self);
            self.file_view
                .sort_model
                .connect_items_changed(move |_, _, _, _| browser.update_status());
        }
        {
            let browser = Rc::clone(self);
            self.file_view
                .selection
                .connect_selection_changed(move |_, _, _| {
                    browser.update_status();
                    browser.schedule_preview();
                });
        }
        {
            let browser = Rc::clone(self);
            self.file_view.dir_list.connect_loading_notify(move |list| {
                browser.update_status();
                if !list.is_loading() {
                    crate::mark("directory loaded");
                    if crate::tracing() {
                        crate::mark(&format!(
                            "  entries={} list={}x{} window={}x{}",
                            list.n_items(),
                            browser.file_view.list_view.width(),
                            browser.file_view.list_view.height(),
                            browser.window.width(),
                            browser.window.height(),
                        ));
                    }
                }
            });
        }
        {
            let browser = Rc::clone(self);
            self.file_view
                .connect_activate(move |position| browser.open_position(position));
        }
        {
            let browser = Rc::clone(self);
            self.search_entry.connect_search_changed(move |entry| {
                let text = entry.text().to_string();
                let generation = browser.search_debounce.next();
                let handle = Rc::clone(&browser);
                glib::timeout_add_local_once(Duration::from_millis(150), move || {
                    if handle.search_debounce.is_current(generation) {
                        handle.file_view.set_search(&text);
                        handle.update_status();
                    }
                });
            });
        }
        {
            let browser = Rc::clone(self);
            self.search_entry.connect_stop_search(move |entry| {
                entry.set_text("");
                browser.search_debounce.invalidate();
                browser.file_view.set_search("");
                browser.search_bar.set_search_mode(false);
                browser.update_status();
            });
        }

        self.install_context_menu();
    }

    fn install_context_menu(&self) {
        let context = gio::Menu::new();
        context.append(Some("Open"), Some("win.open"));
        context.append(Some("Cut"), Some("win.cut"));
        context.append(Some("Copy"), Some("win.copy"));
        context.append(Some("Paste"), Some("win.paste"));
        context.append(Some("Rename"), Some("win.rename"));
        context.append(Some("Delete"), Some("win.delete"));
        context.append(Some("Properties"), Some("win.properties"));
        context.append(Some("New Folder"), Some("win.new-folder"));
        context.append(Some("New File"), Some("win.new-file"));
        context.append(Some("Select All"), Some("win.select-all"));

        let popover = gtk::PopoverMenu::from_model(Some(&context));
        popover.set_has_arrow(false);
        popover.set_position(gtk::PositionType::Bottom);
        popover.set_parent(&self.file_view.stack);

        let gesture = gtk::GestureClick::new();
        gesture.set_button(gtk::gdk::BUTTON_SECONDARY);
        let popover_handle = popover.clone();
        gesture.connect_pressed(move |_, _, x, y| {
            let anchor = gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1);
            popover_handle.set_property_from_value("pointing-to", &anchor.to_value());
            popover_handle.popup();
        });
        self.file_view.stack.add_controller(gesture);
    }

    /// Validates `path` asynchronously, then shows it.
    fn navigate(self: &Rc<Self>, path: PathBuf, mode: HistoryMode) {
        let generation = self.navigate_debounce.next();
        let file = gio::File::for_path(&path);
        let browser = Rc::clone(self);
        file.query_info_async(
            "standard::type,access::can-read,access::can-execute",
            gio::FileQueryInfoFlags::NONE,
            glib::Priority::DEFAULT,
            None::<&gio::Cancellable>,
            move |result| {
                // A newer navigation superseded this one.
                if !browser.navigate_debounce.is_current(generation) {
                    return;
                }
                match result {
                    Ok(info) if info.file_type() != gio::FileType::Directory => {
                        browser.error("Not a directory", Some(&path.to_string_lossy()));
                    }
                    Ok(info)
                        if !info.boolean("access::can-read")
                            || !info.boolean("access::can-execute") =>
                    {
                        browser.error("Permission denied", Some(&path.to_string_lossy()));
                    }
                    Ok(_) => browser.show_dir(path, mode),
                    Err(err) => browser.error("Cannot open location", Some(&err.to_string())),
                }
            },
        );
    }

    fn navigate_text(self: &Rc<Self>, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        self.navigate(crate::navigation::expand_path(text), HistoryMode::Record);
    }

    /// Displays an already validated directory.
    fn show_dir(&self, path: PathBuf, mode: HistoryMode) {
        if matches!(mode, HistoryMode::Record) {
            self.history.borrow_mut().push(path.clone());
        }
        *self.current.borrow_mut() = path.clone();
        self.preview_debounce.invalidate();
        if crate::tracing() {
            crate::mark(&format!("showing {}", path.display()));
        }
        *self.preview_key.borrow_mut() = None;
        self.preview.show_empty();
        self.content_stack.set_visible_child_name("files");
        self.file_view.set_directory(&path);
        self.pathbar.set_path(&path);
        self.update_status();
    }

    fn go_back(&self) {
        if let Some(path) = self.history.borrow_mut().back() {
            self.show_dir(path, HistoryMode::Keep);
        }
    }

    fn go_forward(&self) {
        if let Some(path) = self.history.borrow_mut().forward() {
            self.show_dir(path, HistoryMode::Keep);
        }
    }

    fn go_up(self: &Rc<Self>) {
        let parent = self.current.borrow().parent().map(Path::to_path_buf);
        if let Some(parent) = parent {
            self.navigate(parent, HistoryMode::Record);
        }
    }

    fn refresh(&self) {
        let path = self.current.borrow().clone();
        if !path.as_os_str().is_empty() {
            self.file_view.reload(&path);
        }
    }

    fn open_selected(self: &Rc<Self>) {
        let position = (0..self.file_view.n_items())
            .find(|&position| self.file_view.selection.is_selected(position));
        if let Some(position) = position {
            self.open_position(position);
        }
    }

    fn open_position(self: &Rc<Self>, position: u32) {
        let Some(info) = self.file_view.item_at(position) else {
            return;
        };
        let path = self.current.borrow().join(info.name());

        if info.file_type() == gio::FileType::Directory {
            self.navigate(path, HistoryMode::Record);
            return;
        }

        if thumbnails::is_image_path(&path) && self.config.borrow().general.images_in_viewer {
            self.open_viewer(&path);
            return;
        }

        let file = gio::File::for_path(&path);
        if let Err(err) = gio::AppInfo::launch_default_for_uri(
            file.uri().as_str(),
            None::<&gio::AppLaunchContext>,
        ) {
            self.error("Cannot open file", Some(&err.to_string()));
        }
    }

    fn open_viewer(self: &Rc<Self>, path: &Path) {
        let images = self.image_entries();
        let Some(index) = images.iter().position(|entry| entry.path == path) else {
            return;
        };

        let existing = self.viewer.borrow().clone();
        match existing {
            Some(viewer) => viewer.reopen(images, index),
            None => {
                let viewer = Viewer::new(&self.window, Rc::clone(&self.thumbnails));
                viewer.reopen(images, index);
                *self.viewer.borrow_mut() = Some(viewer);
            }
        }
    }

    /// All images in the current view, in display order.
    fn image_entries(&self) -> Vec<ImageEntry> {
        let current = self.current.borrow().clone();
        let mut entries = Vec::new();
        for position in 0..self.file_view.n_items() {
            let Some(info) = self.file_view.item_at(position) else {
                continue;
            };
            if info.file_type() == gio::FileType::Directory {
                continue;
            }
            let path = current.join(info.name());
            if !thumbnails::is_image_path(&path) {
                continue;
            }
            let mtime = info
                .modification_date_time()
                .map(|date| date.to_unix())
                .unwrap_or(0);
            entries.push(ImageEntry { path, mtime });
        }
        entries
    }

    fn selected_paths(&self) -> Vec<PathBuf> {
        let current = self.current.borrow().clone();
        let mut paths = Vec::new();
        for position in 0..self.file_view.n_items() {
            if self.file_view.selection.is_selected(position)
                && let Some(info) = self.file_view.item_at(position)
            {
                paths.push(current.join(info.name()));
            }
        }
        paths
    }

    fn stage_selection(&self, mode: ClipboardMode) {
        let paths = self.selected_paths();
        if paths.is_empty() {
            return;
        }
        self.clipboard.borrow_mut().set(paths, mode);
    }

    fn paste(self: &Rc<Self>) {
        let (paths, mode) = {
            let clipboard = self.clipboard.borrow();
            (clipboard.paths().to_vec(), clipboard.mode())
        };
        let Some(mode) = mode else {
            return;
        };
        if paths.is_empty() {
            return;
        }
        let destination = self.current.borrow().clone();
        if destination.as_os_str().is_empty() {
            return;
        }

        let kind = match mode {
            ClipboardMode::Copy => OpKind::Copy,
            ClipboardMode::Cut => OpKind::Move,
        };
        self.spawn_operation(kind, paths, Some(destination), mode == ClipboardMode::Cut);
    }

    fn rename_selected(&self) {
        let paths = self.selected_paths();
        let path = match paths.as_slice() {
            [path] => path.clone(),
            _ => return,
        };
        let Some(name) = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
        else {
            return;
        };
        let parent = path.parent().map(Path::to_path_buf).unwrap_or_default();
        let window = self.window.clone();

        dialogs::text_prompt(&self.window, "Rename", &name, "Rename", move |new_name| {
            let new_name = new_name.trim();
            if new_name.is_empty() || new_name.contains('/') || new_name == "." || new_name == ".."
            {
                return;
            }
            let destination = parent.join(new_name);
            if destination == path {
                return;
            }
            if std::fs::symlink_metadata(&destination).is_ok() {
                dialogs::show_error(
                    &window,
                    "Cannot rename item",
                    Some("An item with that name already exists."),
                );
                return;
            }
            // Metadata-only syscall: fast and local, unlike bulk transfers.
            if let Err(error) = std::fs::rename(&path, &destination) {
                dialogs::show_error(&window, "Cannot rename item", Some(&error.to_string()));
            }
        });
    }

    fn create_new(&self, folder: bool) {
        let current = self.current.borrow().clone();
        if current.as_os_str().is_empty() {
            return;
        }
        let window = self.window.clone();
        let (title, action_label) = if folder {
            ("New Folder", "Create Folder")
        } else {
            ("New File", "Create File")
        };

        dialogs::text_prompt(&self.window, title, "", action_label, move |name| {
            let name = name.trim();
            if name.is_empty() {
                return;
            }
            if name.contains('/') || name == "." || name == ".." {
                dialogs::show_error(
                    &window,
                    "Invalid name",
                    Some("The name cannot contain '/' or be '.' or '..'."),
                );
                return;
            }
            let path = current.join(name);
            let result = if folder {
                std::fs::create_dir(&path)
            } else {
                OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&path)
                    .map(|_| ())
            };
            if let Err(error) = result {
                dialogs::show_error(&window, "Cannot create item", Some(&error.to_string()));
            }
        });
    }

    fn delete_selection(self: &Rc<Self>, permanent: bool) {
        let paths = self.selected_paths();
        if paths.is_empty() {
            return;
        }

        let count = paths.len();
        let noun = if count == 1 { "item" } else { "items" };
        let kind = if permanent {
            OpKind::Delete
        } else {
            OpKind::Trash
        };
        let (message, detail, action_label) = if permanent {
            (
                format!("Delete {count} {noun} permanently?"),
                "This cannot be undone.",
                "Delete Permanently",
            )
        } else {
            (
                format!("Move {count} {noun} to Trash?"),
                "Items can be restored from the trash.",
                "Move to Trash",
            )
        };

        let browser = Rc::clone(self);
        let run = move || browser.spawn_operation(kind, paths, None, false);

        let needs_confirmation = permanent || self.config.borrow().general.confirm_delete;
        if needs_confirmation {
            dialogs::confirm(&self.window, &message, detail, action_label, run);
        } else {
            run();
        }
    }

    fn spawn_operation(
        self: &Rc<Self>,
        kind: OpKind,
        sources: Vec<PathBuf>,
        destination: Option<PathBuf>,
        clear_clipboard_on_success: bool,
    ) {
        let title = match kind {
            OpKind::Copy => "Copying…",
            OpKind::Move => "Moving…",
            OpKind::Trash => "Moving to Trash…",
            OpKind::Delete => "Deleting…",
        };

        let (events_tx, events_rx) = async_channel::unbounded();
        let ops::Operation { cancel, policy } = ops::spawn(kind, sources, destination, events_tx);

        let browser = Rc::clone(self);
        glib::spawn_future_local(async move {
            let mut policy = Some(policy);
            let mut progress: Option<Rc<dialogs::ProgressDialog>> = None;
            while let Ok(event) = events_rx.recv().await {
                match event {
                    OpEvent::Conflicts(paths) => {
                        let sender = policy.take();
                        dialogs::choose_conflict(&browser.window, paths.len(), move |choice| {
                            if let Some(sender) = sender {
                                let _ = sender.send(choice);
                            }
                        });
                    }
                    OpEvent::Progress {
                        done,
                        total,
                        current,
                    } => {
                        let name = current
                            .file_name()
                            .map(|name| name.to_string_lossy().into_owned())
                            .unwrap_or_else(|| current.display().to_string());
                        let fraction = (total > 0).then(|| done as f64 / total as f64);
                        let counts = match kind {
                            OpKind::Copy | OpKind::Move => format!(
                                "{} / {}",
                                entry::format_size(done),
                                entry::format_size(total)
                            ),
                            _ => format!("{done} / {total}"),
                        };
                        let dialog = progress.get_or_insert_with(|| {
                            let dialog = dialogs::ProgressDialog::new(&browser.window, title);
                            let cancel = Arc::clone(&cancel);
                            dialog.connect_cancel(move || {
                                cancel.store(true, Ordering::Relaxed);
                            });
                            dialog
                        });
                        dialog.set_progress(fraction, &format!("{counts} · {name}"));
                    }
                    OpEvent::Finished(summary) => {
                        if let Some(dialog) = progress {
                            dialog.finish();
                        }
                        if clear_clipboard_on_success
                            && !summary.cancelled
                            && summary.errors.is_empty()
                        {
                            browser.clipboard.borrow_mut().clear();
                        }
                        if summary.cancelled || !summary.errors.is_empty() {
                            dialogs::show_operation_result(&browser.window, &summary);
                        }
                        break;
                    }
                }
            }
        });
    }

    fn show_search(&self) {
        self.search_bar.set_search_mode(true);
        self.search_entry.grab_focus();
    }

    fn toggle_preview(&self) {
        let visible = !self.preview_visible.get();
        self.preview_visible.set(visible);
        self.preview.widget().set_visible(visible);
        self.config.borrow_mut().view.preview = visible;
        self.save_config();
        if visible {
            self.update_preview();
        }
    }

    /// Debounces preview updates while the user moves the selection quickly.
    fn schedule_preview(self: &Rc<Self>) {
        if !self.preview_visible.get() {
            return;
        }
        let generation = self.preview_debounce.next();
        let browser = Rc::clone(self);
        glib::timeout_add_local_once(Duration::from_millis(100), move || {
            if browser.preview_debounce.is_current(generation) {
                browser.update_preview();
            }
        });
    }

    fn update_preview(&self) {
        if !self.preview_visible.get() {
            return;
        }
        let current = self.current.borrow().clone();
        if current.as_os_str().is_empty() {
            return;
        }

        let selected = (0..self.file_view.n_items())
            .find(|&position| self.file_view.selection.is_selected(position))
            .and_then(|position| self.file_view.item_at(position));
        let Some(info) = selected else {
            *self.preview_key.borrow_mut() = None;
            self.preview.show_empty();
            return;
        };

        let path = current.join(info.name());
        let thumbnails_enabled = self.config.borrow().thumbnails.enabled;
        if thumbnails_enabled && thumbnails::is_image_path(&path) {
            let mtime = info
                .modification_date_time()
                .map(|date| date.to_unix())
                .unwrap_or(0);
            let scale = self.window.scale_factor().max(1);
            let key = ThumbnailKey::new(path, mtime, (PREVIEW_WIDTH * scale) as u32);
            if let Some(thumbnail) = self.thumbnails.cached(&key) {
                *self.preview_key.borrow_mut() = None;
                self.preview.show_thumbnail(&thumbnail);
            } else {
                self.preview.show_info(&info, &key.path);
                *self.preview_key.borrow_mut() = Some(key.clone());
                self.thumbnails.request(key, Priority::Normal);
            }
        } else {
            *self.preview_key.borrow_mut() = None;
            self.preview.show_info(&info, &path);
        }
    }

    fn apply_preview_thumbnail(&self, thumbnail: &Thumbnail) {
        if self.preview_key.borrow().as_ref() == Some(&thumbnail.key) {
            self.preview.show_thumbnail(thumbnail);
            *self.preview_key.borrow_mut() = None;
        }
    }

    /// Single consumer of thumbnail results: rows, preview and viewer.
    fn start_thumbnail_consumer(self: &Rc<Self>) {
        let receiver = self.thumbnails.results();
        let browser = Rc::clone(self);
        glib::spawn_future_local(async move {
            while let Ok(result) = receiver.recv().await {
                if let Some(thumbnail) = browser.thumbnails.accept(result) {
                    browser.file_view.update_thumbnail(&thumbnail);
                    browser.apply_preview_thumbnail(&thumbnail);
                    if let Some(viewer) = browser.viewer.borrow().as_ref() {
                        viewer.apply_thumbnail(&thumbnail);
                    }
                }
            }
        });
    }

    fn show_properties(&self) {
        let current = self.current.borrow().clone();
        if current.as_os_str().is_empty() {
            return;
        }
        let target = (0..self.file_view.n_items())
            .find(|&position| self.file_view.selection.is_selected(position))
            .and_then(|position| self.file_view.item_at(position))
            .map(|info| current.join(info.name()))
            .unwrap_or(current);
        dialogs::show_properties(&self.window, &target);
    }

    fn update_status(&self) {
        let count = self.file_view.n_items();
        let loading = self.file_view.is_loading();
        self.statusbar
            .set_counts(count, self.file_view.selected_count());
        self.statusbar.set_loading(loading);

        if count == 0 && !loading {
            if self.file_view.is_searching() {
                self.empty_label.set_label("No matches");
                self.empty_icon
                    .set_icon_name(Some("system-search-symbolic"));
            } else {
                self.empty_label.set_label("Empty folder");
                self.empty_icon.set_icon_name(Some("folder-open-symbolic"));
            }
            self.content_stack.set_visible_child_name("empty");
        } else {
            self.content_stack.set_visible_child_name("files");
        }
    }

    fn error(&self, message: &str, detail: Option<&str>) {
        dialogs::show_error(&self.window, message, detail);
    }
}

/// Applies the configured color scheme. `System` follows the desktop.
fn apply_theme(mode: ThemeMode) {
    let Some(settings) = gtk::Settings::default() else {
        return;
    };
    let scheme = match mode {
        ThemeMode::System => gtk::InterfaceColorScheme::Default,
        ThemeMode::Light => gtk::InterfaceColorScheme::Light,
        ThemeMode::Dark => gtk::InterfaceColorScheme::Dark,
    };
    settings.set_gtk_interface_color_scheme(scheme);
}
