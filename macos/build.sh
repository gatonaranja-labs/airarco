#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
version=$(awk -F'"' '/^version = /{print $2;exit}' Cargo.toml)
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
app="$work/AirArco.app/Contents"
mkdir -p "$app/MacOS" "$app/Resources" "$work/AirArco.iconset" dist
cp assets/icons/tray/dark-panel-48.png "$app/Resources/Tray.png"
for n in 16 32 128 256 512; do
  double=$((n * 2))
  cp "assets/icons/hicolor/${n}x${n}/apps/airarco.png" "$work/AirArco.iconset/icon_${n}x${n}.png"
  cp "assets/icons/hicolor/${double}x${double}/apps/airarco.png" "$work/AirArco.iconset/icon_${n}x${n}@2x.png"
done
iconutil -c icns "$work/AirArco.iconset" -o "$app/Resources/AirArco.icns"
sed "s/@VERSION@/$version/g" macos/Info.plist > "$app/Info.plist"
plutil -lint "$app/Info.plist"
for arch in arm64 x86_64; do
  xcrun swiftc -O -swift-version 5 -parse-as-library -target "$arch-apple-macos13.0" macos/AirArco.swift -o "$work/$arch"
done
lipo -create "$work/arm64" "$work/x86_64" -output "$app/MacOS/AirArco"
lipo "$app/MacOS/AirArco" -verify_arch x86_64 arm64
codesign --force --sign - "$work/AirArco.app"
codesign --verify --strict "$work/AirArco.app"
"$app/MacOS/AirArco" --self-test
ditto -c -k --keepParent "$work/AirArco.app" dist/airarco-macos-universal.zip
(cd dist && shasum -a 256 airarco-macos-universal.zip > SHA256SUMS-macos)
