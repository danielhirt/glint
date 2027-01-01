use crate::apps::executable_exists;
use crate::compositor::Compositor;
use std::env;
use std::io::Write;
use std::process::{Command, Stdio};
use std::time::Duration;

const MAX_SNAPSHOT_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasteOutcome {
    Pasted,
    CopiedOnly,
}

pub fn current_clipboard_string() -> Option<String> {
    if is_wayland() && executable_exists("wl-paste") {
        let output = Command::new("wl-paste")
            .args(["--no-newline", "--type", "text/plain"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        if output.status.success() {
            return String::from_utf8(output.stdout).ok();
        }
        return None;
    }

    if executable_exists("xclip") {
        let output = Command::new("xclip")
            .args(["-o", "-selection", "clipboard"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        if output.status.success() {
            return String::from_utf8(output.stdout).ok();
        }
    } else if executable_exists("xsel") {
        let output = Command::new("xsel")
            .args(["--clipboard", "--output"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        if output.status.success() {
            return String::from_utf8(output.stdout).ok();
        }
    }

    None
}

pub fn copy_to_clipboard(text: &str) -> Result<(), String> {
    if is_wayland() && executable_exists("wl-copy") {
        let mut child = Command::new("wl-copy")
            .args(["--type", "text/plain;charset=utf-8"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|err| format!("failed to start wl-copy: {err}"))?;

        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(text.as_bytes())
                .map_err(|err| format!("failed to write to wl-copy: {err}"))?;
        }
        // `wl-copy` forks a background server and its parent exits right after EOF.
        let status = child
            .wait()
            .map_err(|err| format!("wl-copy failed: {err}"))?;
        if status.success() {
            return Ok(());
        }
        return Err(format!("wl-copy exited with {status}"));
    }

    if executable_exists("xclip") {
        return pipe_to_command("xclip", &["-i", "-selection", "clipboard"], text);
    }
    if executable_exists("xsel") {
        return pipe_to_command("xsel", &["--clipboard", "--input"], text);
    }

    Err("no clipboard utility found (install wl-clipboard or xclip)".to_string())
}

fn pipe_to_command(bin: &str, args: &[&str], text: &str) -> Result<(), String> {
    let mut child = Command::new(bin)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|err| format!("failed to start {bin}: {err}"))?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(text.as_bytes())
            .map_err(|err| format!("failed to write to {bin}: {err}"))?;
    }
    let status = child.wait().map_err(|err| format!("{bin} failed: {err}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{bin} exited with {status}"))
    }
}

/// Copies `text` to the clipboard and, when supported by the compositor or an input tool,
/// sends a paste keystroke into `target_window` and restores the prior clipboard contents.
pub fn paste_snippet(
    text: &str,
    compositor: &Compositor,
    target_window: Option<&str>,
    target_class: Option<&str>,
) -> PasteOutcome {
    let saved_clipboard = current_clipboard_string().filter(|s| s.len() <= MAX_SNAPSHOT_BYTES);

    if copy_to_clipboard(text).is_err() {
        return PasteOutcome::CopiedOnly;
    }

    let use_terminal_paste = target_class.is_some_and(is_terminal_class);

    if compositor.is_hyprland()
        && let Some(addr) = target_window
    {
        let comp = compositor.clone();
        let addr = addr.to_string();
        let expected_text = text.to_string();
        std::thread::spawn(move || {
            let _ = comp.focus_window(&addr);
            std::thread::sleep(Duration::from_millis(55));
            let mods = if use_terminal_paste {
                "CTRL SHIFT"
            } else {
                "CTRL"
            };
            let _ = comp.send_shortcut(mods, "V", &addr);
            restore_clipboard_later(saved_clipboard, expected_text);
        });
        return PasteOutcome::Pasted;
    }

    if is_wayland() && executable_exists("wtype") {
        let expected_text = text.to_string();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(60));
            let mut cmd = Command::new("wtype");
            if use_terminal_paste {
                cmd.args([
                    "-M", "ctrl", "-M", "shift", "-k", "v", "-m", "shift", "-m", "ctrl",
                ]);
            } else {
                cmd.args(["-M", "ctrl", "-k", "v", "-m", "ctrl"]);
            }
            let _ = cmd
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            restore_clipboard_later(saved_clipboard, expected_text);
        });
        return PasteOutcome::Pasted;
    }

    if !is_wayland() && executable_exists("xdotool") {
        let expected_text = text.to_string();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(60));
            let chord = if use_terminal_paste {
                "ctrl+shift+v"
            } else {
                "ctrl+v"
            };
            let _ = Command::new("xdotool")
                .args(["key", "--clearmodifiers", chord])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            restore_clipboard_later(saved_clipboard, expected_text);
        });
        return PasteOutcome::Pasted;
    }

    PasteOutcome::CopiedOnly
}

fn restore_clipboard_later(saved: Option<String>, expected_snippet: String) {
    let Some(previous) = saved else {
        return;
    };
    if previous == expected_snippet {
        return;
    }
    std::thread::sleep(Duration::from_millis(280));
    if current_clipboard_string().as_deref() == Some(expected_snippet.as_str()) {
        let _ = copy_to_clipboard(&previous);
    }
}

pub fn is_terminal_class(class: &str) -> bool {
    let lower = class.trim().to_ascii_lowercase();
    let tail = lower.rsplit('.').next().unwrap_or(&lower);
    matches!(
        tail,
        "ghostty"
            | "alacritty"
            | "kitty"
            | "foot"
            | "footclient"
            | "wezterm"
            | "org-wezfurlong-wezterm"
            | "konsole"
            | "gnome-terminal"
            | "gnome-terminal-server"
            | "xterm"
            | "uxterm"
            | "urxvt"
            | "st"
            | "tilix"
            | "terminator"
            | "rio"
            | "contour"
            | "ptyxis"
            | "blackbox"
    )
}

fn is_wayland() -> bool {
    env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_terminal_window_classes() {
        assert!(is_terminal_class("com.mitchellh.ghostty"));
        assert!(is_terminal_class("Alacritty"));
        assert!(is_terminal_class("kitty"));
        assert!(is_terminal_class("org.wezfurlong.wezterm"));
        assert!(!is_terminal_class("firefox"));
        assert!(!is_terminal_class("com.t3tools.T3Code"));
    }
}
