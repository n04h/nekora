#!/bin/sh
set -eu
cd "$(dirname "$0")/.."

if [ ! -x dist/Nekora.app/Contents/MacOS/Nekora ]; then
    echo 'Build the app first with sh scripts/bundle.sh debug or release.' >&2
    exit 1
fi

# XCTest terminates an existing instance with the same bundle identifier.
run_dir=$(mktemp -d "${TMPDIR:-/tmp}/nekora-e2e.XXXXXXXX")
trap 'rm -rf "$run_dir"' EXIT
app="$run_dir/Nekora.app"
ditto dist/Nekora.app "$app"
/usr/libexec/PlistBuddy -c "Set :CFBundleIdentifier jp.n04h.nekora.e2e.${run_dir##*.}" "$app/Contents/Info.plist"
# Keep session files isolated even when XCTest omits the --no-session launch argument.
/usr/libexec/PlistBuddy -c "Add :LSEnvironment:HOME string $run_dir" "$app/Contents/Info.plist"
codesign --force --sign - "$app"
export TEST_RUNNER_NEKORA_APP_PATH="$app"
# /usr/bin/git invokes xcrun, which cannot run inside the Xcode test runner.
TEST_RUNNER_NEKORA_GIT_PATH=$(xcrun --find git)
export TEST_RUNNER_NEKORA_GIT_PATH

xcodebuild test -project e2e/NekoraUITests.xcodeproj -scheme NekoraUITests \
    -destination 'platform=macOS' -parallel-testing-enabled NO "$@"
