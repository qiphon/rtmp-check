#!/usr/bin/env bash
# Run in an isolated Xvfb display. Exercise the actual WebKit -> IPC -> worker path.
set -euo pipefail
export XDG_STATE_HOME="$(mktemp -d)"
export WEBKIT_DISABLE_DMABUF_RENDERER=1
log="$XDG_STATE_HOME/rtmp-check/logs/diagnostic.log"
target/release/rtmp-check &
pid=$!
trap 'cat "$log" || true; kill "$pid" 2>/dev/null || true' EXIT
win=$(timeout 25 xdotool search --sync --onlyvisible --name '^RTMP Check$' | head -1)
xdotool windowfocus --sync "$win"
sleep 3
for n in 1 2; do
  xdotool mousemove --window "$win" 240 178 click 1
  xdotool key ctrl+a
  xdotool type --delay 10 'rtmp://127.0.0.1:1/live/local'
  xdotool key Return
  for attempt in {1..60}; do
    kill -0 "$pid"
    if [[ $(grep -c CHECK_RETURNED "$log" || true) == "$n" ]]; then break; fi
    sleep 0.25
  done
  test "$(grep -c CHECK_RETURNED "$log")" = "$n"
  sleep 1
done
grep -q CLOSED_UNVERIFIED "$log"
kill -0 "$pid"
