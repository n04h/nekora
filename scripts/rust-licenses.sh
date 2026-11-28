#!/bin/sh
set -eu
cd "$(dirname "$0")/.."

report=licenses/Rust-dependencies.html
supplement=licenses/Rust-supplemental-notices.txt
version=0.9.3
inputs=$(shasum -a 256 Cargo.toml Cargo.lock about.toml scripts/rust-licenses.hbs scripts/rust-licenses.sh "$supplement")
digest=$(printf '%s\n' "$inputs" | shasum -a 256 | cut -d ' ' -f 1)
header="<!-- Rust license inputs SHA-256: $digest -->"

case "$#:${1:-}" in
  1:--check)
    if [ -s "$report" ] && [ "$(head -n 1 "$report")" = "$header" ]; then
      exit 0
    fi
    echo 'Rust license report is missing or out of date. Run sh scripts/rust-licenses.sh to regenerate it.' >&2
    exit 1
    ;;
  0:) ;;
  *) echo 'Usage: sh scripts/rust-licenses.sh [--check]' >&2; exit 2 ;;
esac

if [ "$(cargo about --version 2>/dev/null)" != "cargo-about $version" ]; then
  echo "Install cargo-about $version with cargo install --locked cargo-about --version $version --features cli." >&2
  exit 1
fi

temporary=$(mktemp "${report}.XXXXXX")
trap 'rm -f "$temporary"' EXIT
printf '%s\n' "$header" > "$temporary"
cargo about generate --frozen --fail --features sparkle scripts/rust-licenses.hbs >> "$temporary"
awk -F '"' '
  FILENAME == ARGV[1] {
    if ($0 ~ /^Crate /) {
      split($0, fields, " ")
      covered[fields[2]] = 1
    }
    next
  }
  /<li data-supplement="/ && !($2 in covered) {
    print "Add an upstream license or attribution to the supplemental notices for " $2 > "/dev/stderr"
    missing = 1
  }
  END { exit missing }
' "$supplement" "$temporary"
chmod 644 "$temporary"
mv "$temporary" "$report"
