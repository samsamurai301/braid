#!/bin/sh
# Prints CHANGELOG.md's section for a version, without its heading.
#   scripts/release-notes.sh 0.2.0
set -eu
cd "$(dirname "$0")/.."
notes=$(awk -v v="$1" '
  /^## / { on = (index($0, "## " v " ") == 1 || $0 == "## " v); next }
  on { print }
' CHANGELOG.md)
if [ -z "$notes" ]; then
  echo "CHANGELOG.md has no section for $1." >&2
  exit 1
fi
printf '%s\n' "$notes"
