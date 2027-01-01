use glint_core::search::AppEntry;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::env;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const CACHE_VERSION: u32 = 1;
const RESCAN_TTL: Duration = Duration::from_secs(300);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DesktopApp {
    pub id: String,
    pub name: String,
    pub desktop_path: String,
    pub exec: String,
    pub working_dir: Option<String>,
    pub icon: Option<String>,
    pub startup_wm_class: Option<String>,
    pub terminal: bool,
    pub keywords: Vec<String>,
    pub exec_basename: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedCatalog {
    version: u32,
    desktop_env: String,
    dirs: Vec<(String, u128)>,
    apps: Vec<DesktopApp>,
}

#[derive(Debug, Default, Clone)]
pub struct AppCatalog {
    apps: Vec<DesktopApp>,
    by_id: HashMap<String, usize>,
    by_desktop_path: HashMap<String, usize>,
    by_wm_class: HashMap<String, usize>,
    by_exec_basename: HashMap<String, usize>,
    by_name_lower: HashMap<String, usize>,
}

impl AppCatalog {
    pub fn from_apps(apps: Vec<DesktopApp>) -> Self {
        let mut by_id = HashMap::with_capacity(apps.len());
        let mut by_desktop_path = HashMap::with_capacity(apps.len());
        let mut by_wm_class = HashMap::with_capacity(apps.len());
        let mut by_exec_basename = HashMap::with_capacity(apps.len());
        let mut by_name_lower = HashMap::with_capacity(apps.len());

        for (idx, app) in apps.iter().enumerate() {
            by_id.insert(app.id.clone(), idx);
            by_desktop_path.insert(app.desktop_path.clone(), idx);

            if let Some(ref wm) = app.startup_wm_class {
                by_wm_class.entry(wm.to_ascii_lowercase()).or_insert(idx);
            }
            // Desktop ID without ".desktop" is the canonical Wayland app_id / WM class.
            let stem = app.id.strip_suffix(".desktop").unwrap_or(&app.id);
            by_wm_class.entry(stem.to_ascii_lowercase()).or_insert(idx);
            if let Some(last_seg) = stem.rsplit('.').next()
                && !last_seg.is_empty()
            {
                by_wm_class
                    .entry(last_seg.to_ascii_lowercase())
                    .or_insert(idx);
            }

            if let Some(ref exec_base) = app.exec_basename {
                by_exec_basename
                    .entry(exec_base.to_ascii_lowercase())
                    .or_insert(idx);
            }
            by_name_lower
                .entry(app.name.to_ascii_lowercase())
                .or_insert(idx);
        }

        Self {
            apps,
            by_id,
            by_desktop_path,
            by_wm_class,
            by_exec_basename,
            by_name_lower,
        }
    }

    pub fn get_by_id(&self, id: &str) -> Option<&DesktopApp> {
        self.by_id.get(id).map(|&idx| &self.apps[idx])
    }

    pub fn get_by_path(&self, path: &str) -> Option<&DesktopApp> {
        self.by_desktop_path.get(path).map(|&idx| &self.apps[idx])
    }

    pub fn to_app_entries(&self) -> Vec<AppEntry> {
        self.apps
            .iter()
            .map(|app| AppEntry {
                id: app.id.clone(),
                name: app.name.clone(),
                path: app.desktop_path.clone(),
                is_running: false,
                keywords: app.keywords.clone(),
            })
            .collect()
    }

    /// Matches a running compositor window (class, initialClass, executable basename, or title)
    /// to an installed desktop entry so running-app status and switching unify cleanly.
    pub fn find_for_window(
        &self,
        class: &str,
        initial_class: &str,
        exe_basename: Option<&str>,
    ) -> Option<&DesktopApp> {
        for raw in [class, initial_class] {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            let lower = trimmed.to_ascii_lowercase();
            let with_desktop = format!("{lower}.desktop");

            // Exact desktop ID match first (case-insensitive via stem lookup).
            if let Some(app) = self.by_id.get(trimmed).map(|&i| &self.apps[i]) {
                return Some(app);
            }
            if let Some(app) = self.by_id.get(&with_desktop).map(|&i| &self.apps[i]) {
                return Some(app);
            }
            if let Some(&idx) = self.by_wm_class.get(&lower) {
                return Some(&self.apps[idx]);
            }
            if let Some(last_seg) = lower.rsplit('.').next()
                && !last_seg.is_empty()
                && let Some(&idx) = self.by_wm_class.get(last_seg)
            {
                return Some(&self.apps[idx]);
            }
            if let Some(&idx) = self.by_exec_basename.get(&lower) {
                return Some(&self.apps[idx]);
            }
            if let Some(&idx) = self.by_name_lower.get(&lower) {
                return Some(&self.apps[idx]);
            }
        }

        if let Some(exe) = exe_basename {
            let lower = exe.to_ascii_lowercase();
            if let Some(&idx) = self.by_exec_basename.get(&lower) {
                return Some(&self.apps[idx]);
            }
            if let Some(&idx) = self.by_wm_class.get(&lower) {
                return Some(&self.apps[idx]);
            }
        }

        None
    }
}

pub struct AppDiscovery {
    cache_path: Option<PathBuf>,
    last_scan_at: Option<SystemTime>,
    last_dir_mtimes: Vec<(String, u128)>,
}

impl AppDiscovery {
    pub fn new() -> Self {
        Self {
            cache_path: None,
            last_scan_at: None,
            last_dir_mtimes: Vec::new(),
        }
    }

    pub fn configure_cache_directory(&mut self, frecency_file: &Path) {
        let cache_dir = env::var_os("XDG_CACHE_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .map(|p| p.join("glint"))
            .or_else(|| frecency_file.parent().map(Path::to_path_buf));
        self.cache_path = cache_dir.map(|dir| dir.join("app-catalog-v1.json"));
    }

    pub fn load_cache_if_valid(&mut self, dirs: &[PathBuf]) -> Option<Vec<DesktopApp>> {
        let cache_path = self.cache_path.as_ref()?;
        let raw = fs::read_to_string(cache_path).ok()?;
        let cached: CachedCatalog = serde_json::from_str(&raw).ok()?;
        if cached.version != CACHE_VERSION {
            return None;
        }
        if cached.desktop_env != current_desktop_env() {
            return None;
        }
        let current_mtimes = snapshot_dir_mtimes(dirs);
        if cached.dirs != current_mtimes {
            return None;
        }
        self.last_dir_mtimes = current_mtimes;
        self.last_scan_at = Some(SystemTime::now());
        Some(cached.apps)
    }

    pub fn needs_rescan(&self, dirs: &[PathBuf], include_periodic_ttl: bool) -> bool {
        let current = snapshot_dir_mtimes(dirs);
        if current != self.last_dir_mtimes {
            return true;
        }
        if include_periodic_ttl {
            match self.last_scan_at {
                Some(last) => last.elapsed().unwrap_or(RESCAN_TTL) >= RESCAN_TTL,
                None => true,
            }
        } else {
            false
        }
    }

    pub fn record_scan_result(&mut self, dirs: &[PathBuf], apps: &[DesktopApp]) {
        let mtimes = snapshot_dir_mtimes(dirs);
        self.last_dir_mtimes = mtimes.clone();
        self.last_scan_at = Some(SystemTime::now());

        if let Some(ref cache_path) = self.cache_path {
            save_catalog_cache(cache_path, mtimes, apps);
        }
    }
}

impl Default for AppDiscovery {
    fn default() -> Self {
        Self::new()
    }
}

pub fn default_app_dirs() -> Vec<String> {
    let mut dirs = Vec::new();
    let mut seen = HashSet::new();

    let home = env::var_os("HOME").filter(|v| !v.is_empty());
    let data_home = env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| home.map(|h| PathBuf::from(h).join(".local/share")));

    if let Some(base) = data_home {
        let app_dir = base.join("applications");
        let s = app_dir.to_string_lossy().into_owned();
        if seen.insert(s.clone()) {
            dirs.push(s);
        }
    }

    let data_dirs_raw = env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".to_string());

    for entry in data_dirs_raw.split(':') {
        let trimmed = entry.trim();
        if trimmed.is_empty() {
            continue;
        }
        let app_dir = PathBuf::from(trimmed).join("applications");
        let s = app_dir.to_string_lossy().into_owned();
        if seen.insert(s.clone()) {
            dirs.push(s);
        }
    }

    dirs
}

pub fn scan_desktop_apps(dirs: &[PathBuf]) -> Vec<DesktopApp> {
    let desktops = active_desktops();
    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut apps = Vec::new();

    for dir in dirs {
        if !dir.is_dir() {
            continue;
        }
        let mut files = Vec::new();
        collect_desktop_files(dir, dir, &mut files);
        files.sort_by(|a, b| a.0.cmp(&b.0));

        for (desktop_id, path) in files {
            // Higher-priority XDG directories override lower-priority ones,
            // including Hidden=true / NoDisplay=true overrides!
            if !seen_ids.insert(desktop_id.clone()) {
                continue;
            }
            if let Some(app) = parse_desktop_file(&path, &desktop_id, &desktops) {
                apps.push(app);
            }
        }
    }

    apps.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    apps
}

fn collect_desktop_files(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            // Avoid symlink loops.
            if fs::symlink_metadata(&path)
                .map(|m| m.file_type().is_symlink())
                .unwrap_or(true)
            {
                continue;
            }
            collect_desktop_files(root, &path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("desktop")
            && let Ok(rel) = path.strip_prefix(root)
        {
            let id = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("-");
            out.push((id, path));
        }
    }
}

pub fn parse_desktop_file(
    path: &Path,
    desktop_id: &str,
    active_desktops: &[String],
) -> Option<DesktopApp> {
    let raw = fs::read_to_string(path).ok()?;
    parse_desktop_str(&raw, path, desktop_id, active_desktops)
}

pub fn parse_desktop_str(
    raw: &str,
    path: &Path,
    desktop_id: &str,
    active_desktops: &[String],
) -> Option<DesktopApp> {
    let mut in_desktop_entry = false;
    let mut entry_type: Option<String> = None;
    let mut name: Option<String> = None;
    let mut localized_name: Option<String> = None;
    let mut generic_name: Option<String> = None;
    let mut comment: Option<String> = None;
    let mut exec: Option<String> = None;
    let mut try_exec: Option<String> = None;
    let mut icon: Option<String> = None;
    let mut working_dir: Option<String> = None;
    let mut startup_wm_class: Option<String> = None;
    let mut keywords_raw: Option<String> = None;
    let mut only_show_in: Option<String> = None;
    let mut not_show_in: Option<String> = None;
    let mut hidden = false;
    let mut no_display = false;
    let mut terminal = false;

    let locale_lang = current_locale_lang();

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            if in_desktop_entry {
                break;
            }
            in_desktop_entry = trimmed == "[Desktop Entry]";
            continue;
        }
        if !in_desktop_entry {
            continue;
        }
        let Some((key, value)) = trimmed.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();

        match key {
            "Type" => entry_type = Some(value.to_string()),
            "Name" => name = Some(unescape_desktop_string(value)),
            "GenericName" => generic_name = Some(unescape_desktop_string(value)),
            "Comment" => comment = Some(unescape_desktop_string(value)),
            "Exec" => exec = Some(value.to_string()),
            "TryExec" => try_exec = Some(value.to_string()),
            "Icon" => {
                if !value.is_empty() {
                    icon = Some(value.to_string());
                }
            }
            "Path" => {
                if !value.is_empty() {
                    working_dir = Some(value.to_string());
                }
            }
            "StartupWMClass" => {
                if !value.is_empty() {
                    startup_wm_class = Some(value.to_string());
                }
            }
            "Keywords" => keywords_raw = Some(value.to_string()),
            "OnlyShowIn" => only_show_in = Some(value.to_string()),
            "NotShowIn" => not_show_in = Some(value.to_string()),
            "Hidden" => hidden = value.eq_ignore_ascii_case("true"),
            "NoDisplay" => no_display = value.eq_ignore_ascii_case("true"),
            "Terminal" => terminal = value.eq_ignore_ascii_case("true"),
            other => {
                if let Some(ref lang) = locale_lang
                    && localized_name.is_none()
                    && let Some(loc) = other
                        .strip_prefix("Name[")
                        .and_then(|rest| rest.strip_suffix(']'))
                    && (loc == lang.full || loc == lang.short)
                {
                    localized_name = Some(unescape_desktop_string(value));
                }
            }
        }
    }

    if entry_type.as_deref() != Some("Application") || hidden || no_display {
        return None;
    }

    if !matches_desktop_filter(
        only_show_in.as_deref(),
        not_show_in.as_deref(),
        active_desktops,
    ) {
        return None;
    }

    if let Some(ref te) = try_exec
        && !te.is_empty()
        && !executable_exists(te)
    {
        return None;
    }

    let final_name = localized_name.or(name)?.trim().to_string();
    if final_name.is_empty() {
        return None;
    }
    let exec = exec?.trim().to_string();
    if exec.is_empty() {
        return None;
    }

    let exec_basename = parse_exec_args(&exec, &final_name, icon.as_deref(), path)
        .first()
        .and_then(|cmd| Path::new(cmd).file_name())
        .and_then(|n| n.to_str())
        .map(str::to_string);

    let mut keywords = Vec::new();
    let mut seen_kw: HashSet<String> = HashSet::new();
    seen_kw.insert(final_name.to_ascii_lowercase());

    let mut push_kw = |raw_kw: &str| {
        let trimmed = raw_kw.trim();
        if trimmed.is_empty() {
            return;
        }
        let lower = trimmed.to_ascii_lowercase();
        if seen_kw.insert(lower) {
            keywords.push(trimmed.to_string());
        }
    };

    if let Some(ref kw_line) = keywords_raw {
        for part in kw_line.split(';') {
            push_kw(part);
        }
    }
    if let Some(ref gn) = generic_name {
        push_kw(gn);
    }
    if let Some(ref wm) = startup_wm_class {
        push_kw(wm);
    }
    if let Some(ref base) = exec_basename {
        push_kw(base);
    }
    if let Some(ref c) = comment
        && c.len() <= 64
    {
        push_kw(c);
    }

    Some(DesktopApp {
        id: desktop_id.to_string(),
        name: final_name,
        desktop_path: path.to_string_lossy().into_owned(),
        exec,
        working_dir,
        icon,
        startup_wm_class,
        terminal,
        keywords,
        exec_basename,
    })
}

fn matches_desktop_filter(
    only_show_in: Option<&str>,
    not_show_in: Option<&str>,
    active: &[String],
) -> bool {
    if let Some(only) = only_show_in {
        let allowed: Vec<String> = only
            .split(';')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_lowercase())
            .collect();
        if !allowed.is_empty() && !active.iter().any(|d| allowed.contains(d)) {
            return false;
        }
    }
    if let Some(not_in) = not_show_in {
        let blocked: Vec<String> = not_in
            .split(';')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_lowercase())
            .collect();
        if active.iter().any(|d| blocked.contains(d)) {
            return false;
        }
    }
    true
}

fn unescape_desktop_string(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('s') => out.push(' '),
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// Parses a Freedesktop `Exec=` line into an argument vector, stripping file/URL field codes.
pub fn parse_exec_args(
    exec: &str,
    name: &str,
    icon: Option<&str>,
    desktop_path: &Path,
) -> Vec<String> {
    let tokens = split_exec_tokens(exec);
    let mut args = Vec::with_capacity(tokens.len());

    for token in tokens {
        match token.as_str() {
            "%f" | "%F" | "%u" | "%U" | "%d" | "%D" | "%n" | "%N" | "%v" | "%m" => continue,
            "%i" => {
                if let Some(icon_name) = icon
                    && !icon_name.is_empty()
                {
                    args.push("--icon".to_string());
                    args.push(icon_name.to_string());
                }
            }
            "%c" => args.push(name.to_string()),
            "%k" => args.push(desktop_path.to_string_lossy().into_owned()),
            _ => {
                let expanded = expand_inline_field_codes(&token, name, desktop_path);
                if !expanded.is_empty() {
                    args.push(expanded);
                }
            }
        }
    }
    args
}

fn split_exec_tokens(exec: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut has_token = false;
    let mut chars = exec.chars().peekable();

    while let Some(ch) = chars.next() {
        if in_quotes {
            match ch {
                '"' => in_quotes = false,
                '\\' => {
                    if let Some(next) = chars.next() {
                        current.push(next);
                    }
                }
                other => current.push(other),
            }
        } else {
            match ch {
                '"' => {
                    in_quotes = true;
                    has_token = true;
                }
                '\\' => {
                    has_token = true;
                    if let Some(next) = chars.next() {
                        current.push(next);
                    }
                }
                c if c.is_whitespace() => {
                    if has_token {
                        tokens.push(std::mem::take(&mut current));
                        has_token = false;
                    }
                }
                other => {
                    has_token = true;
                    current.push(other);
                }
            }
        }
    }

    if has_token {
        tokens.push(current);
    }
    tokens
}

fn expand_inline_field_codes(token: &str, name: &str, desktop_path: &Path) -> String {
    if !token.contains('%') {
        return token.to_string();
    }
    let mut out = String::with_capacity(token.len());
    let mut chars = token.chars();
    while let Some(ch) = chars.next() {
        if ch == '%' {
            match chars.next() {
                Some('%') => out.push('%'),
                Some('c') => out.push_str(name),
                Some('k') => out.push_str(&desktop_path.to_string_lossy()),
                Some('f' | 'F' | 'u' | 'U' | 'd' | 'D' | 'n' | 'N' | 'v' | 'm' | 'i') => {}
                Some(other) => {
                    out.push('%');
                    out.push(other);
                }
                None => out.push('%'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

pub fn launch_app(app: &DesktopApp) -> Result<(), String> {
    let args = parse_exec_args(
        &app.exec,
        &app.name,
        app.icon.as_deref(),
        Path::new(&app.desktop_path),
    );
    if args.is_empty() {
        return Err(format!("desktop entry '{}' has an empty Exec", app.name));
    }

    let final_args = if app.terminal {
        wrap_in_terminal(&args)?
    } else {
        args
    };

    let work_dir = app
        .working_dir
        .as_deref()
        .map(Path::new)
        .filter(|p| p.is_dir());

    if is_uwsm_active() {
        let mut cmd = Command::new("uwsm");
        cmd.arg("app").arg("--").args(&final_args);
        if let Some(dir) = work_dir {
            cmd.current_dir(dir);
        }
        spawn_detached(&mut cmd)
            .map_err(|err| format!("failed to launch '{}' via uwsm: {err}", app.name))?;
        return Ok(());
    }

    let mut cmd = Command::new(&final_args[0]);
    cmd.args(&final_args[1..]);
    if let Some(dir) = work_dir {
        cmd.current_dir(dir);
    }
    spawn_detached(&mut cmd).map_err(|err| format!("failed to launch '{}': {err}", app.name))
}

fn wrap_in_terminal(inner_args: &[String]) -> Result<Vec<String>, String> {
    if let Ok(term) = env::var("TERMINAL") {
        let trimmed = term.trim();
        if !trimmed.is_empty() && executable_exists(trimmed) {
            let mut wrapped = vec![trimmed.to_string()];
            if !trimmed.ends_with("xdg-terminal-exec") {
                wrapped.push("-e".to_string());
            }
            wrapped.extend(inner_args.iter().cloned());
            return Ok(wrapped);
        }
    }

    let candidates: &[(&str, &[&str])] = &[
        ("xdg-terminal-exec", &[]),
        ("ghostty", &["-e"]),
        ("alacritty", &["-e"]),
        ("kitty", &[]),
        ("foot", &[]),
        ("wezterm", &["start", "--"]),
        ("konsole", &["-e"]),
        ("gnome-terminal", &["--"]),
        ("xterm", &["-e"]),
    ];

    for (bin, prefix) in candidates {
        if executable_exists(bin) {
            let mut wrapped = Vec::with_capacity(1 + prefix.len() + inner_args.len());
            wrapped.push((*bin).to_string());
            wrapped.extend(prefix.iter().map(|s| (*s).to_string()));
            wrapped.extend(inner_args.iter().cloned());
            return Ok(wrapped);
        }
    }

    Err("no terminal emulator found to launch terminal application".to_string())
}

pub fn open_file(path: &str) -> Result<(), String> {
    let mut cmd = Command::new("xdg-open");
    cmd.arg(path);
    spawn_detached(&mut cmd).map_err(|err| format!("failed to open '{path}': {err}"))
}

pub fn reveal_in_file_manager(path: &str) {
    let target = path.to_string();
    std::thread::spawn(move || {
        let uri = file_uri_for_path(&target);
        let arg = format!("['{uri}']");
        let dbus_ok = Command::new("gdbus")
            .args([
                "call",
                "--session",
                "--dest",
                "org.freedesktop.FileManager1",
                "--object-path",
                "/org/freedesktop/FileManager1",
                "--method",
                "org.freedesktop.FileManager1.ShowItems",
                &arg,
                "",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);

        if !dbus_ok {
            let parent = Path::new(&target)
                .parent()
                .filter(|p| p.is_dir())
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or(target);
            let _ = open_file(&parent);
        }
    });
}

fn file_uri_for_path(path: &str) -> String {
    let mut out = String::from("file://");
    for byte in path.as_bytes() {
        match *byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => {
                out.push(*byte as char);
            }
            other => {
                out.push_str(&format!("%{other:02X}"));
            }
        }
    }
    out
}

pub fn spawn_detached(cmd: &mut Command) -> std::io::Result<()> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);
    cmd.spawn().map(|_| ())
}

fn is_uwsm_active() -> bool {
    static UWSM_ACTIVE: OnceLock<bool> = OnceLock::new();
    *UWSM_ACTIVE.get_or_init(|| {
        if !executable_exists("uwsm") {
            return false;
        }
        Command::new("uwsm")
            .args(["check", "is-active"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    })
}

pub fn executable_exists(name: &str) -> bool {
    let path = Path::new(name);
    if path.is_absolute() || name.contains('/') {
        return is_executable_file(path);
    }
    let Some(path_var) = env::var_os("PATH") else {
        return false;
    };
    for dir in env::split_paths(&path_var) {
        if is_executable_file(&dir.join(name)) {
            return true;
        }
    }
    false
}

fn is_executable_file(path: &Path) -> bool {
    fs::metadata(path)
        .map(|m| m.is_file() && (m.permissions().mode() & 0o111) != 0)
        .unwrap_or(false)
}

fn current_desktop_env() -> String {
    env::var("XDG_CURRENT_DESKTOP").unwrap_or_default()
}

fn active_desktops() -> Vec<String> {
    current_desktop_env()
        .split(':')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase())
        .collect()
}

struct LocaleLang {
    full: String,
    short: String,
}

fn current_locale_lang() -> Option<LocaleLang> {
    let raw = env::var("LC_MESSAGES").or_else(|_| env::var("LANG")).ok()?;
    let stripped = raw.split('.').next()?.split('@').next()?.trim();
    if stripped.is_empty() || stripped == "C" || stripped == "POSIX" {
        return None;
    }
    let short = stripped.split('_').next().unwrap_or(stripped).to_string();
    Some(LocaleLang {
        full: stripped.to_string(),
        short,
    })
}

fn snapshot_dir_mtimes(dirs: &[PathBuf]) -> Vec<(String, u128)> {
    dirs.iter()
        .map(|dir| {
            let mtime = fs::metadata(dir)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            (dir.to_string_lossy().into_owned(), mtime)
        })
        .collect()
}

fn save_catalog_cache(path: &Path, dirs: Vec<(String, u128)>, apps: &[DesktopApp]) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let payload = CachedCatalog {
        version: CACHE_VERSION,
        desktop_env: current_desktop_env(),
        dirs,
        apps: apps.to_vec(),
    };
    let Ok(encoded) = serde_json::to_vec(&payload) else {
        return;
    };
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    if fs::write(&tmp, encoded).is_ok() {
        let _ = fs::rename(&tmp, path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_desktop_entry_and_strips_exec_field_codes() {
        let raw = r#"
[Desktop Entry]
Type=Application
Name=Ghostty
Comment=A terminal emulator
Exec=ghostty --gtk-single-instance=true %U
Icon=com.mitchellh.ghostty
StartupWMClass=com.mitchellh.ghostty
Keywords=terminal;tty;pty;
Terminal=false

[Desktop Action new-window]
Name=New Window
Exec=ghostty
"#;
        let path = Path::new("/usr/share/applications/com.mitchellh.ghostty.desktop");
        let app = parse_desktop_str(
            raw,
            path,
            "com.mitchellh.ghostty.desktop",
            &["hyprland".into()],
        )
        .unwrap();

        assert_eq!(app.name, "Ghostty");
        assert_eq!(app.icon.as_deref(), Some("com.mitchellh.ghostty"));
        assert_eq!(
            app.startup_wm_class.as_deref(),
            Some("com.mitchellh.ghostty")
        );
        assert_eq!(app.exec_basename.as_deref(), Some("ghostty"));
        assert!(app.keywords.iter().any(|k| k == "terminal"));
        assert!(app.keywords.iter().any(|k| k == "com.mitchellh.ghostty"));
        // Redundant keyword identical to Name (case-insensitive) is deduplicated.
        assert!(!app.keywords.iter().any(|k| k == "ghostty"));

        let args = parse_exec_args(&app.exec, &app.name, app.icon.as_deref(), path);
        assert_eq!(args, vec!["ghostty", "--gtk-single-instance=true"]);
    }

    #[test]
    fn respects_hidden_nodisplay_and_only_not_show_in() {
        let path = Path::new("/usr/share/applications/test.desktop");

        let hidden = "[Desktop Entry]\nType=Application\nName=X\nExec=x\nHidden=true\n";
        assert!(parse_desktop_str(hidden, path, "x.desktop", &["hyprland".into()]).is_none());

        let nodisplay = "[Desktop Entry]\nType=Application\nName=X\nExec=x\nNoDisplay=true\n";
        assert!(parse_desktop_str(nodisplay, path, "x.desktop", &["hyprland".into()]).is_none());

        let only_gnome = "[Desktop Entry]\nType=Application\nName=X\nExec=x\nOnlyShowIn=GNOME;\n";
        assert!(parse_desktop_str(only_gnome, path, "x.desktop", &["hyprland".into()]).is_none());
        assert!(parse_desktop_str(only_gnome, path, "x.desktop", &["gnome".into()]).is_some());

        let not_hypr = "[Desktop Entry]\nType=Application\nName=X\nExec=x\nNotShowIn=Hyprland;\n";
        assert!(parse_desktop_str(not_hypr, path, "x.desktop", &["hyprland".into()]).is_none());
    }

    #[test]
    fn matches_window_classes_to_desktop_catalog() {
        let apps = vec![
            DesktopApp {
                id: "com.mitchellh.ghostty.desktop".into(),
                name: "Ghostty".into(),
                desktop_path: "/usr/share/applications/com.mitchellh.ghostty.desktop".into(),
                exec: "ghostty".into(),
                working_dir: None,
                icon: Some("com.mitchellh.ghostty".into()),
                startup_wm_class: Some("com.mitchellh.ghostty".into()),
                terminal: false,
                keywords: vec!["terminal".into()],
                exec_basename: Some("ghostty".into()),
            },
            DesktopApp {
                id: "firefox.desktop".into(),
                name: "Firefox".into(),
                desktop_path: "/usr/share/applications/firefox.desktop".into(),
                exec: "firefox %u".into(),
                working_dir: None,
                icon: Some("firefox".into()),
                startup_wm_class: Some("firefox".into()),
                terminal: false,
                keywords: vec!["browser".into()],
                exec_basename: Some("firefox".into()),
            },
        ];

        let catalog = AppCatalog::from_apps(apps);
        assert_eq!(
            catalog
                .find_for_window("com.mitchellh.ghostty", "", None)
                .map(|a| a.id.as_str()),
            Some("com.mitchellh.ghostty.desktop")
        );
        assert_eq!(
            catalog
                .find_for_window("Firefox", "Navigator", Some("firefox"))
                .map(|a| a.id.as_str()),
            Some("firefox.desktop")
        );
    }

    #[test]
    fn parses_quoted_exec_arguments_and_inline_field_codes() {
        let path = Path::new("/usr/share/applications/demo.desktop");
        let args = parse_exec_args(
            r#""/opt/My App/bin" --title="%c" --desktop=%k --pct=100%% %F"#,
            "Demo App",
            Some("demo-icon"),
            path,
        );
        assert_eq!(
            args,
            vec![
                "/opt/My App/bin",
                "--title=Demo App",
                "--desktop=/usr/share/applications/demo.desktop",
                "--pct=100%",
            ]
        );
    }

    #[test]
    fn encodes_file_uri_with_spaces_and_special_chars() {
        assert_eq!(
            file_uri_for_path("/home/daniel/My Notes/café #1.txt"),
            "file:///home/daniel/My%20Notes/caf%C3%A9%20%231.txt"
        );
    }
}
