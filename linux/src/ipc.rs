use std::env;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

const CONNECT_TIMEOUT: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IpcCommand {
    Toggle,
    Open,
    Close,
    NewSnippet,
    Reload,
    Quit,
}

impl IpcCommand {
    pub fn as_wire(self) -> &'static str {
        match self {
            Self::Toggle => "toggle",
            Self::Open => "open",
            Self::Close => "close",
            Self::NewSnippet => "new-snippet",
            Self::Reload => "reload",
            Self::Quit => "quit",
        }
    }

    pub fn from_wire(raw: &str) -> Option<Self> {
        match raw.trim() {
            "toggle" => Some(Self::Toggle),
            "open" => Some(Self::Open),
            "close" => Some(Self::Close),
            "new-snippet" => Some(Self::NewSnippet),
            "reload" => Some(Self::Reload),
            "quit" => Some(Self::Quit),
            _ => None,
        }
    }
}

pub fn socket_path() -> PathBuf {
    if let Some(runtime) = env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(runtime).join("glint.sock");
    }
    let user = env::var("USER").unwrap_or_else(|_| "user".to_string());
    env::temp_dir().join(format!("glint-{user}.sock"))
}

/// Attempts to deliver `command` to an already-running Glint daemon.
/// Returns `true` if the daemon acknowledged the command.
pub fn try_send(command: IpcCommand) -> bool {
    try_send_to(&socket_path(), command)
}

pub fn try_send_to(path: &Path, command: IpcCommand) -> bool {
    let Ok(mut stream) = UnixStream::connect(path) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(CONNECT_TIMEOUT));
    let _ = stream.set_write_timeout(Some(CONNECT_TIMEOUT));

    if writeln!(stream, "{}", command.as_wire()).is_err() {
        return false;
    }
    let _ = stream.flush();

    let mut line = String::new();
    let mut reader = BufReader::new(stream);
    reader.read_line(&mut line).is_ok() && line.trim() == "ok"
}

pub struct IpcServerGuard {
    path: PathBuf,
}

impl Drop for IpcServerGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

pub fn start_server<F>(on_command: F) -> Result<IpcServerGuard, String>
where
    F: Fn(IpcCommand) + Send + 'static,
{
    start_server_at(socket_path(), on_command)
}

pub fn start_server_at<F>(path: PathBuf, on_command: F) -> Result<IpcServerGuard, String>
where
    F: Fn(IpcCommand) + Send + 'static,
{
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if path.exists() {
        let _ = fs::remove_file(&path);
    }

    let listener = UnixListener::bind(&path)
        .map_err(|err| format!("failed to bind IPC socket {}: {err}", path.display()))?;

    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let _ = stream.set_read_timeout(Some(CONNECT_TIMEOUT));
            let _ = stream.set_write_timeout(Some(CONNECT_TIMEOUT));
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            if reader.read_line(&mut line).is_ok()
                && let Some(cmd) = IpcCommand::from_wire(&line)
            {
                let mut stream = reader.into_inner();
                let _ = writeln!(stream, "ok");
                let _ = stream.flush();
                on_command(cmd);
            }
        }
    });

    Ok(IpcServerGuard { path })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn round_trips_ipc_commands_over_unix_socket() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let sock = env::temp_dir().join(format!("glint-ipc-test-{nanos}.sock"));

        let (tx, rx) = mpsc::channel();
        let _guard = start_server_at(sock.clone(), move |cmd| {
            let _ = tx.send(cmd);
        })
        .unwrap();

        assert!(try_send_to(&sock, IpcCommand::Toggle));
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(1)).unwrap(),
            IpcCommand::Toggle
        );

        assert!(try_send_to(&sock, IpcCommand::NewSnippet));
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(1)).unwrap(),
            IpcCommand::NewSnippet
        );
    }
}
