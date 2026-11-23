#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
profile="${1:-release}"
updater="${2:-}"
case "$profile" in
  release) set -- --release ;;
  debug) set -- ;;
  *) echo 'Usage: scripts/bundle.sh [release|debug] [--sparkle]' >&2; exit 2 ;;
esac
sh scripts/rust-licenses.sh --check
app="dist/Nekora.app"
case "$updater" in
  --sparkle)
    : "${SPARKLE_PUBLIC_ED_KEY:?Set the Sparkle public key for this build}"
    sh scripts/prepare-sparkle.sh
    set -- "$@" --features sparkle
    app="dist/sparkle/Nekora.app" ;;
  "") ;;
  *) echo "Unknown bundle option: $updater" >&2; exit 2 ;;
esac
cargo build --locked "$@"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "target/$profile/nekora" "$app/Contents/MacOS/Nekora"
cp packaging/Info.plist "$app/Contents/Info.plist"
python3 scripts/release_macos.py metadata --app "$app"
cp packaging/Nekora.icns "$app/Contents/Resources/Nekora.icns"
cp LICENSE THIRD_PARTY_NOTICES.md "$app/Contents/Resources/"
cp -R licenses "$app/Contents/Resources/"
if [ "$app" = "dist/sparkle/Nekora.app" ]; then
    mkdir -p "$app/Contents/Frameworks"
    ditto dist/sparkle-sdk/Sparkle.framework "$app/Contents/Frameworks/Sparkle.framework"
    cp dist/sparkle-sdk/LICENSE "$app/Contents/Resources/licenses/Sparkle.txt"
    python3 scripts/release_macos.py configure-updater --app "$app"
fi
# Development bundles are ad-hoc signed. Distribution needs a Developer ID and notarization.
codesign --force --sign - "$app"
printf 'Created %s/%s\n' "$PWD" "$app"
