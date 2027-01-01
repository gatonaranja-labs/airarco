<p align="center">
  <img src="assets/brand/readme.png" width="480" alt="AirArco">
</p>

# AirPlay for Linux and Windows

Send desktop audio to speakers or cast a video to a display from one tray menu. AirArco is a free software project built with Rust and GPUI. The interface is in Spanish.

[Install on Linux](#install) · [Get the Windows app](#windows-x86-64) · [Compatibility](#current-compatibility) · [Roadmap](#roadmap)

**Development build.** This branch includes the new casting engine and unified controls. The public installer and download links fetch the [latest stable release](https://github.com/gatonaranja-labs/airarco/releases/latest). The Windows v0.3.0 package supports video only. Build this branch from source to try unreleased changes.

## Features

- **One device list.** Speakers, displays and local audio outputs have distinct icons. A receiver with audio and video can show both controls in one row. Right-click the tray icon for device shortcuts, grouping controls where available, and updates.
- **Audio routing.** Adjust volume, mute individual outputs and play on multiple AirPlay receivers, including mixed brands.
- **Casting.** Drop a video into the file prompt, browse for it, paste a direct media URL or share a screen with browser consent.
- **Discovery and pairing.** AirArco browses AirPlay and RAOP using multicast DNS. An **Enlazar** badge identifies displays that need pairing. The PIN and password fields are masked by default.
- **Desktop integration.** The popup closes on focus loss while the tray agent keeps playing. Translucent panels request compositor blur on compatible desktops. Updates always wait for confirmation before installation.

## Cast a video

1. Wake the display, enable AirPlay and connect both devices to a trusted private IPv4 network. Enable multicast DNS and allow AirArco on that network.
2. Click the tray icon. Choose the row with a TV icon. If you see **Enlazar**, click it or choose a video action to start pairing automatically. Check the display name before entering the PIN or password in AirArco.
3. Choose **Archivo** to drag or pick a file, **Enlace** to paste a direct HTTP or HTTPS URL, or **Duplicar** to select a tab, window or screen in your browser. For sound, leave **Compartir audio** checked and enable audio in the browser picker. If no browser audio is available, the page keeps your selection. Choose **Compartir audio del equipo** to send everything playing on the default output, including calls and notifications, or **Continuar solo con vídeo** to share silently. To share only tab audio, select that tab with audio enabled in a compatible browser.
4. Close the popup without interrupting playback. The panel shows **Vídeo y audio** or **Solo vídeo** with elapsed time for mirrored files. Choose **Detener vídeo** in the panel or right-click menu to stop.

When a paired display advertises both playback modes but rejects the direct playback request as unsupported, AirArco tries H.264 mirroring once. Cancellation, access denials and interruptions after playback starts never trigger that retry. For mirrored files, AirArco tries the default soundtrack first, then another decodable track. For best compatibility use H.264 video and stereo AAC-LC in an MP4 file.

Pairing credentials from earlier releases are not imported. Expect to pair once after upgrading. Verified identities are stored per user under `$XDG_CONFIG_HOME/airarco/pairings` (default `~/.config/airarco/pairings`) or `%LOCALAPPDATA%\AirArco\pairings`. Use **Volver a enlazar** if the display forgets the sender.

For direct playback the receiver gets the media URL, including its query parameters. For a local file, AirArco opens a temporary HTTP endpoint restricted to the receiver IP and the selected file. It closes when playback ends. Only share links and files you trust the receiver to access.

### TV audio without a picture

Open a compatible display and choose **Solo audio**. On Linux, when a paired AirPlay 2 display advertises audio but the sound server has no matching RAOP output, AirArco can stream the default playback mix directly with the display's verified identity. This includes other apps and notifications. Local playback continues. **Detener audio** ends the stream. This direct TV path is separate from the Linux combined output and does not open a screen picker. For displays already listed as audio outputs, including on Windows, the normal audio route and volume controls apply. Display discovery alone does not imply audio support.

## Multiroom

Use **Reproducir en ambos** or **Agrupar salidas** on Linux and **Varias salidas** on Windows. The tray menu also offers **Reproducir en todos**. A checkmark identifies active outputs and the light fill indicates volume. Click the percentage to adjust or mute an output without switching rooms. Each destination must be accessible to the platform's audio backend. Pairing or access restrictions still apply.

AirArco recognizes [AirPlay group advertisements](https://github.com/lmcgartland/airplay2-rs/blob/master/AIRPLAY_2_SPEC.md) by group UUID (`gid`). If two or more outputs match unambiguously, the panel and tray offer a shortcut with the available count and the public name when available. The shortcut selects those outputs. It does not change the receiver's own groups. You can also combine independent outputs without any group metadata.

PipeWire or PulseAudio creates a temporary combined output on Linux. Windows feeds the selected senders from one WASAPI stream with a common playback timeline. Different receivers can introduce different delays. **Preferir grupos nativos** can additionally manage compatible Sonos rooms. When mixing brands, select all members of an existing Sonos group. AirArco sends one stream to its verified coordinator and a separate stream to each independent destination. A partial or inconsistent group requires a refresh or a new selection.

## Current compatibility

| Area | Support in this branch | Limits |
| --- | --- | --- |
| Linux audio | PipeWire with PulseAudio compatibility or PulseAudio, RAOP, Sonos control | Requires the relevant discovery modules and network access |
| Windows audio | WASAPI loopback, transient and paired AirPlay 2 ALAC, compatible unencrypted RAOP, Sonos control | Local playback continues. Protected or exclusive audio may be unavailable |
| Linux desktop | X11 and Wayland, StatusNotifierItem, standalone launcher | Position and blur depend on the compositor. A tray extension may be needed on GNOME |
| Windows desktop | x86-64, native tray menu, per-user installation and updates | Native Windows builds run in CI. Physical audio output requires device testing |
| Direct video | Compatible AirPlay URL receivers, local files with HTTP seeking | The receiver must support the format. Subscription pages and protected streams are unsupported |
| Mirrored media | H.264 passthrough and 44.1 kHz stereo ALAC on one clock | AAC-LC mono/stereo, supported ALAC, MP3 and PCM tracks. No HEVC conversion or FairPlay sender support |
| Roku | Linux discovery, PIN pairing, reconnection and a five-second H.264 clip with clean tones and matching flashes confirmed on one Roku | Other models, Windows playback and long sessions need hardware testing |
| Screen sharing | Browser capture with WebCodecs H.264 over a temporary loopback page | Browser sound or explicit desktop mix via `parec` on Linux and WASAPI on Windows. Keep the sharing tab open |

**Choosing a receiver.** AirArco uses advertised capabilities, so the same controls can work with TVs, set-top boxes, speakers, soundbars and AV receivers from different brands. A TV can support video, mirroring or both. Audio-only speakers appear without video actions. An AirPlay receiver is required. Chromecast-only, Miracast-only, DLNA-only and Bluetooth-only devices do not accept an AirPlay stream.

**What the tests cover.** A local software receiver checks the sender's timestamps within 5 ms at two points for both AAC and MP3 soundtracks, including the retry from direct playback. AirArco reads short single-entry MP4 edits for encoder delay. Complex edit lists can affect timing. The physical Roku result is a viewer's sync check. TV image processing, external soundbars, Wi-Fi and receiver buffering can still affect timing. A separate MP4 test checks that center-channel dialogue in a 5.1 ALAC mix reaches both stereo channels. Surround AAC requires a compatible alternate track or receiver-native playback.

The sender uses [cidermill-airplay](https://crates.io/crates/cidermill-airplay/0.12.0) for protocol operations and [Symphonia](https://crates.io/crates/symphonia) for media parsing and soundtrack decoding. Normal playback needs no FFmpeg installation. The browser handles screen selection and encoding. A display appearing in discovery does not guarantee that it accepts this sender.

## Roadmap

- Validate stream setup, audio timing and disconnect recovery across physical Roku and other AirPlay displays.
- Test Windows audio routing, live Sonos groups and updates on more hardware.
- Improve format diagnostics, seeking and playback controls for compatible receivers.
- Expand accessibility and localization in the shared tray interface.

## Windows x86-64

Download [airarco-windows-x86_64.zip](https://github.com/gatonaranja-labs/airarco/releases/latest/download/airarco-windows-x86_64.zip), extract the folder and open `airarco.exe`. Use the source build below for the unified controls until the next release.

1. Click the tray icon to discover nearby speakers. For system audio, leave **Ajustes → Fuente de audio** on **Salida predeterminada**. To isolate an application, choose an existing virtual playback device and direct that application to the same device in Windows Volume Mixer. Source selection lasts for the tray session.
2. Click a speaker or use **Varias salidas**, select speakers, then choose **Reproducir en…**. Click the volume percentage to reveal the slider and mute button. Closing the popup keeps audio playing. Click **Este equipo** or use **Detener audio** in the tray menu to stop capture.
3. **Preferir grupos nativos** uses one AirPlay stream and local group controls when every selected room is identified. The first selected room normally leads. Grouping may interrupt TV sound. Stopping releases rooms added by AirArco that still belong to its group. Use **Detener y separar grupo** to retry if a room was offline. Pre-existing groups and external playback queues are not recreated.
4. For tray updates, choose **Ajustes → Instalar para este usuario** once from the portable copy. AirArco copies the executable into `%LOCALAPPDATA%\Programs\AirArco` without overwriting an existing install, then restarts in the tray. Use this installed copy or enable **Iniciar con Windows**. **Búsqueda automática** checks stable GitHub releases at startup and daily. Choose **Actualizar a v…** from Settings or the right-click menu to download, verify and restart. Stop active sessions before updating. A failed launch restores the previous executable. No administrator access or GitHub login is needed.

**Audio behavior.** WASAPI shares the chosen playback mix, including notifications and any calls on that output. Only selecting a receiver starts capture. The PC can still play locally. Use a silent virtual output for remote-only listening. AirArco does not install a driver, change Windows' default device or record a microphone. **Este equipo** controls the Windows default output. Exclusive or protected audio can be unavailable. An explicitly selected device that disappears is retried for ten seconds without switching to another output.

**Receivers.** Use a trusted private IPv4 network with multicast DNS and allow AirArco on the private network if Windows asks. The sender uses [cidermill-airplay 0.12.0](https://crates.io/crates/cidermill-airplay/0.12.0) (GPL-3.0-or-later) for realtime stereo ALAC. AirPlay 2 audio uses a saved verified identity when available. Receivers advertising PIN or password protection prompt locally. A TV and speaker with the same AirPlay 2 identity can reuse one pairing. Other modern receivers must accept a transient session. Home-only devices remain restricted. Legacy receivers need unencrypted UDP with 44.1 kHz stereo ALAC. AirArco keeps separate audio and video ports and never switches to clear audio after failed authentication. Independent destinations share a timeline, but latency and synchronization depend on the receiver. Sonos hardware controls use local network access on TCP 1400.

For video use Direct3D and a browser with WebCodecs for screen sharing. For a source build use stable Rust 1.100 or newer, x64 MSVC, Visual Studio C++ Build Tools and a Windows SDK containing `fxc.exe`. Run `cargo build --release --locked`.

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

On other distributions or immutable desktops, install the runtime and audio requirements using native system tools, then use `./install.sh --no-deps`. You need Bash, coreutils, a recent `pactl` with JSON support, `parec` for screen audio, Avahi, and an audio server with RAOP modules. The desktop UI uses Vulkan, Fontconfig, FreeType, XCB, xkbcommon, xkbcommon-x11 and your display server's client libraries. GLib's gdbus and libnotify provide optional desktop integration.

For video, use xdg-utils to open the browser and a desktop portal for the file picker. You can also drag a file into the prompt. Avahi provides an additional discovery path on Linux.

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

AirArco uses StatusNotifierItem over D-Bus when available. X11 requests placement at the tray click when the host supplies coordinates. On Wayland only compositors exposing compatible placement protocols, such as Plasma, can anchor this panel directly to the icon. Other compositors choose the position. You can move the panel by dragging its title where the window manager permits. The glass panel takes its tint from the desktop. The blur depends on compositor support and desktop effects settings. File, URL and credential prompts draw their own window controls.

## Linux audio and discovery

Use one of these audio setups with Avahi running and the receivers on the same network.

- **PipeWire** with its PulseAudio compatibility server, session manager, RAOP discovery and sink modules, and command line tools including `pactl`, `pw-dump` and `pw-config`.
- **PulseAudio** with `pactl` supporting JSON output, `module-raop-discover`, `module-raop-sink` and `module-combine-sink`.

AirArco detects the running server. It tries to load RAOP discovery when the server, modules and Avahi are ready. On PipeWire it can add a user drop-in at `~/.config/pipewire/pipewire.conf.d/85-airarco.conf` if needed. With native PulseAudio it loads discovery for the current audio session. Use the settings button to check missing components. Package commands for Arch derivatives, Debian/Ubuntu and Fedora are suggestions for review. The running app never uses sudo or edits firewall rules. UFW diagnostics are optional and depend on readable kernel logs.

**Playback** — Pick an output by name, drag its slider or click its speaker to mute. Use **Reproducir en ambos** for two receivers or **Agrupar salidas** to choose a subset. Start playback in your usual application. AirArco switches the default output and moves ordinary playback streams from the previous default. Applications pinned to other devices may require manual routing. Use **Este equipo** for local playback.

**Multiple receivers** — AirArco creates a temporary combined output. Synchronization depends on the audio server, receivers and network. When all selected destinations can be identified as locally controllable Sonos rooms, **Preferir grupos nativos** can use native grouping instead. This needs network metadata that is typically available with PipeWire. The agent checks the group when streaming starts. Grouping can interrupt TV audio. **Separar grupo** removes rooms that AirArco added if they still have the same coordinator. It cannot restore external sources or music queues.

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
node --test tests/share.mjs
./tests/video.sh
```

The media fixtures use generated test patterns and quiet timing markers, a loopback HTTP server and a software AirPlay receiver. They require FFmpeg with libx264 and libmp3lame, Python 3 and Cargo. They verify PIN pairing, saved audio and video sessions, direct playback, stop, fallback, all 48 H.264 frames, the decoded tones and their timing. The browser tests use Node.js 20+ with simulated capture devices to check consent, missing browser audio, desktop mix selection, timestamps and loss of sound. These tests never play to a real display or speaker. The audio tests use private audio servers, simulated speakers and test streams. Set `AIRARCO_MONITOR_TEST` to the absolute path of the compiled Rust test binary to check the playback monitor on the private server. They need jq, D-Bus, pactl, pacat and either PipeWire with WirePlumber or PulseAudio. The desktop tests use Xvfb, Openbox, xprop, xmessage, a recent Weston with headless fake seat support, weston-simple-shm, procps and software Vulkan (Mesa Lavapipe). Run `bash tests/kwin.sh` with KWin Wayland to verify client-side decorations on the file, URL and credential prompts. Set `AIRARCO_BIN` to an absolute executable path to test a packaged build.

The `compat/xattr` adapter lets GPUI's archive dependency call xattr 1.x on Linux.

See [Git Flow and releases](CONTRIBUTING.md) for branch conventions, packaging and GitHub Actions.

## Remove on Linux

Separate managed groups, select a local output, disable **Abrir al iniciar sesión** and quit. Remove `~/.local/bin/airarco` and, if present, `~/.local/bin/.airarco-previous`. Under your XDG data directory (usually `~/.local/share`), remove `applications/airarco.desktop` and the AirArco launcher and tray icons under `icons/hicolor/`. Remove `doc/airarco/` from the same data directory if installed. Preferences and group state live under the XDG config and state directories in `airarco/`. Remove the PipeWire drop-in only if AirArco created it and you want to stop discovery next session.

## License

AirArco is free software. You can redistribute it and modify it under the [GNU General Public License](LICENSE) as published by the Free Software Foundation, either version 3 of the License or, at your option, any later version (SPDX `GPL-3.0-or-later`). AirArco comes without any warranty, including the implied warranties of merchantability and fitness for a particular purpose.

The [source repository](https://github.com/gatonaranja-labs/airarco) includes build scripts and the locked dependency versions. Get the corresponding source for a published binary from the matching tag on [Releases](https://github.com/gatonaranja-labs/airarco/releases). Release archives include the license and third-party notices. Third-party components retain their own licenses.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="./assets/gato-naranja/sello-proyecto-es-oscuro.svg">
  <img src="./assets/gato-naranja/sello-proyecto-es-claro.svg" width="250" alt="Un proyecto de Gato Naranja">
</picture>
