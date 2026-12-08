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

#[allow(dead_code)]
fn update_dir() -> PathBuf {
    std::env::temp_dir().join("RustSync-update")
}

#[allow(dead_code)]
fn hidden(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
    #[allow(unused_mut)]
    let mut command = std::process::Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    command
}

/// Download the release asset, verify GitHub's SHA-256 digest and start it.
/// The installer replaces the app and reopens it; the portable build swaps
/// its own executable. The caller quits right after `Ok`.
#[cfg(windows)]
pub fn install_update(update: &crate::updates::Update) -> Result<(), String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;

    let url = update.download.as_deref().ok_or("No download for this platform")?;
    let expected = update.sha256.as_deref().ok_or("GitHub published no checksum")?;
    let dir = update_dir();
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(crate::updates::asset_name());
    let output = hidden("curl.exe")
        .args([
            "--fail", "--silent", "--show-error", "--location",
            "--proto", "=https", "--proto-redir", "=https",
            "--max-time", "600", "--max-filesize", "268435456",
            "--user-agent", "RustSync", "--output",
        ])
        .arg(&path)
        .arg(url)
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
    }
    let mut file = std::fs::File::open(&path).map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    drop(file);
    let actual: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if actual != expected {
        let _ = std::fs::remove_file(&path);
        return Err("The download does not match GitHub's checksum.".into());
    }
    if is_installed() {
        hidden(&path)
            .args(["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/CLOSEAPPLICATIONS"])
            .spawn()
            .map_err(|e| e.to_string())?;
        return Ok(());
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let old = exe.with_extension("old");
    let _ = std::fs::remove_file(&old);
    std::fs::rename(&exe, &old).map_err(|e| e.to_string())?;
    if let Err(error) = std::fs::copy(&path, &exe) {
        let _ = std::fs::rename(&old, &exe);
        return Err(error.to_string());
    }
    std::process::Command::new(&exe).spawn().map_err(|e| e.to_string())?;
    Ok(())
}

/// macOS updates come as a disk image: open the release page.
#[cfg(not(windows))]
#[allow(dead_code)]
pub fn install_update(update: &crate::updates::Update) -> Result<(), String> {
    let _ = std::process::Command::new("open").arg(&update.page).spawn();
    Err("Opened the release page.".into())
}

#[allow(dead_code)]
pub fn cleanup_after_update() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::fs::remove_file(exe.with_extension("old"));
    }
    let _ = std::fs::remove_dir_all(update_dir());
}
