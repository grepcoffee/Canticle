#!/usr/bin/env bash
# End-to-end check of the separate audience output process (docs/OUTPUT_PROCESS.md)
# against the real app on a throwaway sample library. Opens real windows.
# Needs a logged-in, awake display (a locked screen draws no frames).
#
#   0. quits the app normally; the host must exit with it
#   1. blocks the app's UI thread for 3 s; the host must keep drawing the audience
#      and stage windows
#   2. kills the host; control must start another that draws both
#   3. starts and quits a second copy, then kills control; the host must stay up
#      and keep drawing both
#   4. starts the app again without the flag; the orphaned host must exit
#   5. with a second copy (no flag) showing screens of its own, kills control; the
#      orphaned host must get out of the way while that copy keeps running
set -euo pipefail
cd "$(dirname "$0")/.."

cargo build -p canticle-app --locked
bin="${CARGO_TARGET_DIR:-target}/debug/canticle"
work="$(mktemp -d)"
log="$work/frames.log"
err="$work/control.log"
: >"$log"
control=""
other=""

hosts() { pgrep -f "canticle output-host $work/library" || true; }
cleanup() {
    [ -n "$control" ] && kill "$control" 2>/dev/null || true
    [ -n "$other" ] && kill "$other" 2>/dev/null || true
    for pid in $(hosts); do kill "$pid" 2>/dev/null || true; done
    echo "logs: $work"
}
trap cleanup EXIT

fail() {
    echo "FAIL: $1" >&2
    exit 1
}
lines() { wc -l <"$log" | tr -d ' '; }
now_ms() { perl -MTime::HiRes=time -e 'printf "%d\n", time*1000'; }
# Whether the frame log has a frame of this kind (audience or stage) after a time.
drew_since() { awk -v k="$1" -v t="$2" '$3 == k && $1 > t { found = 1 } END { exit !found }' "$log"; }
drew_both_since() { drew_since audience "$1" && drew_since stage "$1"; }

PROWORSHIP_OUTPUT_PROCESS=1 PROWORSHIP_SMOKE_QUIT_AFTER_SECS=8 \
    PROWORSHIP_OUTPUT_FRAME_LOG="$log" \
    "$bin" --sample --config-dir "$work/library" --output --stage >/dev/null 2>&1 &
control=$!
wait "$control" || true
control=""
sleep 3
[ "$(lines)" -gt 0 ] || fail "the host drew nothing (is the display awake and unlocked?)"
[ -z "$(hosts)" ] || fail "the host stayed after the app quit normally"
echo "normal quit: host exited with the app"

# The same library again: forget what was live so it opens without asking.
rm -f "$work/library/proworship-live-state.json"
: >"$log"
PROWORSHIP_OUTPUT_PROCESS=1 PROWORSHIP_OUTPUT_FRAME_LOG="$log" \
    PROWORSHIP_BLOCK_UI=8000:3000 \
    "$bin" --sample --config-dir "$work/library" --output --stage >/dev/null 2>"$err" &
control=$!

for _ in $(seq 1 60); do
    grep -q ui-block-end "$err" && break
    sleep 0.5
done
grep -q ui-block-end "$err" || fail "the app never ran the blocked-UI hook"
[ -n "$(hosts)" ] || fail "no output host is running"
[ "$(lines)" -gt 0 ] || fail "the host drew nothing (is the display awake and unlocked?)"
sleep 1

start=$(awk '/^ui-block-start/ {print $2}' "$err")
end=$(awk '/^ui-block-end/ {print $2}' "$err")
for kind in audience stage; do
    awk -v s="$start" -v e="$end" -v k="$kind" '
        $3 == k && $1 >= s && $1 <= e { if (last) { gap = $1 - last } else { gap = $1 - s }
                                        if (gap > max) max = gap; last = $1; n++ }
        END {
            if (last && e - last > max) max = e - last
            printf "UI blocked %d ms: host drew %d %s frames, longest gap %d ms\n", e - s, n, k, max
            exit !(n > 0 && max < 250)
        }' "$log" || fail "$kind output stalled while the UI was blocked"
done

first=$(hosts)
kill -9 "$first"
killed_at=$(now_ms)
for _ in $(seq 1 40); do
    sleep 0.25
    second=$(hosts)
    [ -n "$second" ] && [ "$second" != "$first" ] &&
        drew_both_since "$((killed_at + 100))" && break
done
[ -n "$(hosts)" ] && [ "$(hosts)" != "$first" ] || fail "the host was not relaunched"
drew_both_since "$((killed_at + 100))" || fail "the relaunched host did not draw both windows"
awk -v t="$killed_at" '$1 > t + 100 { print "host killed: relaunched one drawing after " $1 - t " ms"; exit }' "$log"

# A second copy on the same library while the first is still running.
owner="$work/library/proworship-output-host-owner"
token=$(cat "$owner")
rm -f "$work/library/proworship-live-state.json"
PROWORSHIP_SMOKE_QUIT_AFTER_SECS=4 "$bin" --sample --config-dir "$work/library" >/dev/null 2>&1 &
wait $! || true
[ "$(cat "$owner")" != "$token" ] || fail "the second copy did not write the owner file"

kill -9 "$control"
control=""
sleep 1
after=$(now_ms)
sleep 2
[ -n "$(hosts)" ] || fail "the host exited with control"
drew_both_since "$after" || fail "the host stopped drawing after control died"
echo "control killed: host still up and drawing audience and stage"

orphan=$(hosts)
rm -f "$work/library/proworship-live-state.json"
"$bin" --sample --config-dir "$work/library" >/dev/null 2>&1 &
control=$!
for _ in $(seq 1 40); do
    sleep 0.25
    kill -0 "$orphan" 2>/dev/null || break
done
kill -0 "$orphan" 2>/dev/null && fail "the orphaned host was not retired"
kill -0 "$control" 2>/dev/null || fail "the restarted app is not running"
echo "app restarted without the flag: orphan retired"
kill "$control"
wait "$control" 2>/dev/null || true
control=""

# A second copy with screens of its own, running when the first one dies.
rm -f "$work/library/proworship-live-state.json"
: >"$log"
PROWORSHIP_OUTPUT_PROCESS=1 PROWORSHIP_OUTPUT_FRAME_LOG="$log" \
    "$bin" --sample --config-dir "$work/library" --output --stage >/dev/null 2>&1 &
control=$!
for _ in $(seq 1 40); do
    sleep 0.25
    drew_both_since 0 && break
done
drew_both_since 0 || fail "the host drew nothing"
orphan=$(hosts)
rm -f "$work/library/proworship-live-state.json"
"$bin" --sample --config-dir "$work/library" --output >/dev/null 2>&1 &
other=$!
sleep 5
kill -0 "$orphan" 2>/dev/null || fail "a second copy retired a host that still has its control"
kill -9 "$control"
control=""
killed_at=$(now_ms)
for _ in $(seq 1 40); do
    sleep 0.25
    kill -0 "$orphan" 2>/dev/null || break
done
kill -0 "$orphan" 2>/dev/null && fail "the orphaned host stayed over the second copy's screens"
echo "control killed beside a copy with screens: orphan gone after $(($(now_ms) - killed_at)) ms"
kill -0 "$other" 2>/dev/null || fail "the second copy is not running"
echo PASS
