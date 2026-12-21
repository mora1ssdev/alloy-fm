//! Current directory, path validation and navigation history.

use std::path::{Path, PathBuf};

/// Browsing history with a cursor, like a browser.
#[derive(Debug, Default)]
pub struct History {
    entries: Vec<PathBuf>,
    index: usize,
}

impl History {
    /// The location under the cursor, if any.
    pub fn current(&self) -> Option<&Path> {
        self.entries.get(self.index).map(PathBuf::as_path)
    }

    /// Records a new location, discarding the forward branch.
    pub fn push(&mut self, path: PathBuf) {
        if self.current() == Some(path.as_path()) {
            return;
        }
        self.entries.truncate(self.index + 1);
        self.entries.push(path);
        self.index = self.entries.len() - 1;
    }

    /// Moves the cursor one step back and returns the target location.
    pub fn back(&mut self) -> Option<PathBuf> {
        if self.index == 0 {
            return None;
        }
        self.index -= 1;
        self.entries.get(self.index).cloned()
    }

    /// Moves the cursor one step forward and returns the target location.
    pub fn forward(&mut self) -> Option<PathBuf> {
        if self.index + 1 >= self.entries.len() {
            return None;
        }
        self.index += 1;
        self.entries.get(self.index).cloned()
    }
}

/// Expands `~` and `~/…` using the current user's home directory.
pub fn expand_path(input: &str) -> PathBuf {
    let input = input.trim();
    if (input == "~" || input.starts_with("~/"))
        && let Some(home) = std::env::var_os("HOME")
    {
        let mut path = PathBuf::from(home);
        if let Some(rest) = input.strip_prefix("~/") {
            path.push(rest);
        }
        return path;
    }
    PathBuf::from(input)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_walks_back_and_forward() {
        let mut history = History::default();
        history.push(PathBuf::from("/a"));
        history.push(PathBuf::from("/b"));
        history.push(PathBuf::from("/c"));

        assert_eq!(history.back(), Some(PathBuf::from("/b")));
        assert_eq!(history.back(), Some(PathBuf::from("/a")));
        assert_eq!(history.back(), None);

        assert_eq!(history.forward(), Some(PathBuf::from("/b")));
        assert_eq!(history.forward(), Some(PathBuf::from("/c")));
        assert_eq!(history.forward(), None);
    }

    #[test]
    fn pushing_after_back_discards_forward_branch() {
        let mut history = History::default();
        history.push(PathBuf::from("/a"));
        history.push(PathBuf::from("/b"));
        history.back();
        history.push(PathBuf::from("/c"));

        assert_eq!(history.current(), Some(Path::new("/c")));
        assert_eq!(history.forward(), None);
    }

    #[test]
    fn pushing_the_same_path_is_a_no_op() {
        let mut history = History::default();
        history.push(PathBuf::from("/a"));
        history.push(PathBuf::from("/a"));

        assert_eq!(history.back(), None);
    }

    #[test]
    fn expand_path_keeps_absolute_paths() {
        assert_eq!(expand_path("/tmp"), PathBuf::from("/tmp"));
        assert_eq!(expand_path("  /tmp  "), PathBuf::from("/tmp"));
    }
}
