mod app;
mod config;
mod filesystem;
mod navigation;
mod preview;
mod shortcuts;
mod thumbnails;
mod ui;

use std::sync::OnceLock;
use std::time::Instant;

use gtk::gio;
use gtk::glib;
use gtk::prelude::*;

pub const APP_ID: &str = "org.alloyfm.Alloy";

static START: OnceLock<Instant> = OnceLock::new();

/// Whether `ALLOY_TRACE` is set.
pub(crate) fn tracing() -> bool {
    std::env::var_os("ALLOY_TRACE").is_some()
}

/// Prints a timestamped diagnostic when `ALLOY_TRACE` is set.
pub(crate) fn mark(label: &str) {
    if !tracing() {
        return;
    }
    let start = START.get_or_init(Instant::now);
    eprintln!(
        "alloy: {:>8.2} ms  {label}",
        start.elapsed().as_secs_f64() * 1000.0
    );
}

fn main() -> glib::ExitCode {
    let _ = START.set(Instant::now());
    mark("process started");

    let app = gtk::Application::builder()
        .application_id(APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_OPEN)
        .build();

    app.connect_startup(shortcuts::install);
    app.connect_activate(app::activate);
    app.connect_open(app::open);

    app.run()
}
