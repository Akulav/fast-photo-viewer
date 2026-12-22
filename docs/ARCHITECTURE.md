# How it works

One window, a few background threads, no framework.

| File | What it does |
| --- | --- |
| [`src/main.rs`](../src/main.rs) | The window: keys, mouse, menu, zoom and position, which file is shown |
| [`src/loader.rs`](../src/loader.rs) | Background threads: decoding ahead, listing the folder, playing animations |
| [`src/decode.rs`](../src/decode.rs) | File → sRGB pixels, one function per family of formats |
| [`src/gpu.rs`](../src/gpu.rs) | Direct3D 11 textures and Direct2D drawing |
| [`src/shell.rs`](../src/shell.rs) | Recycle bin, clipboard, dialogs, Explorer, remembered window position |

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

## Colours

Embedded profiles (Display P3, Adobe RGB, …) are converted to sRGB. The monitor's own profile is not applied, and HDR pictures are shown in SDR.

## Windows codecs

What the Rust decoders can't read is offered to the codecs installed in Windows. That is how camera RAW (needs *Raw Image Extension* from the Microsoft Store) and JPEG XR open.

## Measuring

```powershell
fast-photo-viewer.exe --time photo.jpg | Out-String
```

prints how long after launch the picture was on screen, and closes.
