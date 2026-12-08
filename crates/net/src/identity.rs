//! The device key. Its public half is the device id.
//!
//! Windows: encrypted with DPAPI (only this Windows user can decrypt it).
//! macOS: Keychain. Linux and Android: a private local file.

use std::path::Path;

#[cfg(windows)]
use anyhow::bail;
use anyhow::{Context, Result};
use iroh::SecretKey;

const FILE: &str = "identity.key";

pub fn load_or_create(data_dir: &Path) -> Result<SecretKey> {
    let path = data_dir.join(FILE);
    #[cfg(feature = "test-fixtures")]
    if let Ok(env) = std::env::var("RUSTSYNC_SECRET_KEY") {
        // Deterministic identities for automated end-to-end tests.
        let seed = blake3::derive_key("rustsync test identity v1", env.as_bytes());
        return Ok(SecretKey::from_bytes(&seed));
    }
    #[cfg(target_os = "macos")]
    return keychain(data_dir, &path);
    #[cfg(not(target_os = "macos"))]
    match std::fs::read(&path) {
        Ok(stored) => {
            let raw = unprotect(&stored).context("cannot read the device key")?;
            let bytes: [u8; 32] = raw
                .as_slice()
                .try_into()
                .map_err(|_| anyhow::anyhow!("device key is damaged"))?;
            Ok(SecretKey::from_bytes(&bytes))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let key = SecretKey::generate();
            std::fs::create_dir_all(data_dir)?;
            let tmp = data_dir.join("identity.key.tmp");
            std::fs::write(&tmp, protect(&key.to_bytes())?)?;
            restrict(&tmp);
            std::fs::rename(&tmp, &path)?;
            Ok(key)
        }
        Err(e) => Err(e.into()),
    }
}

#[cfg(target_os = "macos")]
fn keychain(data_dir: &Path, legacy: &Path) -> Result<SecretKey> {
    use security_framework::passwords::{get_generic_password, set_generic_password};
    const SERVICE: &str = "org.rustsync.desktop.identity";
    let account = std::fs::canonicalize(data_dir)?
        .to_string_lossy()
        .into_owned();
    let raw = match get_generic_password(SERVICE, &account) {
        Ok(raw) => raw,
        Err(e) if e.code() == -25300 => {
            let raw = match std::fs::read(legacy) {
                Ok(raw) => raw,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    SecretKey::generate().to_bytes().to_vec()
                }
                Err(e) => return Err(e.into()),
            };
            let key: [u8; 32] = raw
                .as_slice()
                .try_into()
                .map_err(|_| anyhow::anyhow!("device key is damaged"))?;
            set_generic_password(SERVICE, &account, &key)
                .context("save device key in macOS Keychain")?;
            if legacy.exists() {
                std::fs::remove_file(legacy).context("remove the old plaintext device key")?;
            }
            raw
        }
        Err(e) => return Err(e).context("read the device key from macOS Keychain"),
    };
    let key: [u8; 32] = raw
        .as_slice()
        .try_into()
        .map_err(|_| anyhow::anyhow!("device key is damaged"))?;
    Ok(SecretKey::from_bytes(&key))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn restrict(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
}

#[cfg(not(unix))]
fn restrict(_: &Path) {}

#[cfg(not(any(windows, target_os = "macos")))]
fn protect(raw: &[u8]) -> Result<Vec<u8>> {
    Ok(raw.to_vec())
}

#[cfg(not(any(windows, target_os = "macos")))]
fn unprotect(stored: &[u8]) -> Result<Vec<u8>> {
    Ok(stored.to_vec())
}

#[cfg(windows)]
mod dpapi {
    #[repr(C)]
    pub struct Blob {
        pub len: u32,
        pub data: *mut u8,
    }
    #[link(name = "crypt32")]
    unsafe extern "system" {
        pub fn CryptProtectData(
            input: *const Blob,
            description: *const u16,
            entropy: *const Blob,
            reserved: *const core::ffi::c_void,
            prompt: *const core::ffi::c_void,
            flags: u32,
            output: *mut Blob,
        ) -> i32;
        pub fn CryptUnprotectData(
            input: *const Blob,
            description: *mut *mut u16,
            entropy: *const Blob,
            reserved: *const core::ffi::c_void,
            prompt: *const core::ffi::c_void,
            flags: u32,
            output: *mut Blob,
        ) -> i32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub fn LocalFree(mem: *mut core::ffi::c_void) -> *mut core::ffi::c_void;
    }
    pub const UI_FORBIDDEN: u32 = 1;
}

#[cfg(windows)]
fn protect(raw: &[u8]) -> Result<Vec<u8>> {
    dpapi_call(raw, true)
}

#[cfg(windows)]
fn unprotect(stored: &[u8]) -> Result<Vec<u8>> {
    dpapi_call(stored, false)
}

#[cfg(windows)]
fn dpapi_call(data: &[u8], encrypt: bool) -> Result<Vec<u8>> {
    use dpapi::*;
    let input = Blob {
        len: data.len() as u32,
        data: data.as_ptr() as *mut u8,
    };
    let mut output = Blob {
        len: 0,
        data: std::ptr::null_mut(),
    };
    let ok = unsafe {
        if encrypt {
            CryptProtectData(
                &input,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                UI_FORBIDDEN,
                &mut output,
            )
        }
    };
    if ok == 0 || output.data.is_null() {
        bail!("Windows data protection failed");
    }
    let out = unsafe { std::slice::from_raw_parts(output.data, output.len as usize).to_vec() };
    unsafe { LocalFree(output.data.cast()) };
    Ok(out)
}
