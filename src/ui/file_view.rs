//! File list and grid backed by the shared directory model.
//!
//! The chain is `GtkDirectoryList` → filter (hidden entries and search) →
//! sort → multi-selection → `GtkListView` / `GtkGridView`. Image cells request
//! thumbnails only while they are bound (i.e. visible) and are updated when a
//! result arrives.

use std::cell::{Cell, RefCell};
use std::cmp::Ordering;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gdk, gio, glib};

use crate::filesystem::entry::{self, SortKey, SortState};
use crate::thumbnails::{self, Priority, Service, Thumbnail, ThumbnailKey};
use crate::ui::texture_from_thumbnail;

const ATTRIBUTES: &str = "standard::name,standard::display-name,standard::type,\
standard::size,standard::is-hidden,standard::content-type,standard::icon,time::modified";

const ROW_ICON_SIZE: i32 = 24;

/// Startup-only options that shape how thumbnails and icons are rendered.
#[derive(Clone, Copy)]
pub struct ViewOptions {
    pub icon_size: i32,
    pub thumbnails_enabled: bool,
    pub thumbnail_max_px: u32,
}

/// The file views and the models behind them.
#[derive(Clone)]
pub struct FileView {
    pub dir_list: gtk::DirectoryList,
    pub filter: gtk::CustomFilter,
    pub sorter: gtk::CustomSorter,
    pub sort_model: gtk::SortListModel,
    pub selection: gtk::MultiSelection,
    pub list_view: gtk::ListView,
    pub grid_view: gtk::GridView,
    pub stack: gtk::Stack,
    grid_scrolled: gtk::ScrolledWindow,
    grid_attached: Cell<bool>,
    show_hidden: Rc<Cell<bool>>,
    sort: Rc<RefCell<SortState>>,
    search: Rc<RefCell<String>>,
    current_dir: Rc<RefCell<PathBuf>>,
    targets: Rc<RefCell<ThumbnailTargets>>,
}

impl FileView {
    pub fn new(thumbnails: Rc<Service>, options: ViewOptions) -> Self {
        let dir_list = gtk::DirectoryList::new(Some(ATTRIBUTES), None::<&gio::File>);
        dir_list.set_monitored(true);

        let show_hidden = Rc::new(Cell::new(false));
        let search = Rc::new(RefCell::new(String::new()));
        let hidden = Rc::clone(&show_hidden);
        let query = Rc::clone(&search);
        let filter = gtk::CustomFilter::new(move |object| {
            let Some(info) = object.downcast_ref::<gio::FileInfo>() else {
                return true;
            };
            if !hidden.get() && info.is_hidden() {
                return false;
            }
            let query = query.borrow();
            if query.is_empty() {
                return true;
            }
            info.name()
                .to_string_lossy()
                .to_lowercase()
                .contains(query.as_str())
        });
        let filter_model = gtk::FilterListModel::new(Some(dir_list.clone()), Some(filter.clone()));

        let sort = Rc::new(RefCell::new(SortState::default()));
        let sort_state = Rc::clone(&sort);
        let sorter = gtk::CustomSorter::new(move |a, b| {
            let (Some(a), Some(b)) = (
                a.downcast_ref::<gio::FileInfo>(),
                b.downcast_ref::<gio::FileInfo>(),
            ) else {
                return gtk::Ordering::Equal;
            };
            match entry::compare_infos(a, b, &sort_state.borrow()) {
                Ordering::Less => gtk::Ordering::Smaller,
                Ordering::Equal => gtk::Ordering::Equal,
                Ordering::Greater => gtk::Ordering::Larger,
            }
        });
        let sort_model = gtk::SortListModel::new(Some(filter_model.clone()), Some(sorter.clone()));

        let selection = gtk::MultiSelection::new(Some(sort_model.clone()));

        let current_dir = Rc::new(RefCell::new(PathBuf::new()));
        let targets = Rc::new(RefCell::new(ThumbnailTargets::default()));

        let list_scrolled = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .build();
        let grid_scrolled = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .build();

        let list_factory = Self::list_factory(
            Rc::clone(&thumbnails),
            Rc::clone(&current_dir),
            Rc::clone(&targets),
            options,
        );
        let grid_factory = Self::grid_factory(
            thumbnails,
            Rc::clone(&current_dir),
            Rc::clone(&targets),
            options,
        );

        let list_view = gtk::ListView::new(Some(selection.clone()), Some(list_factory));
        let grid_view = gtk::GridView::new(Some(selection.clone()), Some(grid_factory));
        grid_view.set_vexpand(true);
        grid_view.set_hexpand(true);

        list_scrolled.set_child(Some(&list_view));
        grid_scrolled.set_child(Some(&grid_view));

        let stack = gtk::Stack::new();
        stack.set_vexpand(true);
        stack.set_hexpand(true);
        stack.add_named(&list_scrolled, Some("list"));
        stack.set_visible_child_name("list");

        Self {
            dir_list,
            filter,
            sorter,
            sort_model,
            selection,
            list_view,
            grid_view,
            stack,
            grid_scrolled,
            grid_attached: Cell::new(false),
            show_hidden,
            sort,
            search,
            current_dir,
            targets,
        }
    }

    fn list_factory(
        thumbnails: Rc<Service>,
        current_dir: Rc<RefCell<PathBuf>>,
        targets: Rc<RefCell<ThumbnailTargets>>,
        options: ViewOptions,
    ) -> gtk::SignalListItemFactory {
        let factory = gtk::SignalListItemFactory::new();

        factory.connect_setup(|_, object| {
            let item = object.downcast_ref::<gtk::ListItem>().unwrap();

            let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            row.set_margin_start(8);
            row.set_margin_end(8);
            row.set_margin_top(4);
            row.set_margin_bottom(4);

            let icon = gtk::Image::new();
            icon.set_pixel_size(ROW_ICON_SIZE);

            let name = gtk::Label::new(None);
            name.set_hexpand(true);
            name.set_halign(gtk::Align::Start);
            name.set_ellipsize(gtk::pango::EllipsizeMode::End);

            let size = gtk::Label::new(None);
            size.add_css_class("dim-label");
            size.set_halign(gtk::Align::End);
            size.set_width_chars(9);

            let date = gtk::Label::new(None);
            date.add_css_class("dim-label");
            date.set_width_chars(16);

            row.append(&icon);
            row.append(&name);
            row.append(&size);
            row.append(&date);
            item.set_child(Some(&row));
        });

        let bind_targets = Rc::clone(&targets);
        let unbind_thumbnails = Rc::clone(&thumbnails);
        factory.connect_bind(move |_, object| {
            let item = object.downcast_ref::<gtk::ListItem>().unwrap();
            let Some(info) = item
                .item()
                .and_then(|obj| obj.downcast::<gio::FileInfo>().ok())
            else {
                return;
            };
            let Some(row) = item.child().and_then(|w| w.downcast::<gtk::Box>().ok()) else {
                return;
            };

            // Children are created in this order in `connect_setup`.
            let icon = row.first_child().unwrap().downcast::<gtk::Image>().unwrap();
            let name = icon
                .next_sibling()
                .unwrap()
                .downcast::<gtk::Label>()
                .unwrap();
            let size = name
                .next_sibling()
                .unwrap()
                .downcast::<gtk::Label>()
                .unwrap();
            let date = size
                .next_sibling()
                .unwrap()
                .downcast::<gtk::Label>()
                .unwrap();

            name.set_label(&info.display_name());
            if info.file_type() == gio::FileType::Directory {
                size.set_label("");
            } else {
                size.set_label(&entry::format_size(info.size() as u64));
            }
            date.set_label(&entry::format_date(info.modification_date_time()));
            row.set_tooltip_text(Some(info.display_name().as_str()));

            bind_icon(
                &icon,
                &info,
                &current_dir,
                &thumbnails,
                &bind_targets,
                ROW_ICON_SIZE,
                options,
            );
        });

        factory.connect_unbind(move |_, object| {
            let item = object.downcast_ref::<gtk::ListItem>().unwrap();
            let Some(row) = item.child().and_then(|w| w.downcast::<gtk::Box>().ok()) else {
                return;
            };
            if let Some(icon) = row
                .first_child()
                .and_then(|w| w.downcast::<gtk::Image>().ok())
                && let Some(key) = targets.borrow_mut().untrack(&icon)
            {
                unbind_thumbnails.cancel(&key);
            }
        });

        factory
    }

    fn grid_factory(
        thumbnails: Rc<Service>,
        current_dir: Rc<RefCell<PathBuf>>,
        targets: Rc<RefCell<ThumbnailTargets>>,
        options: ViewOptions,
    ) -> gtk::SignalListItemFactory {
        let factory = gtk::SignalListItemFactory::new();
        let icon_size = options.icon_size;

        factory.connect_setup(move |_, object| {
            let item = object.downcast_ref::<gtk::ListItem>().unwrap();

            let cell = gtk::Box::new(gtk::Orientation::Vertical, 4);
            cell.set_halign(gtk::Align::Center);
            cell.set_valign(gtk::Align::Start);
            cell.set_margin_top(6);
            cell.set_margin_bottom(6);
            cell.set_margin_start(6);
            cell.set_margin_end(6);

            let icon = gtk::Image::new();
            icon.set_pixel_size(icon_size);

            let name = gtk::Label::new(None);
            name.set_ellipsize(gtk::pango::EllipsizeMode::End);
            name.set_max_width_chars(18);
            name.set_justify(gtk::Justification::Center);
            name.set_halign(gtk::Align::Center);

            cell.append(&icon);
            cell.append(&name);
            item.set_child(Some(&cell));
        });

        let bind_targets = Rc::clone(&targets);
        let unbind_thumbnails = Rc::clone(&thumbnails);
        factory.connect_bind(move |_, object| {
            let item = object.downcast_ref::<gtk::ListItem>().unwrap();
            let Some(info) = item
                .item()
                .and_then(|obj| obj.downcast::<gio::FileInfo>().ok())
            else {
                return;
            };
            let Some(cell) = item.child().and_then(|w| w.downcast::<gtk::Box>().ok()) else {
                return;
            };

            let icon = cell
                .first_child()
                .unwrap()
                .downcast::<gtk::Image>()
                .unwrap();
            let name = icon
                .next_sibling()
                .unwrap()
                .downcast::<gtk::Label>()
                .unwrap();

            name.set_label(&info.display_name());
            cell.set_tooltip_text(Some(info.display_name().as_str()));

            bind_icon(
                &icon,
                &info,
                &current_dir,
                &thumbnails,
                &bind_targets,
                icon_size,
                options,
            );
        });

        factory.connect_unbind(move |_, object| {
            let item = object.downcast_ref::<gtk::ListItem>().unwrap();
            let Some(cell) = item.child().and_then(|w| w.downcast::<gtk::Box>().ok()) else {
                return;
            };
            if let Some(icon) = cell
                .first_child()
                .and_then(|w| w.downcast::<gtk::Image>().ok())
                && let Some(key) = targets.borrow_mut().untrack(&icon)
            {
                unbind_thumbnails.cancel(&key);
            }
        });

        factory
    }

    /// Points the views at `path`. Loading is incremental and cancellable.
    pub fn set_directory(&self, path: &Path) {
        self.targets.borrow_mut().clear();
        *self.current_dir.borrow_mut() = path.to_path_buf();
        let file = gio::File::for_path(path);
        self.dir_list.set_file(Some(&file));
    }

    /// Forces the directory to be read again.
    pub fn reload(&self, path: &Path) {
        self.dir_list.set_file(None::<&gio::File>);
        self.set_directory(path);
    }

    pub fn set_show_hidden(&self, show: bool) {
        self.show_hidden.set(show);
        self.filter.changed(gtk::FilterChange::Different);
    }

    /// Filters entries by a case-insensitive name substring.
    pub fn set_search(&self, text: &str) {
        let normalized = text.trim().to_lowercase();
        if *self.search.borrow() == normalized {
            return;
        }
        *self.search.borrow_mut() = normalized;
        self.filter.changed(gtk::FilterChange::Different);
    }

    pub fn is_searching(&self) -> bool {
        !self.search.borrow().is_empty()
    }

    /// Changes the sort key, or reverses the direction when it is already
    /// active.
    pub fn cycle_sort(&self, key: SortKey) {
        self.sort.borrow_mut().toggle(key);
        self.sorter.changed(gtk::SorterChange::Different);
    }

    pub fn apply_sort(&self, state: SortState) {
        *self.sort.borrow_mut() = state;
        self.sorter.changed(gtk::SorterChange::Different);
    }

    pub fn sort_state(&self) -> SortState {
        self.sort.borrow().clone()
    }

    /// Switches between the list and the grid. The grid is only attached when
    /// first requested: a hidden `GtkGridView` still binds rows and would
    /// decode thumbnails for nothing.
    pub fn set_mode(&self, grid: bool) {
        if grid {
            if !self.grid_attached.get() {
                self.stack.add_named(&self.grid_scrolled, Some("grid"));
                self.grid_attached.set(true);
            }
            self.stack.set_visible_child_name("grid");
        } else {
            self.stack.set_visible_child_name("list");
        }
    }

    /// Connects row activation (Enter or double click) for both views.
    pub fn connect_activate<F: Fn(u32) + 'static>(&self, handler: F) {
        let handler = Rc::new(handler);
        let list_handler = Rc::clone(&handler);
        self.list_view
            .connect_activate(move |_, position| list_handler(position));
        let grid_handler = Rc::clone(&handler);
        self.grid_view
            .connect_activate(move |_, position| grid_handler(position));
    }

    pub fn n_items(&self) -> u32 {
        self.selection.n_items()
    }

    pub fn selected_count(&self) -> u64 {
        self.selection.selection().size()
    }

    pub fn item_at(&self, position: u32) -> Option<gio::FileInfo> {
        self.selection
            .item(position)
            .and_then(|obj| obj.downcast::<gio::FileInfo>().ok())
    }

    pub fn is_loading(&self) -> bool {
        self.dir_list.is_loading()
    }

    /// Updates every visible cell showing `thumbnail`.
    pub fn update_thumbnail(&self, thumbnail: &Thumbnail) {
        let texture = texture_from_thumbnail(thumbnail);
        self.targets.borrow_mut().apply(&thumbnail.key, &texture);
    }
}

/// Sets the MIME icon and, when appropriate, requests or applies a thumbnail.
#[allow(clippy::too_many_arguments)]
fn bind_icon(
    icon: &gtk::Image,
    info: &gio::FileInfo,
    current_dir: &Rc<RefCell<PathBuf>>,
    thumbnails: &Rc<Service>,
    targets: &Rc<RefCell<ThumbnailTargets>>,
    logical_size: i32,
    options: ViewOptions,
) {
    if let Some(gicon) = info.icon() {
        icon.set_from_gicon(&gicon);
    } else {
        icon.set_icon_name(Some("text-x-generic-symbolic"));
    }

    if !options.thumbnails_enabled {
        return;
    }

    let path = current_dir.borrow().join(info.name());
    if !thumbnails::is_image_path(&path) {
        return;
    }

    let mtime = info
        .modification_date_time()
        .map(|date| date.to_unix())
        .unwrap_or(0);
    let scale = icon.scale_factor().max(1);
    let size_px = thumbnails::thumbnail_px(logical_size, scale, options.thumbnail_max_px);
    let key = ThumbnailKey::new(path, mtime, size_px);

    if let Some(thumbnail) = thumbnails.cached(&key) {
        icon.set_paintable(Some(&texture_from_thumbnail(&thumbnail)));
    } else {
        targets.borrow_mut().track(icon, key.clone());
        schedule_thumbnail_request(icon, key, Rc::clone(targets), Rc::clone(thumbnails));
    }
}

/// Defers the request until the layout settles: GTK may bind rows that are
/// not actually visible yet, and decoding those would be wasted work.
fn schedule_thumbnail_request(
    icon: &gtk::Image,
    key: ThumbnailKey,
    targets: Rc<RefCell<ThumbnailTargets>>,
    service: Rc<Service>,
) {
    let weak_icon = icon.downgrade();
    glib::idle_add_local_once(move || {
        try_request_thumbnail(&weak_icon, key, targets, service, 3);
    });
}

fn try_request_thumbnail(
    weak_icon: &glib::WeakRef<gtk::Image>,
    key: ThumbnailKey,
    targets: Rc<RefCell<ThumbnailTargets>>,
    service: Rc<Service>,
    remaining: u8,
) {
    let Some(icon) = weak_icon.upgrade() else {
        return;
    };
    if !targets.borrow().is_tracked(&icon, &key) {
        return;
    }

    let bounds = icon.root().and_then(|root| {
        let height = root.height() as f32;
        icon.compute_bounds(&root).map(|bounds| (bounds, height))
    });

    match bounds {
        Some((bounds, height)) if bounds.height() > 0.0 => {
            if bounds.y() < height && bounds.y() + bounds.height() > 0.0 {
                service.request(key, Priority::Low);
            }
        }
        _ if remaining > 0 => {
            let weak = icon.downgrade();
            glib::timeout_add_local_once(Duration::from_millis(33), move || {
                try_request_thumbnail(&weak, key, targets, service, remaining - 1);
            });
        }
        _ => {}
    }
}

/// Keeps track of which image widgets are waiting for which thumbnail, so
/// recycled rows never get a stale texture.
#[derive(Default)]
struct ThumbnailTargets {
    by_key: HashMap<ThumbnailKey, Vec<glib::WeakRef<gtk::Image>>>,
    by_widget: HashMap<usize, ThumbnailKey>,
}

impl ThumbnailTargets {
    fn clear(&mut self) {
        self.by_key.clear();
        self.by_widget.clear();
    }

    fn is_tracked(&self, image: &gtk::Image, key: &ThumbnailKey) -> bool {
        self.by_widget.get(&(image.as_ptr() as usize)) == Some(key)
    }

    fn track(&mut self, image: &gtk::Image, key: ThumbnailKey) {
        let pointer = image.as_ptr() as usize;
        if let Some(old) = self.by_widget.insert(pointer, key.clone()) {
            self.remove_weak(&old, pointer);
        }
        self.by_key.entry(key).or_default().push(image.downgrade());
    }

    fn untrack(&mut self, image: &gtk::Image) -> Option<ThumbnailKey> {
        let pointer = image.as_ptr() as usize;
        let key = self.by_widget.remove(&pointer)?;
        self.remove_weak(&key, pointer);
        (!self.by_key.contains_key(&key)).then_some(key)
    }

    fn remove_weak(&mut self, key: &ThumbnailKey, pointer: usize) {
        if let Some(list) = self.by_key.get_mut(key) {
            list.retain(|weak| {
                weak.upgrade().map(|image| image.as_ptr() as usize) != Some(pointer)
            });
            if list.is_empty() {
                self.by_key.remove(key);
            }
        }
    }

    fn apply<P: IsA<gdk::Paintable>>(&mut self, key: &ThumbnailKey, paintable: &P) {
        let Some(list) = self.by_key.remove(key) else {
            return;
        };
        for weak in list {
            let Some(image) = weak.upgrade() else {
                continue;
            };
            if self.by_widget.get(&(image.as_ptr() as usize)) == Some(key) {
                image.set_paintable(Some(paintable));
            }
        }
    }
}
