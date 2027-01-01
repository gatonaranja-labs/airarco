#!/usr/bin/env bash
# Exercise Wayland decoration negotiation without opening any user windows.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ $# -eq 0 ]]; then
    exec dbus-run-session --config-file=tests/session.conf -- bash tests/kwin.sh isolated
fi
exe=${AIRARCO_BIN:-$PWD/target/debug/airarco}
root=$(mktemp -d)
export HOME="$root" XDG_RUNTIME_DIR="$root" XDG_CONFIG_HOME="$root/config" XDG_DATA_HOME="$root/data"
export XDG_CACHE_HOME="$root/cache" XDG_STATE_HOME="$root/state" DBUS_SYSTEM_BUS_ADDRESS="unix:path=$root/no-system"
export XDG_SESSION_TYPE=wayland XDG_CURRENT_DESKTOP=KDE PIPEWIRE_RUNTIME_DIR="$root" PULSE_SERVER="unix:$root/no-pulse"
unset DISPLAY WAYLAND_DISPLAY WAYLAND_SOCKET XAUTHORITY DESKTOP_STARTUP_ID XDG_ACTIVATION_TOKEN
cleanup(){
    if [[ -n ${child:-} ]]; then kill "$child" 2>/dev/null || true; fi
    if [[ -n ${wm:-} ]]; then kill "$wm" 2>/dev/null || true; fi
    wait || true
    rm -rf -- "$root"
}
trap cleanup EXIT
kwin_wayland --virtual --no-lockscreen --socket airarco-test >"$root/kwin.log" 2>&1 & wm=$!
for _ in {1..100}; do if [[ -S $root/airarco-test ]]; then break; fi; sleep .1; done
if [[ ! -S $root/airarco-test ]]; then tail "$root/kwin.log"; exit 1; fi
export WAYLAND_DISPLAY=airarco-test
for kind in File Url Pin Password; do
    log="$root/$kind.log"
    WAYLAND_DEBUG=client "$exe" --prompt <<<"[\"$kind\",\"Sala\"]" >"$log" 2>&1 & child=$!
    for _ in {1..70}; do
        if grep -Eq 'zxdg_toplevel_decoration_v1.*configure\(1\)' "$log" && grep -q 'attach(wl_buffer' "$log"; then break; fi
        if ! kill -0 "$child" 2>/dev/null; then break; fi
        sleep .1
    done
    if ! grep -Eq 'zxdg_toplevel_decoration_v1.*set_mode\(1\)' "$log" ||
       ! grep -E 'zxdg_toplevel_decoration_v1.*configure\(' "$log" | tail -1 | grep 'configure(1)' >/dev/null ||
       ! grep -q 'attach(wl_buffer' "$log"; then
        grep -E 'decoration|error|panic|failed' "$log" | tail -12 || true
        tail -5 "$root/kwin.log"
        exit 1
    fi
    kill "$child"
    wait "$child" 2>/dev/null || true
    child=
    echo "OK KWin: $kind rendered with client-side decorations"
done
