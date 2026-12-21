//! Main window composition: header bar, search bar, file view, preview and
//! status bar.

use std::rc::Rc;

use gtk::prelude::*;
use gtk::{HeaderBar, gio};

use crate::thumbnails::Service;
use crate::ui::file_view::{FileView, ViewOptions};
use crate::ui::pathbar::PathBar;
use crate::ui::preview::PreviewPane;
use crate::ui::statusbar::StatusBar;

/// Widgets composing the main window.
pub struct Window {
    pub window: gtk::ApplicationWindow,
    pub pathbar: PathBar,
    pub file_view: FileView,
    pub statusbar: StatusBar,
    pub search_bar: gtk::SearchBar,
    pub search_entry: gtk::SearchEntry,
    pub content_stack: gtk::Stack,
    pub empty_icon: gtk::Image,
    pub empty_label: gtk::Label,
    pub preview: PreviewPane,
}

/// Builds the main window and its widgets.
pub fn build(
    application: &gtk::Application,
    thumbnails: Rc<Service>,
    view_options: ViewOptions,
) -> Window {
    let window = gtk::ApplicationWindow::builder()
        .application(application)
        .title("Alloy")
        .default_width(1100)
        .default_height(680)
        .build();

    let pathbar = PathBar::new();
    let file_view = FileView::new(thumbnails, view_options);
    let statusbar = StatusBar::new();
    let preview = PreviewPane::new();

    let header = HeaderBar::new();
    header.set_title_widget(Some(pathbar.widget()));
    header.pack_start(&nav_button("go-previous-symbolic", "Back", "win.back"));
    header.pack_start(&nav_button("go-next-symbolic", "Forward", "win.forward"));
    header.pack_start(&nav_button("go-up-symbolic", "Up", "win.up"));
    header.pack_end(&menu_button());
    window.set_titlebar(Some(&header));

    let search_entry = gtk::SearchEntry::new();
    let search_bar = gtk::SearchBar::new();
    search_bar.set_child(Some(&search_entry));
    search_bar.connect_entry(&search_entry);

    let empty_icon = gtk::Image::from_icon_name("folder-open-symbolic");
    empty_icon.set_pixel_size(64);
    let empty_label = gtk::Label::new(Some("Empty folder"));
    empty_label.add_css_class("dim-label");
    let empty_box = gtk::Box::new(gtk::Orientation::Vertical, 8);
    empty_box.set_valign(gtk::Align::Center);
    empty_box.set_halign(gtk::Align::Center);
    empty_box.set_vexpand(true);
    empty_box.append(&empty_icon);
    empty_box.append(&empty_label);

    let content_stack = gtk::Stack::new();
    content_stack.set_vexpand(true);
    content_stack.set_hexpand(true);
    content_stack.add_named(&file_view.stack, Some("files"));
    content_stack.add_named(&empty_box, Some("empty"));
    content_stack.set_visible_child_name("files");

    let main_area = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    main_area.set_vexpand(true);
    main_area.append(&content_stack);
    main_area.append(preview.widget());

    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.append(&search_bar);
    content.append(&main_area);
    content.append(statusbar.widget());
    window.set_child(Some(&content));

    Window {
        window,
        pathbar,
        file_view,
        statusbar,
        search_bar,
        search_entry,
        content_stack,
        empty_icon,
        empty_label,
        preview,
    }
}

fn nav_button(icon: &str, tooltip: &str, action: &str) -> gtk::Button {
    let button = gtk::Button::from_icon_name(icon);
    button.add_css_class("flat");
    button.set_tooltip_text(Some(tooltip));
    button.set_action_name(Some(action));
    button
}

fn menu_button() -> gtk::MenuButton {
    let create = gio::Menu::new();
    create.append(Some("New Folder"), Some("win.new-folder"));
    create.append(Some("New File"), Some("win.new-file"));

    let edit = gio::Menu::new();
    edit.append(Some("Open"), Some("win.open"));
    edit.append(Some("Cut"), Some("win.cut"));
    edit.append(Some("Copy"), Some("win.copy"));
    edit.append(Some("Paste"), Some("win.paste"));
    edit.append(Some("Select All"), Some("win.select-all"));
    edit.append(Some("Rename"), Some("win.rename"));
    edit.append(Some("Delete"), Some("win.delete"));

    let sort = gio::Menu::new();
    sort.append(Some("Name"), Some("win.sort-name"));
    sort.append(Some("Size"), Some("win.sort-size"));
    sort.append(Some("Type"), Some("win.sort-type"));
    sort.append(Some("Date"), Some("win.sort-date"));

    let view = gio::Menu::new();
    view.append(Some("Grid View"), Some("win.grid-view"));
    view.append(Some("Preview"), Some("win.toggle-preview"));
    view.append(Some("Search"), Some("win.search"));
    view.append(Some("Properties"), Some("win.properties"));
    view.append(Some("Show Hidden Files"), Some("win.show-hidden"));
    view.append(Some("Refresh"), Some("win.refresh"));
    view.append(Some("Location"), Some("win.location"));

    let menu = gio::Menu::new();
    menu.append_section(None, &create);
    menu.append_section(None, &edit);
    menu.append_submenu(Some("Sort"), &sort);
    menu.append_section(None, &view);
    menu.append(Some("Quit"), Some("app.quit"));

    let button = gtk::MenuButton::builder()
        .icon_name("open-menu-symbolic")
        .menu_model(&menu)
        .build();
    button.set_tooltip_text(Some("Menu"));
    button
}
