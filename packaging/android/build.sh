#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
: "${ANDROID_HOME:?Set ANDROID_HOME to the Android SDK}"
: "${ANDROID_NDK_HOME:?Set ANDROID_NDK_HOME to NDK 27.2.12479018}"
# The Gradle dependency on the TLS verifier's Java component must match Cargo.lock,
# otherwise HTTPS calls from Rust crash at runtime.
lock=$(grep -A1 'name = "rustls-platform-verifier-android"' Cargo.lock | sed -n 's/version = "\(.*\)"/\1/p')
grep -q "org.rustls:rustls-platform-verifier:$lock'" android/app/build.gradle \
  || { echo "android/app/build.gradle must use rustls-platform-verifier:$lock" >&2; exit 1; }
# ABIS="arm64-v8a x86_64" adds the emulator ABI for CI smoke tests.
export ABIS="${ABIS:-arm64-v8a}"
rm -rf android/app/src/main/jniLibs
for abi in $ABIS; do
  case $abi in
    arm64-v8a) triple=aarch64-linux-android ;;
    x86_64) triple=x86_64-linux-android ;;
    *) echo "unsupported ABI $abi" >&2; exit 1 ;;
  esac
  var="CARGO_TARGET_$(echo "$triple" | tr 'a-z-' 'A-Z_')_RUSTFLAGS"
  export "$var=-C link-arg=-Wl,-z,max-page-size=16384"
  # The android profile unwinds so panics become error messages, not crashes.
  cargo ndk -t "$abi" -P 26 build --locked -p rustsync-android --profile android
  mkdir -p "android/app/src/main/jniLibs/$abi"
  cp "${CARGO_TARGET_DIR:-target}/$triple/android/librustsync_android.so" "android/app/src/main/jniLibs/$abi/"
done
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
