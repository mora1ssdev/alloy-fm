//! Internal copy/cut clipboard and paste planning.

use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipboardMode {
    Copy,
    Cut,
}

/// Paths staged for a later paste.
#[derive(Debug, Default)]
pub struct Clipboard {
    paths: Vec<PathBuf>,
    mode: Option<ClipboardMode>,
}

impl Clipboard {
    pub fn set(&mut self, paths: Vec<PathBuf>, mode: ClipboardMode) {
        self.paths = paths;
        self.mode = Some(mode);
    }

    pub fn paths(&self) -> &[PathBuf] {
        &self.paths
    }

    pub fn mode(&self) -> Option<ClipboardMode> {
        self.mode
    }

    pub fn clear(&mut self) {
        self.paths.clear();
        self.mode = None;
    }
}
