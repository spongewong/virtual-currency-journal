#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
export MACOSX_DEPLOYMENT_TARGET=11.0
rustup target add aarch64-apple-darwin x86_64-apple-darwin
cargo build --locked --release --bins --target aarch64-apple-darwin
cargo build --locked --release --bins --target x86_64-apple-darwin
target="${CARGO_TARGET_DIR:-$PWD/target}"
stage="$(mktemp -d)"
scripts="$(mktemp -d)"
plist="$(mktemp -t virtual-diary-components).plist"
trap 'rm -rf "$stage" "$scripts" "$plist"' EXIT
app="$stage/虚拟日记.app/Contents"
mkdir -p "$app/MacOS" "$app/Resources" dist
lipo -create "$target/aarch64-apple-darwin/release/virtual-diary" \
    "$target/x86_64-apple-darwin/release/virtual-diary" -output "$app/MacOS/virtual-diary"
lipo -create "$target/aarch64-apple-darwin/release/virtual-diary-sentinel" \
    "$target/x86_64-apple-darwin/release/virtual-diary-sentinel" -output "$app/MacOS/virtual-diary-sentinel"
chmod +x "$app/MacOS/virtual-diary" "$app/MacOS/virtual-diary-sentinel"
codesign --force --sign - "$app/MacOS/virtual-diary-sentinel"
for arch in arm64 x86_64; do
    xcrun swiftc -O -target "$arch-apple-macos11.0" packaging/purchase_ocr.swift \
        -o "$target/purchase-ocr-$arch"
done
lipo -create "$target/purchase-ocr-arm64" "$target/purchase-ocr-x86_64" \
    -output "$app/MacOS/purchase-ocr"
codesign --force --sign - "$app/MacOS/purchase-ocr"
cp assets/app-icon.icns assets/OFL.txt "$app/Resources/"
VERSION="$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -n 1)"
cat > "$app/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleExecutable</key><string>virtual-diary</string>
  <key>CFBundleIdentifier</key><string>local.btc.desktop.quote</string>
  <key>CFBundleName</key><string>虚拟日记</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleIconFile</key><string>app-icon.icns</string>
  <key>CFBundleShortVersionString</key><string>${VERSION}</string>
  <key>CFBundleVersion</key><string>${VERSION}</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSDesktopFolderUsageDescription</key><string>虚拟日记需要访问桌面文件夹以导入您选择的成交截图。</string>
  <key>NSDocumentsFolderUsageDescription</key><string>虚拟日记需要访问文稿文件夹以导入您选择的成交截图。</string>
  <key>NSDownloadsFolderUsageDescription</key><string>虚拟日记需要访问下载文件夹以导入您选择的成交截图。</string>
  <key>NSScreenCaptureUsageDescription</key><string>虚拟日记需要截取您框选的屏幕区域以识别现货成交截图。</string>
</dict></plist>
PLIST
codesign --force --sign - "$stage/虚拟日记.app"
cat > "$scripts/postinstall" <<'POSTINSTALL'
#!/bin/bash
set -euo pipefail
BIN_TARGET="/Applications/虚拟日记.app/Contents/MacOS/virtual-diary-sentinel"
if [ -x "$BIN_TARGET" ]; then
    mkdir -p /usr/local/bin 2>/dev/null || true
    if [ -d /usr/local/bin ]; then
        ln -sfn "$BIN_TARGET" /usr/local/bin/virtual-diary-sentinel 2>/dev/null || true
    fi
fi
exit 0
POSTINSTALL
chmod +x "$scripts/postinstall"
pkgbuild --analyze --root "$stage" "$plist"
/usr/libexec/PlistBuddy -c "Set :0:BundleIsRelocatable false" "$plist"
pkgbuild --root "$stage" --scripts "$scripts" --component-plist "$plist" --identifier local.btc.desktop.quote --version "$VERSION" \
    --install-location /Applications "dist/虚拟日记-macOS-安装包.pkg"
