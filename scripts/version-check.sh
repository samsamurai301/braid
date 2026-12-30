#!/bin/sh
# Fails unless every version field in the repo is the one given.
#   scripts/version-check.sh 0.2.0
set -eu
cd "$(dirname "$0")/.."
fail=0
check() {
  if [ "$2" != "$3" ]; then
    echo "$1 says $2, not $3." >&2
    fail=1
  fi
}
check Cargo.toml "$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)" "$1"
check desktop/src-tauri/Cargo.toml "$(sed -n 's/^version = "\(.*\)"/\1/p' desktop/src-tauri/Cargo.toml | head -1)" "$1"
for f in ui/package.json desktop/package.json desktop/src-tauri/tauri.conf.json; do
  check "$f" "$(sed -n 's/^  "version": "\(.*\)",$/\1/p' "$f" | head -1)" "$1"
done
exit "$fail"
