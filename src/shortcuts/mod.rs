//! Keyboard shortcuts, registered as GIO actions.
//!
//! Actions keep the logic independent from widgets: the UI only maps
//! accelerators and menu entries to action names.

use gtk::gio;
use gtk::prelude::*;

/// Registers the application-wide actions and their accelerators.
pub fn install(app: &gtk::Application) {
    let quit = gio::SimpleAction::new("quit", None);
    let app_handle = app.clone();
    quit.connect_activate(move |_, _| app_handle.quit());

    app.add_action(&quit);
    app.set_accels_for_action("app.quit", &["<primary>q"]);

    // Window actions. The actions themselves are registered by `App`.
    app.set_accels_for_action("win.back", &["<alt>Left", "BackSpace"]);
    app.set_accels_for_action("win.forward", &["<alt>Right"]);
    app.set_accels_for_action("win.up", &["<alt>Up"]);
    app.set_accels_for_action("win.refresh", &["<primary>r"]);
    app.set_accels_for_action("win.show-hidden", &["<primary>h"]);
    app.set_accels_for_action("win.location", &["<primary>l"]);

    // File operations.
    app.set_accels_for_action("win.select-all", &["<primary>a"]);
    app.set_accels_for_action("win.copy", &["<primary>c"]);
    app.set_accels_for_action("win.cut", &["<primary>x"]);
    app.set_accels_for_action("win.paste", &["<primary>v"]);
    app.set_accels_for_action("win.rename", &["F2"]);
    app.set_accels_for_action("win.delete", &["Delete"]);
    app.set_accels_for_action("win.delete-permanent", &["<shift>Delete"]);
    app.set_accels_for_action("win.new-folder", &["<primary><shift>n"]);
    app.set_accels_for_action("win.search", &["<primary>f"]);
    app.set_accels_for_action("win.properties", &["<primary>i"]);
    app.set_accels_for_action("win.toggle-preview", &["F3"]);
}
