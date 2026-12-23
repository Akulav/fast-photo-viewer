<div align="center">

<img src="assets/icon.png" width="128" height="128" alt="Fast Photo Viewer logo">

# Fast Photo Viewer

**Open a photo and see it. A small, very fast photo viewer for Windows, made by Akulav**

No bloat. No telemetry. No ads.

[![Version](https://img.shields.io/github/v/release/Akulav/fast-photo-viewer?style=for-the-badge&label=version&color=3a8dff)](CHANGELOG.md)
[![Downloads](https://img.shields.io/github/downloads/Akulav/fast-photo-viewer/total?style=for-the-badge&color=f4b740)](https://github.com/Akulav/fast-photo-viewer/releases)
[![Commits](https://img.shields.io/github/last-commit/Akulav/fast-photo-viewer/main?style=for-the-badge&label=updated)](https://github.com/Akulav/fast-photo-viewer/commits/main)
[![Build](https://img.shields.io/github/actions/workflow/status/Akulav/fast-photo-viewer/ci.yml?branch=main&style=for-the-badge&label=build)](https://github.com/Akulav/fast-photo-viewer/actions/workflows/ci.yml)

![Windows](https://img.shields.io/badge/Windows-10%20%7C%2011-0078D6?style=flat-square&logo=windows&logoColor=white)
![Rust](https://img.shields.io/badge/made%20with-Rust-B7410E?style=flat-square&logo=rust&logoColor=white)
![License](https://img.shields.io/badge/license-source--available-5c6270?style=flat-square)

[Download](#%EF%B8%8F-download) · [Features](#-features) · [Keys](#%EF%B8%8F-keys) · [Formats](#%EF%B8%8F-formats) · [Speed](#-speed) · [Updates](#-updates-and-privacy) · [Build](#%EF%B8%8F-building-from-source) · [Docs](#-documentation)

### [⬇ Download the latest release](https://github.com/Akulav/fast-photo-viewer/releases/latest)

<sub>Every version is a <a href="https://github.com/Akulav/fast-photo-viewer/releases">GitHub Release</a> with the setup, its source archives (.zip, .tar.gz) and their SHA-256 checksums.</sub>

</div>

---

## ⬇️ Download

| Platform | File | Notes |
| :-- | :-- | :-- |
| 🪟 **Windows 10 / 11** (x64) | [`fast-photo-viewer-X.Y.Z-windows-x64-setup.exe`](https://github.com/Akulav/fast-photo-viewer/releases/latest) | No admin rights needed. The same file updates an installed copy. |

Every release also has `fast-photo-viewer-X.Y.Z-SHA256SUMS.txt`, so you can check your download. The setup is not code-signed, so Windows SmartScreen may warn about it: **More info → Run anyway**.

**Make it your default:** press `S` → **Default app** → **Make default**. Windows opens its page for Fast Photo Viewer; click each type there and pick the app, and it gets its tick in the settings. One click for everything is something Windows gives only to browsers: every other app has to be chosen type by type.

## ✨ Features

| | |
| --- | --- |
| **Opens at once** | The file is decoded while the window is still being made. |
| **Instant next picture** | The neighbours are decoded ahead of time. Hold the arrow key and fly through a folder. |
| **Drawn by the graphics card** | Scaling, zooming and moving run on Direct3D 11. Only decoding uses the processor. |
| **Sharp** | High-quality scaling when smaller, the exact pixels at 100%, crisp squares from 400%. |
| **Right way up, right colours** | Follows the camera's orientation and converts colour profiles such as Display P3 to sRGB. |
| **HDR** | Photos from phones (Ultra HDR JPEG, HEIC), AVIF, JPEG XL, PNG, EXR and Windows' HDR screenshots light up on an HDR screen. On others the bright parts are toned down instead of cut off. |
| **Animations** | GIF, WebP and PNG play, with the same memory use however long they are. |
| **Huge pictures** | Panoramas and scans beyond 16384 pixels work. |
| **Turn and crop** | Saved as a new file next to the original, which is never changed. Turning a JPEG loses no quality. |
| **Up to date** | New, changed and deleted files show up when you come back to the window. |

What it leaves out on purpose: filters and retouching, albums, tags, accounts, cloud.

## ⌨️ Keys

| Key | What it does |
| --- | --- |
| `←` `→`, `Space`, `Backspace`, mouse back / forward | Previous, next picture |
| `Home` `End` | First, last picture |
| Mouse wheel, `+` `-` | Zoom. `Ctrl` and wheel: next picture (the settings can swap the two) |
| Double click | Whole picture ↔ 100% |
| `0`, `1` | Whole picture, 100% |
| Drag | Move a zoomed picture |
| `R`, `Shift+R` | Turn right, left |
| `C` | Crop: drag a selection, `Enter` saves a copy, `Esc` cancels |
| `Ctrl+S` | Save the turned copy |
| `F`, `F11`, `Enter` | Full screen |
| `Ctrl+C` | Copy the picture and the file |
| `Ctrl+O`, or drop a file or folder | Open |
| `I` | Details: size, date, camera, lens, exposure |
| `E` | Show in folder |
| `Delete` | Move to the recycle bin |
| `S` | Settings: HDR, mouse wheel, full screen, background, default app, updates |
| `F1` | Show the keys |
| `Esc` | Leave full screen, close |

A right click has the same in a menu.

## 🖼️ Formats

| | |
| --- | --- |
| **Built in, decoded in Rust** | JPEG, PNG, WebP, GIF, AVIF, HEIC / HEIF, JPEG XL, TIFF, BMP, SVG, PSD, ICO, TGA, DDS, QOI, HDR, EXR, PNM, Farbfeld |
| **Through Windows** | JPEG XR, and camera RAW (DNG, CR2, CR3, NEF, ARW, ORF, RW2, RAF, PEF, SRW) with the free *Raw Image Extension* from the Microsoft Store |

The format is read from the file's content, so a wrong extension doesn't matter. Animated AVIF and JPEG XL show their first frame. HDR needs *Use HDR* turned on in Windows' display settings.

**Saved copies** are called `photo (edited).jpg`. JPEG, PNG, WebP, TIFF and BMP stay what they are; other photos become JPEG, and pictures with transparent parts PNG. The camera's data (date, place, lens) is kept for JPEG, PNG and WebP, without its hidden preview picture, so nothing you cut away stays in the file. Cropped copies are in normal range; a turned JPEG keeps its HDR. Animations can't be saved.

## ⚡ Speed

From starting the program to the picture on screen, middle of 15 runs taking turns (Ryzen 9 9900X, Radeon RX 9070 XT, Windows 11, files already in the disk cache):

| Picture | Decoding | 1.1.0 | 1.2.0 |
| --- | --: | --: | --: |
| JPEG, 12 MP | 19 ms | 87 ms | **78 ms** |
| JPEG, 12 MP, HDR from a phone | 47 ms | 85 ms | **79 ms** |
| JPEG, 24 MP | 44 ms | 115 ms | **95 ms** |
| JPEG, 108 MP | 171 ms | 330 ms | **336 ms** |
| PNG, 3840 × 2160 | 63 ms | 112 ms | **93 ms** |
| WebP, 3840 × 2160 | 96 ms | 147 ms | **126 ms** |
| AVIF, 12 MP | 28 ms | 95 ms | **89 ms** |

Going through a folder of 40 JPEGs with 12 MP each as fast as it can: **85 pictures per second**, each on screen after 17 ms (the slowest: 37 ms).

The price is memory: the pictures around the current one are kept ready, about 500 to 600 MB with 12 MP photos.

Compared with Microsoft Photos 2026.11020 already running in the background (measured from outside, until the picture is visible in the window, middle of 5 runs, version 1.1.0):

| Picture | Fast Photo Viewer | Microsoft Photos |
| --- | --: | --: |
| WebP, 1536 × 1024 | 0.12 s | 1.10 s |
| JPEG, 6000 × 4000 (24 MP) | 0.14 s | 1.30 s |

Most of a small picture's time is Windows starting the program and the graphics driver. Once it is open, a neighbour decoded ahead shows at the next screen refresh.

Measure yours: `scripts\benchmark.ps1 <folder>`, with `-Compare <other exe>` to set two versions against each other.

## 🔄 Updates and privacy

Once a day the app asks GitHub whether there is a newer version; that is its only connection to the internet, and the request carries nothing about you or your pictures. Turn it off in the settings (`S`). Nothing is downloaded until you press **Update**: then the setup is checked against the release's SHA-256, installed, and your picture opens again.

## 🛠️ Building from source

Needs [Rust](https://rustup.rs) with the MSVC build tools, and [Inno Setup 6](https://jrsoftware.org/isinfo.php) for the setup.

```powershell
cargo build --release     # target\release\fast-photo-viewer.exe
cargo test
iscc installer\fast-photo-viewer.iss
```

## 📚 Documentation

- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md): how it works inside, and why it is fast
- [docs/RELEASING.md](docs/RELEASING.md): versions, the changelog, and how a tag becomes a GitHub Release with checksums
- [CHANGELOG.md](CHANGELOG.md): what changed in each version
- [CLAUDE.md](CLAUDE.md): notes for AI coding assistants working on this repo

## 🙏 Credits

[image](https://github.com/image-rs/image), [zune-jpeg](https://github.com/etemesi254/zune-image), [heifer](https://github.com/HarpeLm/Heifer), [jxl-oxide](https://github.com/tirr-c/jxl-oxide), [resvg](https://github.com/linebender/resvg), [moxcms](https://github.com/awxkee/moxcms), [rayon](https://github.com/rayon-rs/rayon), [half](https://github.com/VoidStarKat/half-rs) and [windows-rs](https://github.com/microsoft/windows-rs). Third-party components keep their own licenses.

---

<div align="center">

**Made with ❤️ by [Akulav](https://github.com/Akulav)**

<sub>© 2026 Akulav. Source-available under the <a href="LICENSE">Akulav Source-Available License</a>.</sub>

</div>
