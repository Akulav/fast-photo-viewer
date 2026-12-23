# CLAUDE.md

Notes for AI coding assistants working on Fast Photo Viewer (made by Akulav).

## What this is

A photo viewer for Windows x64: Rust, Win32, Direct3D 11 / Direct2D, no UI framework. See `docs/ARCHITECTURE.md`.

## Rules

- **Fast and small first.** Measure with `scripts\benchmark.ps1 <folder> -Compare <old exe>` before and after a change to start-up, decoding or drawing. Nothing slow on the window's thread.
- **Basic features only.** Turning and cropping are the only edits, always saved as a new file (`src/edit.rs`): never write to the original. No library, tags, accounts or telemetry. The only network access is the update check in `src/update.rs`.
- **Decoders are Rust**, with a licence that fits (MIT, Apache, BSD, Zlib; not GPL or AGPL). C code only as what Windows already ships.
- Anything that shows another window or resizes this one runs outside `with(...)` in `main.rs`: Windows calls back into the window procedure.
- A new extension goes into `EXTENSIONS` in `src/decode.rs` **and** `installer/fast-photo-viewer.iss` (a test compares them).
- Plain language in the UI and docs. Never change the setup's AppId.
- Don't write or forge `UserChoice` to become the default app: Windows protects it, and security software flags it.
- Keep "made with ♥ by Akulav" in the menu and the README.

## Commands

```powershell
cargo test
cargo clippy --all-targets -- -D warnings
cargo build --release
cargo run --example icons    # after editing assets/icon.svg
& "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe" installer\fast-photo-viewer.iss
```

## Release

`docs/RELEASING.md`: notes under `## [Unreleased]`, `scripts\bump-version.ps1 patch|minor|major`, commit `vX.Y.Z: <summary>`, tag `vX.Y.Z`, push both. The tag publishes the release.
