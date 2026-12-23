//! Turning and cropping: always saved as a new file next to the original, which is never touched.

use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};

use image::codecs::{jpeg::JpegEncoder, png::PngEncoder, webp::WebPEncoder};
use image::metadata::Orientation;
use image::{
    DynamicImage, ExtendedColorType, ImageDecoder, ImageEncoder, ImageFormat, ImageReader, RgbImage, RgbaImage,
};
use rayon::prelude::*;

use crate::decode::{self, Decoded, Turn};
use crate::hdr::Screen;

/// A selection in the picture as seen: left, top, right, bottom, at 100%.
pub type Area = [f32; 4];

type Res<T> = Result<T, String>;

/// Saves the picture turned by `quarters` (on top of its own orientation) and cut to `area`. Returns the new file.
pub fn save_copy(path: &Path, quarters: u8, area: Option<Area>) -> Res<PathBuf> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let extension = path.extension().unwrap_or_default().to_string_lossy().to_string();
    let format = image::guess_format(&bytes).ok();
    if area.is_none()
        && format == Some(ImageFormat::Jpeg)
        && let Some(turned) = turn_jpeg(&bytes, quarters)
    {
        return write_new(path, &extension, &turned);
    }
    let picture = decode::decode_file(path, &|| Screen::SDR)?;
    if picture.animated {
        return Err("Animations can’t be turned or cropped.".into());
    }
    let transparent = picture.pixels.transparent;
    let image = cut(&picture, quarters, area);
    let exif = format.and_then(|f| exif_of(&bytes, f));
    // the same kind of file where we can write it, else JPEG for photos and PNG for what has transparent parts
    let (format, extension) = match format {
        Some(f @ (ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::WebP | ImageFormat::Bmp | ImageFormat::Tiff)) => {
            (
                f,
                if ImageFormat::from_extension(&extension) == Some(f) {
                    extension
                } else {
                    f.extensions_str()[0].into()
                },
            )
        }
        Some(ImageFormat::Gif | ImageFormat::Ico | ImageFormat::Qoi | ImageFormat::Tga) => {
            (ImageFormat::Png, "png".into())
        }
        _ if transparent => (ImageFormat::Png, "png".into()),
        _ => (ImageFormat::Jpeg, "jpg".into()),
    };
    let data = encode(image, transparent, format, exif)?;
    write_new(path, &extension, &data)
}

/// "photo (edited).jpg", or "(edited 2)" and so on: never an existing file.
fn write_new(original: &Path, extension: &str, data: &[u8]) -> Res<PathBuf> {
    let name = original.file_stem().unwrap_or_default().to_string_lossy();
    for n in 1..1000 {
        let mark = if n == 1 { "edited".into() } else { format!("edited {n}") };
        let path = original.with_file_name(format!("{name} ({mark}).{extension}"));
        match std::fs::File::create_new(&path) {
            Ok(mut file) => {
                return match file.write_all(data) {
                    Ok(()) => Ok(path),
                    Err(e) => {
                        drop(file);
                        let _ = std::fs::remove_file(&path); // our own half-written file
                        Err(e.to_string())
                    }
                };
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    Err("There are too many edited copies.".into())
}

/// The pixels as seen, straight alpha.
fn cut(picture: &Decoded, quarters: u8, area: Option<Area>) -> RgbaImage {
    let turn = picture.turn.then(quarters);
    let (w, h) = (picture.pixels.width, picture.pixels.height);
    let (seen_w, seen_h) = if turn.quarters % 2 == 1 { (h, w) } else { (w, h) };
    // drawings are decoded larger than their size
    let scale = w as f32 / picture.size.0;
    let area = area.unwrap_or([0.0, 0.0, f32::MAX, f32::MAX]).map(|v| (v * scale).round());
    let left = (area[0] as u32).min(seen_w - 1);
    let top = (area[1] as u32).min(seen_h - 1);
    let width = (area[2].min(seen_w as f32) as u32).saturating_sub(left).max(1);
    let height = (area[3].min(seen_h as f32) as u32).saturating_sub(top).max(1);
    let source = picture.pixels.rgba.as_chunks::<4>().0;
    let mut out = vec![0u8; width as usize * height as usize * 4];
    out.par_chunks_mut(width as usize * 4).enumerate().for_each(|(y, row)| {
        for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (sx, sy) = turn.source(x + left as usize, y + top as usize, w as usize, h as usize);
            let [r, g, b, a] = source[sy * w as usize + sx];
            let straight = |v: u8| {
                if a == 0 { 0 } else { ((v as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8 }
            };
            *pixel = if a == 255 { [r, g, b, a] } else { [straight(r), straight(g), straight(b), a] };
        }
    });
    RgbaImage::from_raw(width, height, out).unwrap()
}

fn encode(image: RgbaImage, transparent: bool, format: ImageFormat, exif: Option<Vec<u8>>) -> Res<Vec<u8>> {
    let failed = |_| "The picture could not be saved.".to_string();
    let (w, h) = image.dimensions();
    let mut out = Cursor::new(Vec::new());
    let rgb = || -> RgbImage { DynamicImage::ImageRgba8(image.clone()).into_rgb8() };
    let (data, color) = if transparent {
        (image.as_raw().clone(), ExtendedColorType::Rgba8)
    } else {
        (rgb().into_raw(), ExtendedColorType::Rgb8)
    };
    macro_rules! with_exif {
        ($encoder:expr) => {{
            let mut encoder = $encoder;
            if let Some(exif) = exif {
                let _ = encoder.set_exif_metadata(exif);
            }
            encoder.write_image(&data, w, h, color).map_err(failed)?;
        }};
    }
    match format {
        ImageFormat::Jpeg => with_exif!(JpegEncoder::new_with_quality(&mut out, 95)),
        ImageFormat::Png => with_exif!(PngEncoder::new(&mut out)),
        ImageFormat::WebP => with_exif!(WebPEncoder::new_lossless(&mut out)),
        other => image::write_buffer_with_format(&mut out, &data, w, h, color, other).map_err(failed)?,
    }
    Ok(out.into_inner())
}

/// The camera's data (date, place, lens), ready for the edited copy.
fn exif_of(bytes: &[u8], format: ImageFormat) -> Option<Vec<u8>> {
    let mut decoder = ImageReader::with_format(Cursor::new(bytes), format).into_decoder().ok()?;
    let mut exif = decoder.exif_metadata().ok()??;
    clean(&mut exif)?;
    Some(exif)
}

/// The tables of an EXIF block (a small TIFF file).
struct Tiff<'a> {
    data: &'a mut [u8],
    little: bool,
}

const ORIENTATION: usize = 0x0112;
const THUMBNAIL_AT: usize = 0x0201;
const THUMBNAIL_LENGTH: usize = 0x0202;
const EXIF_TABLE: usize = 0x8769;
const MAKER_NOTE: usize = 0x927C;

impl<'a> Tiff<'a> {
    fn new(data: &'a mut [u8]) -> Option<Self> {
        let little = match data.get(..4)? {
            b"II*\0" => true,
            b"MM\0*" => false,
            _ => return None,
        };
        Some(Tiff { data, little })
    }

    fn number(&self, at: usize, length: usize) -> Option<usize> {
        let bytes = self.data.get(at..at.checked_add(length)?)?;
        let add = |n: usize, b: &u8| n << 8 | *b as usize;
        Some(if self.little { bytes.iter().rev().fold(0, add) } else { bytes.iter().fold(0, add) })
    }

    fn put_u16(&mut self, at: usize, value: u16) -> Option<()> {
        let bytes = if self.little { value.to_le_bytes() } else { value.to_be_bytes() };
        self.data.get_mut(at..at + 2)?.copy_from_slice(&bytes);
        Some(())
    }

    /// Where the entry for a tag starts, in the table at `table`.
    fn entry(&self, table: usize, tag: usize) -> Option<usize> {
        let count = self.number(table, 2)?;
        (0..count).map(|i| table + 2 + i * 12).find(|at| self.number(*at, 2) == Some(tag))
    }

    fn value(&self, table: usize, tag: usize) -> Option<usize> {
        self.number(self.entry(table, tag)? + 8, 4)
    }

    fn blank(&mut self, at: usize, length: usize) -> Option<()> {
        self.data.get_mut(at..at.checked_add(length)?)?.fill(0);
        Some(())
    }
}

/// The copy's pixels are upright already, and what was cut away must not live on in a hidden preview: the thumbnail
/// and the camera maker's private block are blanked. `None` if the block can't be understood; it is left out then.
fn clean(exif: &mut [u8]) -> Option<()> {
    let mut tiff = Tiff::new(exif)?;
    let main = tiff.number(4, 4)?;
    if let Some(entry) = tiff.entry(main, ORIENTATION) {
        tiff.put_u16(entry + 8, 1)?;
    }
    let next = main + 2 + tiff.number(main, 2)? * 12;
    let second = tiff.number(next, 4)?;
    if second != 0 {
        if let (Some(at), Some(length)) = (tiff.value(second, THUMBNAIL_AT), tiff.value(second, THUMBNAIL_LENGTH)) {
            tiff.blank(at, length)?;
        }
        tiff.blank(next, 4)?;
    }
    if let Some(table) = tiff.value(main, EXIF_TABLE)
        && let Some(entry) = tiff.entry(table, MAKER_NOTE)
    {
        let (length, at) = (tiff.number(entry + 4, 4)?, tiff.number(entry + 8, 4)?);
        if length > 4 {
            tiff.blank(at, length)?;
        }
    }
    Some(())
}

/// What there is to know about a picture: the file, and what the camera wrote down.
pub fn details(path: &Path, size: Option<(f32, f32)>, hdr: bool) -> Vec<(&'static str, String)> {
    use std::io::Read;
    let mut rows = vec![("Name", path.file_name().unwrap_or_default().to_string_lossy().into_owned())];
    if let Some((w, h)) = size {
        let hdr = if hdr { "  ·  HDR" } else { "" };
        rows.push(("Size", format!("{w:.0} × {h:.0}  ·  {:.1} megapixels{hdr}", w * h / 1e6)));
    }
    if let Ok(meta) = path.metadata() {
        let kb = meta.len() as f64 / 1024.0;
        rows.push(("File", if kb < 1024.0 { format!("{kb:.0} KB") } else { format!("{:.1} MB", kb / 1024.0) }));
    }
    let mut head = Vec::new();
    let read = std::fs::File::open(path).and_then(|f| f.take(1 << 20).read_to_end(&mut head));
    if read.is_ok() {
        rows.extend(camera(&mut head));
    }
    rows.push(("Folder", path.parent().unwrap_or(path).display().to_string()));
    rows
}

/// The interesting part of the EXIF block, wherever in the file's beginning it is.
fn camera(head: &mut [u8]) -> Vec<(&'static str, String)> {
    let blocks = [b"Exif\0\0II*\0", b"Exif\0\0MM\0*"];
    let start = (0..head.len().saturating_sub(10)).find(|i| blocks.iter().any(|b| head[*i..].starts_with(*b)));
    let Some(tiff) = start.and_then(|s| Tiff::new(&mut head[s + 6..])) else {
        return Vec::new();
    };
    let Some(main) = tiff.number(4, 4) else {
        return Vec::new();
    };
    let photo = tiff.value(main, EXIF_TABLE).unwrap_or(main);
    let text = |table: usize, tag: usize| {
        let entry = tiff.entry(table, tag)?;
        let length = tiff.number(entry + 4, 4)?;
        let at = if length > 4 { tiff.number(entry + 8, 4)? } else { entry + 8 };
        let text = String::from_utf8_lossy(tiff.data.get(at..at.checked_add(length)?)?);
        let text = text.trim_matches(['\0', ' ']).to_string();
        (!text.is_empty()).then_some(text)
    };
    let ratio = |tag: usize| {
        let at = tiff.value(photo, tag)?;
        let (a, b) = (tiff.number(at, 4)? as f64, tiff.number(at + 4, 4)? as f64);
        (a > 0.0 && b > 0.0).then_some(a / b)
    };
    let mut rows = Vec::new();
    if let Some(taken) = text(photo, 0x9003).or_else(|| text(main, 0x0132)) {
        // 2024:05:31 18:20:00
        let (date, time) = taken.split_once(' ').unwrap_or((&taken, ""));
        rows.push(("Taken", format!("{} {time}", date.replace(':', "-"))));
    }
    if let Some(model) = text(main, 0x0110) {
        let make = text(main, 0x010F).unwrap_or_default();
        let known = model.to_lowercase().starts_with(&make.to_lowercase());
        rows.push(("Camera", if known { model } else { format!("{make} {model}") }));
    }
    rows.extend(text(photo, 0xA434).map(|lens| ("Lens", lens)));
    let exposure = [
        ratio(0x829A).map(|t| if t < 0.4 { format!("1/{:.0} s", 1.0 / t) } else { format!("{t:.1} s") }),
        ratio(0x829D).map(|f| format!("f/{f:.1}")),
        tiff.entry(photo, 0x8827).and_then(|e| tiff.number(e + 8, 2)).map(|iso| format!("ISO {iso}")),
        ratio(0x920A).map(|mm| format!("{mm:.0} mm")),
    ];
    let exposure: Vec<_> = exposure.into_iter().flatten().collect();
    if !exposure.is_empty() {
        rows.push(("Exposure", exposure.join("  ·  ")));
    }
    rows
}

/// Turns a JPEG without touching its pixels, by changing the orientation cameras store. `None` where that can't be done.
fn turn_jpeg(bytes: &[u8], quarters: u8) -> Option<Vec<u8>> {
    let orientation = |turn: Turn| match (turn.mirror, turn.quarters % 4) {
        (false, 0) => 1,
        (false, 1) => 6,
        (false, 2) => 3,
        (false, _) => 8,
        (true, 0) => 2,
        (true, 1) => 7,
        (true, 2) => 4,
        (true, _) => 5,
    };
    let mut at = 2;
    // the blocks before the pixels: FF, kind, length, data
    while bytes.get(at) == Some(&0xFF) && !matches!(bytes.get(at + 1)?, 0xDA | 0xFF) {
        let length = u16::from_be_bytes([*bytes.get(at + 2)?, *bytes.get(at + 3)?]) as usize;
        let end = at + 2 + length;
        if bytes[at + 1] == 0xE1 && bytes.get(at + 4..at + 10) == Some(b"Exif\0\0") {
            let mut out = bytes.to_vec();
            let mut tiff = Tiff::new(out.get_mut(at + 10..end)?)?;
            let entry = tiff.entry(tiff.number(4, 4)?, ORIENTATION)?;
            let own = Orientation::from_exif(tiff.number(entry + 8, 2)? as u8)?;
            tiff.put_u16(entry + 8, orientation(Turn::from(own).then(quarters)))?;
            return Some(out);
        }
        at = end;
    }
    // no camera data: add a block with just the orientation, after the JFIF header if there is one
    let jfif = bytes.get(2..4) == Some(&[0xFF, 0xE0]);
    let place = if jfif { 4 + u16::from_be_bytes([*bytes.get(4)?, *bytes.get(5)?]) as usize } else { 2 };
    let mut block = b"\xFF\xE1\0\x22Exif\0\0MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0".to_vec();
    block.push(orientation(Turn { mirror: false, quarters }) as u8);
    block.extend([0; 6]);
    Some([bytes.get(..place)?, &block, &bytes[place..]].concat())
}

/// What a drag changes: the left/right and top/bottom edges (-1, 0, 1), or, with neither, the whole selection.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grip {
    pub x: i8,
    pub y: i8,
}

/// The part of the selection at a point, `reach` being how close to an edge counts. `None`: outside.
pub fn grip_at(area: Area, x: f32, y: f32, reach: f32) -> Option<Grip> {
    let [l, t, r, b] = area;
    if x < l - reach || x > r + reach || y < t - reach || y > b + reach {
        return None;
    }
    let edge = |v: f32, low: f32, high: f32| match () {
        _ if (v - low).abs() <= reach && (v - low).abs() <= (v - high).abs() => -1,
        _ if (v - high).abs() <= reach => 1,
        _ => 0,
    };
    Some(Grip { x: edge(x, l, r), y: edge(y, t, b) })
}

/// The selection after dragging a grip by (dx, dy) from where `start` was, kept inside the picture.
pub fn drag(start: Area, grip: Grip, dx: f32, dy: f32, size: (f32, f32)) -> Area {
    let axis = |low: f32, high: f32, grip: i8, whole: bool, d: f32, size: f32| match grip {
        _ if whole => {
            let d = d.clamp(-low, size - high);
            (low + d, high + d)
        }
        -1 | 1 => {
            // pulled past the opposite edge it turns over
            let (fixed, moved) = if grip < 0 { (high, low) } else { (low, high) };
            let moved = (moved + d).clamp(0.0, size);
            (fixed.min(moved), fixed.max(moved))
        }
        _ => (low, high),
    };
    let whole = grip == Grip { x: 0, y: 0 };
    let (l, r) = axis(start[0], start[2], grip.x, whole, dx, size.0);
    let (t, b) = axis(start[1], start[3], grip.y, whole, dy, size.1);
    [l, t, r, b]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("fpv-test-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    /// 4 flat colours: red, green / blue, white.
    fn quarters() -> RgbaImage {
        RgbaImage::from_fn(64, 32, |x, y| {
            image::Rgba(match (x < 32, y < 16) {
                (true, true) => [220, 0, 0, 255],
                (false, true) => [0, 200, 0, 255],
                (true, false) => [0, 0, 220, 255],
                _ => [255, 255, 255, 255],
            })
        })
    }

    fn jpeg() -> Vec<u8> {
        encode(quarters(), false, ImageFormat::Jpeg, None).unwrap()
    }

    fn near(a: &[u8], b: [u8; 3]) -> bool {
        a.iter().zip(b).all(|(a, b)| a.abs_diff(b) < 12)
    }

    #[test]
    fn jpegs_turn_without_loss() {
        let original = jpeg();
        let pixels = |b: &[u8]| image::load_from_memory(b).unwrap().into_rgb8();
        let mut turned = original.clone();
        for (quarters, exif) in [(1, 6), (1, 3), (3, 6), (3, 1)] {
            turned = turn_jpeg(&turned, quarters).unwrap();
            assert_eq!(pixels(&turned), pixels(&original), "the pixels must not change");
            let mut decoder =
                ImageReader::with_format(Cursor::new(&turned[..]), ImageFormat::Jpeg).into_decoder().unwrap();
            assert_eq!(decoder.orientation().unwrap().to_exif(), exif);
        }
    }

    #[test]
    fn saves_copies_and_keeps_the_original() {
        let folder = folder("copies");
        let path = folder.join("a.jpg");
        std::fs::write(&path, turn_jpeg(&jpeg(), 1).unwrap()).unwrap();
        let before = std::fs::read(&path).unwrap();
        // seen turned right it is 32 x 64: blue, red / white, green
        let copy = save_copy(&path, 0, Some([0.0, 0.0, 16.0, 32.0])).unwrap();
        assert_eq!(copy, folder.join("a (edited).jpg"));
        let image = image::open(&copy).unwrap().into_rgb8();
        assert_eq!(image.dimensions(), (16, 32));
        assert!(near(&image.get_pixel(8, 16).0, [0, 0, 220]), "{:?}", image.get_pixel(8, 16));
        // one more quarter turn: white, blue / green, red, 64 x 32
        let copy = save_copy(&path, 1, Some([32.0, 16.0, 64.0, 32.0])).unwrap();
        assert_eq!(copy, folder.join("a (edited 2).jpg"));
        let image = image::open(&copy).unwrap().into_rgb8();
        assert!(near(&image.get_pixel(16, 8).0, [220, 0, 0]), "{:?}", image.get_pixel(16, 8));
        assert_eq!(std::fs::read(&path).unwrap(), before);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn transparency_survives() {
        let folder = folder("alpha");
        let path = folder.join("a.png");
        RgbaImage::from_pixel(8, 4, image::Rgba([200, 100, 50, 128])).save(&path).unwrap();
        let image = image::open(save_copy(&path, 1, None).unwrap()).unwrap().into_rgba8();
        assert_eq!(image.dimensions(), (4, 8));
        let p = image.get_pixel(1, 1).0;
        assert!(near(&p[..3], [200, 100, 50]) && p[3] == 128, "{p:?}");
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn hidden_previews_are_blanked() {
        // one table with an orientation, then one with a 4-byte thumbnail
        let mut exif = b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\x1a\0\0\0".to_vec();
        exif.extend(
            b"\x02\0\x01\x02\x04\0\x01\0\0\0\x38\0\0\0\x02\x02\x04\0\x01\0\0\0\x04\0\0\0\0\0\0\0\xAA\xBB\xCC\xDD",
        );
        assert_eq!(exif.len(), 0x3c);
        clean(&mut exif).unwrap();
        assert_eq!(exif[18], 1);
        assert_eq!((&exif[22..26], &exif[0x38..]), (&[0u8; 4][..], &[0u8; 4][..]));
        assert!(clean(&mut b"garbage".to_vec()).is_none());
    }

    #[test]
    fn camera_details() {
        let mut exif = b"....Exif\0\0MM\0*\0\0\0\x08\0\x03".to_vec();
        exif.extend(
            b"\x01\x0F\0\x02\0\0\0\x04Abc\0\x01\x10\0\x02\0\0\0\x03X1\0\0\x87\x69\0\x04\0\0\0\x01\0\0\0\x32\0\0\0\0",
        );
        exif.extend(b"\0\x02\x82\x9A\0\x05\0\0\0\x01\0\0\0\x50\x88\x27\0\x03\0\0\0\x01\0\x64\0\0\0\0\0\0");
        exif.extend(b"\0\0\0\x01\0\0\0\xFA");
        let rows = camera(&mut exif);
        assert_eq!(rows, [("Camera", "Abc X1".to_string()), ("Exposure", "1/250 s  ·  ISO 100".to_string())]);
        for cut in 0..exif.len() {
            camera(&mut exif[..cut].to_vec()); // must not panic
        }
    }

    #[test]
    fn selection() {
        let (area, size) = ([10.0, 10.0, 50.0, 40.0], (100.0, 80.0));
        assert_eq!(grip_at(area, 11.0, 25.0, 3.0), Some(Grip { x: -1, y: 0 }));
        assert_eq!(grip_at(area, 50.0, 41.0, 3.0), Some(Grip { x: 1, y: 1 }));
        assert_eq!(grip_at(area, 30.0, 25.0, 3.0), Some(Grip { x: 0, y: 0 }));
        assert_eq!(grip_at(area, 70.0, 25.0, 3.0), None);
        assert_eq!(drag(area, Grip { x: 0, y: 0 }, 500.0, -500.0, size), [60.0, 0.0, 100.0, 30.0]);
        assert_eq!(drag(area, Grip { x: 1, y: 0 }, 500.0, 9.0, size), [10.0, 10.0, 100.0, 40.0]);
        assert_eq!(drag(area, Grip { x: -1, y: 0 }, 60.0, 0.0, size), [50.0, 10.0, 70.0, 40.0]);
    }
}
