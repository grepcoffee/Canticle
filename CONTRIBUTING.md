# Contributing to Canticle

Thanks for helping. Canticle runs live during church services, so the bar is simple: a change
must never make Sunday morning less reliable.

## Getting started

1. Read [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for the crate map and data flow.
2. Build and run from source (macOS on Apple Silicon, Rust stable). See
   [Build from source](README.md#build-from-source).
3. Run against a throwaway library so you never touch your real one:

   ```sh
   cargo run -p xtask -- try
   cargo run -p canticle-app -- --config-dir /tmp/canticle-dev
   ```

   `try` seeds a sample Sunday service of public-domain hymns, keeps remote control and
   network features off, and never opens the real library.

## Before you open a pull request

```sh
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

CI runs the same three checks on macOS and must pass.

## Clean-room rule

Contributors and AI agents never copy code, assets, icons or text from other
presentation products (ProPresenter, Resolume, VerseVIEW, mxu-slides and the like).
Ideas drawn from public behaviour are fine. Permissively licensed code may be reused
only with its required attribution, and never with that project's name or logo.

## Guidelines

- **Keep the UI thread free.** Disk scans, network calls and model loading go on a worker
  thread and report back over a channel (see *Threading* in the architecture doc).
- **Do not lose user data.** Write through `canticle_store`'s atomic and forward-compatible
  savers. Unknown JSON fields must survive a load/save round trip.
- **Leave legacy identifiers alone.** The `ProWorship` data folder, `proworship-*` files and
  keys, Keychain service names, `PROWORSHIP_*` variables and the bundle id are kept for
  existing installs (see *Legacy compatibility identifiers*).
- **Tests** use temporary directories and public-domain content only. They must not need the
  network, an AI provider, or the developer's real library.
- **No secrets in the repo.** API keys and client IDs come from environment variables at build
  time or from the user's Keychain. Never commit key files such as `youversion.appkey`.
- Keep pull requests focused, and describe how you tested the change. Screenshots help for
  UI changes.

## Reporting bugs

Open an issue with what you did, what you expected, and what happened. If Canticle crashed,
attach the report from `~/Library/Logs/ProWorship/`.

## License

By contributing you agree that your contributions are licensed under the
[GPL-3.0-only](LICENSE) license that covers this project.
