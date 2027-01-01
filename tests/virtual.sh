#!/usr/bin/env bash
# Exercise the built Rust binary using private D-Bus, PipeWire, metadata and silent streams.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ "$#" -eq 0 ]]; then
  exec dbus-run-session --config-file=tests/session.conf -- bash tests/virtual.sh isolated
fi
exe="${AIRARCO_BIN:-$PWD/target/debug/airarco}"
root="$(mktemp -d)"
export HOME="$root" XDG_RUNTIME_DIR="$root" XDG_CONFIG_HOME="$root/config" XDG_STATE_HOME="$root/state"
export DBUS_SYSTEM_BUS_ADDRESS="unix:path=$root/no-system-bus"
export PIPEWIRE_RUNTIME_DIR="$root" PULSE_SERVER="unix:$root/pulse/native"
unset PIPEWIRE_REMOTE PIPEWIRE_CONFIG_DIR PIPEWIRE_CONFIG_NAME PULSE_SINK
pids=()
cleanup() {
  for pid in "${pids[@]}"; do kill "$pid" 2>/dev/null || true; done
  wait || true
  rm -rf -- "$root"
}
trap cleanup EXIT
if [[ ${AIRARCO_SERVER:-pipewire} == pulse ]]; then
  mkdir -p "$root/pulse"
  pulseaudio -n ${PULSE_MODULE_PATH:+-p "$PULSE_MODULE_PATH"} --daemonize=no --exit-idle-time=-1 --use-pid-file=no -L "module-native-protocol-unix socket=$root/pulse/native" >"$root/server.log" 2>&1 & pids+=("$!")
  sleep .6
  a=raop_output.A.local
  b=raop_output.B.local
  c=raop_output.C.local
else
  pipewire >"$root/server.log" 2>&1 & pids+=("$!")
  sleep .4
  pipewire-pulse >>"$root/server.log" 2>&1 & pids+=("$!")
  wp=()
  if grep -q -- '--profile' < <(wireplumber --help 2>&1); then wp=(-p policy); fi
  wireplumber "${wp[@]}" >>"$root/server.log" 2>&1 & pids+=("$!")
  sleep .75
  a=raop_sink.A.local.192.0.2.1.7000
  b=raop_sink.B.local.192.0.2.2.7000
  c=raop_sink.C.local.192.0.2.3.7000
fi
if ! pactl info >/dev/null; then cat "$root/server.log"; exit 1; fi
for name in pc "$a" "$b"; do pactl load-module module-null-sink "sink_name=$name" >/dev/null; done
sleep .4
pactl set-default-sink pc
"$exe" status | jq -e '.devices|length==3'
expected=PipeWire
if [[ $a == raop_output.* ]]; then expected=PulseAudio; fi
"$exe" status | jq -e --arg server "$expected" '.setup.server == $server and ([.devices[]|select(.air)] | length == 2)'
echo "Testing $expected"
if [[ -n ${AIRARCO_MONITOR_TEST:-} ]]; then
  # Test the external default change without disrupting the playback fixture.
  export AIRARCO_TEST_MONITOR="$root"
  AIRARCO_TEST_OTHER="$a" "$AIRARCO_MONITOR_TEST" --ignored cast_stop_respects_external_output
  [[ $(pactl get-default-sink) == pc ]]
  # A 441 Hz stereo tone survives rate conversion between 44.1 and 48 kHz.
  # The old alternating samples sat exactly at the Nyquist frequency.
  python3 - <<'PY' >"$root/pulse.raw"
import math, struct, sys
cycle = [round(1024 * math.sin(2 * math.pi * n / 100)) for n in range(100)]
sys.stdout.buffer.write(b''.join(struct.pack('<hh', v, v) for v in cycle) * 441 * 8)
PY
  pacat -p --client-name=AirArcoMonitorTest --format=s16le --rate=44100 --channels=2 <"$root/pulse.raw" & tone=$!
  pids+=("$tone")
  sleep .4
  local_sink=$(pactl -f json list sinks | jq '.[]|select(.name=="pc")|.index')
  pactl -f json list sink-inputs | jq -e --argjson n "$local_sink" 'map(.sink)==[$n]'
  "$AIRARCO_MONITOR_TEST" --ignored output_monitor_captures_only_the_test_sink
  sleep .2
  [[ $(pactl get-default-sink) == pc ]]
  pactl -f json list sink-inputs | jq -e --argjson n "$local_sink" 'map(.sink)==[$n]'
  wait "$tone"
  if grep -q 'airarco_cast_' < <(pactl list short modules); then exit 1; fi
fi
pacat -p --client-name=AirArcoTest </dev/zero & pids+=("$!")
sleep .5
check_route() {
  "$exe" route "$@"
  sleep .45
  "$exe" status | jq -e --args '([.devices[]|select(.active)|.id]|sort)==($ARGS.positional|sort)' "$@"
  default=$(pactl get-default-sink)
  number=$(pactl -f json list sinks | jq --arg d "$default" '.[]|select(.name==$d)|.index')
  pactl -f json list sink-inputs | jq -e --argjson n "$number" --argjson count "$#" '
    (map(select(.properties["application.name"]=="AirArcoTest")|.sink)==[$n]) and
    (if $count>1 then (map(select(.properties["node.virtual"]=="true" or .driver=="module-combine-sink.c"))|length)==$count else length==1 end)'
}
check_route "$a"
check_route "$a" "$b"
check_route "$b" "$a"
"$exe" status | jq -e '.mixed'
pactl load-module module-null-sink "sink_name=$c" >/dev/null
sleep .4
check_route "$b" "$a" "$c"
check_route "$c" "$a"
check_route "$b"
check_route pc
"$exe" volume "$b" 29
"$exe" mute "$b" true
"$exe" status | jq -e --arg id "$b" '.devices[]|select(.id==$id)|.muted and .volume==29'
if grep -q 'airarco_mix_' < <(pactl list short modules); then exit 1; fi
if "$exe" route "$a" missing-device; then exit 1; fi
[[ $(pactl get-default-sink) == pc ]]
echo "OK: discovery, single, simultaneous, stream routing, volume, mute, cleanup and disconnect."
