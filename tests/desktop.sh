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
# WebKit may still be initializing after the native window becomes visible.
sleep 6
for n in 1 2; do
  echo '{"event":{"code":"PREVIOUS_CHECK"}}' >> "$log"
  xdotool mousemove --window "$win" 240 178 click 1
  sleep 0.5
  xdotool key ctrl+a
  sleep 0.3
  if [[ "$n" == 1 ]]; then
    xdotool type --delay 100 '127.0.0.1:1'
  else
    xdotool type --delay 100 'rtmp://127.0.0.1:1/live'
    # Let WebKit drain the synthetic key events before moving focus.
    sleep 1
    xdotool mousemove --window "$win" 240 234 click 1
    sleep 0.5
    xdotool type --delay 100 'local'
  fi
  sleep 0.5
  xdotool key Return
  if [[ "$n" == 2 ]]; then
    # Auto mode offers a publish confirmation for a supplied key.
    # Select the network-only action. The closed port must still be reported.
    sleep 1
    xdotool key --delay 160 Tab Return
  fi
  for attempt in {1..60}; do
    kill -0 "$pid"
    if ! grep -q PREVIOUS_CHECK "$log" && grep -q CHECK_RETURNED "$log"; then break; fi
    sleep 0.25
  done
  if grep -q PREVIOUS_CHECK "$log"; then exit 1; fi
  for event in CHECK_STARTED WORKER_START WORKER_FINISHED CHECK_RETURNED; do
    test "$(grep -c "$event" "$log")" = 1
  done
  test "$(grep CLOSED_UNVERIFIED "$log" | grep -c '"stage":"B"')" -eq 1
  sleep 1
done
if [[ -n ${GITHUB_RUN_ID:-} ]]; then
  grep -Fx "READY $GITHUB_RUN_ID" "$XDG_STATE_HOME/ready"
fi
kill -0 "$pid"
