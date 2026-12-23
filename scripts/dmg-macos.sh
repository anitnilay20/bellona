#!/bin/sh
# Packs Bellona.app into a drag-to-Applications installer:
# target/release/Bellona-<version>.dmg.
#
#   scripts/dmg-macos.sh              # build Bellona.app (release), then pack it
#   scripts/dmg-macos.sh --no-build   # pack the Bellona.app already built
#
# The app is only ad-hoc signed (see bundle-macos.sh), so on other Macs Gatekeeper asks
# before the first launch. A Developer ID signature and notarization remove that.
set -eu

root=$(cd "$(dirname "$0")/.." && pwd)
if [ "${1:-}" != "--no-build" ]; then
  sh "$root/scripts/bundle-macos.sh" >/dev/null
fi

app="$root/target/release/Bellona.app"
if [ ! -d "$app" ]; then
  echo "No $app yet: run scripts/bundle-macos.sh first." >&2
  exit 1
fi

version=$(/usr/libexec/PlistBuddy -c 'Print CFBundleShortVersionString' "$app/Contents/Info.plist")
dmg="$root/target/release/Bellona-$version.dmg"

stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
# ditto keeps the bundle's signature and attributes intact.
ditto "$app" "$stage/Bellona.app"
ln -s /Applications "$stage/Applications"

hdiutil create -volname "Bellona $version" -srcfolder "$stage" -fs HFS+ \
  -format UDZO -ov "$dmg" >/dev/null
echo "$dmg"
