#!/bin/sh
# Starts the braid and braidd in a folder on a made-up repo, with their own
# home, and checks the daemon serves the app. Port 7471 must be free.
#   scripts/smoke.sh <folder with braid and braidd>
set -eu
bin=$(cd "$1" && pwd)
tmp=$(mktemp -d)
export BRAID_HOME="$tmp/home"
pid=
cleanup() {
  [ -z "$pid" ] || kill "$pid" 2>/dev/null || true
  rm -rf "$tmp"
}
trap cleanup EXIT

mkdir -p "$tmp/code/demo"
cd "$tmp/code/demo"
git init -q
echo one > a.txt
git add a.txt
git -c user.name=smoke -c user.email=smoke@example.com commit -qm one
cd ..

"$bin/braid" --version
"$bin/braid" init .
"$bin/braidd" --port 7471 > "$tmp/braidd.log" 2>&1 &
pid=$!
i=0
until curl -sf http://127.0.0.1:7471/v1/health > /dev/null; do
  i=$((i + 1))
  if [ "$i" -gt 60 ] || ! kill -0 "$pid" 2>/dev/null; then
    cat "$tmp/braidd.log" >&2
    exit 1
  fi
  sleep 0.5
done
curl -sf http://127.0.0.1:7471/app/ | grep -qi '<!doctype html'
"$bin/braid" status | grep -q demo
"$bin/braid" stop
echo "smoke: ok"
