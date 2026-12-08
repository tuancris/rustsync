#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
mkdir -p dist
build="$(mktemp -d)"
trap 'rm -rf "$build"' EXIT
app="$build/RustSync.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Frameworks" "$app/Contents/Resources"
cp packaging/macos/Info.plist "$app/Contents/Info.plist"
cp packaging/rustsync.icns "$app/Contents/Resources/"
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n1)
plutil -replace CFBundleShortVersionString -string "$version" "$app/Contents/Info.plist"
export MACOSX_DEPLOYMENT_TARGET=12.0
for arch in arm64 x86_64; do
  rustarch="$arch"
  [[ "$arch" != arm64 ]] || rustarch=aarch64
  target="$rustarch-apple-darwin"
  rustup target add "$target"
  cargo build --locked --release -p rustsync --bin rustsync --lib --target "$target"
  xcrun swiftc -swift-version 5 -O -parse-as-library -target "$arch-apple-macosx12.0" \
    -import-objc-header packaging/macos/bridge.h -framework AppKit \
    -L "target/$target/release" -lrustsync_bridge \
    -Xlinker -rpath -Xlinker @executable_path/../Frameworks \
    packaging/macos/RustSync.swift -o "$build/RustSync-$arch"
done
for name in lib rustsync; do
  input="rustsync"
  dest="$app/Contents/MacOS/rustsync-cli"
  if [[ "$name" == lib ]]; then input="librustsync_bridge.dylib"; dest="$app/Contents/Frameworks/$input"; fi
  xcrun lipo -create "target/aarch64-apple-darwin/release/$input" "target/x86_64-apple-darwin/release/$input" -output "$dest"
done
xcrun lipo -create "$build/RustSync-arm64" "$build/RustSync-x86_64" -output "$app/Contents/MacOS/RustSync"
install_name_tool -id @rpath/librustsync_bridge.dylib "$app/Contents/Frameworks/librustsync_bridge.dylib"
codesign --force --sign - "$app/Contents/Frameworks/librustsync_bridge.dylib"
codesign --force --sign - "$app/Contents/MacOS/rustsync-cli"
codesign --force --sign - "$app"
codesign --verify --deep --strict "$app"
RUSTSYNC_HOME="$build/smoke-data" "$app/Contents/MacOS/RustSync" --smoke
ln -s /Applications "$build/Applications"
staging="$build/image"
mkdir "$staging"
mv "$app" "$build/Applications" "$staging/"
hdiutil create -ov -format UDZO -volname RustSync -srcfolder "$staging" dist/rustsync-macos-universal.dmg
hdiutil verify dist/rustsync-macos-universal.dmg