#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

mod cli;
mod i18n;
mod sys;
mod ui;
mod updates;

use std::path::PathBuf;

use rustsync_net::{Node, NodeOptions};

/// `RUSTSYNC_HOME` overrides the data directory (tests, portable use).
pub fn data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("RUSTSYNC_HOME") {
        return PathBuf::from(dir);
    }
    sys::data_dir()
}

pub fn start_node(local_only: bool) -> Result<Node, String> {
    Node::start(NodeOptions {
        data_dir: data_dir(),
        default_name: sys::device_name(),
        local_only: local_only || std::env::var_os("RUSTSYNC_LAN_ONLY").is_some(),
    })
    .map_err(|e| {
        let text = format!("{e:#}");
        if text.contains("already open") || text.contains("lock") {
            "RustSync is already running. Quit it first (tray icon > Quit).".to_string()
        } else {
            text
        }
    })
}

fn main() {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
        if std::env::args_os().len() > 1 && std::env::args().nth(1).as_deref() != Some("--tray") {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
    sys::cleanup_after_update();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        None => run_gui(false, false),
        Some("--tray") => run_gui(true, false),
        Some("--smoke") => run_gui(false, true),
        Some(_) => cli::run(&args),
    };
    if let Err(error) = result {
        eprintln!("{error}");
        if args.is_empty() || args.first().is_some_and(|arg| arg == "--tray") {
            sys::show_error(&error);
        }
        std::process::exit(1);
    }
}

fn run_gui(hidden: bool, smoke: bool) -> Result<(), String> {
    #[cfg(windows)]
    if !smoke && ui::activate_existing_instance() {
        return Ok(());
    }
    let node = start_node(false)?;
    i18n::apply(
        node.snapshot()
            .settings
            .get("lang")
            .map(String::as_str)
            .unwrap_or("system"),
    );
    let result = ui::run(node.clone(), hidden, smoke);
    node.shutdown();
    result
}
