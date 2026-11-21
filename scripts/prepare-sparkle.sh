#!/bin/sh
# The official binary distribution contains both the framework and its matching signing tools.
set -eu
cd "$(dirname "$0")/.."
sdk=dist/sparkle-sdk
version=2.10.1
sha=1a856d2a9edb8e628de88121d7be04cf0e2167f8641650b78fca00b14244cf27
mkdir -p "$sdk"
archive="$sdk/Sparkle-$version.tar.xz"
if [ ! -f "$archive" ]; then
    download=$(mktemp "$sdk/download.XXXXXX")
    trap 'rm -f "$download"' EXIT
    curl --fail --location --retry 3 --silent --show-error \
        "https://github.com/sparkle-project/Sparkle/releases/download/$version/Sparkle-$version.tar.xz" -o "$download"
    echo "$sha  $download" | shasum -a 256 -c -
    mv "$download" "$archive"
fi
echo "$sha  $archive" | shasum -a 256 -c -
tar -xJf "$archive" -C "$sdk" Sparkle.framework bin LICENSE
