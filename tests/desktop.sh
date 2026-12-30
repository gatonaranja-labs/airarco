#!/usr/bin/env bash
# Exercise real GPUI surfaces on isolated desktops with no StatusNotifierWatcher.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ $# -eq 0 ]]; then
  # Do not activate the user's desktop portals or session services.
  dbus-run-session --config-file=tests/session.conf -- bash tests/desktop.sh x11
  dbus-run-session --config-file=tests/session.conf -- bash tests/desktop.sh wayland
  exit
fi
exe="${AIRARCO_BIN:-$PWD/target/debug/airarco}"
root=$(mktemp -d)
export HOME="$root" XDG_RUNTIME_DIR="$root" XDG_CONFIG_HOME="$root/config" XDG_STATE_HOME="$root/state" XDG_CACHE_HOME="$root/cache" XDG_DATA_HOME="$root/share"
export XDG_SESSION_TYPE=$1 DBUS_SYSTEM_BUS_ADDRESS="unix:path=$root/no-system" PULSE_SERVER="unix:$root/pulse/native" PIPEWIRE_RUNTIME_DIR="$root"
unset WAYLAND_DISPLAY DISPLAY WAYLAND_SOCKET XAUTHORITY KDE_FULL_SESSION KDE_SESSION_VERSION XDG_ACTIVATION_TOKEN DESKTOP_STARTUP_ID
pids=()
cleanup() {
  result=$?
  trap - EXIT
  if (( result != 0 )); then
    for log in "$root"/*.log; do tail -n 15 "$log"; done
  fi
  for pid in "${pids[@]}"; do kill "$pid" 2>/dev/null || true; done
  wait || true
  rm -rf -- "$root"
  exit $result
}
trap cleanup EXIT
if [[ -z ${VK_DRIVER_FILES:-} ]]; then
  for driver in /usr/share/vulkan/icd.d/lvp*.json; do
    if [[ -f $driver ]]; then export VK_DRIVER_FILES="$driver"; break; fi
  done
fi
await_condition() {
  for _ in {1..80}; do if "$@"; then return 0; fi; sleep .1; done
  echo "Timeout waiting for $*" >&2
  return 1
}
if [[ "$1" = x11 ]]; then
  export XDG_CURRENT_DESKTOP=Openbox
  # This session also tests a missing D-Bus connection.
  export DBUS_SESSION_BUS_ADDRESS="unix:path=$root/no-session-bus"
  Xvfb -displayfd 3 -screen 0 1280x800x24 -nolisten tcp -noreset 3>"$root/display" >"$root/xvfb.log" 2>&1 & pids+=("$!")
  await_condition test -s "$root/display"
  DISPLAY=":$(cat "$root/display")"
  export DISPLAY
  openbox --sm-disable >"$root/wm.log" 2>&1 & wm=$!; pids+=("$wm")
else
  export XDG_CURRENT_DESKTOP=Weston
  weston -B headless --fake-seat --renderer=pixman --shell=kiosk-shell.so --socket=airarco-wl --no-config --idle-time=0 >"$root/wm.log" 2>&1 & wm=$!; pids+=("$wm")
  export WAYLAND_DISPLAY=airarco-wl WAYLAND_DEBUG=client
  await_condition test -S "$root/airarco-wl"
fi
sleep .5
kill -0 "$wm"
mkdir -p "$XDG_CONFIG_HOME/airarco"
touch "$XDG_CONFIG_HOME/airarco/updates-disabled"
"$exe" --tray >"$root/airarco.log" 2>&1 & agent=$!; pids+=("$agent")
await_condition test -S "$root/airarco.sock"
"$exe" --toggle
panel_up() { pgrep -P "$agent" -x airarco >/dev/null; }
panel_down() { ! panel_up; }
await_condition panel_up
if [[ "$1" = x11 ]]; then
  mapped() { grep -q '0x[1-9a-f]' < <(xprop -root _NET_ACTIVE_WINDOW); }
  await_condition mapped
  xprop -id "$(xprop -root _NET_ACTIVE_WINDOW | awk '{print $NF}')" _NET_WM_NAME | grep AirArco
  xmessage -timeout 4 test >"$root/other.log" 2>&1 & pids+=("$!")
else
  await_condition grep -Eq 'wl_surface.*attach\(wl_buffer' "$root/airarco.log"
  weston-simple-shm >"$root/other.log" 2>&1 & pids+=("$!")
fi
await_condition panel_down
echo "OK $XDG_CURRENT_DESKTOP: render and dismiss on focus loss"
"$exe"
await_condition panel_up
sleep .6
panel_up
"$exe" --toggle
await_condition panel_down
"$exe" --quit
wait "$agent"
[[ ! -e "$root/airarco.sock" ]]
echo "OK $XDG_CURRENT_DESKTOP: launcher, toggle and quit without a tray"

