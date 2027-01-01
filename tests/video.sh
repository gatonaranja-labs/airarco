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
  "$AIRARCO_TEST_BIN" video:: --ignored --test-threads=1
else
  cargo test --locked "$@" video:: -- --ignored --test-threads=1
fi
