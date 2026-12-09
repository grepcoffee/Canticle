# ProWorship

Worship presentation software for macOS, written in Rust. ProWorship started as a native
rewrite of [FreeShow](https://github.com/ChurchApps/FreeShow) and reads and writes the
FreeShow data format, so an existing FreeShow library opens as it is.

**Status: Alpha 7 (`0.1.0-alpha.7`).** Expect rough edges. ProWorship backs up your
library every day (see [Backups](#backups)).

### What's new in Alpha 7

- Release builds ship FFmpeg/ffprobe for video backgrounds
- Restore one song or one plan from Settings › Backups
- Library notices use green / orange / red; phone remote checks Origin/Host
- Check for Updates in About and Settings › General
- CI actions pinned to commit SHAs

### Alpha 6

- Safer library restore (keeps every file, recovers if interrupted, blocks edits while it runs)
- Planning Center updates keep handmade song links and notes on older plans
- Remote control: turning it off always stops the server; global wrong-PIN limit; PIN is exactly 6 digits
- Crash reports hide your home folder path; setup files that are aliases recover properly
- Neutral-dark graphite theme

![ProWorship with a service plan open](docs/screenshots/plan.png)

## Features

- Shows, plans and a live control window with audience and stage outputs
- Planning Center: connect in Settings, pull upcoming plans from the toolbar, build missing
  songs from the arrangement's lyrics or from lyrics downloaded online (title and author only)
- Smart: on-device speech recognition that finds the scripture being read and follows the
  song being sung (audio stays on the Mac)
- Imports from FreeShow, ProPresenter 6, OpenLP, OpenSong and EasyWorship libraries, plus
  SongSelect, ChordPro, plain and rich text, PDF, PowerPoint and image folders
- CCLI: song credits on screen and a song usage report to export as CSV
- Lines per slide with automatic fitting, and lower-third, black box and black lines styles
- Auto-advance that follows the singing with Smart (or runs on timers) and can carry on through the whole plan
- Several countdowns, stage and audience messages, and the song key on the stage display
- MIDI control with Learn, and NDI output of the audience screen (needs NDI Tools)
- XML Bibles (Zefania, OSIS, OpenSong, Beblia) and a printable service order
- Remote control from a phone on the same network: off by default, protected by a 6-digit PIN. Use a staff network, not guest Wi-Fi — the PIN is sent unencrypted over HTTP, so anyone on the same network could read it.
- Twenty public-domain Malayalam songs bundled as examples
- Native macOS menu bar, Settings window and keyboard shortcuts

## Screenshots

| | |
|---|---|
| ![Presenting live to the audience output](docs/screenshots/live.png) | ![Smart detecting John 3:16 from what was said](docs/screenshots/smart.png) |
| **Live** — click a slide to present; next/previous carries on through the whole plan | **Smart** — scripture detected from the spoken service, ready to present or queue |
| ![Slide editor](docs/screenshots/editor.png) | ![Planning Center settings](docs/screenshots/planning-center.png) |
| **Edit** — slide editor with position, font, size and colour | **Planning Center** — connect in Settings; the toolbar button pulls upcoming plans |

Screenshots use a demo library of public-domain hymns.

## Download

Download from [Releases](../../releases):

- **`.dmg`**: open it and drag ProWorship into Applications.
- **`.pkg`**: double-click to install ProWorship into Applications (handy for
  installing on several Macs or with management tools).
- A `.zip` of the app and `SHA256SUMS.txt` are attached too.

The same files are published to GitHub Packages:

```sh
oras pull ghcr.io/grepcoffee/proworship:latest   # or :0.1.0-alpha.7
```

Every push to `main` also builds the app in GitHub Actions (see the run's artifacts).

The app is ad-hoc signed, not notarized. The first time, either right-click the app and
choose **Open**, or run:

```sh
xattr -dr com.apple.quarantine /Applications/ProWorship.app
```

### Video backgrounds

Release builds (the `.app` / `.dmg` / `.pkg`) ship `ffmpeg` and `ffprobe` inside the app,
so video backgrounds and motion loops work without installing anything else. FFmpeg is
GPL; its license file is at `ProWorship.app/Contents/Resources/FFmpeg.LICENSE`.

When you run from source (`cargo run`), ProWorship also looks on your `PATH`, in
`/opt/homebrew/bin`, `/usr/local/bin` and `~/.local/bin`. For local video testing without
a bundle, install FFmpeg with [Homebrew](https://brew.sh): `brew install ffmpeg`.

### Backups

ProWorship backs up your songs, plans and setup once a day, and before a Planning Center
update, an import or a restore. Backups are in a `ProWorship Backups` folder inside your
FreeShow data folder, apart from FreeShow's own `Backups` folder. It keeps the last 7
days, 4 weeks, and the last 5 of each kind taken before an operation. Media, audio and Bibles aren't
included.

To restore, open **Settings › Backups** (or **File › Restore from Backup…**), pick a
backup and choose **Restore**. The library as it was just before is backed up first, so
a restore can be undone. Restore waits until nothing is on screen and FreeShow is closed.

**Using FreeShow too?** Both apps work on the same library. Don't have both open at
once: each keeps its own copy in memory and can save over the other's changes. ProWorship
shows a warning while FreeShow is running.

### If something goes wrong

- If ProWorship crashes, a report is saved to `~/Library/Logs/ProWorship/` and the next
  launch tells you where. Please attach it to a bug report.
- If a slide edit can't be saved during a service, ProWorship keeps going and puts a copy
  of the edit in `proworship-unsaved-edits/` inside the FreeShow settings folder
  (`~/Library/Application Support/freeshow`).

## Build from source

Requires Rust (stable) on macOS (Apple Silicon). Some tests use FFmpeg when it is installed.

```sh
cargo test --workspace
cargo run -p xtask -- bundle --release   # -> target/release/ProWorship.app
cargo run -p xtask -- dmg --release      # -> target/release/ProWorship-<version>.dmg
cargo run -p xtask -- pkg --release      # -> target/release/ProWorship-<version>.pkg
open target/release/ProWorship.app
```

### Planning Center

Signing in needs a Planning Center OAuth app (create one at
<https://api.planningcenteronline.com/oauth/applications> with the redirect URI
`http://127.0.0.1:23945/callback`). Either enter its Client ID in the app's Planning
Center sign-in screen, or bake it into your own builds without committing it:

```toml
# .cargo/config.toml (git-ignored)
[env]
PROWORSHIP_PCO_CLIENT_ID = "your client id"
```

For CI builds, add it as the repository secret `PROWORSHIP_PCO_CLIENT_ID`. Sign-in tokens
are kept in the macOS Keychain, never in settings files.

## Releasing

Set `version` in the workspace `Cargo.toml`, then tag and push. GitHub Actions builds the
`.dmg`, `.pkg` and `.zip`, attaches them to the release and pushes them to GitHub Packages:

```sh
git tag v0.1.0-alpha.7 && git push origin v0.1.0-alpha.7
```

## License

GPL-3.0-only, like FreeShow. See [LICENSE](LICENSE). Bebas Neue is bundled under the SIL
Open Font License (`crates/proworship-app/assets/fonts/OFL.txt`). Release builds also
include FFmpeg/`ffprobe` (GPL); see `FFmpeg.LICENSE` inside the app bundle.
