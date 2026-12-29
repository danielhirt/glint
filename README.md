# Glint

Glint is a fast, local-first command launcher for launching apps, switching between running apps, expanding text snippets, and finding local files. It runs on macOS today, with a platform-agnostic Rust core built for a future Linux frontend.

## What Glint does

- **App launcher, switcher, and suggestions:** Press a global hotkey (default `Option+Space`) to open a floating panel. When the search field is empty, Glint shows **Suggestions** ranked by recent OS-wide app switches, running state, and frecency, demoting the app you're already in so `Option+Space` → `Return` jumps straight to your previous app. Typing learns per-query selections over time.
- **Local snippets:** Store plain text snippets in `~/.config/glint/snippets.toml`, search them in the same palette (or prefix your query with `;` to filter to snippets), paste or copy them, and add, edit, or delete snippets inline without leaving the launcher.
- **System actions:** Search built-in system commands alongside apps—including **Empty Trash**, **Sleep**, and **Close All Applications** (which shows an inline confirmation prompt before asking running apps to quit). System actions stay out of empty-query suggestions so a reflex `Return` never triggers them by accident.
- **Fallback file search:** When a query doesn't match an application (default fallback mode), Glint searches local files and folders, ranks them with the same accent-insensitive fuzzy matcher and frecency store, and opens or reveals them. Direct paths starting with `~/` or `/` also resolve immediately.
- **Zero background noise:** Glint doesn't register a Login Item, create extra macOS keychains, or run background file watchers. It checks file modification times when you open the panel and reloads changed config or snippets on demand.

## Requirements

- macOS 13 or newer
- Rust (`cargo` / `rustc`)
- Swift toolchain (Xcode or Command Line Tools)

## Build and run

1. Run the Rust and Swift tests:

   ```sh
   make test
   ```

2. Build and sign the local app bundle (`build/Glint.app`):

   ```sh
   make app
   ```

3. Launch Glint (replacing any running instance):

   ```sh
   make run
   ```

To remove build outputs, run `make clean`. To check formatting and lints, run `make lint`. To install or update `/Applications/Glint.app` and launch it from there, run `make install`.

## Keyboard controls

- **Open or close:** `Option+Space` (configurable)
- **Move selection:** `Up` / `Down` or `Ctrl+P` / `Ctrl+N`
- **Launch app, switch to running app, paste snippet, or open file:** `Return`
- **Reveal app or file in Finder, or copy snippet without pasting:** `Cmd+Return`
- **Filter to snippets only:** start your query with `;`
- **Create a new snippet inline:** `Cmd+N` (save with `Cmd+Return`, cancel with `Esc`)
- **Edit the selected snippet inline:** `Cmd+E`
- **Delete the selected snippet (or the snippet being edited):** `Cmd+Delete` twice to confirm
- **Reload config, snippets, and apps:** `Cmd+R`
- **Close panel:** `Esc`

If you want `Return` to paste snippets directly into the previous app, grant Glint Accessibility access in **System Settings > Privacy & Security > Accessibility**. After pasting, Glint restores your previous clipboard contents. Without Accessibility access, Glint copies the expanded snippet to your clipboard and leaves pasting to you.

> If you rebuild Glint frequently and want macOS to keep your Accessibility grant across rebuilds, sign with a local code-signing certificate instead of the default ad-hoc signature:
>
> ```sh
> make app CODESIGN_IDENTITY="Your Local Cert Name"
> ```

## Configuration

Glint reads OS-agnostic configuration from `~/.config/glint` and stores frecency and per-query history in `~/.local/share/glint/frecency.json`. If `XDG_CONFIG_HOME` or `XDG_DATA_HOME` is set in Glint's process environment (for example when launched from a shell or on Linux), Glint uses those directories instead. Both config files are optional; Glint uses defaults when they don't exist.

### `~/.config/glint/config.toml`

```toml
hotkey = "alt+space"
# app_dirs = ["/Applications", "/System/Applications", "/System/Applications/Utilities", "~/Applications"]
# snippets_path = "~/.config/glint/snippets.toml"

[appearance]
width = 640
max_results = 8
theme = "system" # "system", "dark", or "light"
show_menu_bar_icon = true

[fallback]
mode = "files" # "files" (default) or "none"
# search_dirs = ["~/Documents", "~/Downloads", "~/Desktop"]
```

Combine at least one of `cmd`, `alt` (or `option`), or `ctrl` (plus optional `shift`) with letters, digits, `space`, `return`, `tab`, `escape`, or punctuation, or bind a function key (`f1`–`f12`) with or without modifiers. If you choose a shortcut that macOS reserves (such as `cmd+space`), disable the conflicting macOS shortcut first.

### `~/.config/glint/snippets.toml`

```toml
[[snippet]]
name = "Email sign-off"
keyword = "sig"
content = """
Best,
Daniel"""

[[snippet]]
name = "Today ISO"
keyword = "today"
content = "{{date}}"
```

Typing an exact `keyword` always ranks that snippet first. Supported placeholders are `{{date}}`, `{{time}}`, `{{datetime}}`, and `{{clipboard}}`. Glint expands placeholders in a single pass, so placeholders inside clipboard text aren't re-expanded.

## Architecture

- `crates/glint-core`: Platform-agnostic Rust library for config parsing, accent-insensitive fuzzy matching, frecency and per-query scoring, suggestion ranking, snippet rendering, and file result ranking.
- `crates/glint-ffi`: Minimal C ABI static library (`libglint_ffi.a`) and header (`include/glint_core.h`) bridging `glint-core` to non-Rust UI shells.
- `macos/`: Thin Swift and AppKit shell handling the floating `NSPanel`, Carbon global hotkey, `.app` discovery, OS-wide app-activation observation, Spotlight `MDQuery` fallback file search, and pasteboard actions.

A future Linux frontend can link `glint-core` directly as a Rust crate and share the same `~/.config/glint/` files.

## License

MIT. See [LICENSE](LICENSE).
