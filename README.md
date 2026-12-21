# Alloy

A minimal, fast file manager for Linux/Wayland, written in Rust with GTK4.
Made for CachyOS + Hyprland.

Priority order: **performance > simplicity > functionality > aesthetics**.
Every feature has to justify its cost in CPU, RAM and complexity.

## Features

- Native Wayland/GTK4 UI, no Electron or web engine.
- List and grid views sharing the same model and selection.
- Breadcrumb path bar, `Ctrl+L` location entry, back/forward/up history.
- Natural sorting by name, size, type or date; directories first; hidden files.
- Instant filtering of the current directory (`Ctrl+F`).
- Multi-selection, copy/cut/paste, move, rename, create files and folders.
- Delete to trash with confirmation, or permanent delete with a stronger one.
- Conflict handling (replace / skip / keep both / cancel) with progress and
  cancellation for long operations.
- Image thumbnails (PNG, JPEG, WebP, GIF, BMP, SVG) with a bounded memory LRU
  and a size-capped disk cache.
- Preview sidebar and a built-in image viewer with zoom, fit, pan and
  previous/next navigation.
- Properties dialog with type, size, modification date and permissions.
- TOML configuration.
- Directory monitoring through GIO/inotify, no polling.

## Requirements

- Linux with Wayland (developed on CachyOS + Hyprland)
- GTK 4.20 or newer, with development headers
- Rust stable

On CachyOS:

```sh
sudo pacman -S --needed base-devel gtk4
```

WebP thumbnails use the system gdk-pixbuf WebP loader (present on CachyOS).
If it is missing, install `webp-pixbuf-loader`.

## Build

```sh
cargo build --release
```

## Install

```sh
./install.sh                          # user install in ~/.local
PREFIX=/usr/local sudo ./install.sh    # system-wide install
```

The script installs the binary, the `.desktop` file and the icon.

Prebuilt Linux tarballs are published on GitHub Releases. `scripts/package.sh`
builds the archive and its `SHA256SUMS` locally; the Nebula installer consumes
that release.

## Make it the default file manager

Hyprland has no default-app setting of its own; it uses the XDG defaults:

```sh
xdg-mime default org.alloyfm.Alloy.desktop inode/directory
```

Hyprland keybind example (`~/.config/hypr/hyprland.conf`):

```ini
bind = $mainMod, E, exec, alloy-fm
```

`alloy-fm [PATH]` opens a directory, or forwards it to the running instance.

## Configuration

`$XDG_CONFIG_HOME/alloy/config.toml` (usually `~/.config/alloy/config.toml`).
Missing options use defaults. An invalid file falls back to defaults with a
warning and is left untouched. The file is created when a runtime option
(hidden files, view mode, sorting, preview) is changed.

```toml
[general]
start_dir = "~"
show_hidden = false
confirm_delete = true
delete_mode = "trash"        # trash | permanent
images_in_viewer = true

[view]
mode = "list"               # list | grid
icon_size = 64             # grid icon size, 16..128
dirs_first = true
sort_by = "name"           # name | size | type | date
sort_desc = false
preview = true

[thumbnails]
enabled = true
max_px = 256               # decode cap for list/grid thumbnails
memory_cache_mb = 32
disk_cache_mb = 256

[theme]
mode = "system"            # system | light | dark
```

## Keyboard shortcuts

| Shortcut | Action |
|---|---|
| `Ctrl+L` | Location entry |
| `Alt+Left`, `Backspace` | Back |
| `Alt+Right` | Forward |
| `Alt+Up` | Parent directory |
| `Enter` | Open file or folder |
| `Ctrl+R` | Refresh |
| `Ctrl+H` | Show/hide hidden files |
| `Ctrl+F` | Search the current directory |
| `Ctrl+I` | Properties |
| `F3` | Toggle preview sidebar |
| `Ctrl+A` | Select all |
| `Ctrl+C` / `Ctrl+X` / `Ctrl+V` | Copy / cut / paste |
| `F2` | Rename |
| `Delete` | Move to trash (or permanent, per config) |
| `Shift+Delete` | Delete permanently |
| `Ctrl+Shift+N` | New folder |
| `Ctrl+Q` | Quit |
| `Esc` | Clear search / close dialog |

In the image viewer: `←`/`→` previous/next, `+`/`-` zoom, `Ctrl+scroll` zoom,
`0` fit to window, `1` actual size, `Esc` close.

## Performance

See [PERFORMANCE.md](PERFORMANCE.md) for measured numbers and methodology.

On a GPU-less VM, GTK's software GL renderer dominates memory use. Forcing the
Cairo renderer brings the same window down to roughly a third of the RSS:

```sh
GSK_RENDERER=cairo cargo run
```

On real hardware, leave the default renderer.

## Project structure

```
src/
├── main.rs                # GtkApplication bootstrap
├── app.rs                 # state, GIO actions and file-manager behaviour
├── config/                # TOML schema, defaults, validation
├── filesystem/            # entries, file operations, clipboard
├── navigation/            # current directory and history
├── ui/                    # window, path bar, list/grid, preview, dialogs
├── preview/               # image viewer
├── thumbnails/            # workers, decode, memory and disk caches
└── shortcuts/             # accelerators
```

## Development

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
ALLOY_TRACE=1 cargo run -- ~/Pictures   # timing marks on stderr
scripts/measure.sh ~/Pictures           # RSS, threads, idle CPU
```

## Roadmap

See [ROADMAP.md](ROADMAP.md) for the milestones, performance budgets and
deliberate non-goals.
