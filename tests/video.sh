#!/usr/bin/env bash
# Only the private loopback server and a generated video with two quiet sync markers are used.
set -euo pipefail
cd "$(dirname "$0")/.."
root=$(mktemp -d)
cleanup() {
  if [[ -n ${server:-} ]]; then kill "$server" 2>/dev/null || true; fi
  rm -rf -- "$root"
}
trap cleanup EXIT
export AIRARCO_VIDEO_FILE="$root/clip.mp4"
ffmpeg -nostdin -loglevel error -f lavfi -i "smptebars=size=640x360:rate=24" \
  -f lavfi -i "aevalsrc='0.025*sin(2*PI*660*t)*if(lt(mod(t+0.5,1),0.1),sin(PI*mod(t+0.5,1)/0.1),0)':s=48000" -t 2 -c:v libx264 -pix_fmt yuv420p -ac 2 -c:a aac -movflags +faststart "$AIRARCO_VIDEO_FILE"
# MP3 uses a different encoder delay and leaves a partial first packet.
export AIRARCO_MP3="$root/mp3.mp4"
ffmpeg -nostdin -loglevel error -i "$AIRARCO_VIDEO_FILE" -c:v copy -ar 44100 -c:a libmp3lame "$AIRARCO_MP3"
# Unavailable 5.1 AAC default with an alternate stereo track, then a
# six-channel ALAC track carrying a signal only in the dialogue channel.
export AIRARCO_ALT_AUDIO="$root/alternate.mp4" AIRARCO_CENTER_AUDIO="$root/center.mp4"
ffmpeg -nostdin -loglevel error -i "$AIRARCO_VIDEO_FILE" -f lavfi -i "anullsrc=r=48000:cl=5.1" \
  -t 2 -map 0:v -map 1:a -map 0:a -c:v copy -c:a:0 aac -c:a:1 copy \
  -disposition:a:0 default -disposition:a:1 0 "$AIRARCO_ALT_AUDIO"
ffmpeg -nostdin -loglevel error -i "$AIRARCO_VIDEO_FILE" -f lavfi \
  -i "aevalsrc=0|0|0.02*sin(2*PI*660*t)|0|0|0:s=48000:c=5.1" \
  -t 2 -map 0:v -map 1:a -c:v copy -c:a alac "$AIRARCO_CENTER_AUDIO"
python3 -u - "$root" >"$root/port" <<'PY' &
import http.server, os, sys
os.chdir(sys.argv[1])
with http.server.ThreadingHTTPServer(('127.0.0.1',0),http.server.SimpleHTTPRequestHandler) as server:
    print(server.server_port)
    server.serve_forever()
PY
server=$!
for _ in {1..40}; do if [[ -s $root/port ]]; then break; fi; sleep .1; done
export AIRARCO_VIDEO_URL
AIRARCO_VIDEO_URL="http://127.0.0.1:$(cat "$root/port")/clip.mp4"
if [[ -n ${AIRARCO_TEST_BIN:-} ]]; then
  "$AIRARCO_TEST_BIN" video:: --ignored --skip output_monitor_captures_only_the_test_sink --test-threads=1
else
  cargo test --locked "$@" video:: -- --ignored --skip output_monitor_captures_only_the_test_sink --test-threads=1
fi
