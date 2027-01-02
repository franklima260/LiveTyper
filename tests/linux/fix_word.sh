#!/bin/sh
# Tests the "Fix a word" panel and a fix in an app with real keys, in a headless compositor.
# It does not touch your desktop. Needs sway, wtype, grim and Python.
# LIVETYPER_TEST_SHOTS=folder saves pictures of the panel.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
mkdir -m 700 "$work/run"
unset DISPLAY WAYLAND_DISPLAY SWAYSOCK
export XDG_RUNTIME_DIR="$work/run" PATH="$here:$PATH"
export WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman
export GSK_RENDERER=cairo GDK_BACKEND=wayland GTK_A11Y=none
echo 'output HEADLESS-1 resolution 1000x400 scale 1 bg #55606e solid_color' > "$work/sway.conf"
dbus-run-session sway -c "$work/sway.conf" > "$work/sway.log" 2>&1 &
sway=$!
trap 'kill $sway 2> /dev/null; cat "$work/sway.log" > /dev/null; rm -r "$work"' EXIT
for _ in $(seq 50); do
    [ -S "$XDG_RUNTIME_DIR/wayland-1" ] && break
    sleep 0.1
done
export WAYLAND_DISPLAY=wayland-1
run() { cargo test --locked --no-default-features --bin livetyper "$1" -- --ignored --nocapture; }
run a_hint_after_the_paste_is_small
run the_panel_answers_to_real_keys
run only_the_dictated_text_changes
