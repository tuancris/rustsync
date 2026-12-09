# Changelog

## 0.1.6

- Reopening the running Windows app from its shortcut redraws the window immediately.
- Accepted shares go inside a named subfolder of the selected destination. Existing unrelated files stay outside the share. Existing sync locations are kept as configured.
- Android explains missing folder markers, blocks imports into unavailable folders and allows marker repair after verifying the indexed paths are still present.

## 0.1.5

- Fixed Windows installer packaging so one-click updates can reopen RustSync.
- Windows and macOS CI runners now wait for each other to finish building before testing sync.

## 0.1.4

- **One-click updates on Windows.** "Update now" in Settings downloads the new release, verifies GitHub's SHA-256 checksum, installs it silently and reopens RustSync. Earlier versions only opened the release page.

## 0.1.3

- **Android: fixed the app closing right after launch.** The TLS certificate verifier used for relay connections was never initialized and its Java component was missing from the APK. Rust errors are now reported in the app instead of closing it.
- Redesigned the Android app: dark theme, bottom navigation with icons, folder cards with status, progress and quick actions, a large pairing code, empty states and a device rename option.
- Polished the Windows interface: clearer folder actions, status colors, hover and selection states, and flicker-free resizing.
- CI now installs the APK on an Android emulator and fails the release if the app crashes.

## 0.1.2

- Fixed corrupted Windows rendering when maximizing, resizing or switching views.
- Reorganized Windows Settings into separate sections for language, updates and device details.
- Adjusted Windows dashboard widths and made list panels fit their contents.

## 0.1.1

- Redesigned the native Windows app with a dark sidebar, folder overview cards, readable lists and clear empty states.
- Clarified pairing and folder-sharing actions, with keyboard focus and Windows display scaling support.

## 0.1.0

First preview release of RustSync.

- Two-way file synchronization across paired devices over encrypted iroh connections.
- Native Windows and macOS desktop interfaces and an Android test build for ARM64 phones.
- Resumable transfers, version-vector conflict copies, a 30-day restore bin and a review step for large batches of incoming deletions.
- English and Vietnamese interface options.
