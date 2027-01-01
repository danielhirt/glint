use crate::apps::executable_exists;
use crate::compositor::Compositor;
use std::collections::{HashMap, HashSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SystemActionOutcome {
    Succeeded(String),
    #[allow(dead_code)]
    Cancelled(String),
    AlreadyRunning,
    Failed(String),
}

pub trait SystemActionHandler: Send + Sync {
    fn action_key(&self) -> &'static str;
    fn hides_panel_before_run(&self) -> bool {
        false
    }
    fn execute(&self) -> SystemActionOutcome;
}

#[derive(Clone)]
pub struct SystemActionExecutor {
    handlers: Arc<HashMap<String, Arc<dyn SystemActionHandler>>>,
    in_flight: Arc<Mutex<HashSet<String>>>,
}

impl SystemActionExecutor {
    pub fn make_default(compositor: Compositor) -> Self {
        let mut handlers: HashMap<String, Arc<dyn SystemActionHandler>> = HashMap::new();

        let empty_trash = Arc::new(EmptyTrashHandler::new());
        handlers.insert(empty_trash.action_key().to_string(), empty_trash);

        let sleep = Arc::new(SleepHandler::new());
        handlers.insert(sleep.action_key().to_string(), sleep);

        if compositor.is_hyprland() {
            let close_all = Arc::new(CloseAllAppsHandler::new(compositor));
            handlers.insert(close_all.action_key().to_string(), close_all);
        }

        Self {
            handlers: Arc::new(handlers),
            in_flight: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    pub fn registered_action_keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = self.handlers.keys().cloned().collect();
        keys.sort();
        keys
    }

    pub fn hides_panel_before_run(&self, action_key: &str) -> bool {
        self.handlers
            .get(action_key)
            .is_some_and(|h| h.hides_panel_before_run())
    }

    pub fn is_running(&self, action_key: &str) -> bool {
        self.in_flight
            .lock()
            .map(|set| set.contains(action_key))
            .unwrap_or(false)
    }

    pub fn execute_async<F>(&self, action_key: &str, on_complete: F)
    where
        F: FnOnce(SystemActionOutcome) + Send + 'static,
    {
        let Some(handler) = self.handlers.get(action_key).cloned() else {
            on_complete(SystemActionOutcome::Failed(format!(
                "Unsupported system action '{action_key}'"
            )));
            return;
        };

        let key = action_key.to_string();
        {
            let mut guard = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
            if !guard.insert(key.clone()) {
                on_complete(SystemActionOutcome::AlreadyRunning);
                return;
            }
        }

        let in_flight = Arc::clone(&self.in_flight);
        std::thread::spawn(move || {
            let outcome = handler.execute();
            if let Ok(mut guard) = in_flight.lock() {
                guard.remove(&key);
            }
            on_complete(outcome);
        });
    }
}

pub fn symbolic_icon_name(semantic_name: Option<&str>) -> &'static str {
    match semantic_name {
        Some("trash") => "user-trash-symbolic",
        Some("sleep") => "weather-clear-night-symbolic",
        Some("close_all") => "window-close-symbolic",
        _ => "system-run-symbolic",
    }
}

struct EmptyTrashHandler {
    trash_dir: Option<PathBuf>,
}

impl EmptyTrashHandler {
    fn new() -> Self {
        Self { trash_dir: None }
    }

    fn resolve_trash_dir(&self) -> Option<PathBuf> {
        if let Some(ref custom) = self.trash_dir {
            return Some(custom.clone());
        }
        let data_home = env::var_os("XDG_DATA_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))?;
        Some(data_home.join("Trash"))
    }
}

impl SystemActionHandler for EmptyTrashHandler {
    fn action_key(&self) -> &'static str {
        "empty_trash"
    }

    fn execute(&self) -> SystemActionOutcome {
        let Some(trash_dir) = self.resolve_trash_dir() else {
            return SystemActionOutcome::Failed("Could not determine Trash directory".to_string());
        };

        let files_dir = trash_dir.join("files");
        let info_dir = trash_dir.join("info");

        let has_files = dir_has_entries(&files_dir);
        let has_info = dir_has_entries(&info_dir);

        if !has_files && !has_info {
            return SystemActionOutcome::Succeeded("Trash is already empty".to_string());
        }

        // Prefer `gio trash --empty` when available (handles mounted volumes too), unless testing a custom dir.
        if self.trash_dir.is_none()
            && executable_exists("gio")
            && let Ok(output) = Command::new("gio")
                .args(["trash", "--empty"])
                .stdin(Stdio::null())
                .output()
        {
            if output.status.success() {
                return SystemActionOutcome::Succeeded("Emptied Trash".to_string());
            }
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return SystemActionOutcome::Failed(if stderr.is_empty() {
                format!("Failed to empty Trash (exit {})", output.status)
            } else {
                format!("Failed to empty Trash: {stderr}")
            });
        }

        for dir in [&files_dir, &info_dir] {
            if let Err(err) = clear_directory_contents(dir) {
                return SystemActionOutcome::Failed(format!("Failed to empty Trash: {err}"));
            }
        }

        SystemActionOutcome::Succeeded("Emptied Trash".to_string())
    }
}

fn dir_has_entries(dir: &Path) -> bool {
    fs::read_dir(dir)
        .ok()
        .and_then(|mut it| it.next())
        .is_some()
}

fn clear_directory_contents(dir: &Path) -> Result<(), String> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err.to_string()),
    };

    for entry in entries {
        let entry = entry.map_err(|err| err.to_string())?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path).map_err(|err| err.to_string())?;
        if meta.file_type().is_dir() {
            fs::remove_dir_all(&path).map_err(|err| err.to_string())?;
        } else {
            fs::remove_file(&path).map_err(|err| err.to_string())?;
        }
    }
    Ok(())
}

struct SleepHandler;

impl SleepHandler {
    fn new() -> Self {
        Self
    }
}

impl SystemActionHandler for SleepHandler {
    fn action_key(&self) -> &'static str {
        "sleep"
    }

    fn hides_panel_before_run(&self) -> bool {
        true
    }

    fn execute(&self) -> SystemActionOutcome {
        // Brief pause so releasing the Return key does not immediately wake the machine.
        std::thread::sleep(Duration::from_millis(250));

        let cmd = if executable_exists("systemctl") {
            "systemctl"
        } else if executable_exists("loginctl") {
            "loginctl"
        } else {
            return SystemActionOutcome::Failed(
                "Neither systemctl nor loginctl is available to suspend".to_string(),
            );
        };

        match Command::new(cmd)
            .arg("suspend")
            .stdin(Stdio::null())
            .output()
        {
            Ok(out) if out.status.success() => {
                SystemActionOutcome::Succeeded("Putting computer to sleep…".to_string())
            }
            Ok(out) => {
                let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                let detail = if err.is_empty() {
                    format!("exit {}", out.status)
                } else {
                    err
                };
                SystemActionOutcome::Failed(format!("Failed to sleep: {detail}"))
            }
            Err(err) => SystemActionOutcome::Failed(format!("Failed to sleep: {err}")),
        }
    }
}

struct CloseAllAppsHandler {
    compositor: Compositor,
}

impl CloseAllAppsHandler {
    fn new(compositor: Compositor) -> Self {
        Self { compositor }
    }
}

impl SystemActionHandler for CloseAllAppsHandler {
    fn action_key(&self) -> &'static str {
        "close_all_apps"
    }

    fn hides_panel_before_run(&self) -> bool {
        true
    }

    fn execute(&self) -> SystemActionOutcome {
        let self_pid = std::process::id();
        let candidates: Vec<_> = self
            .compositor
            .clients()
            .into_iter()
            .filter(|w| w.mapped && !w.hidden && w.pid != self_pid)
            .filter(|w| {
                let cls = w.class.to_ascii_lowercase();
                cls != "glint" && cls != "com.danielhirt.glint"
            })
            .collect();

        if candidates.is_empty() {
            return SystemActionOutcome::Succeeded("No running applications to close".to_string());
        }

        let mut requested = 0usize;
        let mut failed_names = Vec::new();
        for win in &candidates {
            match self.compositor.close_window(&win.address) {
                Ok(()) => requested += 1,
                Err(_) => {
                    let label = if !win.title.is_empty() {
                        win.title.clone()
                    } else if !win.class.is_empty() {
                        win.class.clone()
                    } else {
                        win.address.clone()
                    };
                    failed_names.push(label);
                }
            }
        }

        if !failed_names.is_empty() {
            let names = failed_names.join(", ");
            return if requested == 0 {
                SystemActionOutcome::Failed(format!("Could not quit: {names}"))
            } else {
                SystemActionOutcome::Failed(format!("Asked {requested} to quit; refused: {names}"))
            };
        }

        if requested == 1 {
            SystemActionOutcome::Succeeded("Asked 1 application to quit".to_string())
        } else {
            SystemActionOutcome::Succeeded(format!("Asked {requested} applications to quit"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn empty_trash_handler_clears_files_and_info_and_reports_when_empty() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let trash = env::temp_dir().join(format!("glint-trash-test-{nanos}"));
        fs::create_dir_all(trash.join("files/nested")).unwrap();
        fs::create_dir_all(trash.join("info")).unwrap();
        fs::write(trash.join("files/nested/a.txt"), "hello").unwrap();
        fs::write(trash.join("info/a.trashinfo"), "[Trash Info]").unwrap();

        let handler = EmptyTrashHandler {
            trash_dir: Some(trash.clone()),
        };

        assert_eq!(
            handler.execute(),
            SystemActionOutcome::Succeeded("Emptied Trash".to_string())
        );
        assert!(!dir_has_entries(&trash.join("files")));
        assert!(!dir_has_entries(&trash.join("info")));

        assert_eq!(
            handler.execute(),
            SystemActionOutcome::Succeeded("Trash is already empty".to_string())
        );

        let _ = fs::remove_dir_all(trash);
    }
}
