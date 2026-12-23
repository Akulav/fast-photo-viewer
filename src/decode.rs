//! File bytes -> premultiplied sRGB pixels, or light for HDR pictures on HDR screens (hdr.rs). Every common format is decoded by a Rust library; whatever those can't
//! read (camera RAW, JPEG XR, odd files) is offered to the codecs installed in Windows.

use std::io::Cursor;
use std::panic::AssertUnwindSafe;
use std::path::Path;
use std::sync::LazyLock;
use std::time::Duration;

use image::codecs::{gif::GifDecoder, png::PngDecoder, webp::WebPDecoder};
use image::metadata::Orientation;
use image::{AnimationDecoder, DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};
use rayon::prelude::*;

use crate::hdr::{self, Screen, Transfer};

/// What the folder list, the open dialog and the installer treat as a picture.
pub const EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "jpe", "jfif", "png", "apng", "webp", "gif", "bmp", "dib", "avif", "heic", "heif", "hif", "jxl",
    "tif", "tiff", "svg", "svgz", "ico", "tga", "dds", "psd", "qoi", "hdr", "exr", "pbm", "pgm", "ppm", "pnm", "pam",
    "ff", "jxr", "wdp", "dng", "cr2", "cr3", "nef", "arw", "orf", "rw2", "raf", "pef", "srw",
];

/// Camera RAW: often a TIFF whose first picture is a tiny thumbnail, so these go straight to Windows.
const RAW: &[&str] = &["dng", "cr2", "cr3", "nef", "arw", "orf", "rw2", "raf", "pef", "srw"];

const MAX_BYTES: u64 = 4 << 30;

pub struct Pixels {
    pub width: u32,
    pub height: u32,
    /// RGBA, premultiplied: 8 bits of sRGB each, or half floats of light if `wide`.
    pub rgba: Vec<u8>,
    pub wide: bool,
    pub transparent: bool,
}

/// How to turn the stored pixels: mirror left-right first, then this many clockwise quarter turns.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Turn {
    pub mirror: bool,
    pub quarters: u8,
}

impl Turn {
    /// This turn followed by more clockwise quarters.
    pub fn then(self, quarters: u8) -> Self {
        Turn { quarters: (self.quarters + quarters) % 4, ..self }
    }

    /// The stored pixel seen at (x, y), in a picture stored as w x h.
    pub fn source(self, x: usize, y: usize, w: usize, h: usize) -> (usize, usize) {
        let (sx, sy) = match self.quarters % 4 {
            0 => (x, y),
            1 => (y, h - 1 - x),
            2 => (w - 1 - x, h - 1 - y),
            _ => (w - 1 - y, x),
        };
        (if self.mirror { w - 1 - sx } else { sx }, sy)
    }
}

impl From<Orientation> for Turn {
    fn from(o: Orientation) -> Self {
        let (mirror, quarters) = match o {
            Orientation::NoTransforms => (false, 0),
            Orientation::Rotate90 => (false, 1),
            Orientation::Rotate180 => (false, 2),
            Orientation::Rotate270 => (false, 3),
            Orientation::FlipHorizontal => (true, 0),
            Orientation::Rotate270FlipH => (true, 1),
            Orientation::FlipVertical => (true, 2),
            Orientation::Rotate90FlipH => (true, 3),
        };
        Turn { mirror, quarters }
    }
}

pub struct Decoded {
    pub pixels: Pixels,
    /// The picture's own size; differs from the pixels only for SVG, which is drawn larger to stay sharp.
    pub size: (f32, f32),
    pub turn: Turn,
    pub animated: bool,
    /// The file has more than a normal screen can show.
    pub hdr: bool,
}

impl Decoded {
    fn still(pixels: Pixels) -> Self {
        let size = (pixels.width as f32, pixels.height as f32);
        Decoded { pixels, size, turn: Turn::default(), animated: false, hdr: false }
    }
}

type Res<T> = Result<T, String>;

/// Decoders explain themselves in their own jargon; the reader only needs to know this.
fn unreadable<E>(_: E) -> String {
    "The file is damaged, or of a kind this app can’t read.".into()
}

fn extension(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

pub fn is_picture(path: &Path) -> bool {
    EXTENSIONS.contains(&extension(path).as_str())
}

/// `screen` is only asked for HDR pictures: finding out takes a moment that other pictures should not wait for.
pub fn decode_file(path: &Path, screen: &dyn Fn() -> Screen) -> Res<Decoded> {
    let ext = extension(path);
    if RAW.contains(&ext.as_str()) {
        return windows_codec(path, screen).map_err(|_| {
            "Windows has no codec for this camera file. Install “Raw Image Extension” from the Microsoft Store.".into()
        });
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    if bytes.is_empty() {
        return Err("The file is empty.".into());
    }
    // a broken file may make a decoder panic: that is an error like any other
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| decode(&bytes, &ext, screen)))
        .unwrap_or_else(|e| Err(unreadable(e)));
    result.or_else(|e| windows_codec(path, screen).map_err(|_| e))
}

/// Picks the decoder from the content, not the file name: a .jpg that is really a WebP opens fine.
pub fn decode(bytes: &[u8], ext: &str, screen: &dyn Fn() -> Screen) -> Res<Decoded> {
    let head = &bytes[..bytes.len().min(4096)];
    if head.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return photo(bytes, screen);
    }
    if head.starts_with(&[0xFF, 0x0A]) || head.starts_with(b"\0\0\0\x0cJXL ") {
        return jxl(bytes, screen);
    }
    if head.starts_with(b"8BPS") {
        return psd(bytes);
    }
    if head.get(4..8) == Some(b"ftyp") {
        return heif(bytes, screen);
    }
    if ext == "svg" || ext == "svgz" || (head.trim_ascii_start().starts_with(b"<") && contains(head, b"<svg")) {
        return svg(bytes);
    }
    let format =
        image::guess_format(bytes).ok().or_else(|| ImageFormat::from_extension(ext)).ok_or_else(|| unreadable(()))?;
    general(bytes, format, screen)
}

pub fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

// ---- the decoders ----

/// A JPEG, brightened by its gain map if it has one and the screen can show it.
fn photo(bytes: &[u8], screen: &dyn Fn() -> Screen) -> Res<Decoded> {
    let mut photo = jpeg(bytes).or_else(|_| general(bytes, ImageFormat::Jpeg, screen))?;
    if let Some(map) = hdr::gain_map(bytes) {
        photo.hdr = true;
        let screen = screen();
        if screen.is_hdr()
            && let Ok(gains) = jpeg(map.jpeg)
        {
            photo.pixels = map.apply(&photo.pixels, &gains.pixels, screen);
        }
    }
    Ok(photo)
}

fn jpeg(bytes: &[u8]) -> Res<Decoded> {
    use zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};
    let options =
        DecoderOptions::new_fast().set_max_width(65535).set_max_height(65535).jpeg_set_out_colorspace(ColorSpace::RGBA);
    let mut decoder = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(bytes), options);
    decoder.decode_headers().map_err(unreadable)?;
    if matches!(decoder.input_colorspace(), Some(ColorSpace::CMYK | ColorSpace::YCCK)) {
        return Err("CMYK".into()); // `general` converts these
    }
    let mut rgba = decoder.decode().map_err(unreadable)?;
    let (width, height) = decoder.dimensions().ok_or("no size")?;
    if rgba.len() != width * height * 4 {
        return Err("unexpected pixel layout".into());
    }
    if let Some(icc) = decoder.icc_profile() {
        to_srgb(&mut rgba, &icc);
    }
    let turn = decoder.exif().and_then(|e| Orientation::from_exif_chunk(e)).map(Turn::from).unwrap_or_default();
    let pixels = Pixels { width: width as u32, height: height as u32, rgba, wide: false, transparent: false };
    Ok(Decoded { turn, ..Decoded::still(pixels) })
}

fn general(bytes: &[u8], format: ImageFormat, screen: &dyn Fn() -> Screen) -> Res<Decoded> {
    if let Some(mut frames) = Frames::open(bytes, format)
        && let Some((pixels, _)) = frames.next()
    {
        let animated = frames.next().is_some();
        return Ok(Decoded { animated, ..Decoded::still(pixels) });
    }
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits());
    let mut decoder = reader.into_decoder().map_err(unreadable)?;
    let icc = decoder.icc_profile().ok().flatten();
    let turn = decoder.orientation().map(Turn::from).unwrap_or_default();
    let image = DynamicImage::from_decoder(decoder).map_err(unreadable)?;
    let (width, height) = (image.width(), image.height());
    // HDR and EXR hold light
    if matches!(image, DynamicImage::ImageRgb32F(_) | DynamicImage::ImageRgba32F(_)) {
        let light = image.into_rgba32f().into_raw();
        let light = light.as_chunks::<4>().0;
        let hdr = light.par_iter().any(|p| p[..3].iter().any(|v| *v > 1.0));
        let screen = if hdr { screen() } else { Screen::SDR };
        let w = width as usize;
        let pixels = hdr::develop(width, height, screen, |y, line| line.copy_from_slice(&light[y * w..][..w]));
        return Ok(Decoded { turn, hdr, ..Decoded::still(pixels) });
    }
    if format == ImageFormat::Png
        && let Some((matrix, transfer)) = png_light(bytes)
    {
        let stored = image.into_rgba16().into_raw();
        let (stored, w) = (stored.as_chunks::<4>().0, width as usize);
        let pixels = hdr::develop(width, height, screen(), |y, line| {
            for (out, p) in line.iter_mut().zip(&stored[y * w..]) {
                let p = p.map(|v| v as f32 / 65535.0);
                let [r, g, b] = hdr::convert(transfer.light([p[0], p[1], p[2]]), matrix);
                *out = [r, g, b, p[3]];
            }
        });
        return Ok(Decoded { turn, hdr: true, ..Decoded::still(pixels) });
    }
    let mut rgba = to_rgba8(image);
    if let Some(icc) = icc {
        to_srgb(&mut rgba, &icc);
    }
    Ok(Decoded { turn, ..Decoded::still(finish(width, height, rgba)) })
}

fn limits() -> Limits {
    let mut limits = Limits::no_limits();
    limits.max_alloc = Some(MAX_BYTES);
    limits
}

/// The colour block (cICP) of an HDR PNG, such as a screenshot.
fn png_light(bytes: &[u8]) -> Option<(Option<&'static [[f32; 3]; 3]>, Transfer)> {
    let mut at = 8;
    loop {
        let length = u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?) as usize;
        match bytes.get(at + 4..at + 8)? {
            b"cICP" => {
                let code = bytes.get(at + 8..at + 10)?;
                return Some((hdr::matrix(code[0] as u16), Transfer::from_code(code[1] as u16)?));
            }
            b"IDAT" => return None,
            _ => at += length.checked_add(12)?,
        }
    }
}

/// The colours a HEIC or AVIF is stored in, and whether it is HDR: its own light curve, or a gain map next to it.
fn heif_light(bytes: &[u8]) -> (u16, bool) {
    let head = &bytes[..bytes.len().min(1 << 16)];
    let code = |at: usize| head.get(at..at + 2).map_or(0, |b| u16::from_be_bytes([b[0], b[1]]));
    let colours: Vec<_> =
        (0..head.len()).filter(|i| head[*i..].starts_with(b"nclx")).map(|i| (code(i + 4), code(i + 6))).collect();
    let curve = colours.iter().any(|c| Transfer::from_code(c.1).is_some());
    let p3: Vec<u8> = "Display P3".bytes().flat_map(|b| [0, b]).collect();
    let primaries =
        if contains(head, &p3) || contains(head, b"Display P3") { 12 } else { colours.first().map_or(1, |c| c.0) };
    (primaries, curve || contains(head, b"hdrgainmap") || contains(head, b"tmap"))
}

fn heif(bytes: &[u8], screen: &dyn Fn() -> Screen) -> Res<Decoded> {
    let (primaries, hdr) = heif_light(bytes);
    let screen = if hdr { screen() } else { Screen::SDR };
    if screen.is_hdr()
        && let Ok(image) = heifer::decode_hdr_with_options(bytes, &heifer::Options::new(), screen.headroom)
    {
        let (light, w, matrix) = (image.data.as_chunks::<3>().0, image.width as usize, hdr::matrix(primaries));
        let pixels = hdr::develop(image.width, image.height, screen, |y, line| {
            for (out, p) in line.iter_mut().zip(&light[y * w..]) {
                let [r, g, b] = hdr::convert(*p, matrix);
                *out = [r, g, b, 1.0];
            }
        });
        return Ok(Decoded { hdr, ..Decoded::still(pixels) });
    }
    let image = heifer::decode_srgb_rgba8(bytes, &heifer::Options::new()).map_err(unreadable)?;
    Ok(Decoded { hdr, ..Decoded::still(finish(image.width, image.height, image.data)) })
}

fn jxl(bytes: &[u8], screen: &dyn Fn() -> Screen) -> Res<Decoded> {
    use jxl_oxide::{EnumColourEncoding, JxlImage, Moxcms, RenderingIntent};
    let mut image = JxlImage::read_with_defaults(Cursor::new(bytes)).map_err(unreadable)?;
    image.set_cms(Moxcms);
    let hdr = image.hdr_type().is_some();
    let screen = if hdr { screen() } else { Screen::SDR };
    image.request_color_encoding(if screen.is_hdr() {
        EnumColourEncoding::bt2100_pq(RenderingIntent::Relative)
    } else {
        EnumColourEncoding::srgb(RenderingIntent::Relative) // rolls off highlights itself
    });
    let render = image.render_frame(0).map_err(unreadable)?;
    let mut stream = render.stream();
    let (width, height, channels) = (stream.width(), stream.height(), stream.channels() as usize);
    if screen.is_hdr() && channels >= 3 {
        let mut data = vec![0f32; width as usize * height as usize * channels];
        stream.write_to_buffer(&mut data);
        let row = width as usize * channels;
        let pixels = hdr::develop(width, height, screen, |y, line| {
            for (out, p) in line.iter_mut().zip(data[y * row..][..row].chunks_exact(channels)) {
                let [r, g, b] = hdr::convert(Transfer::Pq.light([p[0], p[1], p[2]]), hdr::matrix(9));
                *out = [r, g, b, p.get(3).copied().unwrap_or(1.0)];
            }
        });
        return Ok(Decoded { hdr, ..Decoded::still(pixels) });
    }
    let mut data = vec![0u8; width as usize * height as usize * channels];
    stream.write_to_buffer(&mut data);
    let rgba = expand(&data, channels).ok_or("unexpected pixel layout")?;
    Ok(Decoded { hdr, ..Decoded::still(finish(width, height, rgba)) })
}

/// The flattened picture Photoshop stores in every file (unless "Maximize compatibility" is off). Extra channels are
/// saved selections or a matte over white: not needed.
fn psd(bytes: &[u8]) -> Res<Decoded> {
    const CUT: &str = "The Photoshop file is damaged.";
    let u16_at = |at: usize| bytes.get(at..at + 2).map(|b| u16::from_be_bytes([b[0], b[1]]) as usize).ok_or(CUT);
    let u32_at =
        |at: usize| bytes.get(at..at + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize).ok_or(CUT);
    let (version, channels, height, width, depth, mode) =
        (u16_at(4)?, u16_at(12)?, u32_at(14)?, u32_at(18)?, u16_at(22)?, u16_at(24)?);
    let used = match mode {
        1 => 1, // grey
        3 => 3, // RGB
        4 => 4, // CMYK
        _ => 0,
    };
    if version != 1 || used == 0 || channels < used || !matches!(depth, 8 | 16) {
        return Err("This kind of Photoshop file is not supported.".into());
    }
    if width == 0 || height == 0 || width > 30000 || height > 30000 {
        return Err(CUT.into());
    }
    // three blocks we don't need, each with its length in front: palette, resources, layers
    let mut at = 26;
    for _ in 0..3 {
        at += 4 + u32_at(at)?;
    }
    let packed = match u16_at(at)? {
        0 => false,
        1 => true,
        _ => return Err("This kind of Photoshop file is not supported.".into()),
    };
    at += 2;
    let row = width * depth / 8;
    // the length of every packed row of every channel comes first
    let mut data = if packed { at + height * channels * 2 } else { at };
    let mut planes = vec![0u8; width * height * used];
    let mut line = Vec::with_capacity(row);
    for (i, out) in planes.chunks_exact_mut(width).enumerate() {
        let length = if packed { u16_at(at + i * 2)? } else { row };
        let source = bytes.get(data..data + length).ok_or(CUT)?;
        data += length;
        let source = if packed { unpack(source, &mut line, row) } else { source };
        // of 16 bits the first byte is the upper one
        out.iter_mut().zip(source.iter().step_by(depth / 8)).for_each(|(o, v)| *o = *v);
    }
    let area = width * height;
    let mut rgba = vec![255u8; area * 4];
    for (i, p) in rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let v = |channel: usize| planes[channel * area + i];
        let rgb = match used {
            1 => [v(0); 3],
            3 => [v(0), v(1), v(2)],
            // stored inverted: 255 is no ink
            _ => [0, 1, 2].map(|c| (v(c) as u16 * v(3) as u16 / 255) as u8),
        };
        p[..3].copy_from_slice(&rgb);
    }
    Ok(Decoded::still(Pixels { width: width as u32, height: height as u32, rgba, wide: false, transparent: false }))
}

/// PackBits: a count, then that many bytes as they are, or one byte to repeat.
fn unpack<'a>(mut source: &[u8], line: &'a mut Vec<u8>, row: usize) -> &'a [u8] {
    line.clear();
    while let [n, rest @ ..] = source {
        let used = match *n as i8 {
            -128 => 0,
            n if n >= 0 => {
                let count = (n as usize + 1).min(rest.len());
                line.extend(&rest[..count]);
                count
            }
            n => {
                line.extend(rest.first().into_iter().cycle().take(1 + n.unsigned_abs() as usize));
                1.min(rest.len())
            }
        };
        source = &rest[used..];
        if line.len() >= row {
            break;
        }
    }
    line
}

fn svg(bytes: &[u8]) -> Res<Decoded> {
    use resvg::{tiny_skia, usvg};
    // lists the installed fonts once, when a drawing first has text
    static FONTS: LazyLock<usvg::FontdbResolver> = LazyLock::new(usvg::FontdbResolver::system);
    let resolvers = usvg::Resolvers { font: &*FONTS, ..Default::default() };
    let tree = usvg::Tree::from_data(bytes, &usvg::Options::default(), &resolvers).map_err(unreadable)?;
    let size = (tree.size().width(), tree.size().height());
    let scale = (2560.0 / size.0.max(size.1)).clamp(1.0, 64.0).min(16384.0 / size.0.max(size.1));
    let (width, height) = ((size.0 * scale).ceil().max(1.0) as u32, (size.1 * scale).ceil().max(1.0) as u32);
    let mut pixmap = tiny_skia::Pixmap::new(width, height).ok_or("The drawing is too large.")?;
    let fit = tiny_skia::Transform::from_scale(width as f32 / size.0, height as f32 / size.1);
    resvg::render(&tree, fit, &mut pixmap.as_mut());
    let rgba = pixmap.take(); // already premultiplied
    let transparent = has_alpha(&rgba);
    Ok(Decoded { size, ..Decoded::still(Pixels { width, height, rgba, wide: false, transparent }) })
}

/// The codecs installed in Windows (WIC).
fn windows_codec(path: &Path, screen: &dyn Fn() -> Screen) -> Res<Decoded> {
    use windows::Win32::Foundation::GENERIC_READ;
    use windows::Win32::Graphics::Imaging::*;
    use windows::Win32::System::Com::*;
    use windows::core::{GUID, HSTRING};
    const LIGHT: [GUID; 8] = [
        GUID_WICPixelFormat128bppRGBAFloat,
        GUID_WICPixelFormat128bppPRGBAFloat,
        GUID_WICPixelFormat128bppRGBFloat,
        GUID_WICPixelFormat96bppRGBFloat,
        GUID_WICPixelFormat64bppRGBAHalf,
        GUID_WICPixelFormat64bppPRGBAHalf,
        GUID_WICPixelFormat64bppRGBHalf,
        GUID_WICPixelFormat48bppRGBHalf,
    ];
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED); // stays for the life of this worker thread
        (|| {
            let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let decoder = factory.CreateDecoderFromFilename(
                &HSTRING::from(path),
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            )?;
            let converter = factory.CreateFormatConverter()?;
            let frame = decoder.GetFrame(0)?;
            // floating point is how Windows saves HDR screenshots (.jxr)
            let float = LIGHT.contains(&frame.GetPixelFormat()?);
            converter.Initialize(
                &frame,
                if float { &GUID_WICPixelFormat128bppRGBAFloat } else { &GUID_WICPixelFormat32bppPRGBA },
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )?;
            let (mut width, mut height) = (0, 0);
            converter.GetSize(&mut width, &mut height)?;
            if float {
                let w = width as usize;
                let mut light = vec![[0f32; 4]; w * height as usize];
                let bytes = std::slice::from_raw_parts_mut(light.as_mut_ptr().cast(), size_of_val(&light[..]));
                converter.CopyPixels(std::ptr::null(), width * 16, bytes)?;
                let hdr = light.par_iter().any(|p| p[..3].iter().any(|v| *v > 1.01));
                // 1 is 80 nits here, unless nothing is brighter: then it is just white
                let (screen, scale) = if hdr { (screen(), 80.0 / hdr::WHITE) } else { (Screen::SDR, 1.0) };
                let pixels = hdr::develop(width, height, screen, |y, line| {
                    for (out, p) in line.iter_mut().zip(&light[y * w..]) {
                        *out = [p[0] * scale, p[1] * scale, p[2] * scale, p[3]];
                    }
                });
                return Ok(Decoded { hdr, ..Decoded::still(pixels) });
            }
            let mut rgba = vec![0u8; width as usize * height as usize * 4];
            converter.CopyPixels(std::ptr::null(), width * 4, &mut rgba)?;
            let transparent = has_alpha(&rgba);
            Ok(Decoded::still(Pixels { width, height, rgba, wide: false, transparent }))
        })()
        .map_err(|e: windows::core::Error| e.message())
    }
}

// ---- animation ----

/// The frames of an animated GIF, WebP or PNG, one at a time, with how long each one stays.
pub struct Frames<'a>(image::Frames<'a>);

impl<'a> Frames<'a> {
    fn open(bytes: &'a [u8], format: ImageFormat) -> Option<Self> {
        let cursor = Cursor::new(bytes);
        let frames = match format {
            ImageFormat::Gif => GifDecoder::new(cursor).ok()?.into_frames(),
            ImageFormat::WebP => {
                let decoder = WebPDecoder::new(cursor).ok()?;
                decoder.has_animation().then(|| decoder.into_frames())?
            }
            ImageFormat::Png => {
                // the marker chunk comes before the pixels; most PNGs have none and skip this second look
                if !contains(&bytes[..bytes.len().min(1 << 16)], b"acTL") {
                    return None;
                }
                let decoder = PngDecoder::new(cursor).ok()?;
                decoder.is_apng().ok()?.then(|| decoder.apng().ok())??.into_frames()
            }
            _ => return None,
        };
        Some(Frames(frames))
    }

    pub fn new(bytes: &'a [u8]) -> Option<Self> {
        Self::open(bytes, image::guess_format(bytes).ok()?)
    }
}

impl Iterator for Frames<'_> {
    type Item = (Pixels, Duration);
    fn next(&mut self) -> Option<Self::Item> {
        let frame = self.0.next()?.ok()?;
        let delay = Duration::from(frame.delay());
        // like every browser: a delay of (almost) nothing means "not set"
        let delay = if delay <= Duration::from_millis(10) { Duration::from_millis(100) } else { delay };
        let buffer = frame.into_buffer();
        let (width, height) = buffer.dimensions();
        Some((finish(width, height, buffer.into_raw()), delay))
    }
}

// ---- pixels ----

/// Pixels per parallel piece of work.
const CHUNK: usize = 1 << 16;

fn to_rgba8(image: DynamicImage) -> Vec<u8> {
    match image {
        DynamicImage::ImageRgba8(i) => i.into_raw(),
        DynamicImage::ImageRgb8(i) => expand(i.as_raw(), 3).unwrap(),
        DynamicImage::ImageLuma8(i) => expand(i.as_raw(), 1).unwrap(),
        DynamicImage::ImageLumaA8(i) => expand(i.as_raw(), 2).unwrap(),
        other => other.into_rgba8().into_raw(),
    }
}

/// Grey, grey + alpha, RGB or RGBA to RGBA.
fn expand(data: &[u8], channels: usize) -> Option<Vec<u8>> {
    if !(1..=4).contains(&channels) {
        return None;
    }
    let mut rgba = vec![0u8; data.len() / channels * 4];
    rgba.par_chunks_mut(CHUNK * 4).zip(data.par_chunks(CHUNK * channels)).for_each(|(out, src)| {
        let out = out.as_chunks_mut::<4>().0.iter_mut();
        match channels {
            1 => out.zip(src).for_each(|(o, &g)| *o = [g, g, g, 255]),
            2 => out.zip(src.as_chunks::<2>().0).for_each(|(o, &[g, a])| *o = [g, g, g, a]),
            3 => out.zip(src.as_chunks::<3>().0).for_each(|(o, &[r, g, b])| *o = [r, g, b, 255]),
            _ => out.zip(src.as_chunks::<4>().0).for_each(|(o, s)| *o = *s),
        }
    });
    Some(rgba)
}

fn has_alpha(rgba: &[u8]) -> bool {
    rgba.par_chunks(CHUNK * 4).any(|c| c.as_chunks::<4>().0.iter().fold(255, |a, p| a & p[3]) != 255)
}

/// Straight alpha to premultiplied, which is what the GPU blends.
pub fn finish(width: u32, height: u32, mut rgba: Vec<u8>) -> Pixels {
    let transparent = has_alpha(&rgba);
    if transparent {
        rgba.par_chunks_mut(CHUNK * 4).for_each(|c| {
            for p in c.as_chunks_mut::<4>().0 {
                let a = p[3] as u32;
                for v in &mut p[..3] {
                    *v = ((*v as u32 * a + 127) / 255) as u8;
                }
            }
        });
    }
    Pixels { width, height, rgba, wide: false, transparent }
}

/// Converts from the picture's colour profile (iPhone photos are Display P3, for example). sRGB is left alone.
fn to_srgb(rgba: &mut [u8], icc: &[u8]) {
    use moxcms::{ColorProfile, DataColorSpace, Layout, TransformOptions};
    let wide: Vec<u8> = "sRGB".bytes().flat_map(|b| [0, b]).collect();
    if contains(icc, b"sRGB") || contains(icc, &wide) {
        return;
    }
    let Ok(profile) = ColorProfile::new_from_slice(icc) else {
        return;
    };
    if profile.color_space != DataColorSpace::Rgb {
        return;
    }
    let srgb = ColorProfile::new_srgb();
    let Ok(transform) = profile.create_transform_8bit(Layout::Rgba, &srgb, Layout::Rgba, TransformOptions::default())
    else {
        return;
    };
    rgba.par_chunks_mut(CHUNK * 4).for_each(|chunk| {
        let source = chunk.to_vec();
        let _ = transform.transform(&source, chunk);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(bytes: &[u8], ext: &str) -> Res<Decoded> {
        super::decode(bytes, ext, &|| Screen::SDR)
    }
    use image::{Rgba, RgbaImage};

    /// Left half red, right half blue, bottom row green: enough to see colour, order and orientation.
    fn sample() -> RgbaImage {
        RgbaImage::from_fn(64, 48, |x, y| match (x, y) {
            (_, 32..) => Rgba([0, 200, 0, 255]),
            (..32, _) => Rgba([200, 0, 0, 255]),
            _ => Rgba([0, 0, 200, 255]),
        })
    }

    fn encode(format: ImageFormat, image: DynamicImage) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        image.write_to(&mut out, format).unwrap();
        out.into_inner()
    }

    fn pixel(d: &Decoded, x: u32, y: u32) -> [u8; 4] {
        let at = (y * d.pixels.width + x) as usize * 4;
        d.pixels.rgba[at..at + 4].try_into().unwrap()
    }

    fn close(got: [u8; 4], want: [u8; 4], what: &str) {
        let near = got.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 12);
        assert!(near, "{what}: got {got:?}, expected {want:?}");
    }

    fn check(bytes: &[u8], ext: &str) {
        let d = decode(bytes, ext).unwrap_or_else(|e| panic!("{ext}: {e}"));
        assert_eq!((d.pixels.width, d.pixels.height), (64, 48), "{ext}");
        assert!(!d.pixels.transparent && !d.animated, "{ext}");
        close(pixel(&d, 8, 8), [200, 0, 0, 255], ext);
        close(pixel(&d, 56, 8), [0, 0, 200, 255], ext);
        close(pixel(&d, 30, 44), [0, 200, 0, 255], ext);
    }

    #[test]
    fn common_formats() {
        use ImageFormat::*;
        let rgb = || DynamicImage::ImageRgb8(DynamicImage::ImageRgba8(sample()).into_rgb8());
        for (format, ext) in [
            (Jpeg, "jpg"),
            (Png, "png"),
            (Gif, "gif"),
            (WebP, "webp"),
            (Bmp, "bmp"),
            (Tiff, "tif"),
            (Tga, "tga"),
            (Pnm, "ppm"),
            (Qoi, "qoi"),
        ] {
            check(&encode(format, rgb()), ext);
        }
        check(&encode(Ico, DynamicImage::ImageRgba8(sample())), "ico");
        check(&encode(Farbfeld, DynamicImage::ImageRgba16(DynamicImage::ImageRgba8(sample()).into_rgba16())), "ff");
        check(&encode(Png, DynamicImage::ImageRgb16(rgb().into_rgb16())), "png");
        // linear light, as these formats store it
        let mut linear = rgb().into_rgb32f();
        linear.pixels_mut().for_each(|p| p.0 = p.0.map(|v| ((v + 0.055) / 1.055).powf(2.4) * (v > 0.0) as u8 as f32));
        check(&encode(Hdr, DynamicImage::ImageRgb32F(linear.clone())), "hdr");
        check(&encode(OpenExr, DynamicImage::ImageRgb32F(linear)), "exr");
    }

    #[test]
    fn content_beats_the_extension() {
        check(&encode(ImageFormat::Png, DynamicImage::ImageRgba8(sample())), "jpg");
    }

    #[test]
    fn heic_and_avif() {
        let options = heifer::EncodeOptions::new().with_quality(90);
        let rgb = DynamicImage::ImageRgba8(sample()).into_rgb8();
        check(&heifer::encode_rgb8(64, 48, &rgb, &options).unwrap(), "heic");
        check(&heifer::encode_rgb8(64, 48, &rgb, &options.with_codec(heifer::EncodeCodec::Av1)).unwrap(), "avif");
    }

    /// Like an iPhone photo: a normal picture and a gain map, four times brighter on the right.
    #[test]
    fn heic_with_a_gain_map() {
        let options = heifer::EncodeOptions::new().with_quality(95);
        let base = heifer::decode(&heifer::encode_rgb8(64, 64, &[188; 64 * 64 * 3], &options).unwrap()).unwrap();
        let mut light =
            heifer::decode_hdr(&heifer::encode_rgb8(64, 64, &[188; 64 * 64 * 3], &options).unwrap()).unwrap();
        light
            .data
            .as_chunks_mut::<3>()
            .0
            .iter_mut()
            .enumerate()
            .filter(|(i, _)| i % 64 >= 32)
            .for_each(|(_, p)| p.iter_mut().for_each(|v| *v *= 4.0));
        light.headroom = 4.0;
        let file = heifer::encode_hdr(&base, &light, &options).unwrap();
        assert!(!decode(&file, "heic").unwrap().pixels.wide);
        let d = super::decode(&file, "heic", &|| Screen { headroom: 6.0, white: 1.0 }).unwrap();
        assert!(d.hdr && d.pixels.wide);
        let at = |x: usize| {
            half::f16::from_le_bytes([d.pixels.rgba[(32 * 64 + x) * 8], d.pixels.rgba[(32 * 64 + x) * 8 + 1]]).to_f32()
        };
        assert!((at(8) - 0.5).abs() < 0.05 && (at(56) - 2.0).abs() < 0.2, "{} {}", at(8), at(56));
    }

    #[test]
    fn jpeg_xl() {
        // the example picture from jxl-oxide's documentation
        let bytes = [
            0xff, 0x0a, 0x30, 0x54, 0x10, 0x09, 0x08, 0x06, 0x01, 0x00, 0x78, 0x00, 0x4b, 0x38, 0x41, 0x3c, 0xb6, 0x3a,
            0x51, 0xfe, 0x00, 0x47, 0x1e, 0xa0, 0x85, 0xb8, 0x27, 0x1a, 0x48, 0x45, 0x84, 0x1b, 0x71, 0x4f, 0xa8, 0x3e,
            0x8e, 0x30, 0x03, 0x92, 0x84, 0x01,
        ];
        let d = decode(&bytes, "jxl").unwrap();
        assert!(d.pixels.width > 0 && d.pixels.rgba.len() == (d.pixels.width * d.pixels.height * 4) as usize);
        assert!(d.pixels.rgba.iter().any(|v| *v != d.pixels.rgba[0]));
    }

    /// White at 1000 nits, in every format that can say so.
    #[test]
    fn hdr_pictures() {
        let screen = || Screen { headroom: 6.0, white: 2.0 };
        let first = |bytes: &[u8], ext: &str| {
            let d = super::decode(bytes, ext, &screen).unwrap();
            assert!(d.hdr && d.pixels.wide, "{ext}");
            let sdr = decode(bytes, ext).unwrap();
            assert!(sdr.hdr && !sdr.pixels.wide && sdr.pixels.rgba[0] > 240, "{ext}: {:?}", &sdr.pixels.rgba[..4]);
            half::f16::from_le_bytes([d.pixels.rgba[0], d.pixels.rgba[1]]).to_f32()
        };
        let light = image::Rgb32FImage::from_pixel(8, 8, image::Rgb([1000.0 / 203.0; 3]));
        for (format, ext) in [(ImageFormat::OpenExr, "exr"), (ImageFormat::Hdr, "hdr")] {
            let got = first(&encode(format, DynamicImage::ImageRgb32F(light.clone())), ext);
            assert!((got - 9.85).abs() < 0.2, "{ext}: {got}");
        }
        // PQ stores 1000 nits as 0.7518
        let grey = image::ImageBuffer::from_pixel(8, 8, image::Rgb([(0.7518 * 65535.0) as u16; 3]));
        let mut png = encode(ImageFormat::Png, DynamicImage::ImageRgb16(grey));
        png.splice(33..33, *b"\0\0\0\x04cICP\x09\x10\0\x01\0\0\0\0"); // after the header, checksum unread
        assert_eq!(png_light(&png).map(|l| l.1), Some(Transfer::Pq));
        let got = first(&png, "png");
        assert!((got - 9.85).abs() < 0.2, "png: {got}");
    }

    #[test]
    fn photoshop() {
        let image = DynamicImage::ImageRgba8(sample()).into_rgb8();
        let mut psd = b"8BPS\0\x01\0\0\0\0\0\0\0\x03\0\0\0\x30\0\0\0\x40\0\x08\0\x03".to_vec();
        psd.extend([0; 12]); // no palette, resources or layers
        psd.extend([0, 0]); // uncompressed, one plane after the other
        let header = psd.len();
        (0..3).for_each(|c| psd.extend(image.pixels().map(|p| p[c])));
        check(&psd, "psd");

        // the same packed, with a fourth channel: every half row is one repeated byte
        psd.truncate(header - 2);
        psd[13] = 4;
        psd.extend([0, 1]);
        (0..48 * 4).for_each(|_| psd.extend([0, 4]));
        for c in 0..4 {
            for y in 0..48 {
                let v = |x| if c < 3 { image.get_pixel(x, y)[c] } else { 9 };
                psd.extend([-31i8 as u8, v(0), -31i8 as u8, v(40)]);
            }
        }
        check(&psd, "psd");
        psd.truncate(header + 500);
        assert!(decode(&psd, "psd").is_err());
    }

    #[test]
    fn svg_is_drawn_large() {
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="48">
            <rect width="32" height="48" fill="#c80000"/><text x="40" y="20">a</text></svg>"##;
        let d = decode(svg, "svg").unwrap();
        assert_eq!((d.size, d.pixels.width), ((64.0, 48.0), 2560));
        assert!(d.pixels.transparent);
        close(pixel(&d, 300, 300), [200, 0, 0, 255], "svg");
    }

    #[test]
    fn alpha_is_premultiplied() {
        let image = RgbaImage::from_pixel(5, 5, Rgba([200, 100, 0, 128]));
        let d = decode(&encode(ImageFormat::Png, DynamicImage::ImageRgba8(image)), "png").unwrap();
        assert!(d.pixels.transparent);
        close(pixel(&d, 2, 2), [100, 50, 0, 128], "png");
    }

    #[test]
    fn animations() {
        use image::{Delay, Frame, codecs::gif::GifEncoder};
        let mut gif = Vec::new();
        let mut encoder = GifEncoder::new(&mut gif);
        for (color, ms) in [([255, 0, 0, 255], 50), ([0, 0, 255, 255], 0)] {
            let picture = RgbaImage::from_pixel(8, 8, Rgba(color));
            encoder.encode_frame(Frame::from_parts(picture, 0, 0, Delay::from_numer_denom_ms(ms, 1))).unwrap();
        }
        drop(encoder);
        assert!(decode(&gif, "gif").unwrap().animated);
        let frames: Vec<_> = Frames::new(&gif).unwrap().collect();
        assert_eq!(frames.iter().map(|f| f.1.as_millis()).collect::<Vec<_>>(), [50, 100]);
        assert_eq!(frames[1].0.rgba[..4], [0, 0, 255, 255]);
    }

    #[test]
    fn colour_profiles() {
        use moxcms::ColorProfile;
        // pure Display P3 green is beyond sRGB: red and blue stay 0, green is full
        let p3 = ColorProfile::new_display_p3().encode().unwrap();
        let mut rgba = [180, 120, 90, 255].repeat(10);
        to_srgb(&mut rgba, &p3);
        assert!(rgba[0] > 183 && rgba[2] < 89 && rgba[3] == 255, "{:?}", &rgba[..4]);
    }

    #[test]
    fn the_setup_registers_the_same_extensions() {
        let setup = include_str!("../installer/fast-photo-viewer.iss");
        assert!(setup.contains(&format!("#define Extensions \"{}\"", EXTENSIONS.join(","))));
    }

    #[test]
    fn broken_files_are_errors() {
        let png = encode(ImageFormat::Png, DynamicImage::ImageRgba8(sample()));
        assert!(decode(&png[..40], "png").is_err());
        assert!(decode(b"hello there", "jpg").is_err());
        let missing = decode_file(Path::new("no such file.png"), &|| Screen::SDR);
        assert!(missing.is_err());
    }
}
