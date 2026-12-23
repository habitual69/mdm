#!/usr/bin/env bash
# Packages mDm for macOS into dist/: a disk image with the app in it.
# The app is signed ad hoc only: the first start needs right-click > Open.
set -euo pipefail
cd "$(dirname "$0")/.."

version="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)"
export MACOSX_DEPLOYMENT_TARGET=11.0
cargo build --release --locked -p mdm-cli -p mdm-app

stage="dist/macos"
app="$stage/image/mDm Media Download Manager.app"
rm -rf "$stage"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$stage/mdm.iconset"
cp target/release/mdm-app "$app/Contents/MacOS/"
cp -R extension "$app/Contents/Resources/extension"

for size in 16 32 128 256; do
    sips -z $size $size mdm-app/icons/icon.png --out "$stage/mdm.iconset/icon_${size}x${size}.png" >/dev/null
    sips -z $((size * 2)) $((size * 2)) mdm-app/icons/icon.png --out "$stage/mdm.iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$stage/mdm.iconset" -o "$app/Contents/Resources/mdm.icns"

cat > "$app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>mDm</string>
    <key>CFBundleDisplayName</key><string>mDm Media Download Manager</string>
    <key>CFBundleIdentifier</key><string>dev.mdm.app</string>
    <key>CFBundleExecutable</key><string>mdm-app</string>
    <key>CFBundleIconFile</key><string>mdm</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>${version%%-*}</string>
    <key>CFBundleVersion</key><string>${version%%-*}</string>
    <key>LSMinimumSystemVersion</key><string>11.0</string>
    <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
EOF
plutil -lint "$app/Contents/Info.plist"
codesign --force --deep --sign - "$app"

ln -s /Applications "$stage/image/Applications"
hdiutil create -volname "mDm" -srcfolder "$stage/image" -ov -format UDZO "dist/mDm_${version}_$(uname -m).dmg"
