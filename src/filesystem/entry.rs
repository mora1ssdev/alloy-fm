//! Entry metadata: name, type, size, modification time and formatting helpers.

use std::cmp::Ordering;

use gtk::gio;
use gtk::glib;

/// How the file list is sorted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortKey {
    Name,
    Size,
    Type,
    Date,
}

/// Current sort configuration.
#[derive(Debug, Clone)]
pub struct SortState {
    pub key: SortKey,
    pub descending: bool,
    pub dirs_first: bool,
}

impl Default for SortState {
    fn default() -> Self {
        Self {
            key: SortKey::Name,
            descending: false,
            dirs_first: true,
        }
    }
}

impl SortState {
    /// Selects `key`; selecting the active key again reverses the order.
    pub fn toggle(&mut self, key: SortKey) {
        if self.key == key {
            self.descending = !self.descending;
        } else {
            self.key = key;
            self.descending = false;
        }
    }
}

/// Compares two directory entries for display.
///
/// Directories stay grouped first when `dirs_first` is enabled, regardless of
/// the sort direction. Entries with equal keys fall back to a natural name
/// comparison.
pub fn compare_infos(a: &gio::FileInfo, b: &gio::FileInfo, sort: &SortState) -> Ordering {
    let a_dir = a.file_type() == gio::FileType::Directory;
    let b_dir = b.file_type() == gio::FileType::Directory;
    if sort.dirs_first && a_dir != b_dir {
        return if a_dir {
            Ordering::Less
        } else {
            Ordering::Greater
        };
    }

    let a_name = a.name().to_string_lossy().into_owned();
    let b_name = b.name().to_string_lossy().into_owned();

    let ordering = match sort.key {
        SortKey::Name => natural_cmp(&a_name, &b_name),
        SortKey::Size => a.size().cmp(&b.size()),
        SortKey::Type => a
            .content_type()
            .unwrap_or_default()
            .cmp(&b.content_type().unwrap_or_default()),
        SortKey::Date => a
            .modification_date_time()
            .map(|date| date.to_unix())
            .cmp(&b.modification_date_time().map(|date| date.to_unix())),
    }
    .then_with(|| natural_cmp(&a_name, &b_name));

    if sort.descending {
        ordering.reverse()
    } else {
        ordering
    }
}

/// Case-insensitive natural comparison: digit runs are compared by value, so
/// `file2` sorts before `file10`.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let mut a_chars = a.chars().peekable();
    let mut b_chars = b.chars().peekable();

    loop {
        match (a_chars.peek().copied(), b_chars.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(ca), Some(cb)) => {
                if ca.is_ascii_digit() && cb.is_ascii_digit() {
                    let na = take_digits(&mut a_chars);
                    let nb = take_digits(&mut b_chars);
                    match na.cmp(&nb) {
                        Ordering::Equal => continue,
                        other => return other,
                    }
                }
                let fa = fold(ca);
                let fb = fold(cb);
                if fa != fb {
                    return fa.cmp(&fb);
                }
                a_chars.next();
                b_chars.next();
            }
        }
    }
}

fn take_digits(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> u128 {
    let mut value: u128 = 0;
    while let Some(digit) = chars.peek().copied().and_then(|c| c.to_digit(10)) {
        value = value.saturating_mul(10).saturating_add(digit as u128);
        chars.next();
    }
    value
}

fn fold(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

/// Human-readable size using binary units.
pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];

    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }

    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// Formats a modification time, or an em dash when unavailable.
pub fn format_date(date: Option<glib::DateTime>) -> String {
    date.and_then(|date| date.format("%Y-%m-%d %H:%M").ok())
        .map(|text| text.to_string())
        .unwrap_or_else(|| "—".to_string())
}

/// Formats Unix permission bits as `rwxr-xr-x`.
pub fn format_permissions(mode: u32) -> String {
    const BITS: [(u32, char); 9] = [
        (0o400, 'r'),
        (0o200, 'w'),
        (0o100, 'x'),
        (0o040, 'r'),
        (0o020, 'w'),
        (0o010, 'x'),
        (0o004, 'r'),
        (0o002, 'w'),
        (0o001, 'x'),
    ];
    BITS.iter()
        .map(|(bit, character)| if mode & bit != 0 { *character } else { '-' })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_cmp_orders_numbers_by_value() {
        assert_eq!(natural_cmp("file2", "file10"), Ordering::Less);
        assert_eq!(natural_cmp("file10", "file2"), Ordering::Greater);
        assert_eq!(natural_cmp("file2", "file2"), Ordering::Equal);
    }

    #[test]
    fn natural_cmp_is_case_insensitive() {
        assert_eq!(natural_cmp("Readme", "readme"), Ordering::Equal);
        assert_eq!(natural_cmp("A", "b"), Ordering::Less);
    }

    #[test]
    fn natural_cmp_handles_leading_zeros() {
        assert_eq!(natural_cmp("img01", "img1"), Ordering::Equal);
        assert_eq!(natural_cmp("img01", "img2"), Ordering::Less);
    }

    #[test]
    fn format_permissions_renders_unix_bits() {
        assert_eq!(format_permissions(0o644), "rw-r--r--");
        assert_eq!(format_permissions(0o755), "rwxr-xr-x");
        assert_eq!(format_permissions(0o600), "rw-------");
        assert_eq!(format_permissions(0o000), "---------");
    }

    #[test]
    fn format_size_uses_binary_units() {
        assert_eq!(format_size(0), "0 B");
        assert_eq!(format_size(1023), "1023 B");
        assert_eq!(format_size(1024), "1.0 KiB");
        assert_eq!(format_size(1536), "1.5 KiB");
        assert_eq!(format_size(1024 * 1024), "1.0 MiB");
    }
}
