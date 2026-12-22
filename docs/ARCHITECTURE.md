# How it works

One window, a few background threads, no framework.

| File | What it does |
| --- | --- |
| [`src/main.rs`](../src/main.rs) | The window: keys, mouse, menu, zoom and position, which file is shown |
| [`src/loader.rs`](../src/loader.rs) | Background threads: decoding ahead, listing the folder, playing animations |
| [`src/decode.rs`](../src/decode.rs) | File → sRGB pixels, one function per family of formats |
| [`src/gpu.rs`](../src/gpu.rs) | Direct3D 11 textures and Direct2D drawing |
| [`src/edit.rs`](../src/edit.rs) | Saving turned and cropped copies |
| [`src/shell.rs`](../src/shell.rs) | Recycle bin, clipboard, dialogs, Explorer, default app, the registry |
| [`src/update.rs`](../src/update.rs) | Finding, checking and installing a newer version |

## From a double click to a picture

1. `start()` hands the file to a decoding thread at once. The graphics device and the window are made at the same time.
2. The decoding thread reads the file, picks the decoder from the file's first bytes (not its name) and uploads the pixels to the graphics card itself, so the window never waits for a copy.
3. The window opens once the picture is ready, or after 200 ms, whichever is first.
4. The folder is listed on another thread, in Explorer's name order.

## Browsing

- The current picture gets the whole processor. Once it is there, the next, previous and two more neighbours are decoded.
- Pixels live only in graphics memory. The neighbours are dropped as you move on, and fewer are kept when they pass 1 GB.
- Until the new picture is ready the old one stays: no flicker, no empty window.
- Coming back to the window lists the folder again, so new, changed and deleted files show up.
- Animations are decoded a few frames ahead while they play, so a long one takes no more memory than a short one.

## Drawing

- The window is drawn only when something changes. Idle, the app uses no processor time.
- Smaller than 100%: high-quality cubic scaling. 100%: exactly the picture's pixels. From 400%: sharp squares.
- Pictures wider or taller than 16384 pixels become several textures.
- Without a usable graphics driver Windows' software renderer (WARP) takes over.

## Turning and cropping

- Both write a new file (`create_new`, so an existing one is never replaced). The original is only read.
- A turned JPEG keeps its compressed pixels: only the orientation in its EXIF block changes, or a small block is added.
- Everything else is decoded again, cut and encoded: JPEG at quality 95, PNG and WebP without loss.
- EXIF is copied for JPEG, PNG and WebP. Its thumbnail and the maker's private block are blanked, because they can show what was cut away.

## Colours

Embedded profiles (Display P3, Adobe RGB, …) are converted to sRGB. The monitor's own profile is not applied, and HDR pictures are shown in SDR.

## Windows codecs

What the Rust decoders can't read is offered to the codecs installed in Windows. That is how camera RAW (needs *Raw Image Extension* from the Microsoft Store) and JPEG XR open.

## Updates

- 1.5 seconds after start, if the last check is over a day old, a thread asks `github.com/…/releases/latest` where it leads: that address holds the newest version. The answer is remembered, so other launches that day don't ask.
- **Update** downloads `fast-photo-viewer-X.Y.Z-windows-x64-setup.exe` and `…-SHA256SUMS.txt` from that release. If the SHA-256 matches, the setup runs silently on the same folder and opens the new version with the same picture (`/LAUNCH=1 /OPEN=<picture>`).
- A copy without the setup's uninstaller next to it (built from source) opens the release page instead.
- The file names are part of this: installed copies look for them.

## Settings

`HKEY_CURRENT_USER\Software\Akulav\Fast Photo Viewer`: window position, `AutoUpdate` (0 = off), the last check and its answer. The uninstaller removes it.

## Measuring

```powershell
fast-photo-viewer.exe --time photo.jpg | Out-String
```

prints how long after launch the picture was on screen, and closes.
