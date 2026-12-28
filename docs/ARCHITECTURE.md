# Canticle architecture

This is a map of the code for contributors and reviewers. For how to *use* the app, see the
[user guide](https://grepcoffee.github.io/Canticle/guide/).

Canticle is a native macOS app written in Rust. The UI is [egui](https://github.com/emilk/egui)
through `eframe` on the wgpu backend; slides and outputs are drawn by a custom wgpu compositor.
The on-disk library uses FreeShow's JSON format, so the data model and store are written to
round-trip FreeShow files without losing fields.

## Workspace map

```
crates/
  canticle-app            the `canticle` binary: egui UI, windows, app state, glue
  canticle-model          data model (Show, Slide, Layout, Item, Project, ...), FreeShow JSON
  canticle-styles         box-position schema over FreeShow's inline-CSS style strings
  canticle-store          JSON persistence: paths, atomic writes, forward-compat saves, backups
  canticle-import         importers (FreeShow, ProPresenter 6 and 7, OpenLP, OpenSong, EasyWorship,
                          SongSelect, ChordPro, text/RTF, PDF, PowerPoint, images, XML Bibles)
  canticle-compositor     wgpu renderer: background/slide/overlay/effects layers, transitions
  canticle-effects        GPU-agnostic particle simulation used by the compositor
  canticle-capture        frames out to other apps: NDI (runtime-loaded) and Syphon
  canticle-devices        MIDI, HID and OSC I/O
  canticle-resolume       drives a hidden Resolume Arena over its REST API (OSC fallback)
  canticle-remote-server  LAN phone remote: axum HTTP + WebSocket, PIN, sessions, mDNS
  canticle-cloud          Planning Center, YouVersion, online lyrics search, OAuth callback
  canticle-ai             lyrics search, scripture / song / sermon following, LLM clients
  canticle-stt            on-device speech-to-text (sherpa-onnx, Nemotron streaming model)
xtask/                    build tooling: bundle, dmg, pkg, syphon, try (sample service)
songs/                    public-domain example songs bundled into the app
docs/                     GitHub Pages site and user guide; screenshots
```

Dependency direction is one way: `canticle-app` depends on every other crate; the library
crates depend only on `canticle-model` (and `canticle-compositor` on `canticle-effects` and
`canticle-styles`, `canticle-resolume` on `canticle-devices`). Nothing depends on the app, so
each library crate builds and tests on its own.

```
                         canticle-app
   ┌──────────┬──────────┬────┴─────┬───────────┬──────────┬──────────┐
 store     import    compositor   capture    resolume   remote-   cloud / ai / stt
   │          │       │   │   │               │        server        │
   └──── model ◄──────┘ styles effects      devices                 model
```

## Main data flow: library → plan → show → outputs

1. **Library.** At launch `canticle_store::paths::resolve` finds the config folder
   (`~/Library/Application Support/ProWorship`, overridable with `--config-dir`) and the data
   folder (the same, unless `config.json` sets `dataPath`). `shows.json` is the show catalog;
   each show lives in `Shows/<name>.show`. Plans are FreeShow "projects" in `projects.json`.
   On launch the app adds any bundled example song (`Contents/Resources/Songs`) the library
   does not have yet.
2. **Plan.** A plan (`canticle_model::Project`) is an ordered list of shows, headers and
   placeholders. Plans come from the user, from imports (`canticle-import`), or from Planning
   Center (`canticle-cloud::pco`), which maps a PCO plan to a `Project` and can build missing
   songs from arrangement lyrics.
3. **Show.** Selecting a plan item loads its show (`canticle_store::load_show`). A show has
   slides, layouts (the order slides are presented in) and items (text boxes, media). The
   operator picks a slide in the slide grid or continuous plan view; that sets the live
   cursor for each output that follows the plan.
4. **Outputs.** Output windows (audience, stage) are extra egui viewports opened with
   `show_viewport_immediate`. Each frame, `output_view` adds `egui_wgpu` paint callbacks from
   `canticle-compositor` (background, slide text, overlays, effects, transitions) to the
   window's painter. The operator preview uses the same compositor code with its own GPU
   resources, so it shows the same content but is not a frame-synchronized copy.
   Audience windows can instead run in a second process that survives a blocked or crashed
   control window (experimental, off by default): see [OUTPUT_PROCESS.md](OUTPUT_PROCESS.md).
5. **Out of the app.** The first audience viewport can be sent as NDI (`ndi_output` reads
   eframe's compositor screenshots and sends them through `canticle-capture::ndi`). The live
   lyrics can also be rendered offscreen and published as a Syphon source
   (`lyrics_feeds`, `canticle-capture::syphon`) for Resolume Arena or OBS on the same Mac.

The stage display is computed once per frame as a `StageSnapshot` from app state and painted
by `stage_view`; it keeps no state of its own.

## Threading

- **UI thread.** eframe runs one event loop. All app state lives in one `CanticleApp` struct
  (`crates/canticle-app/src/main.rs`) and is mutated only on this thread, in immediate mode,
  once per frame.
- **Background work** (imports, backups and restore, Planning Center requests, model and
  lyrics downloads, Resolume polling, sermon artwork, speech recognition) runs on
  `std::thread` workers. Results come back over `std::sync::mpsc` channels that the UI polls
  each frame; workers call `egui::Context::request_repaint` so a result shows up promptly.
- **Async runtimes.** The phone remote runs on a tokio runtime owned by the app (created at
  startup, kept in `CanticleApp`); remote actions reach the UI through a bounded tokio channel
  (`canticle_remote_server::queued_actions`). Short async jobs (for example YouVersion) build
  a current-thread tokio runtime on their own worker thread.
- **Resolume.** `canticle_resolume::Connection` is a background worker that polls Arena's
  composition and runs commands off the UI thread; slider moves are throttled latest-wins.
- **Speech-to-text.** `canticle_stt::Listener` captures the microphone and decodes on its own
  worker; the UI drains events with a non-blocking `poll`.

Rule of thumb: nothing that can block (disk scans, network, model loading) runs on the UI
thread, because a stall there freezes the live output during a service.

## Persistence

- **Format.** JSON, matching FreeShow's layout (`shows.json`, `projects.json`,
  `settings.json`, `overlays.json`, `templates.json`, `Shows/*.show`, ...). Model structs keep
  an `extra` catch-all map so unknown fields survive a load/save round trip.
- **Canticle-only settings** live in their own files next to FreeShow's
  (`proworship-ui.json`, `proworship-screens.json`, `proworship-pco.json`, ...), so a FreeShow
  library is never polluted with fields FreeShow does not know.
- **Safe writes.** `canticle_store::atomic` stages each write in the same directory and
  renames it into place only after serialization, write and sync have succeeded, keeping a
  `.bak` of the previous file where it matters. `canticle_store::forward` carries over keys
  written by a newer build, so moving between versions never drops settings.
- **Editor saves** are debounced (about 400 ms after the last edit). If a save fails during a
  service, the edit is kept in `proworship-unsaved-edits/` instead of being lost.
- **Backups.** `canticle_store::backup` takes daily snapshots (and one before a Planning
  Center update, import or restore) into `<data folder>/ProWorship Backups/`, built in a
  hidden `.partial` folder and renamed into place. Restore backs up the current library
  first and is refused while anything is on an output.
- **Secrets** (Planning Center tokens, YouVersion and AI provider keys) are stored in the macOS
  Keychain, never in the JSON files.

## Integrations

| Integration | Where | Notes |
|---|---|---|
| Planning Center Services | `canticle-cloud::pco`, `pco_songs`, `oauth_callback`; app `pco_login`, `pco_sidebar` | OAuth2 with PKCE in the system browser; redirect to `http://127.0.0.1:23945/callback`. A bundled Client ID can be set at build time with `PROWORSHIP_PCO_CLIENT_ID`; users can enter their own. Tokens in the Keychain. |
| Resolume Arena | `canticle-resolume`; app `resolume`, `arena_controls`, `lyrics_feeds` | Finds Arena, enables its webserver (127.0.0.1) and OSC input by editing its preferences while it is closed, launches it hidden, then drives it over REST (`/api/v1/...`, stable `by-id` routes). OSC on UDP 7000 is the fallback for triggers. Lyrics reach Arena as NDI or Syphon sources. |
| NDI | `canticle-capture::ndi`; app `ndi_output` | `libndi.dylib` is loaded at run time from the user's NDI Tools install; nothing is linked, and the app runs normally without it. |
| Syphon | `canticle-capture::syphon`; `xtask syphon` | Built from a pinned upstream commit and placed in `Contents/Frameworks`; loaded at run time. |
| MIDI | `canticle-devices::midi`; app `midi_control` | Input mappings with Learn for presentation actions. |
| Phone remote | `canticle-remote-server`; app `RemoteServer` in `main.rs` | Off by default. HTTP + WebSocket on port 5510, advertised over mDNS. Every route except the page needs a 6-digit PIN or a live session token; per-client and global wrong-PIN lockouts; `Origin` must match `Host`. Sessions are view or control, expire, can be revoked, and can be limited to one plan item; tokens stay in memory. Plain HTTP: meant for a trusted staff network. |
| Speech / Smart | `canticle-stt`, `canticle-ai`; app `smart`, `smart_live`, `song_follow` | On-device recognition; audio never leaves the Mac. The ~680 MB model is downloaded on request with pinned SHA-256 hashes. Transcript text feeds scripture detection and song/sermon following. |
| AI assistant (optional) | `canticle-ai::llm`, `artwork`; app `ai_chat`, `sermon_builder` | Anthropic, OpenAI or Google with the user's own API key (kept in the Keychain), or a local Ollama / Draw Things server. Nothing is sent until the user sets a provider up. |
| Updates | app `update_check` | Checks GitHub Releases for a newer build and shows a banner. |

## Legacy compatibility identifiers

The app was called **ProWorship** before it was renamed Canticle. These identifiers keep the
old name on purpose and must not be renamed: changing any of them would orphan existing users'
libraries, sign-ins, permissions or installs.

| Identifier | Why it stays |
|---|---|
| Bundle id `app.proworship.ProWorship` (`xtask`) | macOS ties microphone permission, firewall rules, saved window state and installer upgrades to it. |
| Data folder `~/Library/Application Support/ProWorship`, `ProWorship Backups/`, `~/Library/Logs/ProWorship/` | Existing libraries, backups and crash reports. |
| `proworship-*.json` settings files and `proworship-unsaved-edits/` | Existing settings. |
| `proworship*` keys inside FreeShow JSON (`proworshipLinesPerSlide`, ...) | Canticle-specific fields already written into users' shows. |
| Keychain services `ProWorship Planning Center`, `ProWorship YouVersion`, `ProWorship AI` | Existing sign-ins and keys. |
| `PROWORSHIP_*` environment variables | Build secrets in CI (`PROWORSHIP_PCO_CLIENT_ID`, `PROWORSHIP_YOUVERSION_APP_KEY`) and test/capture switches. |
| `ghcr.io/<owner>/proworship` | Published package path users already pull from. |
| Saved Syphon/NDI source names ("ProWorship Lyrics", "ProWorship Audience") | Kept for users who set them up before the rename, so layers already added in Arena keep receiving frames; users can rename them in Settings. |

## Testing

`cargo test --workspace` runs unit tests in every crate plus app-level workflow tests
(`crates/canticle-app/src/workflow_tests.rs`, `forward_compat_tests.rs`). Tests use temporary
directories and public-domain content only, and need no network or AI provider. GPU tests
skip when no adapter is available; FFmpeg tests skip when `ffmpeg`/`ffprobe` are not on
`PATH`; the Syphon round trip runs once `cargo run -p xtask -- syphon` has built the
framework (and fails rather than skips in CI if it is missing). Slow model tests in
`canticle-stt` are `#[ignore]`d.

CI (`.github/workflows/build.yml`, macOS 15 on Apple Silicon) runs `cargo fmt --check`,
`cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace`, then
builds the `.app`, `.dmg` and `.pkg`. Tags publish a GitHub release and a GitHub Packages
artifact.

## Known refactor opportunities

These are deliberate follow-ups, not done yet because they touch a lot of code paths that
a live service depends on:

- **`canticle-app/src/main.rs` is large (~6,700 lines).** `CanticleApp` holds more than 130
  fields covering library, editor, outputs, Planning Center, remote, Smart and settings state,
  and its `impl` block is about 3,700 lines. Splitting it into per-feature state structs (each
  with its own `update`/`ui` methods, as `resolume`, `smart` and `screens` already do) would
  make ownership clearer and shrink the main file.
- **Output preview duplication.** The operator preview and output windows each own GPU
  resources; sharing one composited texture would remove duplicate video decoding and make
  the preview frame-exact (noted in `output_view.rs`).
- **Logging.** Recoverable errors are reported with `eprintln!` and in-app notices. A
  structured logger (`log`/`tracing`) with a file sink would make field reports easier.
- **Platform scope.** Paths, Keychain, Syphon and bundling are macOS-only; other platforms
  would need `canticle-store::paths` and the secret store abstracted.
- **Historical comments.** Some module comments still describe the FreeShow port in terms of
  the original rewrite plan ("Phase 0", task numbers). Crate-level docs have been updated;
  module-level ones can be tidied as those files are touched.
