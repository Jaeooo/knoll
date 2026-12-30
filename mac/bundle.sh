#!/bin/sh
# Builds target/Knoll.app for Apple silicon and Intel. Run it on a Mac: sh mac/bundle.sh
set -eu
cd "$(dirname "$0")/.."
export MACOSX_DEPLOYMENT_TARGET=14.5
rustup target add aarch64-apple-darwin x86_64-apple-darwin
cargo build --locked --release --target aarch64-apple-darwin --target x86_64-apple-darwin
app=target/Knoll.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
lipo -create -output "$app/Contents/MacOS/knoll" target/aarch64-apple-darwin/release/knoll target/x86_64-apple-darwin/release/knoll
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
sed "s/VERSION/$version/" mac/Info.plist > "$app/Contents/Info.plist"
cp assets/icon.icns "$app/Contents/Resources/icon.icns"
plutil -lint "$app/Contents/Info.plist"
# Ad-hoc signature: enough to run on Apple silicon, but Gatekeeper still warns about a downloaded copy.
codesign --force --sign - "$app"
codesign --verify --strict "$app"
