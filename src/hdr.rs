//! Pictures brighter than white. Everything here works in linear light with sRGB's primaries, where 1 is the white of
//! a normal picture. On an HDR screen the result is half floats up to the screen's peak; on any other, the highlights
//! are rolled off into 8-bit sRGB instead of being cut.

use std::sync::LazyLock;

use half::slice::HalfFloatSliceExt;
use rayon::prelude::*;

use crate::decode::{Pixels, contains, finish};

/// White in a PQ or HLG picture, in nits (ITU-R BT.2408).
pub const WHITE: f32 = 203.0;

/// What the screen can show.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Screen {
    /// Its peak, in multiples of white. 1: not HDR.
    pub headroom: f32,
    /// White in the units Windows composes HDR in, where 1 is 80 nits.
    pub white: f32,
}

impl Screen {
    pub const SDR: Screen = Screen { headroom: 1.0, white: 1.0 };

    pub fn is_hdr(self) -> bool {
        self.headroom > 1.0
    }
}

type Matrix = [[f32; 3]; 3];
const FROM_P3: Matrix = [[1.224_94, -0.224_94, 0.0], [-0.042_05, 1.042_05, 0.0], [-0.019_63, -0.078_63, 1.098_27]];
const FROM_2020: Matrix =
    [[1.660_49, -0.587_64, -0.072_85], [-0.124_55, 1.132_90, -0.008_34], [-0.018_15, -0.100_57, 1.118_73]];

/// The primaries a picture's numbers are for, by their CICP code.
pub fn matrix(primaries: u16) -> Option<&'static Matrix> {
    match primaries {
        9 => Some(&FROM_2020),
        11 | 12 => Some(&FROM_P3),
        _ => None,
    }
}

pub fn convert(p: [f32; 3], matrix: Option<&Matrix>) -> [f32; 3] {
    matrix.map_or(p, |m| m.map(|r| r[0] * p[0] + r[1] * p[1] + r[2] * p[2]))
}

/// How a PQ or HLG picture stores light (CICP codes 16 and 18).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Transfer {
    Pq,
    Hlg,
}

impl Transfer {
    pub fn from_code(code: u16) -> Option<Self> {
        match code {
            16 => Some(Transfer::Pq),
            18 => Some(Transfer::Hlg),
            _ => None,
        }
    }

    /// Stored values (0 to 1) to light.
    pub fn light(self, p: [f32; 3]) -> [f32; 3] {
        static PQ: LazyLock<Vec<f32>> = LazyLock::new(|| (0..=65535).map(|v| pq(v as f32 / 65535.0)).collect());
        static HLG: LazyLock<Vec<f32>> = LazyLock::new(|| (0..=65535).map(|v| hlg(v as f32 / 65535.0)).collect());
        let index = |v: f32| (v.clamp(0.0, 1.0) * 65535.0 + 0.5) as usize;
        match self {
            Transfer::Pq => p.map(|v| PQ[index(v)]),
            Transfer::Hlg => {
                // the scene's light, then what a 1000 nit reference screen makes of it
                let p = p.map(|v| HLG[index(v)]);
                let y = 0.2627 * p[0] + 0.678 * p[1] + 0.0593 * p[2];
                let system = y.max(1e-6).powf(0.2) * 1000.0 / WHITE;
                p.map(|v| v * system)
            }
        }
    }
}

fn pq(v: f32) -> f32 {
    let p = v.powf(1.0 / 78.84375);
    ((p - 0.835_937_5).max(0.0) / (18.851_563 - 18.6875 * p)).powf(1.0 / 0.159_301_76) * 10000.0 / WHITE
}

fn hlg(v: f32) -> f32 {
    if v <= 0.5 { v * v / 3.0 } else { (((v - 0.559_910_7) / 0.178_832_77).exp() + 0.284_668_92) / 12.0 }
}

/// Leaves everything up to 60% of the screen's peak alone and bends what is brighter so that `peak` just fits.
#[derive(Clone, Copy)]
struct Curve {
    knee: f32,
    room: f32,
    /// How far the picture's peak is above the knee, in rooms.
    top: f32,
    needed: bool,
}

impl Curve {
    fn new(peak: f32, headroom: f32) -> Self {
        let knee = headroom * 0.6;
        let room = headroom - knee;
        Curve { knee, room, top: (peak - knee) / room, needed: peak > headroom }
    }

    /// Scales all three together: the colour stays, only the brightness changes.
    fn bend(self, p: [f32; 3]) -> [f32; 3] {
        let most = p[0].max(p[1]).max(p[2]);
        if !self.needed || most <= self.knee {
            return p;
        }
        let t = ((most - self.knee) / self.room).min(self.top);
        let bent = self.knee + self.room * t * (1.0 + t / (self.top * self.top)) / (1.0 + t);
        p.map(|v| v * bent / most)
    }
}

/// Makes the pixels for a screen. `row` fills row `y` with light, straight alpha; it runs on many threads.
pub fn develop(width: u32, height: u32, screen: Screen, row: impl Fn(usize, &mut [[f32; 4]]) + Sync) -> Pixels {
    let w = width as usize;
    let line = || vec![[0f32; 4]; w];
    let brightest = |line: &[[f32; 4]]| line.iter().fold(0f32, |m, p| m.max(p[0]).max(p[1]).max(p[2]));
    let peak = (0..height as usize)
        .into_par_iter()
        .map_init(line, |line, y| {
            row(y, line);
            brightest(line)
        })
        .reduce(|| 0.0, f32::max)
        .min(10000.0);
    let curve = Curve::new(peak, screen.headroom);
    let bytes = if screen.is_hdr() { 8 } else { 4 };
    let mut out = vec![0u8; w * height as usize * bytes];
    let rows = out.par_chunks_mut(w * bytes).enumerate();
    if !screen.is_hdr() {
        rows.for_each_init(line, |line, (y, out)| {
            row(y, line);
            for (o, p) in out.as_chunks_mut::<4>().0.iter_mut().zip(line.iter()) {
                let [r, g, b] = curve.bend([p[0], p[1], p[2]]);
                *o = [gamma(r), gamma(g), gamma(b), (p[3].clamp(0.0, 1.0) * 255.0 + 0.5) as u8];
            }
        });
        return finish(width, height, out);
    }
    let opaque = rows
        .map_init(
            || (line(), vec![half::f16::ZERO; w * 4]),
            |(line, halves), (y, out)| {
                row(y, line);
                let mut opaque = true;
                for p in line.iter_mut() {
                    let a = p[3].clamp(0.0, 1.0);
                    opaque &= a == 1.0;
                    let [r, g, b] =
                        curve.bend([p[0], p[1], p[2]]).map(|v| if v.is_finite() { v * screen.white * a } else { 0.0 });
                    *p = [r, g, b, a];
                }
                halves.convert_from_f32_slice(line.as_flattened());
                for (o, h) in out.as_chunks_mut::<2>().0.iter_mut().zip(halves.iter()) {
                    *o = h.to_le_bytes();
                }
                opaque
            },
        )
        .reduce(|| true, |a, b| a && b);
    Pixels { width, height, rgba: out, wide: true, transparent: !opaque }
}

/// Light to an 8-bit sRGB value.
fn gamma(v: f32) -> u8 {
    static TABLE: LazyLock<Vec<u8>> = LazyLock::new(|| {
        let curve = |v: f32| {
            if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
        };
        (0..=65535).map(|v| (curve(v as f32 / 65535.0) * 255.0 + 0.5) as u8).collect()
    });
    TABLE[(v.clamp(0.0, 1.0) * 65535.0 + 0.5) as usize] // NaN becomes 0 in the cast
}

/// An 8-bit sRGB value to light.
pub fn linear(v: f32) -> f32 {
    if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

// ---- "Ultra HDR" JPEG: a normal photo, and a second small one that says how much brighter each part should be ----

/// Finds the gain map in a JPEG, without decoding anything: its own JPEG, and its description.
pub fn gain_map(jpeg: &[u8]) -> Option<GainMap<'_>> {
    let (mut described, mut index) = (false, None);
    for (at, block) in Blocks::new(jpeg) {
        described |= block.starts_with(b"http://ns.adobe.com/xap/1.0/\0") && contains(block, b"hdr-gain-map/1.0/");
        if block.starts_with(b"MPF\0") {
            index = Some((at + 4, &block[4..]));
        }
    }
    let (base, index) = index.filter(|_| described)?;
    let little = index.starts_with(b"II");
    let number = |at: usize, length: usize| {
        let bytes = index.get(at..at + length)?.iter();
        let add = |n: usize, b: &u8| n << 8 | *b as usize;
        Some(if little { bytes.rev().fold(0, add) } else { bytes.fold(0, add) })
    };
    let table = number(4, 4)?;
    let entry = (0..number(table, 2)?).map(|i| table + 2 + i * 12).find(|e| number(*e, 2) == Some(0xB002))?;
    let (length, at) = (number(entry + 4, 4)?, number(entry + 8, 4)?);
    (1..length / 16).find_map(|i| {
        let start = base + number(at + i * 16 + 8, 4)?;
        let jpeg = jpeg.get(start..start + number(at + i * 16 + 4, 4)?)?;
        let xmp = Blocks::new(jpeg).map(|b| b.1).find(|b| contains(b, b"hdrgm:GainMapMax"))?;
        GainMap::describe(jpeg, &String::from_utf8_lossy(xmp))
    })
}

/// The blocks before a JPEG's pixels: where the content of each starts, and the content.
struct Blocks<'a>(&'a [u8], usize);

impl<'a> Blocks<'a> {
    fn new(jpeg: &'a [u8]) -> Self {
        Blocks(jpeg, 2)
    }
}

impl<'a> Iterator for Blocks<'a> {
    type Item = (usize, &'a [u8]);
    fn next(&mut self) -> Option<Self::Item> {
        let [0xFF, kind, high, low] = *self.0.get(self.1..self.1 + 4)? else {
            return None;
        };
        let start = self.1 + 4;
        self.1 += 2 + u16::from_be_bytes([high, low]) as usize;
        (kind != 0xDA).then_some(())?;
        Some((start, self.0.get(start..self.1)?))
    }
}

#[derive(Debug)]
pub struct GainMap<'a> {
    pub jpeg: &'a [u8],
    min: [f32; 3],
    max: [f32; 3],
    gamma: [f32; 3],
    offset_sdr: [f32; 3],
    offset_hdr: [f32; 3],
    /// Between these screens (log2 of the headroom) the map is applied in part.
    capacity: (f32, f32),
}

impl<'a> GainMap<'a> {
    fn describe(jpeg: &'a [u8], xmp: &str) -> Option<Self> {
        if xmp.contains("BaseRenditionIsHDR=\"True\"") {
            return None;
        }
        let value = |name: &str, default: f32| values(xmp, name).unwrap_or([default; 3]);
        let max = values(xmp, "GainMapMax")?;
        let map = GainMap {
            jpeg,
            min: value("GainMapMin", 0.0),
            max,
            gamma: value("Gamma", 1.0),
            offset_sdr: value("OffsetSDR", 1.0 / 64.0),
            offset_hdr: value("OffsetHDR", 1.0 / 64.0),
            capacity: (value("HDRCapacityMin", 0.0)[0], value("HDRCapacityMax", max[0])[0]),
        };
        (map.gamma.iter().all(|g| *g > 0.0) && map.capacity.1 > map.capacity.0).then_some(map)
    }

    /// Brightens the normal picture (8-bit sRGB) for this screen. `map` is the decoded gain map, RGBA.
    pub fn apply(&self, picture: &Pixels, map: &Pixels, screen: Screen) -> Pixels {
        const STEPS: usize = 1024;
        let weight = ((screen.headroom.log2() - self.capacity.0) / (self.capacity.1 - self.capacity.0)).clamp(0.0, 1.0);
        let gains: [Vec<f32>; 3] = std::array::from_fn(|c| {
            let gain = |i: usize| {
                let share = (i as f32 / STEPS as f32).powf(1.0 / self.gamma[c]);
                ((self.min[c] + (self.max[c] - self.min[c]) * share) * weight).exp2()
            };
            (0..=STEPS).map(gain).collect()
        });
        let light: Vec<f32> = (0..256).map(|v| linear(v as f32 / 255.0)).collect();
        let (w, h) = (picture.width as usize, picture.height as usize);
        let (mw, mh) = (map.width as usize, map.height as usize);
        let (pixels, map) = (picture.rgba.as_chunks::<4>().0, map.rgba.as_chunks::<4>().0);
        // where a pixel falls between two of the map's: the first, the second, and how far along
        let between = |i: usize, size: usize, map: usize| {
            let at = ((i as f32 + 0.5) * map as f32 / size as f32 - 0.5).clamp(0.0, (map - 1) as f32);
            (at as usize, (at as usize + 1).min(map - 1), at.fract())
        };
        let columns: Vec<_> = (0..w).map(|x| between(x, w, mw)).collect();
        develop(picture.width, picture.height, screen, |y, line| {
            let (y0, y1, fy) = between(y, h, mh);
            let (above, below) = (&map[y0 * mw..][..mw], &map[y1 * mw..][..mw]);
            for ((out, p), (x0, x1, fx)) in line.iter_mut().zip(&pixels[y * w..]).zip(&columns) {
                let light = |c: usize| {
                    let mix = |row: &[[u8; 4]]| row[*x0][c] as f32 * (1.0 - fx) + row[*x1][c] as f32 * fx;
                    let gain = mix(above) * (1.0 - fy) + mix(below) * fy;
                    let gain = gains[c][(gain * STEPS as f32 / 255.0 + 0.5) as usize];
                    ((light[p[c] as usize] + self.offset_sdr[c]) * gain - self.offset_hdr[c]).max(0.0)
                };
                *out = [light(0), light(1), light(2), 1.0];
            }
        })
    }
}

/// `hdrgm:Name="1.5"`, or the same as an element with one or three numbers in it.
fn values(xmp: &str, name: &str) -> Option<[f32; 3]> {
    let start = xmp.find(&format!("hdrgm:{name}"))?;
    let rest = &xmp[start + 6 + name.len()..];
    let numbers: Vec<f32> = if let Some(value) = rest.strip_prefix("=\"") {
        value.split('"').next()?.split(',').filter_map(|v| v.trim().parse().ok()).collect()
    } else {
        rest.split(&format!("</hdrgm:{name}")).next()?.split(['<', '>']).filter_map(|v| v.trim().parse().ok()).collect()
    };
    match numbers[..] {
        [v] => Some([v; 3]),
        [r, g, b] => Some([r, g, b]),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HDR: Screen = Screen { headroom: 4.0, white: 2.5 };

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.02 * b.max(1.0)
    }

    fn halves(p: &Pixels) -> Vec<f32> {
        p.rgba.as_chunks::<2>().0.iter().map(|b| half::f16::from_le_bytes(*b).to_f32()).collect()
    }

    #[test]
    fn transfers() {
        // from the standards: PQ 0.58 is 203 nits, HLG 0.75 is 203 nits on a 1000 nit screen
        assert!(near(Transfer::Pq.light([0.5807; 3])[1], 1.0));
        assert!(near(Transfer::Pq.light([1.0; 3])[0], 10000.0 / 203.0));
        assert!(near(Transfer::Hlg.light([0.75; 3])[2], 1.0));
        assert!(near(Transfer::Hlg.light([1.0; 3])[0], 1000.0 / 203.0));
        for m in [&FROM_P3, &FROM_2020] {
            assert!(convert([1.0; 3], Some(m)).iter().all(|v| near(*v, 1.0)), "white stays white");
        }
    }

    #[test]
    fn highlights_fit_the_screen() {
        for (peak, headroom) in [(8.0, 1.0), (50.0, 3.0), (1.2, 1.0)] {
            let curve = Curve::new(peak, headroom);
            let bend = |v: f32| curve.bend([v, v / 2.0, 0.0]);
            assert_eq!(bend(headroom * 0.5)[0], headroom * 0.5, "the middle is left alone");
            assert!(near(bend(peak)[0], headroom) && near(bend(peak)[1], headroom / 2.0));
            let steps: Vec<f32> = (0..200).map(|i| bend(peak * i as f32 / 199.0)[0]).collect();
            assert!(steps.is_sorted(), "brighter must stay brighter");
        }
    }

    #[test]
    fn developed_for_each_screen() {
        let row = |_: usize, line: &mut [[f32; 4]]| line.copy_from_slice(&[[0.2, 0.2, 0.2, 1.0], [3.0, 3.0, 3.0, 1.0]]);
        let sdr = develop(2, 1, Screen::SDR, row);
        assert!(!sdr.wide && !sdr.transparent);
        assert_eq!((sdr.rgba[0], sdr.rgba[4]), (124, 255));
        let hdr = develop(2, 1, HDR, row);
        assert!(hdr.wide && !hdr.transparent);
        let got = halves(&hdr);
        assert!(near(got[0], 0.5) && near(got[4], 7.5) && got[3] == 1.0, "{got:?}");
    }

    /// A grey JPEG with a gain map: left half unchanged, right half four times as bright.
    pub fn ultra_hdr() -> Vec<u8> {
        use image::{ExtendedColorType::Rgb8, codecs::jpeg::JpegEncoder};
        let jpeg = |pixel: &dyn Fn(u32) -> u8| {
            let image = image::RgbImage::from_fn(64, 32, |x, _| image::Rgb([pixel(x); 3]));
            let mut out = Vec::new();
            JpegEncoder::new_with_quality(&mut out, 100).encode(&image, 64, 32, Rgb8).unwrap();
            out
        };
        let block = |kind: u8, content: &[u8]| {
            let mut out = vec![0xFF, kind];
            out.extend((content.len() as u16 + 2).to_be_bytes());
            out.extend(content);
            out
        };
        let xmp = |text: &str| block(0xE1, format!("http://ns.adobe.com/xap/1.0/\0{text}").as_bytes());
        let insert = |jpeg: &[u8], blocks: &[Vec<u8>]| [&jpeg[..2], &blocks.concat(), &jpeg[2..]].concat();
        let map = insert(
            &jpeg(&|x| if x < 32 { 0 } else { 255 }),
            &[xmp(r#"<rdf xmlns:hdrgm="http://ns.adobe.com/hdr-gain-map/1.0/" hdrgm:GainMapMin="0" hdrgm:Gamma="1">
                <hdrgm:GainMapMax><rdf:Seq><rdf:li>2</rdf:li><rdf:li>2</rdf:li><rdf:li>2</rdf:li></rdf:Seq></hdrgm:GainMapMax>"#)],
        );
        let base = jpeg(&|_| 188);
        let description = xmp(r#"xmlns:hdrgm="http://ns.adobe.com/hdr-gain-map/1.0/" hdrgm:Version="1.0""#);
        // the list of pictures: one table with one entry of two pictures, 16 bytes each
        let mut index = b"MPF\0MM\0*\0\0\0\x08\0\x01\xB0\x02\0\x07\0\0\0\x20\0\0\0\x1A\0\0\0\0".to_vec();
        index.extend([0; 32]);
        let whole = base.len() + description.len() + index.len() + 4;
        let from = whole - (2 + description.len() + 4 + 4);
        index[4 + 26 + 16 + 4..][..4].copy_from_slice(&(map.len() as u32).to_be_bytes());
        index[4 + 26 + 16 + 8..][..4].copy_from_slice(&(from as u32).to_be_bytes());
        [insert(&base, &[description, block(0xE2, &index)]), map].concat()
    }

    #[test]
    fn gain_maps() {
        let file = ultra_hdr();
        let map = gain_map(&file).expect("the gain map is found");
        assert_eq!((map.max, map.min, map.capacity), ([2.0; 3], [0.0; 3], (0.0, 2.0)));
        assert!(gain_map(&file[..500]).is_none());
        let normal = crate::decode::decode(&file, "jpg", &|| Screen::SDR).unwrap();
        assert!(normal.hdr && !normal.pixels.wide && normal.pixels.rgba[0].abs_diff(188) < 3);
        let bright = crate::decode::decode(&file, "jpg", &|| HDR).unwrap();
        assert!(bright.hdr && bright.pixels.wide);
        let got = halves(&bright.pixels);
        // grey 188 is half of white: 0.5 x 2.5, and four times that minus what the bend takes
        assert!((got[4 * 4] - 1.25).abs() < 0.05, "{}", got[4 * 4]);
        assert!((got[60 * 4] - 5.1).abs() < 0.3, "{}", got[60 * 4]);
    }
}
