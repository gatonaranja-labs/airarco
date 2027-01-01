<p align="center">
  <img src="assets/brand/readme.png" width="480" alt="AirArco">
</p>

# AirPlay for Linux and Windows

Cast a video file, a direct media URL or a screen from your system tray. AirArco also sends desktop audio to one or more AirPlay speakers. The app uses Rust and GPUI. Its interface is in Spanish.

## Cast a video

1. Connect the computer and receiver to the same network. Wake the TV and enable AirPlay.
2. Click the AirArco tray icon. Click the display icon next to Settings. It discovers video receivers when opened and refreshes while visible.
3. Select the display. Choose **Abrir archivo** for a local video, **Abrir enlace** for a direct HTTP or HTTPS media URL, or **Duplicar pantalla** for experimental screen sharing. For sharing, the browser opens a local page and asks you to choose a tab, window or screen. Available sound sources depend on the browser and OS.
4. If prompted, enter the code shown on your TV in the local dialog. You can also use **Enlazar pantalla** to initiate pairing. The [tvpipe Rust library](https://docs.rs/tvpipe/0.4.1/tvpipe/) handles the protocol and saves pairings in its per-user AirArco configuration directory.
5. Closing the popup keeps playback running. Reopen the video controls and click **Detener**, or choose **Detener vídeo** from the tray menu.

Try an H.264 MP4 with AAC audio first. Direct video links must lead to playable media. Streaming-service pages, protected content and receivers that require FairPlay are unsupported. Audio-only speakers stay in the audio controls. A display advertising AirPlay may still reject a connection. If the display is asleep or unreachable, wake it, confirm both devices can communicate on the local network and refresh.

## Windows x86-64

Download [airarco-windows-x86_64.zip](https://github.com/gatonaranja-labs/airarco/releases/latest/download/airarco-windows-x86_64.zip), extract the folder and open `airarco.exe`. The published v0.3.0 binary supports video only. The Windows audio and update controls described below are in the next feature release. They require that build once.

1. Click the tray icon to discover nearby speakers. For system audio, leave **Ajustes → Fuente de audio** on **Salida predeterminada**. To isolate an application, choose an existing virtual playback device and direct that application to the same device in Windows Volume Mixer. Source selection lasts for the tray session.
2. Click a speaker or use **Varias salidas**, select speakers, then choose **Reproducir en…**. Drag the level or click the speaker symbol to mute. Closing the popup keeps audio playing. Click **Este equipo** or use **Detener audio** in the tray menu to stop capture.
3. **Agrupación Sonos** uses one AirPlay stream and local group controls when every selected room is identified. The first selected room normally leads. Grouping may interrupt TV sound. Stopping releases rooms added by AirArco that still belong to its group. Use **Detener y separar grupo** to retry if a room was offline. Pre-existing groups and external playback queues are not recreated.
4. For tray updates, choose **Ajustes → Instalar para este usuario** once from the portable copy. AirArco copies the executable into `%LOCALAPPDATA%\Programs\AirArco` without overwriting an existing install, then restarts in the tray. Use this installed copy or enable **Iniciar con Windows**. **Búsqueda automática** checks stable GitHub releases at startup and daily. Choose **Actualizar a v…** from Settings or the right-click menu to download, verify and restart. Stop active sessions before updating. A failed launch restores the previous executable. No administrator access or GitHub login is needed.

**Audio behavior.** WASAPI shares the chosen playback mix, including notifications and any calls on that output. Only selecting a receiver starts capture. The PC can still play locally. Use a silent virtual output for remote-only listening. AirArco does not install a driver, change Windows' default device or record a microphone. **Este equipo** controls the Windows default output. Exclusive or protected audio can be unavailable. An explicitly selected device that disappears is retried for ten seconds without switching to another output.

**Receivers.** Use a trusted private IPv4 network with multicast DNS and allow AirArco on the private network if Windows asks. The sender uses [cidermill-airplay 0.12.0](https://crates.io/crates/cidermill-airplay/0.12.0) (GPL-3.0-or-later) for realtime stereo ALAC. It supports AirPlay 2 receivers accepting transient sessions and legacy RAOP receivers accepting unencrypted audio. Speaker PIN, password and Home-only restrictions can prevent playback. Video pairing is separate. Independent destinations share a timeline, but latency and synchronization depend on the receiver. Sonos hardware controls use local network access on TCP 1400.

For video use Direct3D, Windows PowerShell and a modern browser. For URLs and format conversion, [install FFmpeg](https://ffmpeg.org/download.html) 6 or later with FFprobe on PATH and restart AirArco. For a source build use stable Rust 1.100 or newer, x64 MSVC, Visual Studio C++ Build Tools and a Windows SDK containing `fxc.exe`. Run `cargo build --release --locked`.

To remove AirArco, stop playback, disable **Iniciar con Windows**, quit the tray agent and remove its application folder. Preferences and managed group state are in `%LOCALAPPDATA%\AirArco`.

## Install

### Linux

On x86-64 Linux with glibc, run this command in a terminal as your regular desktop user.

```sh
curl -fsSL https://github.com/gatonaranja-labs/airarco/releases/latest/download/install.sh | bash
```

Open **AirArco** from the application menu or run `~/.local/bin/airarco`. The installer uses public HTTPS downloads and verifies the archive against the release’s SHA256SUMS before extracting it. No GitHub account, GitHub CLI or Rust toolchain is required for the binary install.

To preview the installation, append `-s -- --dry-run` after `bash`. To skip system package and service changes, append `-s -- --no-deps`. You can also [download the installer or archive](https://github.com/gatonaranja-labs/airarco/releases/latest), review the script and run `bash install.sh` locally.

The installer detects PipeWire or PulseAudio and proposes packages for the following desktop distributions.

| Family | Package manager |
| --- | --- |
| Arch, CachyOS, Manjaro | pacman |
| Debian, Ubuntu, Linux Mint | apt |
| Fedora | dnf |

If dependencies are missing or Avahi needs to start, the installer asks before using sudo. Your computer may prompt for your local administrator password. The app, launcher and icons install for your user. Your existing audio server keeps running. Some newly installed services may need a new login. The installer leaves the firewall and login preferences alone.

| Option | Behavior |
| --- | --- |
| `--dry-run` | Print a plan without writing files or installing packages |
| `--audio pulse` or `--audio pipewire` | Select the dependency set manually |
| `--deps-only` | Prepare dependencies and skip the application install |
| `--no-deps` | Install the application with no package or service changes |
| `--yes` | Accept dependency and service prompts |
| `--debug` | Build the development profile in a source checkout |

### Other Linux systems and source builds

The archive targets x86-64 Linux with glibc. For other architectures, try a source build with recent stable Rust, Cargo, a native compiler, pkg-config, Clang, OpenSSL and development libraries for Wayland, X11, XCB, xkbcommon, xkbcommon-x11, Fontconfig and FreeType. On supported distributions, running the installer inside the checkout installs build dependencies, offers rustup if needed and runs `cargo build --locked --release`.

On other distributions or immutable desktops, install the runtime and audio requirements using native system tools, then use `./install.sh --no-deps`. You need Bash, coreutils, a recent `pactl` with JSON support, Avahi, and an audio server with RAOP modules. The desktop UI uses Vulkan, Fontconfig, FreeType, XCB, xkbcommon, xkbcommon-x11 and your display server's client libraries. GLib's gdbus and libnotify provide optional desktop integration.

For video, keep KDialog or Zenity, xdg-utils, avahi-browse, and FFmpeg with FFprobe available. FFmpeg 6 or newer with H.264 encoding is recommended for URLs and conversion. Upgrading an existing installation from the tray leaves system packages untouched, so add missing video tools with your package manager. The installer includes these dependencies for new Linux installations.

## Linux updates

Starting with **v0.2.0**, AirArco checks GitHub for a newer stable release about 10 seconds after launch and every 24 hours while running. If a check fails, it retries in an hour. When a release is available, AirArco shows its version in the tray menu and sends a desktop notification once per version where supported.

- Select **Actualizar a v…** in the tray menu or **Ajustes** to download, verify and restart AirArco. Installation always waits for your click.
- In **Ajustes**, turn off **Búsqueda automática** to stop scheduled checks. You can still use **Buscar actualizaciones** or **Volver a buscar** at any time. The command `airarco --check-updates` only reports the available version.
- If you're on v0.1.x, use the [installation command](#install) once to get the updater. Future updates require no installer, sudo or GitHub credentials.

In-app installation is for the user-owned executable at `~/.local/bin/airarco` on x86-64 Linux with glibc. Other installations show availability and leave upgrades to your package manager or build process. AirArco checks the archive against the SHA-256 digest from GitHub and tests the executable's version before replacing it atomically. It keeps the previous binary at `~/.local/bin/.airarco-previous` and restores it if launching the new executable fails. Updating leaves the audio server, system packages and preferences in place.

## Linux audio controls

- Start **AirArco** from your application launcher. Drag the title to move a standalone panel. Escape goes back or closes it. Closing the panel leaves the audio agent running.
- Click the tray icon to toggle the popup. The popup closes when it loses focus. Hosts that present a menu on left click offer **Abrir AirArco**. Select **Salir de AirArco** in settings or the tray menu to stop the agent.
- If your desktop has no tray, bind `~/.local/bin/airarco --toggle` to any shortcut or panel button. The launcher also provides toggle and quit actions where supported. On GNOME, [AppIndicator and KStatusNotifierItem Support](https://extensions.gnome.org/extension/615/appindicator-support/) is an optional way to add the icon.
- **Abrir al iniciar sesión** creates an XDG autostart entry. On minimal window managers that skip XDG autostart, add `~/.local/bin/airarco --tray` to your session startup commands. No systemd user service is required.

The tray uses the unboxed AirArco symbol in seven sizes. Set `AIRARCO_PANEL=light` or `AIRARCO_PANEL=dark` when starting the agent if the panel background differs from the desktop color scheme. Launchers use the separate navy and mint icon. The brand assets come from the AirArco Resonance kit.

AirArco uses StatusNotifierItem over D-Bus when available. X11 requests placement at the tray click when the host supplies coordinates. On Wayland only compositors exposing compatible placement protocols, such as Plasma, can anchor this panel directly to the icon. Other compositors choose the position. You can move the panel by dragging its title where the window manager permits. The dark glass surface stays readable when desktop blur is unavailable.

## Linux audio and discovery

Use one of these audio setups with Avahi running and the receivers on the same network.

- **PipeWire** with its PulseAudio compatibility server, session manager, RAOP discovery and sink modules, and command line tools including `pactl`, `pw-dump` and `pw-config`.
- **PulseAudio** with `pactl` supporting JSON output, `module-raop-discover`, `module-raop-sink` and `module-combine-sink`.

AirArco detects the running server. It tries to load RAOP discovery when the server, modules and Avahi are ready. On PipeWire it can add a user drop-in at `~/.config/pipewire/pipewire.conf.d/85-airarco.conf` if needed. With native PulseAudio it loads discovery for the current audio session. Use the settings button to check missing components. Package commands for Arch derivatives, Debian/Ubuntu and Fedora are suggestions for review. The running app never uses sudo or edits firewall rules. UFW diagnostics are optional and depend on readable kernel logs.

**Playback** — Pick an output by name, drag its slider or click its speaker to mute. Use **Reproducir en ambos** for two receivers or **Agrupar salidas** to choose a subset. Start playback in your usual application. AirArco switches the default output and moves ordinary playback streams from the previous default. Applications pinned to other devices may require manual routing. Use **Este equipo** for local playback.

**Multiple receivers** — AirArco creates a temporary combined output. Synchronization depends on the audio server, receivers and network. When all selected destinations can be identified as locally controllable Sonos rooms, **Usar grupos Sonos** can use native grouping instead. This needs network metadata that is typically available with PipeWire. The agent checks the group when streaming starts. Grouping can interrupt TV audio. **Separar grupo Sonos** removes rooms that AirArco added if they still have the same coordinator. It cannot restore external sources or music queues.

**Scope** — AirArco controls audio receivers that the selected RAOP backend can open. The RAOP audio path has separate compatibility limits. Pairing a display for video does not enable audio pairing for an unsupported speaker.

## Commands and tests

On Linux, run `airarco video-list` to list video receivers. Use the exact display name, quoted if it contains spaces.

```sh
airarco cast "Living Room" ./movie.mp4
airarco cast "Living Room" "https://example.org/video.mp4"
airarco pair "Living Room"
airarco mirror "Living Room"
```

Use the popup for private URLs to keep them out of shell history. The following commands cover the Linux audio agent and development tests.

`airarco status` prints JSON with device IDs and setup information. Other commands include `setup`, `route ID...`, `mix ID...` (force a combined output), `volume ID 0-100`, `mute ID true|false`, `release`, `--tray`, `--toggle`, `--quit` and `--panel` (standalone view).

```sh
cargo build --locked
cargo test --locked
cargo clippy --locked --all-targets --no-deps -- -D warnings
./tests/virtual.sh
AIRARCO_SERVER=pulse ./tests/virtual.sh
./tests/desktop.sh
./tests/video.sh
```

The video tests use a generated silent clip, a loopback HTTP server and a local capture consent page. They require FFmpeg with libx264, Python 3 and Cargo. The audio tests use private audio servers, a silent stream and simulated speakers. They need jq, D-Bus, pactl, pacat and either PipeWire with WirePlumber or PulseAudio. The desktop tests use Xvfb, Openbox, xprop, xmessage, a recent Weston with headless fake seat support, weston-simple-shm, procps and software Vulkan (Mesa Lavapipe). Set `AIRARCO_BIN` to an absolute executable path to test a packaged build.

The `compat/xattr` adapter lets GPUI's archive dependency call xattr 1.x on Linux.

See [Git Flow and releases](CONTRIBUTING.md) for branch conventions, packaging and GitHub Actions.

## Remove on Linux

Separate managed groups, select a local output, disable **Abrir al iniciar sesión** and quit. Remove `~/.local/bin/airarco` and, if present, `~/.local/bin/.airarco-previous`. Under your XDG data directory (usually `~/.local/share`), remove `applications/airarco.desktop` and the AirArco launcher and tray icons under `icons/hicolor/`. Preferences and group state live under the XDG config and state directories in `airarco/`. Remove the PipeWire drop-in only if AirArco created it and you want to stop discovery next session.
