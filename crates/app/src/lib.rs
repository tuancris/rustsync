//! C ABI consumed by the native AppKit interface.
#![cfg(target_os = "macos")]

mod sys;
mod updates;

use std::ffi::{c_char, CStr, CString};
use std::sync::Mutex;

use rustsync_net::{Node, NodeOptions};
use serde_json::json;

static NODE: Mutex<Option<Node>> = Mutex::new(None);

fn output(s: String) -> *mut c_char {
    CString::new(s)
        .expect("JSON contains no literal NUL")
        .into_raw()
}

fn error(error: impl std::fmt::Display) -> *mut c_char {
    output(json!({"ok": false, "error": error.to_string()}).to_string())
}

#[no_mangle]
pub extern "C" fn rustsync_start() -> *mut c_char {
    let Ok(mut guard) = NODE.lock() else {
        return error("RustSync is unavailable");
    };
    if guard.is_none() {
        let data_dir = std::env::var_os("RUSTSYNC_HOME")
            .map(Into::into)
            .unwrap_or_else(sys::data_dir);
        match Node::start(NodeOptions {
            data_dir,
            default_name: sys::device_name(),
            local_only: std::env::var_os("RUSTSYNC_LAN_ONLY").is_some(),
        }) {
            Ok(node) => *guard = Some(node),
            Err(e) => return error(format!("{e:#}")),
        }
    }
    output(json!({"ok": true}).to_string())
}

/// # Safety
/// `request` must be a NUL-terminated UTF-8 string valid for this call.
#[no_mangle]
pub unsafe extern "C" fn rustsync_request(request: *const c_char) -> *mut c_char {
    if request.is_null() {
        return error("missing request");
    }
    let Ok(request) = CStr::from_ptr(request).to_str() else {
        return error("invalid UTF-8");
    };
    let Some(node) = NODE.lock().ok().and_then(|guard| guard.clone()) else {
        return error("RustSync has not started");
    };
    output(node.command(request))
}

#[no_mangle]
pub extern "C" fn rustsync_update() -> *mut c_char {
    match updates::check() {
        Ok(Some(version)) => output(json!({"ok": true, "version": version.version}).to_string()),
        Ok(None) => output(json!({"ok": true}).to_string()),
        Err(e) => error(e),
    }
}

/// # Safety
/// `text` must be a live response returned by this module and freed once.
#[no_mangle]
pub unsafe extern "C" fn rustsync_free(text: *mut c_char) {
    if !text.is_null() {
        drop(CString::from_raw(text));
    }
}

#[no_mangle]
pub extern "C" fn rustsync_stop() {
    if let Some(node) = NODE.lock().ok().and_then(|mut guard| guard.take()) {
        node.shutdown();
    }
}
