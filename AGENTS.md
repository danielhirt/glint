# AGENTS.md

This file describes the repository layout, platform boundaries, and rules for changes in Glint.

## Scope

Keep Glint minimal and local-first. Stick to app launching, running-app switching with smart suggestions, plain-file snippets, fallback local file search, and clean local ergonomics. Don't add plugin systems, clipboard history, password management, telemetry, auto-registered Login Items, or extra macOS keychains.

## Architecture and platform boundaries

- **`crates/glint-core`** owns all platform-agnostic logic: XDG path resolution, `config.toml` parsing, hotkey syntax parsing, `snippets.toml` loading/saving and placeholder expansion, the extensible `ActionRegistry` (`actions.rs`) for system actions, accent-insensitive fuzzy matching, frecency and per-query decay/persistence, suggestion ranking (including activation recency and frontmost-app demotion), and fallback file ranking. Keep it free of OS-specific frameworks, hardcoded macOS paths, and UI assumptions so a future Linux frontend can import it directly.
- **`crates/glint-ffi`** exposes a small C ABI (`crates/glint-ffi/include/glint_core.h`) as a static library (`libglint_ffi.a`). Keep FFI payloads simple and JSON-serialized so non-Rust hosts don't depend on fragile struct layouts.
- **`macos/`** holds the Swift and AppKit shell (`Sources/GlintApp/` library + `Sources/Glint/main.swift` entrypoint + `Tests/GlintTests/`):
  - `CoreBridge.swift`: Swift wrapper over `CGlintCore`.
  - `HotkeyManager.swift`: Carbon `RegisterEventHotKey` registration.
  - `AppDiscovery.swift`: Parallel `.app` bundle scanning, directory-mtime catalog cache, pre-rasterized icon caching, running-app detection, and app/file launch and reveal.
  - `FileSearch.swift`: Debounced, cancellable in-process Spotlight `MDQuery` and direct-path fallback file search.
  - `SystemActions.swift`: Extensible `SystemActionHandler` protocol and `SystemActionExecutor` registry mapping `action_key` values to macOS implementations.
  - `PasteService.swift`: Pasteboard writes, clipboard restoration, and lazy `AXIsProcessTrusted()` + `CGEvent` `Cmd+V` pasting.
  - `LauncherPanel.swift`: Non-activating `NSPanel`, contextual section headers, inline snippet editor, inline action confirmation prompt, keyboard navigation, and result rendering.
  - `AppDelegate.swift`: App lifecycle, `didActivateApplicationNotification` tracking, reload-on-open checks, optional menu bar item, and action dispatch.

- **`linux/`** holds the native Rust + GTK 4 frontend linking `glint-core` directly (`linux/Cargo.toml`, excluded from the root Cargo workspace so macOS builds don't require GTK 4 headers):
  - `main.rs`: CLI subcommands (`toggle`, `open`, `close`, `new-snippet`, `reload`, `daemon`, `quit`) and GTK application bootstrap.
  - `ipc.rs`: Lightweight single-instance Unix socket server/client at `$XDG_RUNTIME_DIR/glint.sock`.
  - `apps.rs`: XDG `.desktop` discovery, directory-mtime catalog cache, window-class matching, `uwsm`/detached app launching, and `xdg-open`/`FileManager1` file actions.
  - `compositor.rs`: Hyprland Unix socket IPC (`clients`, `activewindow`, `monitors`, `focuswindow`, `closewindow`, `sendshortcut`, and `.socket2.sock` live event listener) with graceful generic fallback.
  - `file_search.rs`: Cancellable breadth-first local file search and direct-path resolution.
  - `paste.rs`: Wayland (`wl-copy`/`wl-paste`) and X11 clipboard helpers, snippet auto-paste (terminal-aware `Ctrl+Shift+V` vs `Ctrl+V`), and clipboard restoration.
  - `system_actions.rs`: Extensible `SystemActionHandler` trait and `SystemActionExecutor` registry (`empty_trash`, `sleep`, `close_all_apps`).
  - `ui.rs` & `style.css`: GTK 4 + `gtk4-layer-shell` overlay panel (with floating-window fallback), active-monitor placement, contextual section headers, inline snippet editor, inline action confirmation prompt, and dark/light theming.
  - `app.rs`: Controller wiring `glint-core::Engine`, compositor events, IPC commands, reload-on-open checks, and action dispatch.

Put new logic in `glint-core` whenever it doesn't directly touch AppKit, Carbon, GTK, or OS APIs.

## Common commands

- Run tests: `make test`
- Check Rust formatting and clippy lints: `make lint`
- Build the frontend binary: `make build`
- Build (and on macOS, sign `build/Glint.app`): `make app`
- Build and launch locally (replacing any running instance): `make run`
- Build and install (`/Applications/Glint.app` on macOS, `~/.local/bin/glint` on Linux): `make install`
- Clean build outputs: `make clean`

## Conventions

- Run `make lint`, `make test`, and `make app` before finishing a change that touches Rust, FFI, or Swift code.
- Keep `~/.config/glint/config.toml` and `~/.config/glint/snippets.toml` 100% OS-agnostic.
- Never prompt for Accessibility permission on startup; check `AXIsProcessTrusted()` lazily only when pasting a snippet, and fall back to copying to the clipboard.
- Keep documentation concise and limited to `README.md` and `AGENTS.md`.
- Keep all prose and code comments original and self-contained; don't reference other launchers as prior art or inspiration.
