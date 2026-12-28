#!/usr/bin/env bash
# End-to-end check of the separate audience output process (docs/OUTPUT_PROCESS.md)
# against the real app on a throwaway sample library. Opens real windows.
# On macOS it runs the packaged app (`cargo run -p xtask -- bundle`, which fetches Syphon once),
# with NDI and Syphon on and a stand-in NDI runtime that only writes a log.
# Needs a logged-in, awake display (a locked screen draws no frames).
#
#   0. quits the app normally; the host must exit with it
#   1. blocks the app's UI thread for 3 s; the host must keep drawing the audience
#      and stage windows
#   2. kills the host; control must start another that draws both
#   2b. stops (hangs) the host with nothing new to show; control must replace it
#   3. starts and quits a second copy, then kills control; the host must stay up
#      and keep drawing both
#   4. starts the app again without the flag; the orphaned host must exit
#   5. with a second copy (no flag) showing screens of its own, kills control; the
#      orphaned host must get out of the way while that copy keeps running
#   6. (macOS) removes the helper app; the app must send NDI itself
# On macOS, checks 1 to 3 also require that the host, never control, sends NDI and
# publishes Syphon from the outer app's framework, and that no two NDI senders ever
# have the same name.
set -euo pipefail
cd "$(dirname "$0")/.."

mac=""
[ "$(uname)" = Darwin ] && mac=1
if [ -n "$mac" ]; then
    # xtask always builds into ./target.
    unset CARGO_TARGET_DIR
    cargo run -q -p xtask -- bundle
    app="$PWD/target/debug/Canticle.app"
    bin="$app/Contents/MacOS/canticle"
else
    cargo build -p canticle-app --locked
    bin="${CARGO_TARGET_DIR:-target}/debug/canticle"
fi
work="$(mktemp -d)"
ndi="$work/ndi.log"
: >"$ndi"
log="$work/frames.log"
err="$work/control.log"
: >"$log"
control=""
other=""

hosts() { pgrep -f "canticle output-host $work/library" || true; }
cleanup() {
    if [ -e "$work/helper.app" ]; then
        mv "$work/helper.app" "$app/Contents/Helpers/Canticle Output.app"
    fi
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
# The stand-in runtime logs `<wall ms> <pid> <create|video|destroy|DUPLICATE> <name>`.
ndi_since() { awk -v p="$1" -v t="$2" '$2 == p && $3 == "video" && $1 > t { found = 1 } END { exit !found }' "$ndi"; }
feeds_since() { [ -z "$mac" ] || { ndi_since "$(hosts)" "$1" && drew_since syphon "$1"; }; }
no_duplicate_senders() { ! grep -q DUPLICATE "$ndi" || fail "two NDI senders had the same name"; }

if [ -n "$mac" ]; then
    cat >"$work/ndi.c" <<'EOF'
#include <fcntl.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/file.h>
#include <sys/time.h>
#include <unistd.h>

typedef struct { const char *name; const char *groups; bool clock_video, clock_audio; } settings;
typedef struct { int lock; char name[256]; } sender;

static void say(const char *what, const char *name) {
    const char *path = getenv("CANTICLE_STUB_NDI_LOG");
    FILE *log = path ? fopen(path, "a") : NULL;
    if (!log) return;
    struct timeval now;
    gettimeofday(&now, NULL);
    fprintf(log, "%lld %d %s %s\n", now.tv_sec * 1000LL + now.tv_usec / 1000, getpid(), what, name);
    fclose(log);
}

bool NDIlib_initialize(void) { return true; }
void NDIlib_destroy(void) {}
void *NDIlib_send_create(const settings *wanted) {
    sender *s = calloc(1, sizeof *s);
    snprintf(s->name, sizeof s->name, "%s", wanted->name);
    char path[1024];
    snprintf(path, sizeof path, "%s.%s.lock", getenv("CANTICLE_STUB_NDI_LOG"), s->name);
    s->lock = open(path, O_CREAT | O_RDWR | O_CLOEXEC, 0600);
    say(flock(s->lock, LOCK_EX | LOCK_NB) ? "DUPLICATE" : "create", s->name);
    return s;
}
void NDIlib_send_send_video_v2(void *s, const void *frame) { (void)frame; say("video", ((sender *)s)->name); }
int NDIlib_send_get_no_connections(void *s, unsigned timeout) { (void)s; (void)timeout; return 0; }
void NDIlib_send_destroy(void *s) {
    say("destroy", ((sender *)s)->name);
    flock(((sender *)s)->lock, LOCK_UN);
    close(((sender *)s)->lock);
    free(s);
}
EOF
    mkdir "$work/ndi"
    clang -dynamiclib -o "$work/ndi/libndi.dylib" "$work/ndi.c"
    export NDI_RUNTIME_DIR_V6="$work/ndi" CANTICLE_STUB_NDI_LOG="$ndi"
fi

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

if [ -n "$mac" ]; then
    printf '%s' '{"enabled":true,"name":"Canticle Verify","fps":30,"syphon":{"enabled":true,"name":"Canticle Verify","size":[1280,720]}}' \
        >"$work/library/proworship-ndi.json"
fi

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
if [ -n "$mac" ]; then
    awk -v s="$start" -v e="$end" '
        $3 == "video" && $1 >= s && $1 <= e { if (last) { gap = $1 - last } else { gap = $1 - s }
                                               if (gap > max) max = gap; last = $1; n++ }
        END {
            if (last && e - last > max) max = e - last
            printf "UI blocked %d ms: %d NDI frames sent, longest gap %d ms\n", e - s, n, max
            exit !(n > 0 && max < 500)
        }' "$ndi" || fail "NDI stalled while the UI was blocked"
    awk -v s="$start" -v e="$end" '$3 == "syphon" && $1 >= s && $1 <= e { n++ } END { exit !n }' "$log" ||
        fail "Syphon was not published while the UI was blocked"
    grep -q " syphon $app/Contents/Frameworks/Syphon.framework" "$log" ||
        fail "the host did not load Syphon from the app: $(awk '$3 == "syphon" { print; exit }' "$log")"
    awk -v p="$control" '$2 == p { found = 1 } END { exit found }' "$ndi" ||
        fail "control used NDI while the host had it"
fi

first=$(hosts)
kill -9 "$first"
killed_at=$(now_ms)
for _ in $(seq 1 40); do
    sleep 0.25
    second=$(hosts)
    [ -n "$second" ] && [ "$second" != "$first" ] &&
        drew_both_since "$((killed_at + 100))" && feeds_since "$((killed_at + 100))" && break
done
[ -n "$(hosts)" ] && [ "$(hosts)" != "$first" ] || fail "the host was not relaunched"
drew_both_since "$((killed_at + 100))" || fail "the relaunched host did not draw both windows"
feeds_since "$((killed_at + 100))" || fail "the relaunched host did not resume NDI and Syphon"
awk -v t="$killed_at" '$1 > t + 100 { print "host killed: relaunched one drawing after " $1 - t " ms"; exit }' "$log"

# A host that hangs, with the app sitting idle.
sleep 2
hung=$(hosts)
kill -STOP "$hung"
hung_at=$(now_ms)
for _ in $(seq 1 80); do
    sleep 0.25
    fresh=$(hosts)
    [ -n "$fresh" ] && [ "$fresh" != "$hung" ] &&
        drew_both_since "$((hung_at + 100))" && feeds_since "$((hung_at + 100))" && break
done
kill -0 "$hung" 2>/dev/null && fail "the hung host was not killed"
drew_both_since "$((hung_at + 100))" || fail "the hung host was not replaced"
awk -v t="$hung_at" '$1 > t + 100 { print "host hung: relaunched one drawing after " $1 - t " ms"; exit }' "$log"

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
feeds_since "$after" || fail "NDI or Syphon stopped after control died"
no_duplicate_senders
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

if [ -n "$mac" ]; then
    kill "$other"
    wait "$other" 2>/dev/null || true
    other=""
    mv "$app/Contents/Helpers/Canticle Output.app" "$work/helper.app"
    rm -f "$work/library/proworship-live-state.json"
    : >"$ndi"
    PROWORSHIP_OUTPUT_PROCESS=1 "$bin" --sample --config-dir "$work/library" --output >/dev/null 2>&1 &
    control=$!
    for _ in $(seq 1 40); do
        sleep 0.25
        ndi_since "$control" 0 && break
    done
    ndi_since "$control" 0 || fail "without a host the app did not send NDI itself"
    [ -z "$(hosts)" ] || fail "a host ran without the helper app"
    no_duplicate_senders
    echo "no helper app: NDI sent in-process"
fi
echo PASS
