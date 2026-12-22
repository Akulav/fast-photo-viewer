# Versions and releases

Fast Photo Viewer follows the same versioning and release convention as every Akulav desktop app (Fast Disk Eraser, Fast File Recovery, Fast Photo Viewer, Akulav Tracker, Hyve, IPTrail, SeePass, Akulav Launcher, Lumen and Tsukimi). The web apps share it too; they just publish no program files.

## Versions

- **[Semantic versioning](https://semver.org/)**: `MAJOR.MINOR.PATCH`. Breaking change (files, settings or command line that no longer work as before) → major; new feature → minor; fix → patch. Plain `X.Y.Z`: no pre-release suffixes.
- **One version file**, the source of truth: `version` in `Cargo.toml`; `Cargo.lock` and `installer/fast-photo-viewer.iss` (`#define AppVersion`) carry it too (CI checks the setup script).
- **`CHANGELOG.md`** in the [Keep a Changelog](https://keepachangelog.com/) layout. Work in progress goes under `## [Unreleased]`; a release turns it into `## [X.Y.Z] - YYYY-MM-DD`, with `### Added`, `### Changed`, `### Fixed`, `### Removed` or `### Security` subsections. The newest release is always at the top.
- **The release commit** is titled `vX.Y.Z: <what changed, in a few words>` and tagged **`vX.Y.Z`**.

## Releasing

1. Bump the version file and move the `[Unreleased]` notes under a new `## [X.Y.Z] - YYYY-MM-DD` heading. `scripts\bump-version.ps1 patch|minor|major` updates `Cargo.toml`, `Cargo.lock` and `installer/fast-photo-viewer.iss` and turns `## [Unreleased]` into the dated heading.
2. Check locally: `bash .github/scripts/version.sh` prints the version, or says what disagrees.
3. Commit as `vX.Y.Z: …`, tag `vX.Y.Z`, push the commit and the tag.

A push to `main` only runs the checks; **the tag is what publishes**. Pushing it runs [`.github/workflows/release.yml`](../.github/workflows/release.yml):

1. [`ci.yml`](../.github/workflows/ci.yml) runs again as a reusable workflow: the checks, then the build, which leaves the setup as an artifact;
2. `version.sh vX.Y.Z` checks that the tag equals the version file and that `CHANGELOG.md` has that version's section, which becomes the release notes;
3. the setup gets its release name (below);
4. **`fast-photo-viewer-X.Y.Z-SHA256SUMS.txt`** is made: the SHA-256 of every release file and of GitHub's two source archives (`fast-photo-viewer-X.Y.Z.zip`, `fast-photo-viewer-X.Y.Z.tar.gz`), downloaded exactly as the release page serves them;
5. `gh release create` publishes "Fast Photo Viewer vX.Y.Z" with the files, the checksums and a downloads list in the notes. GitHub attaches **Source code (zip)** and **Source code (tar.gz)** itself.

### Release files

One file, it installs and updates:

| File | System |
|---|---|
| `fast-photo-viewer-X.Y.Z-windows-x64-setup.exe` | Windows x64: Inno Setup, installs and updates |
| `fast-photo-viewer-X.Y.Z-SHA256SUMS.txt` | SHA-256 of the setup and of the source archives |

The pattern is `<repo>-X.Y.Z-<system>` in every Akulav repository. **These names are API**: installed copies download their update by name and refuse it unless it matches its line in the checksums file. Never rename them.

## Checking a download

```bash
sha256sum -c fast-photo-viewer-X.Y.Z-SHA256SUMS.txt --ignore-missing
```

(On Windows: `Get-FileHash <file> -Algorithm SHA256` and compare with the line in the file.)

## CI

[`ci.yml`](../.github/workflows/ci.yml) runs on every push to `main` and every pull request:

- **Version**: the same in every Akulav repository, `bash .github/scripts/version.sh`.
- **Windows x64**: the setup script has the same version, Clippy with `-D warnings`, tests, the release build and the setup (`installer/`). For a release tag the setup is kept and published.
