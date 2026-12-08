# ProWorship

Worship presentation software for macOS, written in Rust. ProWorship started as a native
rewrite of [FreeShow](https://github.com/ChurchApps/FreeShow) and reads and writes the
FreeShow data format, so an existing FreeShow library opens as it is.

**Status: Alpha 2 (`0.1.0-alpha.2`).** Expect rough edges; keep a backup of your library.

![ProWorship with a service plan open](docs/screenshots/plan.png)

## Features

- Shows, plans and a live control window with audience and stage outputs
- Planning Center: sign in, open recent and upcoming plans, build missing songs from the
  arrangement's lyrics or from lyrics downloaded online (title and author only are sent)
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
- Native macOS menu bar, Settings window and keyboard shortcuts

## Screenshots

| | |
|---|---|
| ![Presenting live to the audience output](docs/screenshots/live.png) | ![Smart detecting John 3:16 from what was said](docs/screenshots/smart.png) |
| **Live** — click a slide to present; next/previous carries on through the whole plan | **Smart** — scripture detected from the spoken service, ready to present or queue |
| ![Slide editor](docs/screenshots/editor.png) | ![Planning Center settings](docs/screenshots/planning-center.png) |
| **Edit** — slide editor with position, font, size and colour | **Planning Center** — sign in on Planning Center's own page; tokens stay in the Keychain |

Screenshots use a demo library of public-domain hymns.

## Download

Download the latest **`.dmg`** from [Releases](../../releases), open it and drag
ProWorship into Applications. A `.zip` of the app and `SHA256SUMS.txt` are attached too.

The same files are published to GitHub Packages:

```sh
oras pull ghcr.io/grepcoffee/proworship:latest   # or :0.1.0-alpha.2
```

Every push to `main` also builds the app in GitHub Actions (see the run's artifacts).

The app is ad-hoc signed, not notarized. The first time, either right-click the app and
choose **Open**, or run:

```sh
xattr -dr com.apple.quarantine ProWorship.app
```

## Build from source

Requires Rust (stable) on macOS (Apple Silicon).

```sh
cargo test --workspace
cargo run -p xtask -- bundle --release   # -> target/release/ProWorship.app
cargo run -p xtask -- dmg --release      # -> target/release/ProWorship-<version>.dmg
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

Set `version` in the workspace `Cargo.toml`, then tag and push:

```sh
git tag v0.1.0-alpha.2 && git push origin v0.1.0-alpha.2
```

## License

GPL-3.0-only, like FreeShow. See [LICENSE](LICENSE). Bebas Neue is bundled under the SIL
Open Font License (`crates/freeshow-app/assets/fonts/OFL.txt`).
