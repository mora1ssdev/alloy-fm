//! Preview sidebar for the selected entry.

use std::path::Path;

use gtk::gio;
use gtk::prelude::*;

use crate::filesystem::entry;
use crate::thumbnails::Thumbnail;
use crate::ui::texture_from_thumbnail;

/// Sidebar showing the selected image or basic file information.
#[derive(Clone)]
pub struct PreviewPane {
    root: gtk::Box,
    stack: gtk::Stack,
    picture: gtk::Picture,
    info_icon: gtk::Image,
    info_name: gtk::Label,
    info_details: gtk::Label,
}

impl PreviewPane {
    pub fn new() -> Self {
        let stack = gtk::Stack::new();
        stack.set_transition_type(gtk::StackTransitionType::Crossfade);
        stack.set_vexpand(true);

        let empty = gtk::Label::new(Some("No selection"));
        empty.add_css_class("dim-label");

        let picture = gtk::Picture::new();
        picture.set_content_fit(gtk::ContentFit::Contain);
        picture.set_can_shrink(true);
        picture.set_vexpand(true);
        picture.set_margin_top(8);
        picture.set_margin_bottom(8);
        picture.set_margin_start(8);
        picture.set_margin_end(8);

        let info_icon = gtk::Image::new();
        info_icon.set_pixel_size(64);

        let info_name = gtk::Label::new(None);
        info_name.set_wrap(true);
        info_name.set_justify(gtk::Justification::Center);

        let info_details = gtk::Label::new(None);
        info_details.add_css_class("dim-label");
        info_details.set_wrap(true);
        info_details.set_justify(gtk::Justification::Center);

        let info_box = gtk::Box::new(gtk::Orientation::Vertical, 8);
        info_box.set_valign(gtk::Align::Center);
        info_box.set_halign(gtk::Align::Center);
        info_box.set_margin_start(12);
        info_box.set_margin_end(12);
        info_box.append(&info_icon);
        info_box.append(&info_name);
        info_box.append(&info_details);

        stack.add_named(&empty, Some("empty"));
        stack.add_named(&picture, Some("image"));
        stack.add_named(&info_box, Some("info"));
        stack.set_visible_child_name("empty");

        let pane = gtk::Box::new(gtk::Orientation::Vertical, 0);
        pane.set_size_request(300, -1);
        pane.append(&stack);

        let root = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        root.append(&gtk::Separator::new(gtk::Orientation::Vertical));
        root.append(&pane);

        Self {
            root,
            stack,
            picture,
            info_icon,
            info_name,
            info_details,
        }
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    pub fn show_empty(&self) {
        self.stack.set_visible_child_name("empty");
    }

    pub fn show_info(&self, info: &gio::FileInfo, path: &Path) {
        if let Some(icon) = info.icon() {
            self.info_icon.set_from_gicon(&icon);
        }
        self.info_name.set_label(&info.display_name());

        let kind = if info.file_type() == gio::FileType::Directory {
            "Folder".to_string()
        } else {
            info.content_type()
                .map(|kind| kind.to_string())
                .unwrap_or_else(|| "File".to_string())
        };
        let size = if info.file_type() == gio::FileType::Directory {
            String::new()
        } else {
            format!(" · {}", entry::format_size(info.size() as u64))
        };
        self.info_details.set_label(&format!(
            "{kind}{size}\n{}\n{}",
            entry::format_date(info.modification_date_time()),
            path.display()
        ));
        self.stack.set_visible_child_name("info");
    }

    pub fn show_thumbnail(&self, thumbnail: &Thumbnail) {
        let texture = texture_from_thumbnail(thumbnail);
        self.picture.set_paintable(Some(&texture));
        self.stack.set_visible_child_name("image");
    }
}

impl Default for PreviewPane {
    fn default() -> Self {
        Self::new()
    }
}
