#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
: "${ANDROID_HOME:?Set ANDROID_HOME to the Android SDK}"
: "${ANDROID_NDK_HOME:?Set ANDROID_NDK_HOME to NDK 27.2.12479018}"
# The JNI library statically links the Rust transport. Cargo also emits
# standalone iroh cdylibs, which are unnecessary in the APK.
export CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS="-C link-arg=-Wl,-z,max-page-size=16384"
cargo ndk -t arm64-v8a -P 26 build --locked -p rustsync-android --release
mkdir -p android/app/src/main/jniLibs/arm64-v8a
cp "${CARGO_TARGET_DIR:-target}/aarch64-linux-android/release/librustsync_android.so" android/app/src/main/jniLibs/arm64-v8a/
gradle -p android :app:assembleRelease --console=plain
mkdir -p dist
tools="$ANDROID_HOME/build-tools/35.0.0"
"$tools/zipalign" -P 16 -f 4 android/app/build/outputs/apk/release/app-release-unsigned.apk dist/aligned.apk
if [[ -v RUSTSYNC_KEYSTORE ]]; then
  "$tools/apksigner" sign --ks "$RUSTSYNC_KEYSTORE" --ks-key-alias rustsync --ks-pass env:RUSTSYNC_KEY_PASSWORD \
    --out dist/rustsync-android-arm64.apk dist/aligned.apk
  "$tools/apksigner" verify --verbose --print-certs dist/rustsync-android-arm64.apk
else
  mv dist/aligned.apk dist/rustsync-android-arm64-unsigned.apk
fi
if [[ -f dist/aligned.apk ]]; then rm dist/aligned.apk; fi