//! GTK widgets and views.
//!
//! This layer only orchestrates widgets. File-system logic lives in
//! [`crate::filesystem`]; navigation state lives in [`crate::navigation`].

pub mod dialogs;
pub mod file_view;
pub mod pathbar;
pub mod preview;
pub mod statusbar;
pub mod window;

use std::cell::Cell;

use gtk::{gdk, glib};

use crate::thumbnails::{PixelFormat, Thumbnail};

/// Guards debounced callbacks: only the latest scheduled generation runs.
///
/// This avoids keeping and removing `SourceId`s, which panic if the timeout
/// already fired (GLib removes fired sources itself).
#[derive(Default)]
pub struct Debounce {
    generation: Cell<u64>,
}

impl Debounce {
    /// Starts a new generation and returns its token.
    pub fn next(&self) -> u64 {
        let generation = self.generation.get().wrapping_add(1);
        self.generation.set(generation);
        generation
    }

    /// Invalidates any pending callback.
    pub fn invalidate(&self) {
        self.next();
    }

    /// Whether `generation` is still the latest one.
    pub fn is_current(&self, generation: u64) -> bool {
        self.generation.get() == generation
    }
}

/// Turns decoded RGBA pixels into a GPU-backed texture (main thread only).
pub fn texture_from_thumbnail(thumbnail: &Thumbnail) -> gdk::MemoryTexture {
    let format = match thumbnail.format {
        PixelFormat::Straight => gdk::MemoryFormat::R8g8b8a8,
        PixelFormat::Premultiplied => gdk::MemoryFormat::R8g8b8a8Premultiplied,
    };
    let bytes = glib::Bytes::from_owned(thumbnail.pixels.clone());
    gdk::MemoryTexture::new(
        thumbnail.width as i32,
        thumbnail.height as i32,
        format,
        &bytes,
        thumbnail.stride() as usize,
    )
}

#[cfg(test)]
mod tests {
    use super::Debounce;

    #[test]
    fn only_the_latest_generation_is_current() {
        let debounce = Debounce::default();
        let first = debounce.next();
        let second = debounce.next();

        assert!(!debounce.is_current(first));
        assert!(debounce.is_current(second));

        debounce.invalidate();
        assert!(!debounce.is_current(second));
    }
}
