#!/usr/bin/env bash
# Run in an isolated Xvfb display. Exercise the actual WebKit -> IPC -> worker path.
set -euo pipefail
export XDG_STATE_HOME="$(mktemp -d)"
export WEBKIT_DISABLE_DMABUF_RENDERER=1
log="$XDG_STATE_HOME/rtmp-check/logs/diagnostic.log"
RTMP_CHECK_RESTART="${GITHUB_RUN_ID:-}" target/release/rtmp-check > "$XDG_STATE_HOME/ready" &
pid=$!
trap 'cat "$log" || true; kill "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true' EXIT
win=$(timeout 25 xdotool search --sync --onlyvisible --name '^RTMP Check$' | head -1)
xdotool windowfocus --sync "$win"
# WebKit may still be initializing after the window becomes visible.
# Paste instead of synthesizing punctuation via the runner's keyboard layout.
# Wait for the exact field value before submitting, even on a slow display.
paste_field() {
  local expected=$1 y=$2 attempt
  for attempt in {1..5}; do
    xdotool mousemove --window "$win" 240 "$y" click 1
    sleep 0.5
    printf '%s' "$expected" | xclip -selection clipboard
    xdotool key ctrl+a
    sleep 0.3
    xdotool key ctrl+v
    sleep 1
    # Replace clipboard contents so a missed copy cannot pass the assertion.
    printf '%s' placeholder | xclip -selection clipboard
    xdotool key ctrl+a
    sleep 0.3
    xdotool key ctrl+c
    sleep 0.6
    if [[ "$(xclip -selection clipboard -out)" == "$expected" ]]; then return 0; fi
  done
  echo "WebKit input at y=$y did not receive the expected text" >&2
  return 1
}
sleep 6
for n in 1 2; do
  echo '{"event":{"code":"PREVIOUS_CHECK"}}' >> "$log"
  if [[ "$n" == 1 ]]; then
    paste_field '127.0.0.1:1' 178
  else
    paste_field 'rtmp://127.0.0.1:1/live' 178
    paste_field 'local' 234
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
