# Moon Player: instructions for agents

Moon Player is a media player for **Windows only**, in Rust (Slint UI over libmpv). It is
[Vivi](https://github.com/Loafer19/vivi) (MIT) with the Moon look. The source map is in
[docs/architecture.md](docs/architecture.md).

## Rules

- Everything in this repository is in **English**: code, comments, UI texts, docs, commits.
- Keep Vivi's structure and names, so that newer versions merge: no moving or reformatting of its
  files beyond `cargo fmt`. Comments and log prefixes that say "Vivi" stay.
- The plugin interface keeps its names: `script-message vivi-*`, `user-data/vivi/*`, `vivi://`,
  `min_vivi`, `VIVI_*` variables. Vivi's plugins stop working when they change.
- Texts the user sees say "Moon Player". Data folders are `moon-player`, never `vivi`.
- Keep Vivi's copyright line in LICENSE and the "Based on Vivi" credit on the About page and in the README.
- Colours, radii and font sizes only in `ui/core/theme.slint`. The Moon palette is the one of
  Moon-Cord and Moon Snip: `#130F28`, `#1A1535`, `#8E7CFF`, `#B8ABFF`, `#EEEAFF`, mint `#7FE3C6`.
- Ship nothing for Linux or macOS. Their code paths stay: they come from Vivi, are not in the
  Windows build, and let the app run in a cloud session.

## Checks before a pull request

```sh
apt-get install -y libmpv-dev libxkbcommon-x11-dev libfontconfig1-dev xvfb
cargo fmt --check
cargo test
xvfb-run -a cargo run          # VIVI_LIB=home, VIVI_SETTINGS=Interface, ... open a page: src/app/debug.rs
```

CI builds and tests on Windows for every pull request; the installer is in the run's artifacts.

## Taking a newer Vivi

1. `python3 tools/upstream_sync.py` on a clean branch merges Vivi's newest release into the working tree.
2. Solve the conflicts. Ours matters in `theme.slint`, `about.slint`, `about.rs`, the texts and the folders.
3. Set `VIVI_VERSION` in `src/plugins/packages.rs` to the version in `tools/upstream.json`.
4. Look for what a merge cannot see: new texts that say "Vivi", new grey colours, new `vivi` folders, new links.
5. Run the checks.

## Releases

Raise `version` in `Cargo.toml` (and `Cargo.lock`), add its section to `CHANGELOG.md`, merge, then run
the Release workflow on `main` (Actions → Release → *Run workflow*). It builds x64 and arm64, sets the tag
`v<version>` and publishes. On another branch it only builds, as a trial.
