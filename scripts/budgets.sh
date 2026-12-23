#!/bin/sh
# Measures the git client's budgets (docs/plan/06-git-client.md) on a made-up
# repo of 100,000 commits and 10,000 files, in a temp folder that is removed
# afterwards. Takes a minute; run it with nothing else busy.
set -eu
cd "$(dirname "$0")/.."
exec cargo test --release -p braidd --test budgets -- --ignored --nocapture
