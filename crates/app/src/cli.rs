//! Command line interface. Handy for servers, scripts and the automated
//! end-to-end tests; the window app is the main way to use RustSync.

use std::path::Path;
use std::time::{Duration, Instant};

use rustsync_net::config::Config;
use rustsync_net::core::FolderId;
use rustsync_net::{EventKind, FolderState, PairingView, Snapshot};

const USAGE: &str = "\
RustSync — sync folders between your devices, no cloud.

Usage:
  rustsync                         open the app
  rustsync id                      show this device's id and name
  rustsync name <new name>         rename this device
  rustsync pair host               show a pairing code and wait
  rustsync pair join <code>        pair with the device showing <code>
  rustsync device list
  rustsync device add <id> <name>  trust a device by id (no pairing)
  rustsync device remove <id>
  rustsync folder list
  rustsync folder add <path> [--label L] [--id HEX] [--share DEVICE_ID]...
  rustsync folder share <folder-id> <device-id>
  rustsync folder remove <folder-id>   (files stay on disk)
  rustsync status [--json]         sync once and print the state
  rustsync daemon [--local] [--status-file F]   run without a window
  rustsync version

Data lives in %APPDATA%\\RustSync or ~/Library/Application Support/RustSync;
set RUSTSYNC_HOME to use another folder.";

pub fn run(args: &[String]) -> Result<(), String> {
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    match a.as_slice() {
        ["version" | "--version" | "-V"] => {
            println!("RustSync v{}", crate::updates::CURRENT);
            Ok(())
        }
        ["help" | "--help" | "-h"] => {
            println!("{USAGE}");
            Ok(())
        }
        ["id"] => {
            let node = crate::start_node(true)?;
            let s = node.snapshot();
            println!("{}\n{} ({})", s.device_id, s.device_name, s.device_short);
            node.shutdown();
            Ok(())
        }
        ["name", name @ ..] if !name.is_empty() => {
            with_node(true, |n| n.set_device_name(&name.join(" ")).map_err(err))
        }
        ["device", "list"] => {
            let c = config()?;
            for d in &c.devices {
                println!("{}  {}", d.id, d.name);
            }
            Ok(())
        }
        ["device", "add", id, name @ ..] => with_node(true, |n| {
            let name = if name.is_empty() {
                "Device".to_string()
            } else {
                name.join(" ")
            };
            n.add_device(id, &name).map_err(err)
        }),
        ["device", "remove", id] => with_node(true, |n| n.remove_device(id).map_err(err)),
        ["folder", "list"] => {
            let c = config()?;
            for f in &c.folders {
                println!(
                    "{}  {}  {}  shared with {}",
                    f.id,
                    f.label,
                    f.path.display(),
                    f.devices.len()
                );
            }
            Ok(())
        }
        ["folder", "add", path, rest @ ..] => {
            let mut label = None;
            let mut id = None;
            let mut shares = Vec::new();
            let mut it = rest.iter();
            while let Some(flag) = it.next() {
                let value = it.next().ok_or(format!("{flag} needs a value"))?;
                match *flag {
                    "--label" => label = Some(value.to_string()),
                    "--id" => id = Some(value.parse::<FolderId>()?),
                    "--share" => shares.push(value.to_string()),
                    other => return Err(format!("unknown option {other}")),
                }
            }
            if let Some(id) = id {
                // Pre-seed the marker so several devices agree on the id.
                let meta = Path::new(path).join(".rustsync");
                std::fs::create_dir_all(&meta).map_err(|e| e.to_string())?;
                let marker = meta.join("folder-id");
                if !marker.exists() {
                    std::fs::write(marker, id.hex()).map_err(|e| e.to_string())?;
                }
            }
            with_node(true, |n| {
                let fid = n
                    .add_folder(Path::new(path), label.as_deref())
                    .map_err(err)?;
                for d in &shares {
                    n.share_folder(&fid, d, true).map_err(err)?;
                }
                println!("{fid}");
                Ok(())
            })
        }
        ["folder", "share", folder, device] => {
            with_node(true, |n| n.share_folder(folder, device, true).map_err(err))
        }
        ["folder", "remove", folder] => with_node(true, |n| n.remove_folder(folder).map_err(err)),
        ["pair", "host"] => {
            let node = crate::start_node(false)?;
            let code = node.start_pairing().map_err(err)?;
            println!("Pairing code: {code}\nType it on the other device. Waiting (10 minutes)…");
            let r = wait_pairing(&node);
            std::thread::sleep(Duration::from_secs(2));
            node.shutdown();
            r
        }
        ["pair", "join", code @ ..] if !code.is_empty() => {
            let node = crate::start_node(false)?;
            node.join_pairing(&code.join("")).map_err(err)?;
            println!("Connecting…");
            let r = wait_pairing(&node);
            node.shutdown();
            r
        }
        ["status", rest @ ..] => {
            let node = crate::start_node(false)?;
            std::thread::sleep(Duration::from_secs(8));
            let s = node.snapshot();
            if rest.contains(&"--json") {
                println!("{}", serde_json::to_string_pretty(&s).unwrap_or_default());
            } else {
                print_status(&s);
            }
            node.shutdown();
            Ok(())
        }
        ["daemon", rest @ ..] => daemon(rest),
        _ => Err(USAGE.to_string()),
    }
}

fn err(e: rustsync_net::anyhow::Error) -> String {
    format!("{e:#}")
}

fn config() -> Result<Config, String> {
    Config::load_or_default(&crate::data_dir(), "").map_err(|e| format!("{e:#}"))
}

fn with_node(
    local: bool,
    f: impl FnOnce(&rustsync_net::Node) -> Result<(), String>,
) -> Result<(), String> {
    let node = crate::start_node(local)?;
    let r = f(&node);
    node.shutdown();
    r
}

fn wait_pairing(node: &rustsync_net::Node) -> Result<(), String> {
    let start = Instant::now();
    loop {
        match node.snapshot().pairing {
            PairingView::Done { device } => {
                println!("Paired with {device}.");
                return Ok(());
            }
            PairingView::Failed(e) => return Err(format!("Pairing failed: {e}")),
            _ if start.elapsed() > Duration::from_secs(11 * 60) => {
                return Err("Pairing timed out".into())
            }
            _ => std::thread::sleep(Duration::from_millis(300)),
        }
    }
}

fn state_text(s: &FolderState) -> String {
    match s {
        FolderState::UpToDate => "up to date".into(),
        FolderState::Scanning => "scanning".into(),
        FolderState::Syncing => "syncing".into(),
        FolderState::Waiting => "waiting for devices".into(),
        FolderState::Paused => "paused".into(),
        FolderState::NeedsConfirm(n) => format!("{n} deletions need approval"),
        FolderState::Error(e) => format!("error: {e}"),
    }
}

fn print_status(s: &Snapshot) {
    println!(
        "{} ({}) {}",
        s.device_name,
        s.device_short,
        if s.online { "online" } else { "offline" }
    );
    for d in &s.devices {
        println!(
            "  device {} {} {}",
            d.name,
            if d.online { "online" } else { "offline" },
            if d.online {
                format!("{} {} ms", d.link, d.rtt_ms)
            } else {
                String::new()
            }
        );
    }
    for f in &s.folders {
        println!(
            "  folder {} — {} — {} files — {}",
            f.label,
            f.path,
            f.files,
            state_text(&f.state)
        );
        for e in f.errors.iter().take(10) {
            println!("    ! {}: {}", e.path, e.error);
        }
    }
}

/// Runs the node without a window. Prints events as they happen and, with
/// `--status-file`, keeps a JSON snapshot up to date (used by the
/// end-to-end tests).
fn daemon(rest: &[&str]) -> Result<(), String> {
    let local = rest.contains(&"--local");
    let status_file = rest
        .iter()
        .position(|a| *a == "--status-file")
        .and_then(|i| rest.get(i + 1))
        .map(|s| s.to_string());
    let node = crate::start_node(local)?;
    let s = node.snapshot();
    println!(
        "RustSync {} running as {} ({})",
        s.version, s.device_name, s.device_id
    );
    let mut seen = 0i64;
    let mut last_states = String::new();
    loop {
        let s = node.snapshot();
        for e in s.events.iter().rev().filter(|e| e.time > seen) {
            let what = match e.kind {
                EventKind::Added => "added",
                EventKind::Updated => "updated",
                EventKind::Deleted => "deleted",
                EventKind::Conflict => "conflict copy",
                EventKind::Error => "error",
                EventKind::Connected => "connected",
                EventKind::Disconnected => "disconnected",
                EventKind::Paired => "paired",
            };
            println!("[{}] {what} {} {} {}", e.device, e.folder, e.path, e.detail);
        }
        seen = s.events.first().map(|e| e.time).unwrap_or(seen).max(seen);
        let states: String = s
            .folders
            .iter()
            .map(|f| format!("{}={} ", f.label, state_text(&f.state)))
            .collect();
        if states != last_states {
            println!("state: {states}");
            last_states = states;
        }
        if let Some(path) = &status_file {
            let tmp = format!("{path}.tmp");
            if std::fs::write(&tmp, serde_json::to_vec_pretty(&s).unwrap_or_default()).is_ok() {
                let _ = std::fs::rename(&tmp, path);
            }
        }
        if Path::new(&crate::data_dir()).join("stop").exists() {
            let _ = std::fs::remove_file(Path::new(&crate::data_dir()).join("stop"));
            node.shutdown();
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}
