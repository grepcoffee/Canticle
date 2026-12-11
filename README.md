# Canticle

Worship presentation software for macOS, written in Rust. Canticle started as a native
rewrite of [FreeShow](https://github.com/ChurchApps/FreeShow) and keeps its own library
under `~/Library/Application Support/ProWorship`. The on-disk format matches FreeShow so
you can import shows and plans; the two apps do not share a live library.

**[User guide](https://grepcoffee.github.io/Canticle/guide/)**: install Canticle, build a service
plan, set up screens and run Sunday morning, written for church media teams.

**Status: Alpha 12 (`0.1.0-alpha.12`).** Expect rough edges. Canticle backs up your
library every day (see [Backups](#backups)).

**Formerly ProWorship.** Canticle is the same app under a new name. Your library,
settings, sign-ins and Arena/NDI/Syphon setup carry over untouched: the data folder is
still `~/Library/Application Support/ProWorship`, and a Syphon or NDI source you already
added in Arena keeps its old name ("ProWorship Lyrics", "ProWorship Audience") until you
rename it in Settings › Resolume. Both the `.dmg` and the `.pkg` install a separate
`Canticle.app` next to the old one; once Canticle opens your library you can delete the
old `ProWorship.app`.

### What's new in Alpha 8

- Bundled Planning Center Client ID — sign in with username/password only
- Audience/stage: assign to a display, or Virtual (setup / preview) without covering the presenter's Mac
- Update banner with Download / Remind me later; quieter backup restore jobs
- Branded drag-to-Applications DMG; example songs polished to bilingual 2-lines-per-slide
- `FreeShowApp` renamed to `CanticleApp`

### Alpha 7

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

![Canticle with a service plan open](docs/screenshots/plan.png)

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

## Vision

![Canticle app icon](assets/icon/canticle-256.png)

At its core, Canticle is built on the belief that technology should support worship,
not distract from it. Every transition, every slide, and every moment should work
together so that the congregation can remain focused on what truly matters.

That vision is shown in our logo: a C written as one calligraphic stroke, the way a
canticle is written out by hand, with a quiet gold arc inside it. The outer stroke carries
the service from one moment to the next, from worship to Scripture, from prayer to the
message.

The C stays open to the right, facing forward: movement, progression, and intentionality,
empowering church media teams to stay in sync with the service rather than simply
operate a presentation.

## Download

Download from [Releases](../../releases):

- **`.dmg`**: open it and drag Canticle into Applications (branded install window).
- **`.pkg`**: double-click to install Canticle into Applications (handy for
  installing on several Macs or with management tools). It always installs
  `/Applications/Canticle.app`; an older `ProWorship.app` is left alone and can be
  deleted (your data carries over).
- A `.zip` of the app and `SHA256SUMS.txt` are attached too.

The same files are published to GitHub Packages:

```sh
oras pull ghcr.io/grepcoffee/proworship:latest   # or :0.1.0-alpha.12
```

Every push to `main` also builds the app in GitHub Actions (see the run's artifacts).

#### Opening an unsigned build

Canticle is ad-hoc signed and not notarized (there is no Apple Developer ID behind it),
so the first launch is blocked with *"Canticle" Not Opened* / *Apple could not verify…*.
On macOS 15 and later, right-click → **Open** no longer bypasses this. Instead:

1. Drag Canticle into **Applications** and try to open it once. Click **Done** on the warning.
2. Open **System Settings → Privacy & Security**, scroll to **Security**, and click
   **Open Anyway** next to the Canticle message (it shows for about an hour after step 1).
3. Confirm with your password or Touch ID, then click **Open Anyway** again.

macOS remembers the choice. You only need to do this again after installing a new build.
Or, from Terminal, clear the quarantine flag and open it normally:

```sh
xattr -dr com.apple.quarantine /Applications/Canticle.app
```

Only do this with builds downloaded from this repository's Releases page.

### Video backgrounds

Release builds (the `.app` / `.dmg` / `.pkg`) ship `ffmpeg` and `ffprobe` inside the app,
so video backgrounds and motion loops work without installing anything else. FFmpeg is
GPL; its license file is at `Canticle.app/Contents/Resources/FFmpeg.LICENSE`.

When you run from source (`cargo run`), Canticle also looks on your `PATH`, in
`/opt/homebrew/bin`, `/usr/local/bin` and `~/.local/bin`. For local video testing without
a bundle, install FFmpeg with [Homebrew](https://brew.sh): `brew install ffmpeg`.

### Backups

Canticle backs up your songs, plans and setup once a day, and before a Planning Center
update, an import or a restore. Backups are in a `ProWorship Backups` folder inside your
Canticle data folder. It keeps the last 7 days, 4 weeks, and the last 5 of each kind
taken before an operation. Media, audio and Bibles aren't included.

To restore, open **Settings › Backups** (or **File › Restore from Backup…**), pick a
backup and choose **Restore**. The library as it was just before is backed up first, so
a restore can be undone. Restore waits until nothing is on screen.

### If something goes wrong

- If Canticle crashes, a report is saved to `~/Library/Logs/ProWorship/` and the next
  launch tells you where. Please attach it to a bug report.
- If a slide edit can't be saved during a service, Canticle keeps going and puts a copy
  of the edit in `proworship-unsaved-edits/` inside the Canticle settings folder
  (`~/Library/Application Support/ProWorship`).

## Build from source

Requires Rust (stable) on macOS (Apple Silicon). Some tests use FFmpeg when it is installed.

```sh
cargo test --workspace
cargo run -p xtask -- bundle --release   # -> target/release/Canticle.app
cargo run -p xtask -- dmg --release      # -> target/release/Canticle-<version>.dmg
cargo run -p xtask -- pkg --release      # -> target/release/Canticle-<version>.pkg
open target/release/Canticle.app
```

### Planning Center

Release builds ship a bundled Planning Center OAuth Client ID, so you only sign in with
your Planning Center username and password in the browser (PKCE; Canticle never sees
the password). Tokens stay in the macOS Keychain.

A custom OAuth app is optional (Settings › Planning Center › Advanced), or set
`PROWORSHIP_PCO_CLIENT_ID` at compile time / as the CI repository secret to override the
bundled id. Redirect URI for a custom app: `http://127.0.0.1:23945/callback`.

## Releasing

Set `version` in the workspace `Cargo.toml`, then tag and push. GitHub Actions builds the
`.dmg`, `.pkg` and `.zip`, attaches them to the release and pushes them to GitHub Packages:

```sh
git tag v0.1.0-alpha.12 && git push origin v0.1.0-alpha.12
```

## License

GPL-3.0-only, like FreeShow. See [LICENSE](LICENSE). Bebas Neue is bundled under the SIL
Open Font License (`crates/canticle-app/assets/fonts/OFL.txt`). Release builds also
include FFmpeg/`ffprobe` (GPL); see `FFmpeg.LICENSE` inside the app bundle.
