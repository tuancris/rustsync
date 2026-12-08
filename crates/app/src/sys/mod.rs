use std::path::PathBuf;

pub fn data_dir() -> PathBuf {
    #[cfg(windows)]
    let dir = std::env::var_os("APPDATA").map(PathBuf::from);
    #[cfg(target_os = "macos")]
    let dir = std::env::var_os("HOME")
        .map(|home| PathBuf::from(home).join("Library/Application Support"));
    #[cfg(not(any(windows, target_os = "macos")))]
    let dir = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from);
    dir.unwrap_or_else(std::env::temp_dir).join("RustSync")
}

pub fn device_name() -> String {
    std::env::var(if cfg!(windows) {
        "COMPUTERNAME"
    } else {
        "HOSTNAME"
    })
    .ok()
    .filter(|name| !name.is_empty())
    .or_else(|| {
        std::process::Command::new("hostname")
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
    })
    .unwrap_or_else(|| "RustSync".into())
}

#[cfg(windows)]
pub fn prefers_vietnamese() -> bool {
    unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() & 0x3ff == 0x2a }
}
#[cfg(not(windows))]
pub fn prefers_vietnamese() -> bool {
    std::env::var("LANG").is_ok_and(|lang| lang.starts_with("vi"))
}

#[cfg(windows)]
pub fn show_error(error: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR};
    let w = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<_>>();
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            w(error).as_ptr(),
            w("RustSync").as_ptr(),
            MB_ICONERROR,
        );
    }
}
#[cfg(not(windows))]
pub fn show_error(_: &str) {}

pub fn is_installed() -> bool {
    cfg!(windows)
        && std::env::current_exe()
            .ok()
            .zip(std::env::var_os("LOCALAPPDATA"))
            .is_some_and(|(exe, local)| {
                exe.starts_with(PathBuf::from(local).join("Programs").join("RustSync"))
            })
}

pub fn http_get(url: &str, limit: usize) -> Result<Vec<u8>, String> {
    // Windows ships curl.exe and macOS ships /usr/bin/curl. A child process
    // keeps update networking out of the resident sync process.
    let mut options = std::process::Command::new(if cfg!(windows) { "curl.exe" } else { "curl" });
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        options.creation_flags(0x08000000);
    }
    let output = options
        .args([
            "--fail",
            "--silent",
            "--show-error",
            "--proto",
            "=https",
            "--max-time",
            "15",
            "--max-filesize",
            &limit.to_string(),
            "--user-agent",
            "RustSync",
            url,
        ])
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() || output.stdout.len() > limit {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
    }
    Ok(output.stdout)
}
