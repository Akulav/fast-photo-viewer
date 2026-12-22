# Changelog

All notable changes to Fast Photo Viewer are documented here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [1.1.0] - 2026-12-23

### Added

- **Settings** (`S`, or the right-click menu).
- **Default photo viewer:** shows how many picture types open with this app and which are left, and opens the app's page in Windows' settings to choose them. Windows does not let an app do that by itself.
- **Updates:** asks GitHub once a day for a newer version (can be turned off) or on demand. One click downloads the setup, checks its SHA-256, installs it and reopens the picture.

- **Crop** (`C`): drag a selection, move it or its edges, `Enter` saves it.
- **Save turned pictures** (`Ctrl+S`). JPEGs are turned without losing quality.
- Both save a new file, `photo (edited).jpg`, next to the original, which is never changed.

### Changed

- The window has a smallest size, so the settings always fit.

## [1.0.0] - 2026-12-23

The first release.

### Added

- A photo viewer that draws everything on the graphics card (Direct3D 11) and decodes the next and previous pictures ahead of time.
- JPEG, PNG, WebP, GIF, AVIF, HEIC, JPEG XL, TIFF, BMP, SVG, PSD, ICO, TGA, DDS, QOI, HDR, EXR and PNM, decoded in Rust; animated GIF, WebP and PNG play. Camera RAW and JPEG XR through the codecs installed in Windows.
- Zoom, move, turn, full screen, copy, show in folder, delete to the recycle bin, drag and drop.
- Photo orientation (EXIF) and colour profiles (converted to sRGB).
- A setup that installs per user and adds the app to "Open with" and Settings → Default apps.
