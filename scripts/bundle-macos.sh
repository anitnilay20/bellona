#!/bin/sh
# Builds Bellona.app (macOS) in target/<profile>/, with Bellona's icon.
# Run from the bundle, notifications are Bellona's own: a click brings Bellona forward.
#
#   scripts/bundle-macos.sh            # release build
#   scripts/bundle-macos.sh --debug    # debug build
set -eu

root=$(cd "$(dirname "$0")/.." && pwd)
profile=release
flag=--release
if [ "${1:-}" = "--debug" ]; then
  profile=debug
  flag=
fi

cd "$root"
cargo build -p bellona-ui $flag

app="$root/target/$profile/Bellona.app"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$root/target/$profile/bellona-ui" "$app/Contents/MacOS/bellona-ui"

# The icon, at every size macOS asks for.
png="$root/crates/bellona-ui/assets/bellona-icon.png"
set_dir="$work/Bellona.iconset"
mkdir -p "$set_dir"
for size in 16 32 128 256 512; do
  sips -z $size $size "$png" --out "$set_dir/icon_${size}x${size}.png" >/dev/null
  double=$((size * 2))
  sips -z $double $double "$png" --out "$set_dir/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$set_dir" -o "$app/Contents/Resources/Bellona.icns"

version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -1)
cat > "$app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Bellona</string>
  <key>CFBundleDisplayName</key><string>Bellona</string>
  <key>CFBundleIdentifier</key><string>dev.bellona.app</string>
  <key>CFBundleExecutable</key><string>bellona-ui</string>
  <key>CFBundleIconFile</key><string>Bellona</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>${version:-0.1.0}</string>
  <key>CFBundleVersion</key><string>${version:-0.1.0}</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSBluetoothAlwaysUsageDescription</key><string>Bellona's browser uses Bluetooth to sign in with a passkey on your phone.</string>
  <key>NSCameraUsageDescription</key><string>Websites in Bellona's browser can ask to use the camera.</string>
  <key>NSMicrophoneUsageDescription</key><string>Bellona uses the microphone for voice input in chat, and websites in its browser can ask to use it.</string>
  <key>NSSpeechRecognitionUsageDescription</key><string>Bellona turns your voice into text for chat messages.</string>
</dict>
</plist>
EOF

# Ad-hoc signed, so macOS keeps its notification permission between builds.
codesign --force --deep --sign - "$app" >/dev/null 2>&1 || true

echo "$app"
