#!/usr/bin/env bash
# Run in an isolated Xvfb display. Exercise the actual WebKit -> IPC -> worker path.
set -euo pipefail
export XDG_STATE_HOME="$(mktemp -d)"
export WEBKIT_DISABLE_DMABUF_RENDERER=1
log="$XDG_STATE_HOME/rtmp-check/logs/diagnostic.log"
RTMP_CHECK_RESTART="${GITHUB_RUN_ID:-}" target/release/rtmp-check > "$XDG_STATE_HOME/ready" &
pid=$!
trap 'cat "$log" || true; kill "$pid" 2>/dev/null || true' EXIT
win=$(timeout 25 xdotool search --sync --onlyvisible --name '^RTMP Check$' | head -1)
xdotool windowfocus --sync "$win"
sleep 3
for n in 1 2; do
  xdotool mousemove --window "$win" 240 178 click 1
  xdotool key ctrl+a
  if [[ "$n" == 1 ]]; then
    xdotool type --delay 10 '127.0.0.1:1'
  else
    xdotool type --delay 10 'rtmp://127.0.0.1:1/live'
    xdotool mousemove --window "$win" 240 234 click 1
    xdotool type --delay 10 'local'
  fi
  xdotool key Return
  for attempt in {1..60}; do
    kill -0 "$pid"
    if [[ $(grep -c CHECK_RETURNED "$log" || true) == "$n" ]]; then break; fi
    sleep 0.25
  done
  test "$(grep -c CHECK_RETURNED "$log")" = "$n"
  sleep 1
done
test "$(grep CLOSED_UNVERIFIED "$log" | grep -c '"stage":"B"')" -eq 2
grep -q CLOSED_UNVERIFIED "$log"
if [[ -n ${GITHUB_RUN_ID:-} ]]; then
  grep -Fx "READY $GITHUB_RUN_ID" "$XDG_STATE_HOME/ready"
fi
kill -0 "$pid"
