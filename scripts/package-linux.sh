#!/usr/bin/env bash
# Packages mDm for Linux into dist/: a .deb, and an .AppImage if APPIMAGETOOL
# names the appimagetool program (https://github.com/AppImage/appimagetool).
# The engines are not included; mDm fetches them, verified, at the first start.
set -euo pipefail
cd "$(dirname "$0")/.."

version="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)"
arch="$(dpkg --print-architecture)"
cargo build --release --locked -p mdm-cli -p mdm-app

root="dist/linux/root"
rm -rf dist/linux
mkdir -p "$root/usr/bin" "$root/usr/share/applications" "$root/DEBIAN"

# The program looks for the extension next to itself.
install -Dm755 target/release/mdm-app "$root/usr/lib/mdm/mdm-app"
cp -r extension "$root/usr/lib/mdm/extension"
ln -s ../lib/mdm/mdm-app "$root/usr/bin/mdm-app"
install -Dm755 target/release/mdm "$root/usr/bin/mdm"
for size in 32x32 128x128 128x128@2x; do
    dir="${size/128x128@2x/256x256}"
    install -Dm644 "mdm-app/icons/$size.png" "$root/usr/share/icons/hicolor/$dir/apps/mdm.png"
done
install -Dm644 mdm-app/icons/icon.png "$root/usr/share/icons/hicolor/512x512/apps/mdm.png"
install -Dm644 LICENSE "$root/usr/share/doc/mdm/copyright"
cat > "$root/usr/share/applications/mdm.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=mDm Media Download Manager
Comment=Download files, videos and torrents
Exec=mdm-app
Icon=mdm
Terminal=false
Categories=Network;FileTransfer;
StartupWMClass=mdm
EOF

# "~" sorts before the final release: 0.1.0~alpha.4 < 0.1.0
cat > "$root/DEBIAN/control" <<EOF
Package: mdm
Version: ${version/-/\~}
Architecture: $arch
Maintainer: mDm Project <noreply@github.com>
Installed-Size: $(du -sk "$root/usr" | cut -f1)
Section: net
Priority: optional
Homepage: https://github.com/habitual69/mdm
Depends: libc6, libxkbcommon0, libxkbcommon-x11-0, libx11-6, libx11-xcb1, libxcursor1, libxi6, libvulkan1 | libgl1
Recommends: xdg-desktop-portal, mesa-vulkan-drivers, libnotify-bin
Description: Media download manager
 Downloads files, videos and torrents with aria2, yt-dlp and FFmpeg.
EOF
chmod -R u=rwX,go=rX "$root"
dpkg-deb --root-owner-group --build "$root" "dist/mDm_${version}_${arch}.deb"

if [ -n "${APPIMAGETOOL:-}" ]; then
    app="dist/linux/mDm.AppDir"
    mkdir -p "$app"
    cp -a "$root/usr" "$app/usr"
    cp "$root/usr/share/applications/mdm.desktop" mdm-app/icons/icon.png "$app/"
    mv "$app/icon.png" "$app/mdm.png"
    ln -s usr/lib/mdm/mdm-app "$app/AppRun"
    ARCH="$(uname -m)" "$APPIMAGETOOL" "$app" "dist/mDm_${version}_${arch}.AppImage"
fi
ls -lh dist/*.deb dist/*.AppImage 2>/dev/null || true
