use crate::apps::AppCatalog;
use glint_core::config::HotkeySpec;
use glint_core::search::AppEntry;
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::env;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

const IPC_TIMEOUT: Duration = Duration::from_millis(500);
const GLINT_BIND_DESCRIPTION: &str = "Toggle Glint";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyRegistration {
    /// Dynamically registered by Glint for this session (should be unbound on exit/change).
    RegisteredDynamic,
    /// Already bound to Glint in the user's compositor config (leave untouched on exit).
    AlreadyBoundToGlint,
    /// Not supported by this compositor backend.
    Unsupported,
}

#[derive(Debug, Clone)]
pub struct WindowInfo {
    pub address: String,
    pub class: String,
    pub initial_class: String,
    pub title: String,
    pub initial_title: String,
    pub pid: u32,
    pub focus_history_id: i32,
    pub mapped: bool,
    pub hidden: bool,
}

#[derive(Debug, Clone)]
pub struct MonitorInfo {
    pub name: String,
    pub width: i32,
    pub height: i32,
    pub scale: f64,
}

#[derive(Debug, Clone)]
pub enum CompositorEvent {
    ActiveWindowChanged { address: Option<String> },
    WindowsChanged,
    ConfigReloaded,
}

#[derive(Debug, Default)]
pub struct RunningSnapshot {
    pub running_ids: HashSet<String>,
    pub extra_running: Vec<AppEntry>,
    /// Maps an `AppEntry.id` to the most recently focused window address for instant switching.
    pub window_for_app_id: HashMap<String, String>,
    /// Maps a window address (normalized with `0x` prefix) to its `AppEntry.id`.
    pub app_id_for_window: HashMap<String, String>,
    /// Maps a window address to its compositor class (for terminal paste detection).
    pub class_for_window: HashMap<String, String>,
}

#[derive(Debug, Clone)]
pub enum Compositor {
    Hyprland(HyprlandClient),
    Generic,
}

impl Compositor {
    pub fn detect() -> Self {
        if let Some(client) = HyprlandClient::from_env() {
            Self::Hyprland(client)
        } else {
            Self::Generic
        }
    }

    pub fn is_hyprland(&self) -> bool {
        matches!(self, Self::Hyprland(_))
    }

    pub fn clients(&self) -> Vec<WindowInfo> {
        match self {
            Self::Hyprland(h) => h.clients(),
            Self::Generic => Vec::new(),
        }
    }

    pub fn active_window(&self) -> Option<WindowInfo> {
        match self {
            Self::Hyprland(h) => h.active_window(),
            Self::Generic => None,
        }
    }

    pub fn focused_monitor(&self) -> Option<MonitorInfo> {
        match self {
            Self::Hyprland(h) => h.focused_monitor(),
            Self::Generic => None,
        }
    }

    pub fn focus_window(&self, address: &str) -> Result<(), String> {
        match self {
            Self::Hyprland(h) => h.focus_window(address),
            Self::Generic => Err("window focusing is not supported on this compositor".to_string()),
        }
    }

    pub fn close_window(&self, address: &str) -> Result<(), String> {
        match self {
            Self::Hyprland(h) => h.close_window(address),
            Self::Generic => Err("closing windows is not supported on this compositor".to_string()),
        }
    }

    pub fn send_shortcut(&self, mods: &str, key: &str, address: &str) -> Result<(), String> {
        match self {
            Self::Hyprland(h) => h.send_shortcut(mods, key, address),
            Self::Generic => {
                Err("sending shortcuts is not supported on this compositor".to_string())
            }
        }
    }

    pub fn register_hotkey(
        &self,
        spec: &HotkeySpec,
        toggle_command: &str,
    ) -> Result<HotkeyRegistration, String> {
        match self {
            Self::Hyprland(h) => h.register_hotkey(spec, toggle_command),
            Self::Generic => Ok(HotkeyRegistration::Unsupported),
        }
    }

    pub fn unregister_hotkey(&self, spec: &HotkeySpec) {
        if let Self::Hyprland(h) = self {
            let _ = h.unregister_hotkey(spec);
        }
    }

    pub fn spawn_event_listener<F>(&self, on_event: F)
    where
        F: Fn(CompositorEvent) + Send + 'static,
    {
        if let Self::Hyprland(h) = self {
            h.spawn_event_listener(on_event);
        }
    }

    pub fn running_snapshot(&self, catalog: &AppCatalog) -> RunningSnapshot {
        let mut snapshot = RunningSnapshot::default();
        let self_pid = std::process::id();
        let mut clients = self.clients();
        // Lowest focus_history_id is the most recently focused window.
        clients.sort_by_key(|c| c.focus_history_id);

        let mut seen_extra_ids: HashSet<String> = HashSet::new();

        for win in clients {
            if !win.mapped || win.hidden || win.pid == self_pid {
                continue;
            }
            if is_glint_window(&win) {
                continue;
            }

            let addr = normalize_address(&win.address);
            let best_class = if !win.class.is_empty() {
                win.class.clone()
            } else {
                win.initial_class.clone()
            };
            snapshot
                .class_for_window
                .insert(addr.clone(), best_class.clone());

            let exe_base = process_exe_basename(win.pid);
            if let Some(app) =
                catalog.find_for_window(&win.class, &win.initial_class, exe_base.as_deref())
            {
                snapshot.running_ids.insert(app.id.clone());
                snapshot
                    .window_for_app_id
                    .entry(app.id.clone())
                    .or_insert_with(|| addr.clone());
                snapshot.app_id_for_window.insert(addr, app.id.clone());
            } else {
                let extra_id = extra_window_app_id(&win);
                snapshot.running_ids.insert(extra_id.clone());
                snapshot
                    .window_for_app_id
                    .entry(extra_id.clone())
                    .or_insert_with(|| addr.clone());
                snapshot
                    .app_id_for_window
                    .insert(addr.clone(), extra_id.clone());

                if seen_extra_ids.insert(extra_id.clone()) {
                    let display_name = extra_window_display_name(&win);
                    let mut keywords = Vec::new();
                    if !win.class.is_empty() && !win.class.eq_ignore_ascii_case(&display_name) {
                        keywords.push(win.class.clone());
                    }
                    if !win.title.is_empty() && !win.title.eq_ignore_ascii_case(&display_name) {
                        keywords.push(win.title.clone());
                    }
                    snapshot.extra_running.push(AppEntry {
                        id: extra_id,
                        name: display_name,
                        path: format!("window:{addr}"),
                        is_running: true,
                        keywords,
                    });
                }
            }
        }

        snapshot
    }
}

fn is_glint_window(win: &WindowInfo) -> bool {
    let cls = win.class.to_ascii_lowercase();
    let init = win.initial_class.to_ascii_lowercase();
    cls == "glint"
        || cls == "com.danielhirt.glint"
        || init == "glint"
        || init == "com.danielhirt.glint"
}

fn extra_window_app_id(win: &WindowInfo) -> String {
    let key = if !win.class.trim().is_empty() {
        win.class.trim().to_ascii_lowercase()
    } else if !win.initial_class.trim().is_empty() {
        win.initial_class.trim().to_ascii_lowercase()
    } else {
        normalize_address(&win.address)
    };
    format!("window:{key}")
}

fn extra_window_display_name(win: &WindowInfo) -> String {
    if !win.initial_title.trim().is_empty() {
        return win.initial_title.trim().to_string();
    }
    if !win.class.trim().is_empty() {
        let cls = win.class.trim();
        let tail = cls.rsplit('.').next().unwrap_or(cls);
        if !tail.is_empty() {
            return tail.to_string();
        }
    }
    if !win.title.trim().is_empty() {
        return win.title.trim().to_string();
    }
    "Window".to_string()
}

pub fn normalize_address(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.starts_with("0x") || trimmed.starts_with("0X") {
        format!("0x{}", trimmed[2..].to_ascii_lowercase())
    } else {
        format!("0x{}", trimmed.to_ascii_lowercase())
    }
}

fn process_exe_basename(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    let exe_path = fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    exe_path
        .file_name()
        .and_then(|n| n.to_str())
        .map(|s| s.trim_end_matches(" (deleted)").to_string())
        .filter(|s| !s.is_empty())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HyprlandDialect {
    Lua,
    Hyprlang,
}

#[derive(Debug, Clone)]
pub struct HyprlandClient {
    socket1: PathBuf,
    socket2: PathBuf,
    dialect: HyprlandDialect,
}

impl HyprlandClient {
    pub fn from_env() -> Option<Self> {
        let sig = env::var("HYPRLAND_INSTANCE_SIGNATURE")
            .ok()
            .filter(|s| !s.is_empty())?;
        let base = env::var_os("XDG_RUNTIME_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .map(|p| p.join("hypr").join(&sig))
            .filter(|p| p.join(".socket.sock").exists())
            .unwrap_or_else(|| PathBuf::from("/tmp/hypr").join(&sig));

        let socket1 = base.join(".socket.sock");
        let socket2 = base.join(".socket2.sock");
        if !socket1.exists() {
            return None;
        }

        let mut client = Self {
            socket1,
            socket2,
            dialect: HyprlandDialect::Hyprlang,
        };
        if client
            .request("eval return 1")
            .is_ok_and(|resp| resp.trim() == "ok")
        {
            client.dialect = HyprlandDialect::Lua;
        }
        Some(client)
    }

    fn request(&self, command: &str) -> Result<String, String> {
        let mut stream = UnixStream::connect(&self.socket1)
            .map_err(|err| format!("failed to connect to Hyprland IPC: {err}"))?;
        let _ = stream.set_read_timeout(Some(IPC_TIMEOUT));
        let _ = stream.set_write_timeout(Some(IPC_TIMEOUT));

        stream
            .write_all(command.as_bytes())
            .map_err(|err| format!("failed to send Hyprland IPC command: {err}"))?;
        let _ = stream.shutdown(std::net::Shutdown::Write);

        let mut response = String::new();
        stream
            .read_to_string(&mut response)
            .map_err(|err| format!("failed to read Hyprland IPC response: {err}"))?;
        Ok(response)
    }

    pub fn clients(&self) -> Vec<WindowInfo> {
        let Ok(raw) = self.request("j/clients") else {
            return Vec::new();
        };
        let Ok(parsed): Result<Vec<HyprWindow>, _> = serde_json::from_str(&raw) else {
            return Vec::new();
        };
        parsed.into_iter().map(WindowInfo::from).collect()
    }

    pub fn active_window(&self) -> Option<WindowInfo> {
        let raw = self.request("j/activewindow").ok()?;
        let parsed: HyprWindow = serde_json::from_str(&raw).ok()?;
        if parsed.address.is_empty() || parsed.address == "0x0" {
            return None;
        }
        Some(WindowInfo::from(parsed))
    }

    pub fn focused_monitor(&self) -> Option<MonitorInfo> {
        let raw = self.request("j/monitors").ok()?;
        let parsed: Vec<HyprMonitor> = serde_json::from_str(&raw).ok()?;
        let mon = parsed
            .iter()
            .find(|m| m.focused)
            .or_else(|| parsed.first())?;
        Some(MonitorInfo {
            name: mon.name.clone(),
            width: mon.width,
            height: mon.height,
            scale: if mon.scale > 0.0 { mon.scale } else { 1.0 },
        })
    }

    pub fn focus_window(&self, address: &str) -> Result<(), String> {
        let addr = normalize_address(address);
        let cmd = match self.dialect {
            HyprlandDialect::Lua => {
                format!("eval hl.dispatch(hl.dsp.focus({{ window = \"address:{addr}\" }}))")
            }
            HyprlandDialect::Hyprlang => format!("dispatch focuswindow address:{addr}"),
        };
        let resp = self.request(&cmd)?;
        if resp.trim() == "ok" {
            Ok(())
        } else {
            Err(format!("Hyprland focuswindow failed: {}", resp.trim()))
        }
    }

    pub fn close_window(&self, address: &str) -> Result<(), String> {
        let addr = normalize_address(address);
        let cmd = match self.dialect {
            HyprlandDialect::Lua => {
                format!("eval hl.dispatch(hl.dsp.window.close({{ window = \"address:{addr}\" }}))")
            }
            HyprlandDialect::Hyprlang => format!("dispatch closewindow address:{addr}"),
        };
        let resp = self.request(&cmd)?;
        if resp.trim() == "ok" {
            Ok(())
        } else {
            Err(format!("Hyprland closewindow failed: {}", resp.trim()))
        }
    }

    pub fn send_shortcut(&self, mods: &str, key: &str, address: &str) -> Result<(), String> {
        let addr = normalize_address(address);
        let cmd = match self.dialect {
            HyprlandDialect::Lua => format!(
                "eval hl.dispatch(hl.dsp.send_shortcut({{ mods = {}, key = {}, window = \"address:{addr}\" }}))",
                lua_quote(mods),
                lua_quote(key),
            ),
            HyprlandDialect::Hyprlang => {
                format!("dispatch sendshortcut {mods},{key},address:{addr}")
            }
        };
        let resp = self.request(&cmd)?;
        if resp.trim() == "ok" {
            Ok(())
        } else {
            Err(format!("Hyprland sendshortcut failed: {}", resp.trim()))
        }
    }

    pub fn register_hotkey(
        &self,
        spec: &HotkeySpec,
        toggle_command: &str,
    ) -> Result<HotkeyRegistration, String> {
        let target_mask = hypr_modmask(spec);
        let target_key = hypr_key_name(&spec.key);

        if let Some(existing) = self.find_bind(target_mask, target_key) {
            if existing.description == GLINT_BIND_DESCRIPTION
                || existing.arg.to_ascii_lowercase().contains("glint")
            {
                return Ok(HotkeyRegistration::AlreadyBoundToGlint);
            }
            let desc = if existing.description.is_empty() {
                existing.dispatcher
            } else {
                existing.description
            };
            return Err(format!("already bound in Hyprland ({desc})"));
        }

        let cmd = match self.dialect {
            HyprlandDialect::Lua => {
                let combo = format_lua_hotkey(spec);
                format!(
                    "eval hl.bind({}, hl.dsp.exec_cmd({}), {{ description = {} }})",
                    lua_quote(&combo),
                    lua_quote(toggle_command),
                    lua_quote(GLINT_BIND_DESCRIPTION),
                )
            }
            HyprlandDialect::Hyprlang => {
                let mods = format_hyprlang_mods(spec);
                format!("keyword bind {mods}, {target_key}, exec, {toggle_command}")
            }
        };

        let resp = self.request(&cmd)?;
        if resp.trim() == "ok" {
            Ok(HotkeyRegistration::RegisteredDynamic)
        } else {
            Err(format!("Hyprland bind failed: {}", resp.trim()))
        }
    }

    pub fn unregister_hotkey(&self, spec: &HotkeySpec) -> Result<(), String> {
        let cmd = match self.dialect {
            HyprlandDialect::Lua => {
                let combo = format_lua_hotkey(spec);
                format!("eval hl.unbind({})", lua_quote(&combo))
            }
            HyprlandDialect::Hyprlang => {
                let mods = format_hyprlang_mods(spec);
                let key = hypr_key_name(&spec.key);
                format!("keyword unbind {mods}, {key}")
            }
        };
        let resp = self.request(&cmd)?;
        if resp.trim() == "ok" {
            Ok(())
        } else {
            Err(format!("Hyprland unbind failed: {}", resp.trim()))
        }
    }

    fn find_bind(&self, modmask: u32, key: &str) -> Option<HyprBind> {
        let raw = self.request("j/binds").ok()?;
        let binds: Vec<HyprBind> = serde_json::from_str(&raw).ok()?;
        binds.into_iter().find(|b| {
            b.submap.is_empty() && b.modmask == modmask && b.key.eq_ignore_ascii_case(key)
        })
    }

    pub fn spawn_event_listener<F>(&self, on_event: F)
    where
        F: Fn(CompositorEvent) + Send + 'static,
    {
        let socket2 = self.socket2.clone();
        std::thread::spawn(move || {
            loop {
                match UnixStream::connect(&socket2) {
                    Ok(stream) => {
                        let reader = BufReader::new(stream);
                        for line in reader.lines() {
                            let Ok(line) = line else { break };
                            if let Some(evt) = parse_hypr_event(&line) {
                                on_event(evt);
                            }
                        }
                    }
                    Err(_) => {
                        std::thread::sleep(Duration::from_secs(2));
                        continue;
                    }
                }
                std::thread::sleep(Duration::from_millis(500));
            }
        });
    }
}

fn parse_hypr_event(line: &str) -> Option<CompositorEvent> {
    let (event_name, payload) = line.split_once(">>")?;
    match event_name {
        "activewindowv2" => {
            let trimmed = payload.trim();
            let address = if trimmed.is_empty() || trimmed == "0" {
                None
            } else {
                Some(normalize_address(trimmed))
            };
            Some(CompositorEvent::ActiveWindowChanged { address })
        }
        "openwindow" | "closewindow" => Some(CompositorEvent::WindowsChanged),
        "configreloaded" => Some(CompositorEvent::ConfigReloaded),
        _ => None,
    }
}

fn hypr_modmask(spec: &HotkeySpec) -> u32 {
    let mut mask = 0u32;
    if spec.modifiers.shift {
        mask |= 1;
    }
    if spec.modifiers.control {
        mask |= 4;
    }
    if spec.modifiers.option {
        mask |= 8;
    }
    if spec.modifiers.command {
        mask |= 64;
    }
    mask
}

fn hypr_key_name(key: &str) -> &str {
    match key {
        "space" => "space",
        "return" => "Return",
        "tab" => "Tab",
        "escape" => "Escape",
        "f1" => "F1",
        "f2" => "F2",
        "f3" => "F3",
        "f4" => "F4",
        "f5" => "F5",
        "f6" => "F6",
        "f7" => "F7",
        "f8" => "F8",
        "f9" => "F9",
        "f10" => "F10",
        "f11" => "F11",
        "f12" => "F12",
        "/" => "slash",
        "." => "period",
        "," => "comma",
        ";" => "semicolon",
        "'" => "apostrophe",
        "[" => "bracketleft",
        "]" => "bracketright",
        "-" => "minus",
        "=" => "equal",
        "`" => "grave",
        "\\" => "backslash",
        other => other,
    }
}

fn format_lua_hotkey(spec: &HotkeySpec) -> String {
    let mut parts: Vec<&str> = Vec::with_capacity(5);
    if spec.modifiers.command {
        parts.push("SUPER");
    }
    if spec.modifiers.control {
        parts.push("CTRL");
    }
    if spec.modifiers.option {
        parts.push("ALT");
    }
    if spec.modifiers.shift {
        parts.push("SHIFT");
    }
    parts.push(hypr_key_name(&spec.key));
    parts.join(" + ")
}

fn format_hyprlang_mods(spec: &HotkeySpec) -> String {
    let mut parts: Vec<&str> = Vec::with_capacity(4);
    if spec.modifiers.command {
        parts.push("SUPER");
    }
    if spec.modifiers.control {
        parts.push("CTRL");
    }
    if spec.modifiers.option {
        parts.push("ALT");
    }
    if spec.modifiers.shift {
        parts.push("SHIFT");
    }
    parts.join(" ")
}

fn lua_quote(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 2);
    out.push('"');
    for ch in raw.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

#[derive(Debug, Deserialize)]
struct HyprBind {
    #[serde(default)]
    modmask: u32,
    #[serde(default)]
    key: String,
    #[serde(default)]
    submap: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    dispatcher: String,
    #[serde(default)]
    arg: String,
}

#[derive(Debug, Deserialize)]
struct HyprWindow {
    #[serde(default)]
    address: String,
    #[serde(default)]
    class: String,
    #[serde(default, rename = "initialClass")]
    initial_class: String,
    #[serde(default)]
    title: String,
    #[serde(default, rename = "initialTitle")]
    initial_title: String,
    #[serde(default)]
    pid: i64,
    #[serde(default, rename = "focusHistoryID")]
    focus_history_id: i32,
    #[serde(default)]
    mapped: bool,
    #[serde(default)]
    hidden: bool,
}

impl From<HyprWindow> for WindowInfo {
    fn from(w: HyprWindow) -> Self {
        Self {
            address: normalize_address(&w.address),
            class: w.class,
            initial_class: w.initial_class,
            title: w.title,
            initial_title: w.initial_title,
            pid: w.pid.max(0) as u32,
            focus_history_id: w.focus_history_id,
            mapped: w.mapped,
            hidden: w.hidden,
        }
    }
}

#[derive(Debug, Deserialize)]
struct HyprMonitor {
    #[serde(default)]
    name: String,
    #[serde(default)]
    width: i32,
    #[serde(default)]
    height: i32,
    #[serde(default)]
    scale: f64,
    #[serde(default)]
    focused: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_hyprland_addresses() {
        assert_eq!(normalize_address("557cf15021e0"), "0x557cf15021e0");
        assert_eq!(normalize_address("0x557CF15021E0"), "0x557cf15021e0");
    }

    #[test]
    fn parses_hyprland_socket2_events() {
        match parse_hypr_event("activewindowv2>>557cf15021e0") {
            Some(CompositorEvent::ActiveWindowChanged { address }) => {
                assert_eq!(address.as_deref(), Some("0x557cf15021e0"));
            }
            other => panic!("unexpected event: {other:?}"),
        }

        match parse_hypr_event("activewindowv2>>") {
            Some(CompositorEvent::ActiveWindowChanged { address }) => {
                assert_eq!(address, None);
            }
            other => panic!("unexpected event: {other:?}"),
        }

        assert!(matches!(
            parse_hypr_event("openwindow>>557cf15021e0,2,com.mitchellh.ghostty,btop"),
            Some(CompositorEvent::WindowsChanged)
        ));
        assert!(matches!(
            parse_hypr_event("closewindow>>557cf15021e0"),
            Some(CompositorEvent::WindowsChanged)
        ));
        assert!(matches!(
            parse_hypr_event("configreloaded>>"),
            Some(CompositorEvent::ConfigReloaded)
        ));
        assert!(parse_hypr_event("workspace>>2").is_none());
    }

    #[test]
    fn formats_hotkeys_for_hyprland_lua_and_hyprlang() {
        let spec = glint_core::config::parse_hotkey("alt+space").unwrap();
        assert_eq!(hypr_modmask(&spec), 8);
        assert_eq!(format_lua_hotkey(&spec), "ALT + space");
        assert_eq!(format_hyprlang_mods(&spec), "ALT");

        let spec2 = glint_core::config::parse_hotkey("super+shift+k").unwrap();
        assert_eq!(hypr_modmask(&spec2), 65);
        assert_eq!(format_lua_hotkey(&spec2), "SUPER + SHIFT + k");
        assert_eq!(format_hyprlang_mods(&spec2), "SUPER SHIFT");
    }
}
