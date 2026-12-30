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
  sed "s|^  os=/etc/os-release|  os=$root/os-release|" "$app/install.sh" >"$app/simulate"
  for backend in pipewire pulse; do
    plan=$(bash "$app/simulate" --audio "$backend" --dry-run)
    [[ $plan == *avahi* && $plan != *cargo* ]]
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
"$HOME/.local/bin/airarco" --version
echo 'OK desktop entry, icons and installed binary'
