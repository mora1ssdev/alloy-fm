//! Image preview and the full-size image viewer.
//!
//! The viewer decodes at the current viewport size (bounded), keeps one texture
//! at a time and drops it when navigating. Zooming scales that texture; it does
//! not trigger new decodes.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gdk, glib};

use crate::thumbnails::{Priority, Service, Thumbnail, ThumbnailKey};
use crate::ui::Debounce;
use crate::ui::texture_from_thumbnail;

/// One image in the viewer playlist.
#[derive(Clone, Debug)]
pub struct ImageEntry {
    pub path: PathBuf,
    pub mtime: i64,
}

/// A single reusable image viewer window.
pub struct Viewer {
    window: gtk::Window,
    picture: gtk::Picture,
    scrolled: gtk::ScrolledWindow,
    spinner: gtk::Spinner,
    title: gtk::Label,
    service: Rc<Service>,
    images: RefCell<Vec<ImageEntry>>,
    index: Cell<usize>,
    key: RefCell<Option<ThumbnailKey>>,
    natural: Cell<(u32, u32)>,
    scale: Cell<f64>,
    fit: Cell<bool>,
    viewport: Cell<(i32, i32)>,
    load_debounce: Debounce,
}

impl Viewer {
    pub fn new(parent: &impl IsA<gtk::Window>, service: Rc<Service>) -> Rc<Self> {
        let window = gtk::Window::builder()
            .title("Image Viewer")
            .transient_for(parent)
            .default_width(900)
            .default_height(650)
            .hide_on_close(true)
            .build();

        let title = gtk::Label::new(None);
        let header = gtk::HeaderBar::new();
        header.set_title_widget(Some(&title));

        let previous = header_button("go-previous-symbolic", "Previous image");
        let next = header_button("go-next-symbolic", "Next image");
        let zoom_out = header_button("zoom-out-symbolic", "Zoom out");
        let zoom_in = header_button("zoom-in-symbolic", "Zoom in");
        let fit = header_button("zoom-fit-best-symbolic", "Fit to window");
        header.pack_start(&previous);
        header.pack_start(&next);
        header.pack_end(&zoom_in);
        header.pack_end(&zoom_out);
        header.pack_end(&fit);
        window.set_titlebar(Some(&header));

        let picture = gtk::Picture::new();
        picture.set_can_shrink(true);
        picture.set_content_fit(gtk::ContentFit::Contain);

        let scrolled = gtk::ScrolledWindow::builder()
            .child(&picture)
            .hscrollbar_policy(gtk::PolicyType::Automatic)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .build();

        let spinner = gtk::Spinner::new();
        spinner.set_halign(gtk::Align::Center);
        spinner.set_valign(gtk::Align::Center);
        spinner.set_size_request(48, 48);
        spinner.set_visible(false);

        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&scrolled));
        overlay.add_overlay(&spinner);
        window.set_child(Some(&overlay));

        let viewer = Rc::new(Self {
            window,
            picture,
            scrolled,
            spinner,
            title,
            service,
            images: RefCell::new(Vec::new()),
            index: Cell::new(0),
            key: RefCell::new(None),
            natural: Cell::new((0, 0)),
            scale: Cell::new(1.0),
            fit: Cell::new(true),
            viewport: Cell::new((1200, 800)),
            load_debounce: Debounce::default(),
        });

        let handle = Rc::clone(&viewer);
        previous.connect_clicked(move |_| handle.previous());
        let handle = Rc::clone(&viewer);
        next.connect_clicked(move |_| handle.next());
        let handle = Rc::clone(&viewer);
        zoom_in.connect_clicked(move |_| handle.zoom_by(1.2));
        let handle = Rc::clone(&viewer);
        zoom_out.connect_clicked(move |_| handle.zoom_by(1.0 / 1.2));
        let handle = Rc::clone(&viewer);
        fit.connect_clicked(move |_| handle.fit());

        let keys = gtk::EventControllerKey::new();
        let handle = Rc::clone(&viewer);
        keys.connect_key_pressed(move |_, key, _, _| handle.on_key(key));
        viewer.window.add_controller(keys);

        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        let handle = Rc::clone(&viewer);
        scroll.connect_scroll(move |controller, _, dy| {
            if controller
                .current_event_state()
                .contains(gdk::ModifierType::CONTROL_MASK)
            {
                handle.zoom_by(if dy < 0.0 { 1.2 } else { 1.0 / 1.2 });
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        viewer.scrolled.add_controller(scroll);

        let handle = Rc::clone(&viewer);
        viewer
            .scrolled
            .connect_notify_local(Some("width"), move |_, _| handle.viewport_changed());
        let handle = Rc::clone(&viewer);
        viewer
            .scrolled
            .connect_notify_local(Some("height"), move |_, _| handle.viewport_changed());

        viewer
    }

    /// Shows a new playlist, starting at `index`.
    pub fn reopen(&self, images: Vec<ImageEntry>, index: usize) {
        self.load_debounce.invalidate();
        let last = images.len().saturating_sub(1);
        *self.images.borrow_mut() = images;
        self.index.set(index.min(last));
        self.fit.set(true);
        self.window.present();
        self.load();
    }

    /// Applies a decoded image if it belongs to what is on screen now.
    pub fn apply_thumbnail(&self, thumbnail: &Thumbnail) {
        if self.key.borrow().as_ref() != Some(&thumbnail.key) {
            return;
        }

        let texture = texture_from_thumbnail(thumbnail);
        self.picture.set_paintable(Some(&texture));
        self.natural.set((thumbnail.width, thumbnail.height));
        self.spinner.stop();
        self.spinner.set_visible(false);
        self.update_layout();
    }

    fn load(&self) {
        let (path, mtime, count, index) = {
            let images = self.images.borrow();
            if images.is_empty() {
                return;
            }
            let index = self.index.get().min(images.len() - 1);
            let entry = &images[index];
            (entry.path.clone(), entry.mtime, images.len(), index)
        };
        self.index.set(index);

        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        self.title
            .set_label(&format!("{name} ({}/{count})", index + 1));

        let scale = self.window.scale_factor().max(1) as f64;
        let (width, height) = self.viewport.get();
        let px = ((width.max(height) as f64) * scale).clamp(256.0, 2048.0) as u32;
        let key = ThumbnailKey::new(path, mtime, px);

        if let Some(thumbnail) = self.service.cached(&key) {
            *self.key.borrow_mut() = Some(key);
            self.apply_thumbnail(&thumbnail);
        } else {
            *self.key.borrow_mut() = Some(key.clone());
            self.picture.set_paintable(None::<&gdk::Texture>);
            self.spinner.set_visible(true);
            self.spinner.start();
            self.service.request(key, Priority::High);
        }
    }

    fn update_layout(&self) {
        let (natural_width, natural_height) = self.natural.get();
        let (viewport_width, viewport_height) = self.viewport.get();
        if natural_width == 0 || natural_height == 0 || viewport_width <= 0 || viewport_height <= 0
        {
            return;
        }

        if self.fit.get() {
            let scale = (viewport_width as f64 / natural_width as f64)
                .min(viewport_height as f64 / natural_height as f64);
            self.scale.set(scale);
            self.picture.set_content_fit(gtk::ContentFit::Contain);
            self.picture
                .set_size_request(viewport_width, viewport_height);
        } else {
            let scale = self.scale.get();
            self.picture.set_content_fit(gtk::ContentFit::Fill);
            self.picture.set_size_request(
                (natural_width as f64 * scale).round() as i32,
                (natural_height as f64 * scale).round() as i32,
            );
        }
    }

    fn viewport_changed(&self) {
        let width = self.scrolled.width();
        let height = self.scrolled.height();
        if width > 0 && height > 0 {
            self.viewport.set((width, height));
            if self.fit.get() {
                self.update_layout();
            }
        }
    }

    fn zoom_by(&self, factor: f64) {
        if self.fit.get() {
            let (natural_width, natural_height) = self.natural.get();
            let (viewport_width, viewport_height) = self.viewport.get();
            let fit_scale = if natural_width > 0 && natural_height > 0 {
                (viewport_width as f64 / natural_width as f64)
                    .min(viewport_height as f64 / natural_height as f64)
            } else {
                1.0
            };
            self.scale.set(fit_scale);
            self.fit.set(false);
        }
        self.scale.set((self.scale.get() * factor).clamp(0.05, 8.0));
        self.update_layout();
    }

    fn fit(&self) {
        self.fit.set(true);
        self.update_layout();
    }

    fn actual_size(&self) {
        self.fit.set(false);
        self.scale.set(1.0);
        self.update_layout();
    }

    fn next(self: &Rc<Self>) {
        let count = self.images.borrow().len();
        if count == 0 {
            return;
        }
        self.index.set((self.index.get() + 1) % count);
        self.fit.set(true);
        self.schedule_load();
    }

    fn previous(self: &Rc<Self>) {
        let count = self.images.borrow().len();
        if count == 0 {
            return;
        }
        self.index.set((self.index.get() + count - 1) % count);
        self.fit.set(true);
        self.schedule_load();
    }

    /// Debounces rapid next/previous presses so intermediate images are not
    /// decoded.
    fn schedule_load(self: &Rc<Self>) {
        let generation = self.load_debounce.next();
        let handle = Rc::clone(self);
        glib::timeout_add_local_once(Duration::from_millis(100), move || {
            if handle.load_debounce.is_current(generation) {
                handle.load();
            }
        });
    }

    fn on_key(self: &Rc<Self>, key: gdk::Key) -> glib::Propagation {
        match key {
            gdk::Key::Escape => {
                self.window.close();
                glib::Propagation::Stop
            }
            gdk::Key::Left => {
                self.previous();
                glib::Propagation::Stop
            }
            gdk::Key::Right => {
                self.next();
                glib::Propagation::Stop
            }
            gdk::Key::plus | gdk::Key::equal => {
                self.zoom_by(1.2);
                glib::Propagation::Stop
            }
            gdk::Key::minus => {
                self.zoom_by(1.0 / 1.2);
                glib::Propagation::Stop
            }
            gdk::Key::_0 => {
                self.fit();
                glib::Propagation::Stop
            }
            gdk::Key::_1 => {
                self.actual_size();
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        }
    }
}

fn header_button(icon: &str, tooltip: &str) -> gtk::Button {
    let button = gtk::Button::from_icon_name(icon);
    button.add_css_class("flat");
    button.set_tooltip_text(Some(tooltip));
    button
}
