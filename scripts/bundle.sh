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
set -- --app "$app" --binary "target/$profile/nekora"
if [ "$updater" = "--sparkle" ]; then set -- "$@" --sparkle-sdk dist/sparkle-sdk; fi
python3 scripts/release_macos.py assemble "$@"
# Development bundles are ad-hoc signed. Distribution needs a Developer ID and notarization.
codesign --force --sign - "$app"
printf 'Created %s/%s\n' "$PWD" "$app"
