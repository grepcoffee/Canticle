# Canticle

[![Build](https://github.com/grepcoffee/Canticle/actions/workflows/build.yml/badge.svg)](https://github.com/grepcoffee/Canticle/actions/workflows/build.yml)
[![License: GPL-3.0-only](https://img.shields.io/badge/license-GPL--3.0--only-blue.svg)](LICENSE)

Worship presentation software for macOS, written in Rust.

Church media teams use Canticle to build a service plan, put lyrics, scripture and media on
the audience and stage screens, and run the service live. It is a native app (egui + wgpu)
that started as a rewrite of [FreeShow](https://github.com/ChurchApps/FreeShow) and reads and
writes FreeShow's library format, so shows and plans can be imported.

**[User guide](https://grepcoffee.github.io/Canticle/guide/)**: install Canticle, build a plan,
set up screens and run Sunday morning.

**Status: alpha (`0.1.0-alpha.17`).** Expect rough edges. The library is backed up every day
(see [Backups](#backups)). Release notes are on the [Releases](../../releases) page.

![Canticle with a service plan open](docs/screenshots/plan.png)

## Features

- **Plans, shows and live control** with separate audience and stage outputs, assigned to
  displays or run as virtual windows; continuous plan view that advances across items
- **Planning Center**: sign in, pull upcoming plans from the toolbar, and build missing songs
  from the arrangement's lyrics or from lyrics found online (title and author only)
- **Smart**: on-device speech recognition finds the scripture being read and follows the
  song being sung; audio stays on the Mac
- **Imports** from FreeShow, ProPresenter 6 and 7 (including songs in `.probundle` files), OpenLP, OpenSong and EasyWorship libraries, plus
  SongSelect, ChordPro, plain and rich text, PDF, PowerPoint and image folders
- **Lyrics layout**: lines per slide with automatic fitting; lower-third, black box and
  black-lines styles; multi-language songs
- **Auto-advance** that follows the singing (with Smart) or runs on timers
- **Stage display** with clock, current/next slide, countdowns, messages and song key
- **CCLI**: song credits on screen and a song usage report exported as CSV
- **Outputs to other apps**: NDI (needs NDI Tools) and Syphon; drives a hidden
  Resolume Arena for LED walls and effects
- **MIDI** control with Learn
- **Bibles**: XML Bibles (Zefania, OSIS, OpenSong, Beblia) and YouVersion
- **Phone remote** on the same network: off by default and protected by a 6-digit PIN. You can
  also issue view, control or planner sessions that expire and can be revoked. A planner
  session can reorder the open plan, add a library song, or remove an item, and cannot
  change the live slide. It is plain HTTP, so use a trusted staff network, not guest Wi-Fi.
- Printable service order, native macOS menu bar, Settings window and keyboard shortcuts
- Twenty public-domain hymns bundled as examples (Malayalam with English titles)

| | |
|---|---|
| ![Presenting live to the audience output](docs/screenshots/live.png) | ![Smart detecting John 3:16 from what was said](docs/screenshots/smart.png) |
| **Live**: click a slide to present; next/previous carries on through the whole plan | **Smart**: scripture detected from the spoken service, ready to present or queue |
| ![Slide editor](docs/screenshots/editor.png) | ![Planning Center settings](docs/screenshots/planning-center.png) |
| **Edit**: slide editor with position, font, size and colour | **Planning Center**: connect in Settings; the toolbar button pulls upcoming plans |

Screenshots use a demo library of public-domain hymns.

## Install

Download the `.dmg` (drag to Applications) or `.pkg` (installer) from
[Releases](../../releases). A `.zip` and `SHA256SUMS.txt` are attached too, and the same files
are published to GitHub Packages:

```sh
oras pull ghcr.io/grepcoffee/proworship:latest   # or :0.1.0-alpha.17
```

Canticle is ad-hoc signed and not notarized, so macOS blocks the first launch. Open it once,
then go to **System Settings → Privacy & Security** and click **Open Anyway** (macOS 15 no
longer offers right-click → Open for this). Or clear the quarantine flag for a build you
downloaded from this repository's Releases page:

```sh
xattr -dr com.apple.quarantine /Applications/Canticle.app
```

**Windows and Linux (experimental):** download
`Canticle-<version>-windows-x86_64.zip` (unzip and run `Canticle.exe`),
`Canticle-<version>-linux-x86_64.tar.gz` / `.AppImage`, or, on 64-bit ARM Linux (Raspberry Pi 5
and similar), `Canticle-<version>-linux-aarch64.tar.gz` / `.AppImage` (`chmod +x` and run). These builds are
unsigned, so Windows SmartScreen asks once (**More info → Run anyway**). The library lives in
`%APPDATA%\ProWorship` on Windows and `~/.local/share/ProWorship` on Linux; saved sign-ins and
API keys use Windows Credential Manager or the Secret Service (GNOME Keyring, KWallet).
Syphon and the native menu bar are macOS-only. Linux and Windows release builds bundle
GPL `ffmpeg`/`ffprobe` next to the Canticle executable; macOS release builds use `ffmpeg`
and `ffprobe` from your `PATH` because the available static Mac asset was not redistributable.
NDI output uses an installed NDI 5/6 runtime. The
[install guide](https://grepcoffee.github.io/Canticle/guide/install.html) has step-by-step
screenshots.

### Formerly ProWorship

Canticle was called ProWorship. Libraries, settings, sign-ins and Arena/NDI/Syphon setup carry
over: the data folder is still `~/Library/Application Support/ProWorship`. Installing Canticle
adds `Canticle.app` next to the old app, which can be deleted once Canticle has opened your
library. See [Legacy compatibility identifiers](docs/ARCHITECTURE.md#legacy-compatibility-identifiers).

### Backups

Canticle backs up songs, plans and setup once a day, and before a Planning Center update, an
import or a restore, into `ProWorship Backups` inside the data folder. It keeps the last 7
days, 4 weeks, and the last 5 of each kind taken before an operation. Media, audio and Bibles
are not included. Restore from **Settings › Backups** (or **File › Restore from Backup…**); the
current library is backed up first, so a restore can be undone.

### If something goes wrong

- Crash reports are saved to `~/Library/Logs/ProWorship/`; the next launch says where. Please
  attach one to a bug report.
- If a slide edit cannot be saved during a service, Canticle keeps going and saves a copy in
  `proworship-unsaved-edits/` inside the data folder.

## Build from source

Requirements: macOS on Apple Silicon, Rust stable (`rustup`), and the Xcode Command Line
Tools (`xcode-select --install`). Windows (MSVC, with
`RUSTFLAGS="-C target-feature=+crt-static"`) and Linux also build with
`cargo build -p canticle-app --release`; Linux needs `libasound2-dev`, `libudev-dev` and
`pkg-config`. The first build downloads sherpa-onnx's prebuilt static
libraries for speech recognition. FFmpeg (`brew install ffmpeg`) is optional when running from
source; without it video backgrounds and a few tests are skipped.

```sh
git clone https://github.com/grepcoffee/Canticle.git
cd Canticle
cargo run -p canticle-app --release                # run the app from source
cargo run -p xtask -- try                          # sample service in a throwaway library
cargo run -p xtask -- bundle --release             # -> target/release/Canticle.app
cargo run -p xtask -- dmg --release                # -> target/release/Canticle-<version>.dmg
cargo run -p xtask -- pkg --release                # -> target/release/Canticle-<version>.pkg
```

`cargo run -p xtask -- try` opens Canticle on a temporary library with a sample Sunday
service of public-domain hymns. Remote control and network features stay off, and your
real library is not used. Close the window to finish.

`cargo run -p canticle-app -- --help` lists command-line options, such as `--config-dir PATH`
to run against a separate library instead of your real one, and `--sample` to seed that
folder with the same sample service.

Optional build-time settings (release CI sets them from repository secrets):

- `PROWORSHIP_PCO_CLIENT_ID`: bundled Planning Center OAuth Client ID. Without it users can
  enter their own in Settings › Planning Center › Advanced (redirect URI
  `http://127.0.0.1:23945/callback`).
- `PROWORSHIP_YOUVERSION_APP_KEY` (or a gitignored `youversion.appkey` file at the workspace
  root): enables YouVersion online Bibles.

Run-time switch for automation: `PROWORSHIP_SMOKE_QUIT_AFTER_SECS=N` closes the window normally
N seconds after launch. CI's launch smoke test uses it to start each packaged Linux and
Windows build under a throwaway data folder, screenshot the main window, and check that the
app quits cleanly (screenshots are uploaded as the `launch-smoke-*` workflow artifacts).

## Testing

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Tests use temporary directories and public-domain content only, and need no network or AI
provider. GPU tests skip without an adapter and FFmpeg tests skip without `ffmpeg` on `PATH`.
The Syphon round-trip test runs after `cargo run -p xtask -- syphon` has built the framework.
CI runs all three commands on macOS for every pull request.

## Architecture

A Cargo workspace of focused crates around one app crate:

| Crate | Role |
|---|---|
| `canticle-app` | The `canticle` binary: egui UI, output windows, app state, glue |
| `canticle-model` | Show / slide / layout / plan data model, FreeShow-JSON compatible |
| `canticle-store` | Persistence: atomic writes, forward-compatible saves, backups |
| `canticle-styles` | Item position schema over FreeShow's inline CSS styles |
| `canticle-import` | Importers for other presentation apps and file formats |
| `canticle-compositor` | wgpu renderer for slides, backgrounds, overlays, transitions |
| `canticle-effects` | Particle effects (snow, stars, ...) used by the compositor |
| `canticle-capture` | NDI and Syphon output |
| `canticle-devices` | MIDI, HID and OSC I/O |
| `canticle-resolume` | Drives Resolume Arena over REST/OSC |
| `canticle-remote-server` | Phone remote: axum HTTP + WebSocket, PIN, sessions, mDNS |
| `canticle-cloud` | Planning Center, YouVersion, online lyrics search |
| `canticle-ai` | Scripture detection, song/sermon following, optional LLM clients |
| `canticle-stt` | On-device speech-to-text (sherpa-onnx) |
| `xtask` | Build tooling: `.app` bundle, `.dmg`, `.pkg`, Syphon framework, sample-service `try` |

[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) covers the data flow from library to outputs,
threading, persistence, each integration, and known refactor opportunities.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md).

## Releasing

Set `version` in the workspace `Cargo.toml`, then push a matching tag. GitHub Actions builds
the macOS, Linux x86_64/aarch64, and Windows packages, attaches them to a GitHub release and
pushes them to GitHub Packages:

```sh
git tag v0.1.0-alpha.17 && git push origin v0.1.0-alpha.17
```

## Vision

![Canticle app icon](assets/icon/canticle-256.png)

Technology should support worship, not distract from it: every transition, slide and moment
should work together so the congregation can stay focused on what matters. The logo is a C
written as one calligraphic stroke with a quiet gold arc inside, open to the right: the
service carried forward from worship to Scripture, from prayer to the message.

## License

GPL-3.0-only, like FreeShow. See [LICENSE](LICENSE) and
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md). Bebas Neue is bundled under the SIL Open
Font License (`crates/canticle-app/assets/fonts/OFL.txt`). Linux and Windows release builds
include GPL FFmpeg and carry its license and build notes; macOS release builds use FFmpeg
installed on `PATH`.
