# Zipwell

A Windows app that extracts zip, RAR, 7z, tar, gz, bz2, xz and zst archives.

**[Download the installer](https://github.com/bennchann/zipwell/releases/latest/download/Zipwell-Setup.exe)** (Windows 10 or 11, 64-bit). It isn't signed, so Windows may show "Windows protected your PC". Click **More info**, then **Run anyway**. After that, Zipwell updates itself in the background.

## Releasing

Raise `version` in `Cargo.toml` (and run `cargo check`, which updates `Cargo.lock`), then merge to `main`. GitHub Actions tests it on Windows and publishes the release.

## The code

- `src/engine.rs` unpacks one archive: into its own place, never overwriting, never outside the folder.
- `src/formats.rs` and `src/rar.rs` read the formats. `src/names.rs` makes stored names safe and readable.
- `src/update.rs` finds new releases and installs them while the app is closed.
- `src/app.rs`, `src/look.rs` and `src/style.rs` are the window. `src/instance.rs` keeps it to one window.
- `vendor/unrar_sys` is the UnRAR source with three small changes: it can be cross-compiled, links advapi32, and its include names are lower case.

## Build on Linux

Needs Rust with the `x86_64-pc-windows-gnu` target, `g++-mingw-w64-x86-64` and `nsis`.

    cargo build --release --target x86_64-pc-windows-gnu
    python3 installer/make_licenses.py installer/licenses.txt
    cd installer && makensis -DVERSION=1.0.0 -DEXE=../target/x86_64-pc-windows-gnu/release/zipwell.exe -DOUT=../target/Zipwell-Setup.exe zipwell.nsi

## Test

Needs `7z` and `zstd` to make the test archives. The second command runs the Windows build through Wine.

    python3 -I tests/make_fixtures.py target/fixtures
    cargo test
    cargo test --release --target x86_64-pc-windows-gnu --lib --test engine
