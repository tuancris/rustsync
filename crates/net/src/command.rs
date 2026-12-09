//! JSON command interface (used by the Android app through JNI).
//!
//! Request:  `{"cmd": "add_folder", "path": "/storage/emulated/0/Sync"}`
//! Response: `{"ok": true, "result": …}` or `{"ok": false, "error": "…"}`

use serde_json::{json, Value};

use crate::Node;

fn s<'a>(v: &'a Value, key: &str) -> Result<&'a str, String> {
    v.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("missing \"{key}\""))
}

pub fn dispatch(node: &Node, request: &str) -> String {
    let result = run(node, request);
    match result {
        Ok(value) => json!({ "ok": true, "result": value }).to_string(),
        Err(error) => json!({ "ok": false, "error": error }).to_string(),
    }
}

fn run(node: &Node, request: &str) -> Result<Value, String> {
    let v: Value = serde_json::from_str(request).map_err(|e| e.to_string())?;
    let e = |e: anyhow::Error| format!("{e:#}");
    match s(&v, "cmd")? {
        "snapshot" => serde_json::to_value(node.snapshot()).map_err(|e| e.to_string()),
        "set_device_name" => node
            .set_device_name(s(&v, "name")?)
            .map(|_| Value::Null)
            .map_err(e),
        "set_setting" => node
            .set_setting(s(&v, "key")?, s(&v, "value")?)
            .map(|_| Value::Null)
            .map_err(e),
        "add_folder" => node
            .add_folder(
                std::path::Path::new(s(&v, "path")?),
                v.get("label").and_then(Value::as_str),
            )
            .map(Value::String)
            .map_err(e),
        "accept_offer" => node
            .accept_offer(
                s(&v, "folder")?,
                s(&v, "device")?,
                std::path::Path::new(s(&v, "path")?),
            )
            .map(|_| Value::Null)
            .map_err(e),
        "ignore_offer" => node
            .ignore_offer(s(&v, "folder")?, s(&v, "device")?)
            .map(|_| Value::Null)
            .map_err(e),
        "share_folder" => node
            .share_folder(
                s(&v, "folder")?,
                s(&v, "device")?,
                v.get("share").and_then(Value::as_bool).unwrap_or(true),
            )
            .map(|_| Value::Null)
            .map_err(e),
        "remove_folder" => node
            .remove_folder(s(&v, "folder")?)
            .map(|_| Value::Null)
            .map_err(e),
        "repair_folder_marker" => node
            .repair_folder_marker(s(&v, "folder")?)
            .map(|_| Value::Null)
            .map_err(e),
        "pause_folder" => node
            .pause_folder(
                s(&v, "folder")?,
                v.get("paused").and_then(Value::as_bool).unwrap_or(true),
            )
            .map(|_| Value::Null)
            .map_err(e),
        "rename_folder" => node
            .rename_folder(s(&v, "folder")?, s(&v, "label")?)
            .map(|_| Value::Null)
            .map_err(e),
        "rescan" => {
            node.rescan(v.get("folder").and_then(Value::as_str));
            Ok(Value::Null)
        }
        "allow_deletions" => {
            node.allow_deletions(s(&v, "folder")?);
            Ok(Value::Null)
        }
        "start_pairing" => node.start_pairing().map(Value::String).map_err(e),
        "join_pairing" => node
            .join_pairing(s(&v, "code")?)
            .map(|_| Value::Null)
            .map_err(e),
        "cancel_pairing" => {
            node.cancel_pairing();
            Ok(Value::Null)
        }
        "remove_device" => node
            .remove_device(s(&v, "device")?)
            .map(|_| Value::Null)
            .map_err(e),
        "rename_device" => node
            .rename_device(s(&v, "device")?, s(&v, "name")?)
            .map(|_| Value::Null)
            .map_err(e),
        "trash" => serde_json::to_value(node.trash()).map_err(|e| e.to_string()),
        "restore" => node
            .restore(s(&v, "folder")?, s(&v, "day")?, s(&v, "path")?)
            .map(|p| Value::String(p.to_string_lossy().to_string()))
            .map_err(e),
        other => Err(format!("unknown command \"{other}\"")),
    }
}
