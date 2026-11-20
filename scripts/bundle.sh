#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
profile="${1:-release}"
case "$profile" in
  release) cargo build --release --locked ;;
  debug) cargo build --locked ;;
  *) echo 'Usage: scripts/bundle.sh [release|debug]' >&2; exit 2 ;;
esac
app="dist/Nekora.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "target/$profile/nekora" "$app/Contents/MacOS/Nekora"
cp packaging/Info.plist "$app/Contents/Info.plist"
python3 scripts/release_macos.py metadata --app "$app"
cp packaging/Nekora.icns "$app/Contents/Resources/Nekora.icns"
cp LICENSE THIRD_PARTY_NOTICES.md "$app/Contents/Resources/"
cp -R licenses "$app/Contents/Resources/"
# Development bundles are ad-hoc signed. Distribution needs a Developer ID and notarization.
codesign --force --sign - "$app"
printf 'Created %s/dist/Nekora.app\n' "$PWD"
