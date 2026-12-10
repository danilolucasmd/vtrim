#!/bin/bash
# Records vtrim driving the demo steps below. Needs Hyprland, wtype and wf-recorder, and takes over
# the keyboard focus for about 35 seconds: don't touch the keyboard or move the mouse over the window.
set -euo pipefail
cd "$(dirname "$0")"
REPO=$(cd .. && pwd)
W=.work
rm -f "$W/sintel.mp4" "$W/sintel (1).mp4" "$W/rec.mp4"
cp "$W/source.mp4" "$W/sintel.mp4"

(cd "$REPO" && cargo build --release -q)
pkill -x vtrim || true
"$REPO/target/release/vtrim" "$W/sintel.mp4" >/dev/null 2>&1 &
VTRIM=$!
trap 'kill $VTRIM 2>/dev/null || true' EXIT
sleep 2

active() { hyprctl activewindow -j | python3 -c "import json,sys; d=json.load(sys.stdin); print($1)"; }
[ "$(active 'd.get("class")')" = vtrim ] || { echo "vtrim window is not focused" >&2; exit 1; }
hyprctl dispatch 'hl.dsp.window.float({ action = "enable" })' >/dev/null
hyprctl dispatch 'hl.dsp.window.resize({ x = 1280, y = 720 })' >/dev/null
hyprctl dispatch 'hl.dsp.window.center()' >/dev/null
sleep 0.8
geo=$(active '"%d,%d %dx%d" % (*d["at"], *d["size"])')
# Park the pointer in the screen's bottom right corner so it stays out of the recording.
corner=$(hyprctl monitors -j | python3 -c 'import json,sys; m=[m for m in json.load(sys.stdin) if m["focused"]][0]; print("x = %d, y = %d" % (m["x"] + m["width"] / m["scale"] - 2, m["y"] + m["height"] / m["scale"] - 2))')
hyprctl dispatch "hl.dsp.cursor.move({ $corner })" >/dev/null

: > "$W/steps.txt"
: > "$W/keys.txt"
wf-recorder -g "$geo" -r 30 -c libx264 -p crf=14 -p preset=veryfast -f "$W/rec.mp4" >/dev/null 2>&1 &
REC=$!
sleep 1.0
T0=$(date +%s.%N)
now() { echo "$(date +%s.%N) - $T0" | bc; }
step() { echo "$(now)|$1" >> "$W/steps.txt"; }
# key <label> <wtype args>: label is what the keycap shows ("shift+H" draws two caps).
key() { local label=$1; shift; local a; a=$(now); wtype "$@"; echo "$a|$(now)|$label" >> "$W/keys.txt"; }
# wtype quirks: press and release a held key in one call (-P x -s ms -p x), and send $ or ^ after an
# unbound key ('q$') so they don't get the Escape scancode.

sleep 1.0
step "play and pause"; key "space" " "; sleep 1.6; key "space" " "; sleep 0.7
step "every key at a glance"; key "?" 'q?'; sleep 2.6; key "esc" -k Escape; sleep 0.6
step "slide the playhead"; key "L" -P l -s 500 -p l; sleep 0.7
step "insert mode: edit the selection"; key "i" i; sleep 0.9
step "move the start edge"; key "L" -P l -s 400 -p l; sleep 0.7
step "jump to the end edge"; key '$' 'q$'; sleep 0.9
step "move the end edge"; key "H" -P h -s 600 -p h; sleep 0.7
step "move the whole selection"; key "shift+H" -M shift -P h -s 300 -p h -m shift; sleep 0.8
step "back to normal mode"; key "esc" -k Escape; sleep 0.9
step "slide back into it"; key "H" -P h -s 500 -p h; sleep 0.7
step "split it in two"; key "c" c; sleep 1.1
step "previous selection"; key "b" b; sleep 0.9
step "next selection"; key "w" w; sleep 0.9
step "delete it"; key "x" x; sleep 1.0
step "undo"; key "u" u; sleep 1.0
step "keep another part"; key "L" -P l -s 800 -p l; sleep 0.3; key "v" v; sleep 0.4; key "L" -P l -s 350 -p l; sleep 0.3; key "enter" -k Return; sleep 1.0
step "zoom in and out"; key "+" +; sleep 0.6; key "+" +; sleep 0.9; key "-" -- -; sleep 0.5; key "-" -- -; sleep 0.8
step "save"; key "s" s; sleep 1.2
step "override or save as"; key "j" j; sleep 1.0
step "confirm"; key "enter" -k Return; sleep 0.3
step "saved and reopened"; sleep 4.5
step "end"

kill -INT $REC
wait $REC 2>/dev/null || true
