use serde::{Deserialize, Serialize};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

const ALLOWED_TOP_LEVEL_KEYS: &[&str] = &[
    "hotkey",
    "app_dirs",
    "snippets_path",
    "appearance",
    "fallback",
];
const ALLOWED_APPEARANCE_KEYS: &[&str] = &["width", "max_results", "theme", "show_menu_bar_icon"];
const ALLOWED_FALLBACK_KEYS: &[&str] = &["mode", "search_dirs"];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Paths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub home_dir: Option<PathBuf>,
}

impl Paths {
    pub fn from_env() -> Self {
        let home_dir = env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);

        let config_base = env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| home_dir.as_ref().map(|h| h.join(".config")))
            .unwrap_or_else(|| PathBuf::from(".config"));

        let data_base = env::var_os("XDG_DATA_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| home_dir.as_ref().map(|h| h.join(".local").join("share")))
            .unwrap_or_else(|| PathBuf::from(".local/share"));

        Self {
            config_dir: config_base.join("glint"),
            data_dir: data_base.join("glint"),
            home_dir,
        }
    }

    pub fn from_roots(config_dir: PathBuf, data_dir: PathBuf, home_dir: Option<PathBuf>) -> Self {
        Self {
            config_dir,
            data_dir,
            home_dir,
        }
    }

    pub fn config_file(&self) -> PathBuf {
        self.config_dir.join("config.toml")
    }

    pub fn default_snippets_file(&self) -> PathBuf {
        self.config_dir.join("snippets.toml")
    }

    pub fn frecency_file(&self) -> PathBuf {
        self.data_dir.join("frecency.json")
    }

    pub fn expand_path(&self, raw: &str) -> PathBuf {
        expand_tilde(raw, self.home_dir.as_deref())
    }
}

pub fn expand_tilde(raw: &str, home: Option<&Path>) -> PathBuf {
    if raw == "~" {
        if let Some(home) = home {
            return home.to_path_buf();
        }
    } else if let Some(rest) = raw.strip_prefix("~/")
        && let Some(home) = home
    {
        return home.join(rest);
    }
    PathBuf::from(raw)
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    System,
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum FallbackMode {
    #[default]
    Files,
    None,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(default)]
pub struct FallbackConfig {
    pub mode: FallbackMode,
    pub search_dirs: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct AppearanceConfig {
    pub width: u32,
    pub max_results: usize,
    pub theme: Theme,
    pub show_menu_bar_icon: bool,
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self {
            width: 640,
            max_results: 8,
            theme: Theme::System,
            show_menu_bar_icon: true,
        }
    }
}

impl AppearanceConfig {
    pub fn normalized(mut self) -> Self {
        self.width = self.width.clamp(360, 1200);
        self.max_results = self.max_results.clamp(1, 30);
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Config {
    pub hotkey: String,
    pub app_dirs: Option<Vec<String>>,
    pub snippets_path: Option<String>,
    pub appearance: AppearanceConfig,
    pub fallback: FallbackConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            hotkey: "alt+space".to_string(),
            app_dirs: None,
            snippets_path: None,
            appearance: AppearanceConfig::default(),
            fallback: FallbackConfig::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigLoadResult {
    pub config: Config,
    pub warnings: Vec<String>,
}

impl Config {
    /// Loads config with non-fatal warnings for unknown keys or an invalid hotkey
    /// (preserving all other valid settings when only the hotkey is invalid).
    pub fn load_with_warnings(path: &Path) -> Result<ConfigLoadResult, String> {
        let raw = match fs::read_to_string(path) {
            Ok(raw) => raw,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Ok(ConfigLoadResult {
                    config: Self::default(),
                    warnings: Vec::new(),
                });
            }
            Err(err) => {
                return Err(format!("failed to read {}: {err}", path.display()));
            }
        };

        let value: toml::Value = toml::from_str(&raw)
            .map_err(|err| format!("failed to parse {}: {err}", path.display()))?;

        let mut warnings = collect_unknown_key_warnings(&value);

        let mut cfg: Self = value
            .try_into()
            .map_err(|err| format!("failed to parse {}: {err}", path.display()))?;
        cfg.appearance = cfg.appearance.normalized();

        if let Err(err) = parse_hotkey(&cfg.hotkey) {
            warnings.push(format!("{err}; using default hotkey 'alt+space'"));
            cfg.hotkey = Self::default().hotkey;
        }

        Ok(ConfigLoadResult {
            config: cfg,
            warnings,
        })
    }

    pub fn load_from(path: &Path) -> Result<Self, String> {
        let loaded = Self::load_with_warnings(path)?;
        Ok(loaded.config)
    }

    pub fn resolved_snippets_path(&self, paths: &Paths) -> PathBuf {
        match &self.snippets_path {
            Some(custom) if !custom.trim().is_empty() => paths.expand_path(custom.trim()),
            _ => paths.default_snippets_file(),
        }
    }

    pub fn effective_app_dirs(&self, paths: &Paths, platform_defaults: &[String]) -> Vec<PathBuf> {
        let source = match &self.app_dirs {
            Some(dirs) if !dirs.is_empty() => dirs.as_slice(),
            _ => platform_defaults,
        };
        source
            .iter()
            .map(|entry| paths.expand_path(entry.trim()))
            .collect()
    }

    pub fn effective_file_search_dirs(&self, paths: &Paths) -> Vec<PathBuf> {
        if let Some(dirs) = &self.fallback.search_dirs {
            let resolved: Vec<PathBuf> = dirs
                .iter()
                .map(|entry| entry.trim())
                .filter(|entry| !entry.is_empty())
                .map(|entry| paths.expand_path(entry))
                .collect();
            if !resolved.is_empty() {
                return resolved;
            }
        }
        paths.home_dir.clone().into_iter().collect()
    }

    pub fn parsed_hotkey(&self) -> Result<HotkeySpec, String> {
        parse_hotkey(&self.hotkey)
    }
}

fn collect_unknown_key_warnings(value: &toml::Value) -> Vec<String> {
    let mut warnings = Vec::new();
    let Some(table) = value.as_table() else {
        return warnings;
    };

    let mut unknown_top: Vec<&str> = table
        .keys()
        .map(String::as_str)
        .filter(|k| !ALLOWED_TOP_LEVEL_KEYS.contains(k))
        .collect();
    unknown_top.sort_unstable();
    for key in unknown_top {
        warnings.push(format!("unknown config key '{key}'"));
    }

    if let Some(appearance) = table.get("appearance").and_then(toml::Value::as_table) {
        let mut unknown_app: Vec<&str> = appearance
            .keys()
            .map(String::as_str)
            .filter(|k| !ALLOWED_APPEARANCE_KEYS.contains(k))
            .collect();
        unknown_app.sort_unstable();
        for key in unknown_app {
            warnings.push(format!("unknown config key 'appearance.{key}'"));
        }
    }

    if let Some(fallback) = table.get("fallback").and_then(toml::Value::as_table) {
        let mut unknown_fb: Vec<&str> = fallback
            .keys()
            .map(String::as_str)
            .filter(|k| !ALLOWED_FALLBACK_KEYS.contains(k))
            .collect();
        unknown_fb.sort_unstable();
        for key in unknown_fb {
            warnings.push(format!("unknown config key 'fallback.{key}'"));
        }
    }

    warnings
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct HotkeyModifiers {
    pub command: bool,
    pub option: bool,
    pub control: bool,
    pub shift: bool,
}

impl HotkeyModifiers {
    pub fn any(self) -> bool {
        self.command || self.option || self.control || self.shift
    }

    pub fn has_non_shift(self) -> bool {
        self.command || self.option || self.control
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HotkeySpec {
    pub modifiers: HotkeyModifiers,
    pub key: String,
}

pub fn parse_hotkey(input: &str) -> Result<HotkeySpec, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("hotkey cannot be empty".to_string());
    }

    let mut modifiers = HotkeyModifiers::default();
    let mut key: Option<String> = None;

    for raw_part in trimmed.split('+') {
        let part = raw_part.trim().to_ascii_lowercase();
        if part.is_empty() {
            return Err(format!("invalid hotkey '{input}': empty segment"));
        }
        match part.as_str() {
            "cmd" | "command" | "meta" | "super" => modifiers.command = true,
            "alt" | "opt" | "option" => modifiers.option = true,
            "ctrl" | "control" => modifiers.control = true,
            "shift" => modifiers.shift = true,
            other => {
                if key.is_some() {
                    return Err(format!("invalid hotkey '{input}': multiple keys specified"));
                }
                let normalized = normalize_key_name(other).ok_or_else(|| {
                    format!("invalid hotkey '{input}': unsupported key '{other}'")
                })?;
                key = Some(normalized.to_string());
            }
        }
    }

    let key = key.ok_or_else(|| format!("invalid hotkey '{input}': missing key"))?;
    let is_function_key = key.starts_with('f') && key[1..].parse::<u8>().is_ok();
    if !is_function_key && !modifiers.has_non_shift() {
        return Err(format!(
            "invalid hotkey '{input}': must include cmd, alt, or ctrl (shift alone is not allowed)"
        ));
    }

    Ok(HotkeySpec { modifiers, key })
}

fn normalize_key_name(key: &str) -> Option<&'static str> {
    match key {
        "space" => Some("space"),
        "return" | "enter" => Some("return"),
        "tab" => Some("tab"),
        "escape" | "esc" => Some("escape"),
        "a" => Some("a"),
        "b" => Some("b"),
        "c" => Some("c"),
        "d" => Some("d"),
        "e" => Some("e"),
        "f" => Some("f"),
        "g" => Some("g"),
        "h" => Some("h"),
        "i" => Some("i"),
        "j" => Some("j"),
        "k" => Some("k"),
        "l" => Some("l"),
        "m" => Some("m"),
        "n" => Some("n"),
        "o" => Some("o"),
        "p" => Some("p"),
        "q" => Some("q"),
        "r" => Some("r"),
        "s" => Some("s"),
        "t" => Some("t"),
        "u" => Some("u"),
        "v" => Some("v"),
        "w" => Some("w"),
        "x" => Some("x"),
        "y" => Some("y"),
        "z" => Some("z"),
        "0" => Some("0"),
        "1" => Some("1"),
        "2" => Some("2"),
        "3" => Some("3"),
        "4" => Some("4"),
        "5" => Some("5"),
        "6" => Some("6"),
        "7" => Some("7"),
        "8" => Some("8"),
        "9" => Some("9"),
        "f1" => Some("f1"),
        "f2" => Some("f2"),
        "f3" => Some("f3"),
        "f4" => Some("f4"),
        "f5" => Some("f5"),
        "f6" => Some("f6"),
        "f7" => Some("f7"),
        "f8" => Some("f8"),
        "f9" => Some("f9"),
        "f10" => Some("f10"),
        "f11" => Some("f11"),
        "f12" => Some("f12"),
        "/" | "slash" => Some("/"),
        "." | "period" => Some("."),
        "," | "comma" => Some(","),
        ";" | "semicolon" => Some(";"),
        "'" | "quote" => Some("'"),
        "[" | "leftbracket" => Some("["),
        "]" | "rightbracket" => Some("]"),
        "-" | "minus" => Some("-"),
        "=" | "equal" => Some("="),
        "`" | "grave" => Some("`"),
        "\\" | "backslash" => Some("\\"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = env::temp_dir().join(format!("glint-config-test-{label}-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn default_config_when_missing() {
        let dir = temp_dir("missing");
        let cfg = Config::load_from(&dir.join("config.toml")).unwrap();
        assert_eq!(cfg, Config::default());
        assert_eq!(cfg.fallback.mode, FallbackMode::Files);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn loads_partial_toml_and_clamps_appearance() {
        let dir = temp_dir("partial");
        let path = dir.join("config.toml");
        fs::write(
            &path,
            r#"
hotkey = "cmd+shift+k"
snippets_path = "~/notes/snippets.toml"

[appearance]
width = 9999
max_results = 0
theme = "dark"

[fallback]
mode = "files"
search_dirs = ["~/Documents", "~/Downloads"]
"#,
        )
        .unwrap();

        let loaded = Config::load_with_warnings(&path).unwrap();
        assert!(loaded.warnings.is_empty());
        let cfg = loaded.config;
        assert_eq!(cfg.hotkey, "cmd+shift+k");
        assert_eq!(cfg.appearance.width, 1200);
        assert_eq!(cfg.appearance.max_results, 1);
        assert_eq!(cfg.appearance.theme, Theme::Dark);
        assert!(cfg.appearance.show_menu_bar_icon);
        assert_eq!(cfg.fallback.mode, FallbackMode::Files);

        let paths = Paths::from_roots(
            dir.clone(),
            dir.clone(),
            Some(PathBuf::from("/Users/alice")),
        );
        assert_eq!(
            cfg.resolved_snippets_path(&paths),
            PathBuf::from("/Users/alice/notes/snippets.toml")
        );
        assert_eq!(
            cfg.effective_file_search_dirs(&paths),
            vec![
                PathBuf::from("/Users/alice/Documents"),
                PathBuf::from("/Users/alice/Downloads"),
            ]
        );

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn bad_hotkey_preserves_other_settings_and_warns() {
        let dir = temp_dir("bad-hotkey");
        let path = dir.join("config.toml");
        fs::write(
            &path,
            r#"
hotkey = "shift+a"
hotkye = "cmd+k"

[appearance]
width = 720
theme = "dark"
typo = true

[fallback]
mode = "none"
extra = 1
"#,
        )
        .unwrap();

        let loaded = Config::load_with_warnings(&path).unwrap();
        assert_eq!(loaded.config.hotkey, "alt+space");
        assert_eq!(loaded.config.appearance.width, 720);
        assert_eq!(loaded.config.appearance.theme, Theme::Dark);
        assert_eq!(loaded.config.fallback.mode, FallbackMode::None);
        assert!(
            loaded
                .warnings
                .iter()
                .any(|w| w.contains("unknown config key 'hotkye'"))
        );
        assert!(
            loaded
                .warnings
                .iter()
                .any(|w| w.contains("unknown config key 'appearance.typo'"))
        );
        assert!(
            loaded
                .warnings
                .iter()
                .any(|w| w.contains("unknown config key 'fallback.extra'"))
        );
        assert!(
            loaded
                .warnings
                .iter()
                .any(|w| w.contains("shift alone is not allowed"))
        );

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn expands_tilde_paths() {
        let home = Path::new("/home/alice");
        assert_eq!(expand_tilde("~", Some(home)), PathBuf::from("/home/alice"));
        assert_eq!(
            expand_tilde("~/Applications", Some(home)),
            PathBuf::from("/home/alice/Applications")
        );
        assert_eq!(
            expand_tilde("/Applications", Some(home)),
            PathBuf::from("/Applications")
        );
    }

    #[test]
    fn parses_hotkeys_and_rejects_invalid() {
        let spec = parse_hotkey("Option+Shift+Space").unwrap();
        assert!(spec.modifiers.option);
        assert!(spec.modifiers.shift);
        assert!(!spec.modifiers.command);
        assert_eq!(spec.key, "space");

        let fn_key = parse_hotkey("f12").unwrap();
        assert!(!fn_key.modifiers.any());
        assert_eq!(fn_key.key, "f12");

        let shift_fn = parse_hotkey("shift+f12").unwrap();
        assert!(shift_fn.modifiers.shift);
        assert_eq!(shift_fn.key, "f12");

        assert!(parse_hotkey("space").is_err());
        assert!(parse_hotkey("shift+a").is_err());
        assert!(parse_hotkey("shift+space").is_err());
        assert!(parse_hotkey("cmd+alt+").is_err());
        assert!(parse_hotkey("cmd+a+b").is_err());
        assert!(parse_hotkey("cmd+unknownkey").is_err());
    }
}
