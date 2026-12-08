#[cfg(windows)]
mod win32;

#[cfg(windows)]
pub use win32::{activate_existing_instance, run};

#[cfg(not(windows))]
pub fn run(_: rustsync_net::Node, _: bool, _: bool) -> Result<(), String> {
    Err(
        "Open RustSync.app to use the desktop interface, or run rustsync --help for the CLI."
            .into(),
    )
}
