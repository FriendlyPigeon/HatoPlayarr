#!/usr/bin/env bash
# Start the AppImage the way someone who just downloaded it does, on a screen that isn't
# there, and check that it's still running with a window a little later.
#   start-linux.sh FILE
set -euo pipefail
file=$(realpath "$1")
mkdir -p started
chmod +x "$file"
export HOME=$PWD/started/home
mkdir -p "$HOME"
unset WAYLAND_DISPLAY XDG_CONFIG_HOME XDG_CACHE_HOME XDG_DATA_HOME XDG_RUNTIME_DIR

export DISPLAY=:99
Xvfb "$DISPLAY" -screen 0 1280x800x24 &
trap 'kill $(jobs -p) 2>/dev/null || true; rm -rf "$HOME"' EXIT
sleep 2

"$file" > started/log.txt 2>&1 &
app=$!
for _ in $(seq 30); do
  sleep 1
  kill -0 "$app" 2>/dev/null || { cat started/log.txt; echo "It stopped right away." >&2; exit 1; }
  window=$(xwininfo -root -tree | grep -i hatoplayarr || true)
  [ -n "$window" ] && break
done
[ -n "$window" ] || { cat started/log.txt; echo "It didn't open a window." >&2; exit 1; }
sleep 5
import -window root started/linux.png
cat started/log.txt
kill -0 "$app" || { echo "It stopped after opening its window." >&2; exit 1; }
echo "It runs:$window"
