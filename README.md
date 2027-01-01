<p align="center">
  <img src="assets/brand/readme.png" width="480" alt="AirArco">
</p>

# AirPlay for Windows and Linux

AirArco sends desktop audio, local videos, direct media links and screen sharing to compatible AirPlay receivers from the system tray. It runs on **Windows x64** and **Linux x86-64**. The interface is in Spanish. AirArco is free software built with Rust and GPUI.

[Windows setup](#windows) · [Linux setup](#linux) · [Features](#features) · [Compatibility](#current-compatibility) · [Audio](#audio-and-volume) · [Video](#cast-a-video) · [Roadmap](#roadmap)

## Install

| Platform | Download | Start AirArco |
| --- | --- | --- |
| [Windows x64](#windows) | [Windows ZIP](https://github.com/gatonaranja-labs/airarco/releases/latest/download/airarco-windows-x86_64.zip) | Extract the folder and open `AirArco\airarco.exe` |
| [Linux x86-64 with glibc](#linux) | [Installer](https://github.com/gatonaranja-labs/airarco/releases/latest/download/install.sh) · [Linux archive](https://github.com/gatonaranja-labs/airarco/releases/latest/download/airarco-linux-x86_64.tar.gz) | Run the installer below and open **AirArco** from the application menu |

Both downloads come from the [latest stable release](https://github.com/gatonaranja-labs/airarco/releases/latest). Neither requires a GitHub account or GitHub CLI. Connect the computer and the receiver to the same trusted private IPv4 network, enable AirPlay on the receiver and allow multicast DNS.

> **Which version am I using?** [v0.4.0](https://github.com/gatonaranja-labs/airarco/releases/tag/v0.4.0) includes desktop audio, Sonos grouping, video and tray updates on both platforms. That version can still play audio locally on Windows and uses separate video controls. For URL playback and conversion in v0.4.0, install FFmpeg 6+ with FFprobe on PATH. The unified list, volume gestures, direct TV audio and local playback suppression below describe **this source tree**. See [Build from source](#build-from-source) to try changes before release.

### Windows

1. Extract the entire ZIP into a writable folder and run `airarco.exe`. Look in the taskbar's hidden icons if AirArco is not visible. Allow access to your private network if Windows asks. The interface requires Direct3D.
2. Open **Ajustes → Fuente de audio**. Keep **Salida predeterminada** for system audio. To share one app, select an existing virtual playback device and route the app to that device in Windows Volume Mixer. The choice lasts for the tray session.
3. Choose **Instalar para este usuario** once for in-app updates. AirArco copies the executable to `%LOCALAPPDATA%\Programs\AirArco` and restarts without administrator access. It leaves existing installations intact. **Iniciar con Windows** is optional.

### Linux

Run this command as your regular desktop user.

```sh
curl -fsSL https://github.com/gatonaranja-labs/airarco/releases/latest/download/install.sh | bash
```

Open **AirArco** from the launcher or run `~/.local/bin/airarco`. The installer verifies the release checksum, detects PipeWire or PulseAudio and offers missing packages on Arch, CachyOS, Manjaro, Debian, Ubuntu, Linux Mint and Fedora. It asks before using sudo for dependencies or Avahi. Your launcher, icons and app install per user.

<details>
<summary>Linux installer options and desktop integration</summary>

To preview the installation, append `-s -- --dry-run` after `bash`. To skip system package and service changes, append `-s -- --no-deps`. You can also [download the installer or archive](https://github.com/gatonaranja-labs/airarco/releases/latest), review the script and run `bash install.sh` locally.

| Option | Behavior |
| --- | --- |
| `--dry-run` | Print a plan without writing files or installing packages |
| `--audio pulse` or `--audio pipewire` | Select the dependency set manually |
| `--deps-only` | Prepare dependencies and skip the application install |
| `--no-deps` | Install the application with no package or service changes |
| `--yes` | Accept dependency and service prompts |
| `--debug` | Build the development profile in a source checkout |

- Start **AirArco** from your application launcher. Drag the title to move a standalone panel. Escape goes back or closes it. Closing the panel leaves the audio agent running.
- Click the tray icon to toggle the popup. The popup closes when it loses focus. Hosts that present a menu on left click offer **Abrir AirArco**. Select **Salir de AirArco** in settings or the tray menu to stop the agent.
- If your desktop has no tray, bind `~/.local/bin/airarco --toggle` to any shortcut or panel button. The launcher also provides toggle and quit actions where supported. On GNOME, [AppIndicator and KStatusNotifierItem Support](https://extensions.gnome.org/extension/615/appindicator-support/) is an optional way to add the icon.
- **Abrir al iniciar sesión** creates an XDG autostart entry. On minimal window managers that skip XDG autostart, add `~/.local/bin/airarco --tray` to your session startup commands. No systemd user service is required.

The tray uses the unboxed AirArco symbol in seven sizes. Set `AIRARCO_PANEL=light` or `AIRARCO_PANEL=dark` when starting the agent if the panel background differs from the desktop color scheme. Launchers use the separate navy and mint icon. The brand assets come from the AirArco Resonance kit.

AirArco uses StatusNotifierItem over D-Bus when available. X11 requests placement at the tray click when the host supplies coordinates. On Wayland only compositors exposing compatible placement protocols, such as Plasma, can anchor this panel directly to the icon. Other compositors choose the position. You can move the panel by dragging its title where the window manager permits. The glass panel takes its tint from the desktop. The blur depends on compositor support and desktop effects settings. File, URL and credential prompts draw their own window controls.

Use one of these audio setups with Avahi running and the receivers on the same network.

- **PipeWire** with its PulseAudio compatibility server, session manager, RAOP discovery and sink modules, and command line tools including `pactl`, `pw-dump` and `pw-config`.
- **PulseAudio** with `pactl` supporting JSON output, `module-raop-discover`, `module-raop-sink` and `module-combine-sink`.

AirArco detects the running server. It tries to load RAOP discovery when the server, modules and Avahi are ready. On PipeWire it can add a user drop-in at `~/.config/pipewire/pipewire.conf.d/85-airarco.conf` if needed. With native PulseAudio it loads discovery for the current audio session. Use the settings button to check missing components. Package commands for Arch derivatives, Debian/Ubuntu and Fedora are suggestions for review. The running app never uses sudo or edits firewall rules. UFW diagnostics are optional and depend on readable kernel logs.

</details>

## Features

- Open a single list of speakers, TVs and local outputs. Pair a display with a PIN or password from the tray.
- Listen on one receiver, combine compatible rooms across brands or choose a group already advertised on the network.
- Send a local file, paste a direct video link or share a tab, window or screen with explicit audio consent.
- Review available updates in the tray and choose when to install them.

## Current compatibility

| Feature | Windows x64 | Linux x86-64 |
| --- | --- | --- |
| System tray | Native tray, per-user install and optional login startup | StatusNotifierItem on Wayland and X11, standalone launcher and `--toggle` shortcut |
| Desktop audio | WASAPI loopback of the default or selected playback device | PipeWire with PulseAudio compatibility or native PulseAudio, with RAOP support |
| TV audio without video | Compatible AirPlay audio endpoints use the speaker path | RAOP outputs or direct audio to a paired AirPlay 2 display with audio support |
| Volume and mute | Per-stream gain or supported room controls | Sound server volume or supported room controls |
| Multiple rooms | One capture clock feeds multiple compatible receivers | Temporary combined output for compatible RAOP receivers |
| Native groups | Compatible Sonos rooms on the local network | Compatible Sonos rooms when the audio server exposes their network identity |
| Video and pairing | Local files, direct URLs, PIN or password, H.264 mirroring | Same features, with a portal or drag and drop for files |
| Screen sharing | WebCodecs browser, optional tab sound or default WASAPI mix | WebCodecs browser, optional tab sound or desktop mix via `parec` |
| Updates | Installed per-user copy, ZIP verification and restart | User installation in `~/.local/bin`, archive verification and restart |
| Validation | Native MSVC build, tests, executable smoke test and packaging in CI. Physical playback still needs verification | Automated audio and desktop tests. One physical Roku confirmed a short H.264 clip with matching tones and flashes |

**Choosing a receiver.** AirArco uses advertised capabilities, so the same controls can work with TVs, set-top boxes, speakers, soundbars and AV receivers from different brands. A TV can support video, mirroring or both. Audio-only speakers appear without video actions. An AirPlay receiver is required. Chromecast-only, Miracast-only, DLNA-only and Bluetooth-only devices do not accept an AirPlay stream.

**Receiver requirements.** AirPlay 2 audio on Windows uses a verified identity when available. Other modern receivers must accept a transient session. A TV and speaker with the same identity can share a pairing. Legacy Windows audio needs unencrypted UDP with 44.1 kHz stereo ALAC. Authentication failures never trigger a switch to clear audio. Linux RAOP support depends on the installed sound server. Home-only restrictions still apply.

## Audio and volume

1. Click the tray icon. Choose a speaker or the name of an audio-capable TV. Choose **Enlazar** if prompted. The right-click menu also lists devices and actions.
2. Play audio in your usual app. A spinner shows a pending connection. A check identifies the active output. Drag horizontally on an adjustable row to change the level. The fill and percentage follow the gesture. Click the check to mute and the muted speaker to restore sound.
3. When **Volumen en la TV** appears, use the TV remote. AirArco hides the slider when it cannot confirm volume control for that display. **Sin multiroom** identifies a direct TV stream that cannot join a group.
4. Close the panel to keep listening. Choose **Este equipo** to return to local playback or **Detener audio** to end a direct session.

### Where the sound goes

- **Windows** captures the chosen playback mix through WASAPI and temporarily mutes that endpoint. On normal stop it restores a mute it applied, preserving an existing mute. It leaves the system default and volume level in place. Some drivers also silence loopback when muted. Test the selected output if the receiver is silent. Protected or exclusive audio may be unavailable. A disconnected fixed source is retried for ten seconds without switching to another device.
- **Linux** moves ordinary playback streams from the previous default to the selected output. For a paired AirPlay 2 TV without a matching RAOP output, **Solo audio** uses a temporary silent output and sends its monitor to the TV. Stopping restores the previous output unless you chose another one. Apps pinned to a different output, calls and audio filters may use separate routing.
- Only start desktop audio when you intend to share the mix, including other apps and notifications on that output. AirArco uses playback devices and never selects a microphone.

## Multiroom

| Windows | Linux |
| --- | --- |
| Select **Varias salidas**, choose receivers and click **Reproducir en…**. | Select **Reproducir en 2 salidas** for two receivers or **Agrupar salidas** to choose a subset. |

You can combine different brands that expose compatible audio endpoints. The tray also offers **Reproducir en todos** when available. Direct TV sessions without a groupable output stay separate. Latency varies by receiver, audio server and network.

AirArco recognizes [AirPlay group advertisements](https://github.com/lmcgartland/airplay2-rs/blob/master/AIRPLAY_2_SPEC.md) by group UUID (`gid`). If two or more outputs match unambiguously, the panel and tray offer a shortcut with the available count and the public name when available. The shortcut selects those outputs. It does not change the receiver's own groups. You can also combine independent outputs without any group metadata.

**Preferir grupos nativos** can control compatible Sonos rooms via local TCP port 1400. Grouping can interrupt TV sound. When mixing brands, select all members of an existing group. AirArco sends one stream to its verified coordinator and one to each independent destination. Use **Separar grupo** on Linux or **Detener y separar grupo** on Windows to release rooms that AirArco added and that still have the same coordinator. External playback queues and previous sources cannot be recreated.

## Cast a video

1. Open the tray panel and choose **Vídeo** next to the TV or open the display row. Check the display name before entering a PIN or password. AirArco can prompt when you choose an action.
2. Choose **Archivo** to drop or browse for a local file, **Enlace** for a direct HTTP or HTTPS media URL, or **Duplicar** to choose a tab, window or screen in the browser. Keep the sharing page open. A browser that can encode H.264 with WebCodecs is required for screen sharing.
3. With **Compartir audio** checked, enable tab sound in the picker. If the browser cannot provide sound or confirm that local playback is muted, the selection stays open. Choose **Compartir audio del equipo** to send the default output, including other apps and notifications, or **Continuar solo con vídeo** to share silently.
4. The panel shows **Vídeo y audio** or **Solo vídeo** for mirrored files. Use **Detener vídeo** in the panel or tray menu to stop.

When a paired display advertises both playback modes but rejects the direct playback request as unsupported, AirArco tries H.264 mirroring once. Cancellation, access denials and interruptions after playback starts never trigger that retry. For mirrored files, AirArco tries the default soundtrack first, then another decodable track. For best compatibility use H.264 video and stereo AAC-LC in an MP4 file.

Pairing credentials from earlier releases are not imported. Expect to pair once after upgrading. Verified identities are stored per user under `$XDG_CONFIG_HOME/airarco/pairings` (default `~/.config/airarco/pairings`) or `%LOCALAPPDATA%\AirArco\pairings`. Use **Volver a enlazar** if the display forgets the sender.

For direct playback the receiver gets the media URL, including its query parameters. For a local file, AirArco opens a temporary HTTP endpoint restricted to the receiver IP and the selected file. It closes when playback ends. Only share links and files you trust the receiver to access.

### Adjust video sync for one display

When AirArco sends the picture and soundtrack itself, it can estimate an audio advance from the display's reported realtime output latency. It ignores missing, conflicting or out-of-range hints and keeps the original timing. This estimate cannot measure the delay between the TV's screen and speakers.

If audio arrives late, try a temporary advance with a familiar clip. Use the display's name from the tray. On Windows, replace `airarco` with `.\airarco.exe` in the app's directory.

```sh
airarco cast "Living Room" ./movie.mp4 --audio-advance-ms 120
```

To reuse a confirmed setting for files and links from the tray, run `airarco sync "Living Room" 120`. AirArco saves the value (0–250 ms) locally for that receiver. Use `airarco sync "Living Room"` to check it, `0` to disable compensation or `airarco sync "Living Room" auto` to remove the override. Screen sharing, audio-only sessions and videos decoded directly by the TV keep their own timing.

<details>
<summary>Formats, synchronization and test coverage</summary>

Direct playback depends on the receiver. For mirrored media, the sender passes through H.264 and sends 44.1 kHz stereo ALAC on a shared clock. It decodes supported AAC-LC mono or stereo, ALAC, MP3 and PCM soundtracks. HEVC conversion, streaming service pages and protected content requiring FairPlay are unsupported.

**What the tests cover.** A local software receiver checks the sender's timestamps within 5 ms at two points for both AAC and MP3 soundtracks, including the retry from direct playback. It also checks a 120 ms correction with the same AAC clip from a local file and a loopback HTTP URL. AirArco reads short single-entry MP4 edits for encoder delay. Complex edit lists can affect timing. The physical Roku result is a viewer's sync check. TV image processing, external soundbars, Wi-Fi and receiver buffering can still affect timing. A separate MP4 test checks that center-channel dialogue in a 5.1 ALAC mix reaches both stereo channels. Surround AAC requires a compatible alternate track or receiver-native playback.

The sender uses [cidermill-airplay](https://crates.io/crates/cidermill-airplay/0.12.0) for protocol operations and [Symphonia](https://crates.io/crates/symphonia) for media parsing and soundtrack decoding. Normal playback needs no FFmpeg installation. The browser handles screen selection and encoding. A display appearing in discovery does not guarantee that it accepts this sender.

</details>

## Updates

On either platform, **Búsqueda automática** checks for stable GitHub releases after startup and daily. **Buscar actualizaciones** runs a manual check. Stop active streams and choose **Actualizar a v…** in the tray menu or settings to download, verify and restart. Installation requires your confirmation. If the replacement fails to launch, AirArco restores the previous executable.

- **Windows** requires the installed user copy for updates. Reopen that copy after installation.
- **Linux** requires the user-owned executable at `~/.local/bin/airarco` on x86-64 glibc. Other installations can check availability. Use the original package manager or build process to upgrade those. A backup is kept at `~/.local/bin/.airarco-previous`.

## Roadmap

- Validate stream setup, audio timing and disconnect recovery across physical Roku and other AirPlay displays.
- Test Windows audio routing, live Sonos groups and updates on more hardware.
- Improve format diagnostics, seeking and playback controls for compatible receivers.
- Expand accessibility and localization in the shared tray interface.

## Build from source

Use the same checkout on both platforms. Keep the lockfile and run the commands from the repository root.

### Windows build

Use stable Rust for `x86_64-pc-windows-msvc`, Visual Studio C++ Build Tools and a Windows SDK containing `fxc.exe`. In a Developer PowerShell session, set `GPUI_FXC_PATH` if the shader compiler is outside PATH.

```powershell
$env:GPUI_FXC_PATH = (Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\fxc.exe" | Sort-Object FullName -Descending | Select-Object -First 1).FullName
cargo build --release --locked
cargo test --release --locked
python -X utf8 tests/windows.py
.\target\release\airarco.exe
```

The Python 3.11+ smoke test checks the Windows application manifest and executable version. [Windows CI](.github/workflows/windows.yml) also creates the ZIP and SHA-256 checksum.

### Linux build

For a Linux source build, use recent stable Rust, Cargo, a native compiler, pkg-config, Clang, OpenSSL and development libraries for Wayland, X11, XCB, xkbcommon, xkbcommon-x11, Fontconfig and FreeType. On supported distributions, running the installer inside the checkout installs build dependencies, offers rustup if needed and runs `cargo build --locked --release`.

On other distributions or immutable desktops, install the runtime and audio requirements using native system tools, then use `./install.sh --no-deps`. You need Bash, coreutils, a recent `pactl` with JSON support, `parec` and `module-null-sink` for desktop audio to a display, Avahi, and an audio server with RAOP modules. The desktop UI uses Vulkan, Fontconfig, FreeType, XCB, xkbcommon, xkbcommon-x11 and your display server's client libraries. GLib's gdbus and libnotify provide optional desktop integration.

For video, use xdg-utils to open the browser and a desktop portal for the file picker. You can also drag a file into the prompt. Avahi provides an additional discovery path on Linux.

### Linux commands and tests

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

## Uninstall

**On Windows**, stop playback, disable **Iniciar con Windows**, quit the tray agent and remove the app folder. Preferences, pairing files and managed group state live in `%LOCALAPPDATA%\AirArco`.

**On Linux**, separate managed groups, select a local output, disable **Abrir al iniciar sesión** and quit. Remove `~/.local/bin/airarco` and, if present, `~/.local/bin/.airarco-previous`. Under your XDG data directory (usually `~/.local/share`), remove `applications/airarco.desktop` and the AirArco launcher and tray icons under `icons/hicolor/`. Remove `doc/airarco/` from the same data directory if installed. Preferences and group state live under the XDG config and state directories in `airarco/`. Remove the PipeWire drop-in only if AirArco created it and you want to stop discovery next session.

## License

AirArco is free software. You can redistribute it and modify it under the [GNU General Public License](LICENSE) as published by the Free Software Foundation, either version 3 of the License or, at your option, any later version (SPDX `GPL-3.0-or-later`). AirArco comes without any warranty, including the implied warranties of merchantability and fitness for a particular purpose.

The [source repository](https://github.com/gatonaranja-labs/airarco) includes build scripts and the locked dependency versions. Get the corresponding source for a published binary from the matching tag on [Releases](https://github.com/gatonaranja-labs/airarco/releases). Release archives include the license and third-party notices. Third-party components retain their own licenses.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="./assets/gato-naranja/sello-proyecto-es-oscuro.svg">
  <img src="./assets/gato-naranja/sello-proyecto-es-claro.svg" width="250" alt="Un proyecto de Gato Naranja">
</picture>
