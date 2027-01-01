#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
root=$(mktemp -d)
trap 'rm -rf -- "$root"' EXIT
export HOME="$root/home with spaces" XDG_DATA_HOME="$root/xdg data" XDG_CONFIG_HOME="$root/config"
export XDG_RUNTIME_DIR="$root" PIPEWIRE_RUNTIME_DIR="$root" PULSE_SERVER="unix:$root/no-audio"
export DBUS_SESSION_BUS_ADDRESS="unix:path=$root/no-session"
(cd dist && sha256sum -c SHA256SUMS)
tar -xzf dist/airarco-linux-x86_64.tar.gz -C "$root"
app="$root/AirArco"
for os in arch debian fedora; do
  echo "ID=$os" >"$root/os-release"
  sed "s|^ *os=/etc/os-release|  os=$root/os-release|" "$app/install.sh" >"$app/simulate"
  for backend in pipewire pulse; do
    plan=$(bash "$app/simulate" --audio "$backend" --dry-run)
    [[ $plan == *avahi* && $plan == *ffmpeg* && $plan == *xdg-utils* && $plan != *cargo* ]]
    if [[ $backend == pulse ]]; then
      [[ $plan == *pulseaudio* && $plan != *pipewire-pulse* && $plan != *pipewire-pulseaudio* ]]
    else
      [[ $plan == *pipewire* && $plan != *pulseaudio-module-* ]]
    fi
    echo "OK $os $backend dependency plan"
  done
done
[[ ! -e $HOME/.local/bin/airarco ]]
sh "$app/install.sh" --no-deps
launcher="$XDG_DATA_HOME/applications/airarco.desktop"
desktop-file-validate "$launcher"
grep -Fx 'Icon=airarco' "$launcher"
grep -Fx "Exec=\"$HOME/.local/bin/airarco\"" "$launcher"
cmp "$HOME/.local/bin/airarco" "$app/bin/airarco"
theme="$XDG_DATA_HOME/icons/hicolor"
test -s "$theme/scalable/apps/airarco.svg"
test -s "$theme/symbolic/apps/airarco-symbolic.svg"
for size in 16 20 22 24 32 48 64; do
  test -s "$theme/${size}x$size/apps/airarco.png"
  for tone in light dark; do
    cmp "$theme/${size}x$size/status/airarco-tray-$tone-panel.png" "assets/icons/tray/$tone-panel-$size.png"
  done
done
expected=$(jq -er '.["."]' .release-please-manifest.json)
actual=$("$HOME/.local/bin/airarco" --version)
if [[ $actual != "AirArco $expected" ]]; then
  echo "Expected AirArco $expected, got $actual" >&2
  exit 1
fi
echo 'OK desktop entry, icons and installed binary'

# Simulate the public release endpoint. Pipe from inside the source checkout
# to catch an accidental local build, and fail any attempt to authenticate.
export RELEASE_FIXTURE="$root/release"
mkdir -p "$root/tools" "$RELEASE_FIXTURE"
cp dist/{SHA256SUMS,airarco-linux-x86_64.tar.gz} "$RELEASE_FIXTURE"
cat >"$root/tools/gh" <<'SH'
#!/bin/sh
exit 99
SH
cat >"$root/tools/curl" <<'SH'
#!/usr/bin/env bash
set -eu
while [[ $1 != --output ]]; do shift; done
case "$3" in
  https://github.com/gatonaranja-labs/airarco/releases/latest/download/airarco-linux-x86_64.tar.gz|https://github.com/gatonaranja-labs/airarco/releases/latest/download/SHA256SUMS)
    cp "$RELEASE_FIXTURE/${3##*/}" "$2" ;;
  *) exit 1 ;;
esac
SH
chmod +x "$root/tools/"*
export HOME="$root/new user" PATH="$root/tools:$PATH"
unset GITHUB_TOKEN GH_TOKEN
printf 'damaged' >>"$RELEASE_FIXTURE/airarco-linux-x86_64.tar.gz"
if bash -s -- --no-deps <dist/install.sh >"$root/rejected" 2>&1; then exit 1; fi
grep -Fq 'FAILED' "$root/rejected"
[[ ! -e "$HOME/.local/bin/airarco" ]]
cp dist/airarco-linux-x86_64.tar.gz "$RELEASE_FIXTURE/"
bash -s -- --no-deps <dist/install.sh
cmp "$HOME/.local/bin/airarco" "$app/bin/airarco"
echo 'OK anonymous install from stdin and rejection of a damaged archive'
