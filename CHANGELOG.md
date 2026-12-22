# Changelog

All notable changes to Fast Photo Viewer are documented here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [1.0.0] - 2026-12-23

The first release.

### Added

- A photo viewer that draws everything on the graphics card (Direct3D 11) and decodes the next and previous pictures ahead of time.
- JPEG, PNG, WebP, GIF, AVIF, HEIC, JPEG XL, TIFF, BMP, SVG, PSD, ICO, TGA, DDS, QOI, HDR, EXR and PNM, decoded in Rust; animated GIF, WebP and PNG play. Camera RAW and JPEG XR through the codecs installed in Windows.
- Zoom, move, turn, full screen, copy, show in folder, delete to the recycle bin, drag and drop.
- Photo orientation (EXIF) and colour profiles (converted to sRGB).
- A setup that installs per user and adds the app to "Open with" and Settings → Default apps.
