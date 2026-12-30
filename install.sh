#!/usr/bin/env bash
# Only system packages and the Avahi service need elevated privileges.
if [ -z "$BASH_VERSION" ]; then exec bash "$0" "$@"; fi
set -euo pipefail
cd -- "$(dirname -- "$0")"
export PATH="$HOME/.cargo/bin:$PATH"
repo=gatonaranja-labs/airarco
deps=1 only=0 dry=0 yes=0 audio=auto profile=release
die() { printf 'AirArco: %s\n' "$*" >&2; exit 1; }
have() { command -v "$1" >/dev/null 2>&1; }
while (($#)); do
  case "$1" in
    --no-deps) deps=0 ;;
    --deps-only) only=1 ;;
    --dry-run) dry=1 ;;
    --yes|-y) yes=1 ;;
    --debug|debug) profile=debug ;;
    release) profile=release ;;
    --audio) shift; audio=${1:-} ;;
    --help|-h)
      cat <<'USAGE'
Usage: ./install.sh [--dry-run] [--yes] [--audio auto|pipewire|pulse]
                    [--deps-only | --no-deps] [--debug]
Install the release in ~/.local/bin and your XDG data directory.
A source checkout builds with Cargo. A standalone script downloads the
latest Linux archive and SHA256SUMS using the authenticated GitHub CLI.
--yes approves dependencies and starting Avahi. No firewall changes.
--no-deps skips package, service and toolchain changes.
USAGE
      exit ;;
    *) die "Unknown option $1. See --help." ;;
  esac
  shift
done
(( deps || !only )) || die 'Choose either --deps-only or --no-deps.'
[[ $audio == auto || $audio == pulse || $audio == pipewire ]] || die 'Choose auto, pulse or pipewire.'
[[ $(uname -s) == Linux ]] || die 'Linux is required.'
(( EUID != 0 || dry )) || die 'Run as your desktop user. The installer calls sudo only when needed.'
[[ "$HOME" == /* ]] || die 'HOME must be absolute.'
case "$HOME" in *'"'*|*'%'*|*'$'*|*$'\x60'*|*\\*|*$'\n'*|*$'\r'*) die 'Unsupported desktop entry path.' ;; esac

show() { printf '  '; printf '%q ' "$@"; printf '\n'; }
run() { if (( dry )); then show "$@"; else "$@"; fi; }
confirm() {
  if (( yes || dry )); then return; fi
  [[ -t 0 ]] || die 'Review --dry-run, then use --yes or --no-deps.'
  read -r -p "$1 [y/N] " answer
  [[ $answer == [yY] || $answer == [yY][eE][sS] ]] || die 'Cancelled.'
}
system_cmd() {
  show sudo "$@"
  confirm 'Proceed with this system change?'
  if (( !dry )); then
    have sudo || die 'Install these packages as an administrator, then use --no-deps.'
    sudo "$@"
  fi
}
mode=download
if [[ -f Cargo.toml && -f src/main.rs && -d assets/icons ]]; then mode=source
elif [[ -x bin/airarco && -d assets/icons ]]; then mode=binary
fi
if [[ $mode == download && $only == 0 ]]; then
  [[ $(uname -m) == x86_64 ]] || die 'Build from the source checkout for this architecture.'
  archive=airarco-linux-x86_64.tar.gz
  if (( dry )); then show gh release download --repo "$repo" --pattern "$archive" --pattern SHA256SUMS
  else
    have gh || die 'Sign in with gh, or extract the release archive and run its installer.'
    tmp=$(mktemp -d)
    trap 'rm -rf -- "$tmp"' EXIT
    gh release download --repo "$repo" --pattern "$archive" --pattern SHA256SUMS --dir "$tmp"
    (
      cd "$tmp"
      awk -v f="$archive" '$2 == f {print $1 "  " f}' SHA256SUMS | sha256sum --check --strict -
      tar -xzf "$archive" --no-same-owner
    )
    cd "$tmp/AirArco"
    mode=binary
  fi
fi

if (( deps )); then
  if [[ $audio == auto ]]; then
    server=$(LC_ALL=C pactl info 2>/dev/null | sed -n 's/^Server Name: //p' || true)
    case "$server" in
      *PipeWire*) audio=pipewire ;;
      *[Pp]ulse[Aa]udio*) audio=pulse ;;
      *) if have pulseaudio && ! have pipewire-pulse; then audio=pulse; else audio=pipewire; fi ;;
    esac
  fi
  os=/etc/os-release
  [[ -r $os ]] || os=/usr/lib/os-release
  [[ -r $os ]] || die 'No os-release. See README.md and use --no-deps.'
  ids=$(sed -n -E 's/^(ID|ID_LIKE)=//p' "$os" | tr -d "\"'" | tr '\n' ' ')
  echo "AirArco / $mode / $audio"
  case " $ids " in
    *" arch "*|*" archlinux "*|*" manjaro "*|*" cachyos "*)
      manager=(pacman -S --needed)
      if (( yes )); then manager+=(--noconfirm); fi
      runtime=(coreutils dbus glib2 avahi libpulse libnotify fontconfig freetype2 libx11 libxcb libxkbcommon libxkbcommon-x11 wayland vulkan-icd-loader vulkan-swrast)
      pw=(pipewire pipewire-pulse pipewire-zeroconf wireplumber)
      pa=(pulseaudio pulseaudio-zeroconf pulseaudio-rtp)
      build=(base-devel clang pkgconf openssl curl ca-certificates)
      ;;
    *" debian "*|*" ubuntu "*|*" linuxmint "*)
      manager=(apt-get install --no-remove)
      if (( yes )); then manager+=(-y); fi
      runtime=(coreutils dbus libglib2.0-bin avahi-daemon pulseaudio-utils libnotify-bin fontconfig libfreetype6 libx11-6 libxcb1 libxkbcommon0 libxkbcommon-x11-0 libwayland-client0 libwayland-cursor0 libvulkan1 mesa-vulkan-drivers)
      pw=(pipewire pipewire-bin pipewire-pulse libpipewire-0.3-modules wireplumber)
      pa=(pulseaudio pulseaudio-module-raop pulseaudio-module-zeroconf)
      build=(build-essential clang pkg-config libssl-dev libfontconfig1-dev libfreetype-dev libx11-dev libxcb1-dev libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev curl ca-certificates)
      ;;
    *" fedora "*|*" nobara "*)
      manager=(dnf install)
      if (( yes )); then manager+=(-y); fi
      runtime=(coreutils dbus glib2 avahi pulseaudio-utils libnotify fontconfig freetype libX11 libxcb libxkbcommon libxkbcommon-x11 wayland-libs vulkan-loader mesa-vulkan-drivers)
      pw=(pipewire pipewire-libs pipewire-utils pipewire-pulseaudio wireplumber)
      pa=(pulseaudio pulseaudio-module-zeroconf)
      build=(gcc gcc-c++ make clang pkgconf-pkg-config openssl-devel fontconfig-devel freetype-devel libX11-devel libxcb-devel libxkbcommon-devel libxkbcommon-x11-devel wayland-devel curl ca-certificates)
      ;;
    *) die 'Unsupported package manager. See README.md and use --no-deps.' ;;
  esac
  packages=("${runtime[@]}")
  if [[ $audio == pipewire ]]; then packages+=("${pw[@]}"); else packages+=("${pa[@]}"); fi
  if [[ $mode == source ]]; then packages+=("${build[@]}"); fi
  if [[ -e /run/ostree-booted ]]; then die 'Immutable host. Install dependencies with system tools, then use --no-deps.'; fi
  if [[ ${manager[0]} == apt-get ]]; then system_cmd apt-get update; fi
  system_cmd "${manager[@]}" "${packages[@]}"
  if ! avahi-daemon --check >/dev/null 2>&1; then
    if [[ -d /run/systemd/system ]] && have systemctl; then
      if ! systemctl is-active -q avahi-daemon.service; then system_cmd systemctl enable --now avahi-daemon.service; fi
    elif have rc-service && [[ -x /etc/init.d/avahi-daemon ]]; then
      system_cmd rc-service avahi-daemon start
    else
      echo 'Start avahi-daemon with your service manager for network discovery.'
    fi
  fi
fi
if [[ $mode == source ]] && { ! have cargo || ! have rustc; }; then
  (( deps )) || die 'Install a recent stable Rust toolchain with Cargo.'
  confirm 'Install the stable Rust toolchain for your user via rustup.rs?'
  if (( dry )); then echo '  Install stable Rust via rustup.rs'
  else
    installer=$(mktemp)
    trap 'rm -f -- "$installer"' EXIT
    curl --proto '=https' --tlsv1.2 -fsSL https://sh.rustup.rs -o "$installer"
    sh "$installer" -y --profile minimal --default-toolchain stable --no-modify-path
  fi
fi
if (( only )); then exit 0; fi
if [[ $mode == source ]]; then
  args=(build --locked)
  if [[ $profile == release ]]; then args+=(--release); fi
  run cargo "${args[@]}"
  binary="${CARGO_TARGET_DIR:-target}/$profile/airarco"
else
  binary=bin/airarco
fi
data="${XDG_DATA_HOME:-$HOME/.local/share}"
exe="$HOME/.local/bin/airarco"
if (( dry )); then echo "Install $binary as $exe and desktop integration in $data"; exit 0; fi
"$binary" --version
install -Dm755 "$binary" "$exe.new"
mv -f "$exe.new" "$exe"
icons="$data/icons/hicolor"
for source_icon in assets/icons/hicolor/*/apps/airarco*; do
  install -Dm644 "$source_icon" "$icons/${source_icon#assets/icons/hicolor/}"
done
for panel in light dark; do
  for size in 16 20 22 24 32 48 64; do
    install -Dm644 "assets/icons/tray/$panel-panel-$size.png" "$icons/${size}x$size/status/airarco-tray-$panel-panel.png"
  done
  install -Dm644 "assets/icons/tray/$panel-panel-regular.svg" "$icons/scalable/status/airarco-tray-$panel-panel.svg"
done
mkdir -p "$data/applications"
cat > "$data/applications/airarco.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=AirArco
Comment=Choose AirPlay audio outputs
Comment[es]=Elige las salidas de audio AirPlay
Exec="$exe"
Icon=airarco
Terminal=false
Categories=AudioVideo;Audio;Mixer;
Keywords=Sonos;AirPlay;PipeWire;PulseAudio;
StartupNotify=false
Actions=Toggle;Quit;

[Desktop Action Toggle]
Name=Toggle audio panel
Name[es]=Mostrar u ocultar panel de audio
Exec="$exe" --toggle

[Desktop Action Quit]
Name=Quit AirArco
Name[es]=Salir de AirArco
Exec="$exe" --quit
DESKTOP
if have gtk-update-icon-cache; then gtk-update-icon-cache -qtf "$icons" || true; fi
if have update-desktop-database; then update-desktop-database -q "$data/applications" || true; fi
echo "Installed $exe. Launch AirArco from the application menu or run $exe --toggle."
