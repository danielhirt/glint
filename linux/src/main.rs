mod app;
mod apps;
mod compositor;
mod file_search;
mod ipc;
mod paste;
mod system_actions;
mod ui;

use app::{GlintController, StartupMode};
use gtk4::Application;
use gtk4::gio::ApplicationFlags;
use gtk4::prelude::*;
use ipc::IpcCommand;
use std::cell::RefCell;
use std::env;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let mode = match parse_cli(&args) {
        Ok(CliAction::PrintHelp) => {
            print_help();
            return ExitCode::SUCCESS;
        }
        Ok(CliAction::PrintVersion) => {
            println!("glint {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Ok(CliAction::Dispatch {
            ipc_command,
            start_if_not_running,
        }) => {
            if let Some(cmd) = ipc_command
                && ipc::try_send(cmd)
            {
                return ExitCode::SUCCESS;
            }
            match start_if_not_running {
                Some(startup_mode) => startup_mode,
                None => return ExitCode::SUCCESS,
            }
        }
        Err(err) => {
            eprintln!("glint: {err}");
            eprintln!("Run 'glint --help' for usage.");
            return ExitCode::FAILURE;
        }
    };

    // We manage single-instance IPC over `$XDG_RUNTIME_DIR/glint.sock` so `glint toggle`
    // exits in <2 ms without initializing GTK in the client process.
    let application = Application::builder()
        .application_id("com.danielhirt.glint")
        .flags(ApplicationFlags::NON_UNIQUE)
        .build();

    let controller_slot: RefCell<Option<GlintController>> = RefCell::new(None);
    application.connect_activate(move |gtk_app| {
        if controller_slot.borrow().is_none() {
            let controller = GlintController::start(gtk_app, mode);
            *controller_slot.borrow_mut() = Some(controller);
        }
    });

    // Pass empty argv so GTK does not reject our CLI subcommands.
    application.run_with_args::<&str>(&[]).into()
}

enum CliAction {
    PrintHelp,
    PrintVersion,
    Dispatch {
        ipc_command: Option<IpcCommand>,
        start_if_not_running: Option<StartupMode>,
    },
}

fn parse_cli(args: &[String]) -> Result<CliAction, String> {
    match args.first().map(String::as_str) {
        None | Some("toggle") => Ok(CliAction::Dispatch {
            ipc_command: Some(IpcCommand::Toggle),
            start_if_not_running: Some(StartupMode::ShowPanel),
        }),
        Some("open") => Ok(CliAction::Dispatch {
            ipc_command: Some(IpcCommand::Open),
            start_if_not_running: Some(StartupMode::ShowPanel),
        }),
        Some("close") => Ok(CliAction::Dispatch {
            ipc_command: Some(IpcCommand::Close),
            start_if_not_running: None,
        }),
        Some("new-snippet") => Ok(CliAction::Dispatch {
            ipc_command: Some(IpcCommand::NewSnippet),
            start_if_not_running: Some(StartupMode::ShowNewSnippet),
        }),
        Some("reload") => Ok(CliAction::Dispatch {
            ipc_command: Some(IpcCommand::Reload),
            start_if_not_running: None,
        }),
        Some("quit") => Ok(CliAction::Dispatch {
            ipc_command: Some(IpcCommand::Quit),
            start_if_not_running: None,
        }),
        Some("daemon" | "--daemon") => Ok(CliAction::Dispatch {
            ipc_command: None,
            start_if_not_running: if ipc::try_send(IpcCommand::Close) {
                None
            } else {
                Some(StartupMode::DaemonHidden)
            },
        }),
        Some("-h" | "--help" | "help") => Ok(CliAction::PrintHelp),
        Some("-V" | "--version" | "version") => Ok(CliAction::PrintVersion),
        Some(other) => Err(format!("unknown command '{other}'")),
    }
}

fn print_help() {
    println!(
        "\
Glint - fast, local-first command launcher

Usage:
  glint [command]

Commands:
  toggle        Open or close Glint (default; starts daemon if needed)
  open          Open the launcher panel
  close         Hide the launcher panel
  new-snippet   Open the inline snippet editor
  reload        Reload config, snippets, and applications
  daemon        Start the background daemon without opening the panel
  quit          Stop the running Glint daemon
  --version     Show version information
  --help        Show this help message"
    );
}
