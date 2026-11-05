#!/bin/sh
# Fails when a commit in BASE..HEAD has no DCO sign-off from its author.
#   scripts/dco-check.sh origin/main HEAD
set -eu

base="$1"
head="$2"
fail=0
for c in $(git rev-list --no-merges "$base..$head"); do
  author=$(git show -s --format='%an <%ae>' "$c")
  if ! git show -s --format=%B "$c" | grep -Fqi "Signed-off-by: $author"; then
    echo "::error::$(git show -s --format='%h %s' "$c") has no sign-off by $author. Use git commit -s."
    fail=1
  fi
done
exit "$fail"
