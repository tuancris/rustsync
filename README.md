<p align="center"><img src="packaging/rustsync.png" width="96" height="96" alt="RustSync icon"></p>

<h1 align="center">RustSync</h1>
<p align="center">Two-way folder sync between your devices, without cloud storage.</p>

<p align="center">
  <a href="https://github.com/tuancris/rustsync/releases">Downloads</a> ·
  <a href="https://github.com/tuancris/rustsync/actions">Builds and tests</a> ·
  <a href="README.vi.md">Tiếng Việt</a>
</p>

RustSync keeps a folder in sync between Windows and macOS. The Android preview can join the same shares, import files from Android’s file picker and export copies back to the phone. There is no account to create and no storage server to operate.

![RustSync’s Windows dashboard showing three sample sync folders](docs/screenshots/windows-folders.png)

<details>
<summary>Windows Settings preview</summary>

![Language, updates and device information in RustSync Settings](docs/screenshots/windows-settings.png)

</details>

## Install

| Platform | Download from [GitHub Releases](https://github.com/tuancris/rustsync/releases) | Requirements |
| --- | --- | --- |
| Windows | `rustsync-windows-x64-setup.exe` or portable `rustsync-windows-x64.exe` | Windows 10 or later, x64 |
| macOS | `rustsync-macos-universal.dmg` | macOS 12 or later, Apple silicon or Intel |
| Android | `rustsync-android-arm64.apk` | Android 8 or later, ARM64 |

The first desktop packages are unsigned by a commercial certificate or Apple Developer ID. Windows and macOS may ask for approval the first time you open them. The Android APK is signed with the release key. Compare each download with `SHA256SUMS.txt` from its release.

## Sync your first folder

1. Open RustSync on two devices. In **Devices**, choose **Generate code** on the first device. Enter that invitation on the second device. Share the invitation privately. It grants pairing access and expires in ten minutes.
2. On the first device, open **Folders**, choose **Add folder**, and select a local test folder. Select it and choose **Share** or **Share / Accept**, then pick the paired device.
3. On the second device, accept the incoming share. On desktop, pick the parent directory. If the shared folder is named `test`, its files appear in a `test` subfolder there. If that name is already in use, RustSync picks a free name such as `test (2)`. On Android, RustSync creates the folder inside its own app storage. Keep the Android app open during sync.
4. Add a small file on each device and check that both appear on both sides. Open **Activity** to see transfers and **Restore** to recover versions removed or replaced by incoming sync activity.

Start with a test folder for the preview and keep an independent backup of files that matter. Closing the desktop window leaves RustSync in the tray or menu bar. Use **Quit** there to stop sync. Desktop updates are surfaced in **Settings** and downloaded from GitHub Releases.

### Android preview

Folders on Android live in RustSync’s app storage. **Import file** adds a local file to a share, and **Export a file** saves an accessible copy via the system picker. Uninstalling clears RustSync’s local Android copies and device identity, so export anything you need to keep. The preview syncs while the app is open.

## How it works

- **Transport.** iroh discovers peers on the local network using multicast discovery and attempts a direct QUIC connection. Across networks it may use iroh’s public discovery and relay infrastructure. Relays forward encrypted traffic and can observe connection metadata. File contents stay on your devices when idle. Set `RUSTSYNC_LAN_ONLY=1` before launching the desktop app to disable discovery and relays outside the LAN. Desktop update checks still use GitHub.
- **Identity and pairing.** Devices have Ed25519 identities and authorize only paired keys. A single-use 128-bit invitation authenticates the initial pairing. Windows protects the identity with DPAPI, macOS uses Keychain and Android keeps it in the app sandbox. TLS protects the transfer, while synced files remain readable by apps with local filesystem access.
- **Data integrity.** FastCDC divides files into content-defined blocks, BLAKE3 verifies incoming blocks and completed files, and verified data is staged on the destination volume before being moved into place. Verified partial downloads can be reused after interruptions.
- **Conflict handling.** Version vectors track which edits a device has seen. Concurrent file edits are preserved as conflict copies. Incoming deletions and replacements go to the local restore bin for up to 30 days. A review step pauses large incoming deletion batches. Sync pauses when the folder marker is missing.
- **Resource use.** The Rust engine uses filesystem notifications, periodic reconciliation, a redb disk index and bounded transfer batches. The desktop interfaces use Win32 and AppKit. Android uses native views and JNI. Large initial scans and active transfers use more memory than an idle peer.

## Build and test

Install stable Rust. Windows also needs the MSVC C++ build tools and the Windows SDK. macOS requires Xcode command-line tools. The Android build uses the Android SDK, NDK 27.2.12479018, JDK 17, Gradle 8.11.1 and cargo-ndk 4.1.2.

```sh
cargo test --locked --workspace
cargo run --locked -p rustsync-net --example lan_smoke
cargo build --locked --release -p rustsync --bin rustsync
bash packaging/macos/build-dmg.sh
bash packaging/android/build.sh
```

Run the platform packaging script on the corresponding build host. The macOS script produces a universal DMG. The Android script outputs an unsigned build unless `RUSTSYNC_KEYSTORE` and `RUSTSYNC_KEY_PASSWORD` are configured. Windows installer sources are in `packaging/windows`. GitHub Actions checks the core on both desktop OSes and runs a two-runner iroh test that verifies byte-for-byte transfer and sync deletion in both directions before publishing a release.

`rustsync help` lists CLI commands. On Windows, run `rustsync.exe help` from a terminal. On macOS the CLI is bundled as `RustSync.app/Contents/MacOS/rustsync-cli`. Quit the desktop app first if the CLI will use the same index. Set `RUSTSYNC_HOME` for an isolated test profile.

## License

MIT. See [LICENSE](LICENSE).
