#!/usr/bin/env bash
# Launch smoke test for a packaged Linux build: start it under Xvfb with a throwaway data
# folder, wait for the main window, screenshot it, and check that it is still running and
# then quits cleanly (PROWORSHIP_SMOKE_QUIT_AFTER_SECS). Fails if the app exits early,
# never shows a window, renders a blank screen, or exits with an error.
#
# Usage: launch-smoke-linux.sh <path/to/canticle> <output dir> <screenshot name>
set -uo pipefail

bin=$1
out=$2
name=$3
quit_after=${SMOKE_QUIT_AFTER_SECS:-45}
mkdir -p "$out"
out=$(cd "$out" && pwd)

tmp=$(mktemp -d)
export HOME="$tmp/home" XDG_DATA_HOME="$tmp/data" XDG_CONFIG_HOME="$tmp/config" XDG_CACHE_HOME="$tmp/cache"
mkdir -p "$HOME" "$XDG_DATA_HOME" "$XDG_CONFIG_HOME" "$XDG_CACHE_HOME"
unset WAYLAND_DISPLAY

collect() {
  # The crash log folder is `Logs` inside the data folder (crates/canticle-app/src/crash_log.rs).
  if [ -d "$XDG_DATA_HOME/ProWorship/Logs" ]; then
    cp -R "$XDG_DATA_HOME/ProWorship/Logs" "$out/crash-logs"
  fi
}

fail() {
  echo "::error::launch smoke test: $*"
  [ -n "${app:-}" ] && kill "$app" 2>/dev/null
  collect
  echo "--- app output ---"; cat "$out/app.log" 2>/dev/null
  exit 1
}

export DISPLAY=:99
Xvfb "$DISPLAY" -screen 0 1920x1080x24 -nolisten tcp >"$out/xvfb.log" 2>&1 &
xvfb=$!
trap 'kill "$xvfb" 2>/dev/null' EXIT
for _ in $(seq 50); do xdpyinfo >/dev/null 2>&1 && break; sleep 0.2; done
xdpyinfo >/dev/null 2>&1 || fail "Xvfb did not start"

PROWORSHIP_SMOKE_QUIT_AFTER_SECS=$quit_after "$bin" >"$out/app.log" 2>&1 &
app=$!
started=$SECONDS

window=""
while [ $((SECONDS - started)) -lt 60 ]; do
  kill -0 "$app" 2>/dev/null || { wait "$app"; fail "the app exited (status $?) before its window appeared"; }
  window=$(xdotool search --onlyvisible --name '^Canticle$' 2>/dev/null | head -1)
  [ -n "$window" ] && break
  sleep 1
done
[ -n "$window" ] || fail "no Canticle window after 60 s"
echo "window $window up after $((SECONDS - started)) s"

# Let the first frames render (bundled songs load in the background).
sleep 10
kill -0 "$app" 2>/dev/null || { wait "$app"; fail "the app exited (status $?) before the screenshot"; }
import -window root "$out/$name.png" || fail "screenshot failed"
kill -0 "$app" 2>/dev/null || { wait "$app"; fail "the app exited (status $?) while taking the screenshot"; }
colors=$(identify -format '%k' "$out/$name.png")
echo "screenshot $out/$name.png: $colors colours"
[ "$colors" -ge 16 ] || fail "the screenshot is blank ($colors colours)"

# PROWORSHIP_SMOKE_QUIT_AFTER_SECS closes the window; wait for a clean exit.
for _ in $(seq $((quit_after + 60))); do
  kill -0 "$app" 2>/dev/null || break
  sleep 1
done
kill -0 "$app" 2>/dev/null && fail "the app did not quit $quit_after s after launch"
wait "$app"
status=$?
collect
[ "$status" -eq 0 ] || fail "the app exited with status $status"
echo "launch smoke test passed (quit cleanly after $((SECONDS - started)) s)"
