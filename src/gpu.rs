//! Drawing: Direct3D 11 textures, scaled and blended by Direct2D on the graphics card, text by DirectWrite.

use windows::Win32::Foundation::{HMODULE, HWND};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::core::{Interface, Result, w};
use windows_numerics::{Matrix3x2, Vector2};

use crate::decode::{Pixels, Turn};

/// The largest texture every Direct3D 11 card takes; larger pictures become several.
const MAX_SIDE: u32 = 16384;

/// Dark theme colours shared by Akulav's apps.
pub const BACKGROUND: u32 = 0x0a0c11;
const SURFACE: u32 = 0x13161d;
const TEXT: u32 = 0xf2f4f8;
const TEXT_DIM: u32 = 0x868d9c;
const RAISED: u32 = 0x262b36;
const ACCENT: u32 = 0x2d6fe8;

fn color(rgb: u32, a: f32) -> D2D1_COLOR_F {
    let c = |shift: u32| (rgb >> shift & 255) as f32 / 255.0;
    D2D1_COLOR_F { r: c(16), g: c(8), b: c(0), a }
}

fn rect(left: f32, top: f32, right: f32, bottom: f32) -> D2D_RECT_F {
    D2D_RECT_F { left, top, right, bottom }
}

/// The graphics device. Its methods may be called from any thread, so the decoding threads upload their own pictures.
pub struct Device(ID3D11Device);
unsafe impl Send for Device {}
unsafe impl Sync for Device {}

struct Tile {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    texture: ID3D11Texture2D,
}

/// A picture in graphics memory.
pub struct Texture {
    tiles: Vec<Tile>,
    pub width: u32,
    pub height: u32,
    pub transparent: bool,
}
unsafe impl Send for Texture {}

impl Texture {
    pub fn bytes(&self) -> u64 {
        self.width as u64 * self.height as u64 * 4
    }
}

impl Device {
    pub fn new() -> Result<Self> {
        // the software renderer is for PCs without a usable graphics driver
        Self::create(D3D_DRIVER_TYPE_HARDWARE).or_else(|_| Self::create(D3D_DRIVER_TYPE_WARP))
    }

    fn create(kind: D3D_DRIVER_TYPE) -> Result<Self> {
        let mut device = None;
        unsafe {
            D3D11CreateDevice(
                None,
                kind,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )?;
        }
        Ok(Device(device.unwrap()))
    }

    pub fn upload(&self, pixels: &Pixels) -> Result<Texture> {
        let (width, height) = (pixels.width, pixels.height);
        let mut tiles = Vec::new();
        for y in (0..height).step_by(MAX_SIDE as usize) {
            for x in (0..width).step_by(MAX_SIDE as usize) {
                let (w, h) = ((width - x).min(MAX_SIDE), (height - y).min(MAX_SIDE));
                let desc = D3D11_TEXTURE2D_DESC {
                    Width: w,
                    Height: h,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                    ..Default::default()
                };
                let offset = (y as usize * width as usize + x as usize) * 4;
                let data = D3D11_SUBRESOURCE_DATA {
                    pSysMem: pixels.rgba[offset..].as_ptr().cast(),
                    SysMemPitch: width * 4,
                    SysMemSlicePitch: 0,
                };
                let mut texture = None;
                unsafe { self.0.CreateTexture2D(&desc, Some(&data), Some(&mut texture))? };
                tiles.push(Tile { x, y, width: w, height: h, texture: texture.unwrap() });
            }
        }
        Ok(Texture { tiles, width, height, transparent: pixels.transparent })
    }
}

/// Where a picture goes: its size on screen before turning, its turn, and the top-left corner after it.
pub struct Placement {
    pub width: f32,
    pub height: f32,
    pub turn: Turn,
    pub left: f32,
    pub top: f32,
}

impl Placement {
    /// Maps the unturned rectangle (0, 0, width, height) to its place in the window.
    fn matrix(&self) -> Matrix3x2 {
        let (w, h) = (self.width, self.height);
        // mirror left-right first ...
        let (a, e) = if self.turn.mirror { (-1.0, w) } else { (1.0, 0.0) };
        // ... then turn clockwise, keeping the corner at 0, 0
        let (m11, m12, m21, m22, dx, dy) = match self.turn.quarters % 4 {
            0 => (a, 0.0, 0.0, 1.0, e, 0.0),
            1 => (0.0, a, -1.0, 0.0, h, e),
            2 => (-a, 0.0, 0.0, -1.0, w - e, h),
            _ => (0.0, -a, 1.0, 0.0, 0.0, w - e),
        };
        Matrix3x2 { m11, m12, m21, m22, m31: dx + self.left, m32: dy + self.top }
    }
}

const SETTINGS_ROW: f32 = 84.0;

pub struct SettingsRow {
    pub title: &'static str,
    pub detail: String,
    /// Empty: nothing to press.
    pub button: String,
    pub accent: bool,
}

/// The window's drawing surface. Used by the window's thread only.
pub struct Canvas {
    context: ID2D1DeviceContext,
    swapchain: IDXGISwapChain1,
    write: IDWriteFactory,
    brush: ID2D1SolidColorBrush,
    checker: ID2D1BitmapBrush1,
    pub width: f32,
    pub height: f32,
    /// 1 at 96 dpi.
    pub dpi: f32,
}

fn bitmap_properties(format: DXGI_FORMAT, alpha: D2D1_ALPHA_MODE, options: D2D1_BITMAP_OPTIONS) -> D2D1_BITMAP_PROPERTIES1 {
    D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT { format, alphaMode: alpha },
        dpiX: 96.0,
        dpiY: 96.0,
        bitmapOptions: options,
        ..Default::default()
    }
}

impl Canvas {
    pub fn new(device: &Device, hwnd: HWND, width: u32, height: u32, dpi: f32) -> Result<Self> {
        unsafe {
            let dxgi: IDXGIDevice1 = device.0.cast()?;
            dxgi.SetMaximumFrameLatency(1)?; // the newest mouse position, not one from three frames ago
            let factory: IDXGIFactory2 = dxgi.GetAdapter()?.GetParent()?;
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: width.max(1),
                Height: height.max(1),
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_NONE,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                AlphaMode: DXGI_ALPHA_MODE_IGNORE,
                ..Default::default()
            };
            let swapchain = factory.CreateSwapChainForHwnd(&device.0, hwnd, &desc, None, None)?;
            factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER)?;

            let d2d: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let context = d2d.CreateDevice(&dxgi)?.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            context.SetUnitMode(D2D1_UNIT_MODE_PIXELS);
            // straight edges on whole pixels: no seam between the tiles of a huge picture
            context.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED);
            context.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let brush = context.CreateSolidColorBrush(&color(TEXT, 1.0), None)?;

            const LIGHT: u32 = 0xff33_3842;
            const DARK: u32 = 0xff24_2831;
            let cells = [LIGHT, DARK, DARK, LIGHT];
            let props =
                bitmap_properties(DXGI_FORMAT_B8G8R8A8_UNORM, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_BITMAP_OPTIONS_NONE);
            let size = D2D_SIZE_U { width: 2, height: 2 };
            let bitmap = context.CreateBitmap(size, Some(cells.as_ptr().cast()), 8, &props)?;
            let checker = context.CreateBitmapBrush(
                &bitmap,
                Some(&D2D1_BITMAP_BRUSH_PROPERTIES1 {
                    extendModeX: D2D1_EXTEND_MODE_WRAP,
                    extendModeY: D2D1_EXTEND_MODE_WRAP,
                    interpolationMode: D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                }),
                None,
            )?;
            let write = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let mut canvas =
                Canvas { context, swapchain, write, brush, checker, width: width as f32, height: height as f32, dpi };
            canvas.attach()?;
            canvas.set_dpi(dpi);
            Ok(canvas)
        }
    }

    pub fn set_dpi(&mut self, dpi: f32) {
        self.dpi = dpi;
        let cell = 10.0 * dpi;
        unsafe { self.checker.SetTransform(&Matrix3x2::scale(cell, cell)) };
    }

    /// Points Direct2D at the window's back buffer.
    fn attach(&mut self) -> Result<()> {
        let props = bitmap_properties(
            DXGI_FORMAT_B8G8R8A8_UNORM,
            D2D1_ALPHA_MODE_IGNORE,
            D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
        );
        unsafe {
            let surface: IDXGISurface = self.swapchain.GetBuffer(0)?;
            let target = self.context.CreateBitmapFromDxgiSurface(&surface, Some(&props))?;
            self.context.SetTarget(&target);
        }
        Ok(())
    }

    pub fn resize(&mut self, width: u32, height: u32) -> Result<()> {
        let (width, height) = (width.max(1), height.max(1));
        if (width as f32, height as f32) == (self.width, self.height) {
            return Ok(());
        }
        (self.width, self.height) = (width as f32, height as f32);
        unsafe {
            self.context.SetTarget(None);
            self.swapchain.ResizeBuffers(0, width, height, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))?;
        }
        self.attach()
    }

    pub fn begin(&self) {
        unsafe {
            self.context.BeginDraw();
            self.context.SetTransform(&Matrix3x2::identity());
            self.context.Clear(Some(&color(BACKGROUND, 1.0)));
        }
    }

    pub fn end(&self) -> Result<()> {
        unsafe {
            self.context.EndDraw(None, None)?;
            self.swapchain.Present(1, DXGI_PRESENT(0)).ok()
        }
    }

    pub fn picture(&self, texture: &Texture, place: &Placement) -> Result<()> {
        let (sx, sy) = (place.width / texture.width as f32, place.height / texture.height as f32);
        let mode = if sx >= 4.0 || (sx - 1.0).abs() < 1e-4 {
            D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR // exact pixels
        } else {
            D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC
        };
        let props =
            bitmap_properties(DXGI_FORMAT_R8G8B8A8_UNORM, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_BITMAP_OPTIONS_NONE);
        unsafe {
            if texture.transparent {
                let turned = place.turn.quarters % 2 == 1;
                let (w, h) = if turned { (place.height, place.width) } else { (place.width, place.height) };
                self.context.FillRectangle(&rect(place.left, place.top, place.left + w, place.top + h), &self.checker);
            }
            self.context.SetTransform(&place.matrix());
            for t in &texture.tiles {
                let surface: IDXGISurface = t.texture.cast()?;
                let bitmap = self.context.CreateBitmapFromDxgiSurface(&surface, Some(&props))?;
                let (x, y) = (t.x as f32 * sx, t.y as f32 * sy);
                let area = rect(x, y, x + t.width as f32 * sx, y + t.height as f32 * sy);
                self.context.DrawBitmap(&bitmap, Some(&area), 1.0, mode, None, None);
            }
            self.context.SetTransform(&Matrix3x2::identity());
        }
        Ok(())
    }

    fn paint(&self, rgb: u32, a: f32) -> &ID2D1SolidColorBrush {
        unsafe { self.brush.SetColor(&color(rgb, a)) };
        &self.brush
    }

    fn layout(&self, text: &str, size: f32, bold: bool, width: f32) -> Result<IDWriteTextLayout> {
        let weight = if bold { DWRITE_FONT_WEIGHT_SEMI_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL };
        unsafe {
            let format = self.write.CreateTextFormat(
                w!("Segoe UI"),
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size * self.dpi,
                w!("en-us"),
            )?;
            let text: Vec<u16> = text.encode_utf16().collect();
            self.write.CreateTextLayout(&text, &format, width, 10000.0)
        }
    }

    /// A title and a line of text in the middle of the window.
    pub fn message(&self, title: &str, body: &str) -> Result<()> {
        unsafe {
            let width = (self.width - 48.0 * self.dpi).clamp(1.0, 640.0 * self.dpi);
            let x = ((self.width - width) / 2.0).round();
            let mut y = (self.height / 2.0 - 34.0 * self.dpi).round();
            for (text, size, bold, rgb) in [(title, 20.0, true, TEXT), (body, 14.0, false, TEXT_DIM)] {
                let layout = self.layout(text, size, bold, width)?;
                layout.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
                self.context.DrawTextLayout(Vector2 { x, y }, &layout, self.paint(rgb, 1.0), D2D1_DRAW_TEXT_OPTIONS_NONE);
                let mut metrics = DWRITE_TEXT_METRICS::default();
                layout.GetMetrics(&mut metrics)?;
                y += (metrics.height + 8.0 * self.dpi).round();
            }
        }
        Ok(())
    }

    /// The list of keys, on a card in the middle.
    pub fn keys(&self, rows: &[(&str, &str)]) -> Result<()> {
        let d = self.dpi;
        let (width, line, pad) = (440.0 * d, 26.0 * d, 24.0 * d);
        let height = rows.len() as f32 * line + 2.0 * pad;
        let (x, y) = (((self.width - width) / 2.0).round(), ((self.height - height) / 2.0).round());
        unsafe {
            self.context.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            let card = D2D1_ROUNDED_RECT { rect: rect(x, y, x + width, y + height), radiusX: 16.0 * d, radiusY: 16.0 * d };
            self.context.FillRoundedRectangle(&card, self.paint(SURFACE, 0.96));
            self.context.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED);
            for (i, (key, what)) in rows.iter().enumerate() {
                let y = y + pad + i as f32 * line;
                let key = self.layout(key, 14.0, true, 170.0 * d)?;
                let what = self.layout(what, 14.0, false, width - 220.0 * d)?;
                self.context.DrawTextLayout(Vector2 { x: x + pad, y }, &key, self.paint(TEXT, 1.0), D2D1_DRAW_TEXT_OPTIONS_NONE);
                let at = Vector2 { x: x + pad + 180.0 * d, y };
                self.context.DrawTextLayout(at, &what, self.paint(TEXT_DIM, 1.0), D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
        }
        Ok(())
    }

    /// A rounded box, smooth edges.
    fn round_box(&self, r: D2D_RECT_F, radius: f32, rgb: u32, a: f32) {
        let radius = radius * self.dpi;
        unsafe {
            self.context.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            let shape = D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius };
            self.context.FillRoundedRectangle(&shape, self.paint(rgb, a));
            self.context.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED);
        }
    }

    /// Text in the middle of a box.
    fn label(&self, text: &str, r: D2D_RECT_F) -> Result<()> {
        unsafe {
            let layout = self.layout(text, 13.0, true, r.right - r.left)?;
            layout.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
            let mut metrics = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut metrics)?;
            let at = Vector2 { x: r.left, y: ((r.top + r.bottom - metrics.height) / 2.0).round() };
            self.context.DrawTextLayout(at, &layout, self.paint(TEXT, 1.0), D2D1_DRAW_TEXT_OPTIONS_NONE);
        }
        Ok(())
    }

    fn settings_card(&self) -> D2D_RECT_F {
        let (w, h) = (560.0 * self.dpi, (72.0 + SETTINGS_ROW * 3.0) * self.dpi);
        let (x, y) = (((self.width - w) / 2.0).round(), ((self.height - h) / 2.0).round());
        rect(x, y, x + w, y + h)
    }

    fn settings_button(&self, row: usize) -> D2D_RECT_F {
        let (card, d) = (self.settings_card(), self.dpi);
        let top = card.top + (64.0 + SETTINGS_ROW * row as f32 + 10.0) * d;
        rect(card.right - 176.0 * d, top, card.right - 24.0 * d, top + 34.0 * d)
    }

    /// The row whose button is at this point.
    pub fn settings_hit(&self, x: f32, y: f32) -> Option<usize> {
        let inside = |r: D2D_RECT_F| (r.left..r.right).contains(&x) && (r.top..r.bottom).contains(&y);
        (0..3).find(|row| inside(self.settings_button(*row)))
    }

    pub fn in_settings(&self, x: f32, y: f32) -> bool {
        let r = self.settings_card();
        (r.left..r.right).contains(&x) && (r.top..r.bottom).contains(&y)
    }

    pub fn settings(&self, rows: &[SettingsRow; 3], hot: Option<usize>) -> Result<()> {
        let (card, d) = (self.settings_card(), self.dpi);
        self.round_box(card, 16.0, SURFACE, 0.98);
        let left = card.left + 24.0 * d;
        let text = |text: &str, size, bold, y: f32, width, rgb| -> Result<()> {
            let layout = self.layout(text, size, bold, width)?;
            let at = Vector2 { x: left, y: y.round() };
            unsafe { self.context.DrawTextLayout(at, &layout, self.paint(rgb, 1.0), D2D1_DRAW_TEXT_OPTIONS_NONE) };
            Ok(())
        };
        text("Settings", 20.0, true, card.top + 20.0 * d, 400.0 * d, TEXT)?;
        for (i, row) in rows.iter().enumerate() {
            let y = card.top + (64.0 + SETTINGS_ROW * i as f32 + 8.0) * d;
            let width = 336.0 * d;
            text(row.title, 14.0, true, y, width, TEXT)?;
            text(&row.detail, 13.0, false, y + 21.0 * d, width, TEXT_DIM)?;
            if row.button.is_empty() {
                continue;
            }
            let button = self.settings_button(i);
            if hot == Some(i) {
                let o = 2.0 * d;
                let ring = rect(button.left - o, button.top - o, button.right + o, button.bottom + o);
                self.round_box(ring, 12.0, TEXT, 0.55);
            }
            self.round_box(button, 10.0, if row.accent { ACCENT } else { RAISED }, 1.0);
            self.label(&row.button, button)?;
        }
        Ok(())
    }

    /// Darkens everything outside the selection (left, top, right, bottom in the window) and draws its frame.
    pub fn selection(&self, area: [f32; 4]) {
        let [l, t, r, b] = area.map(f32::round);
        let (w, h, d) = (self.width, self.height, self.dpi);
        let fill = |r: D2D_RECT_F, rgb: u32, a: f32| unsafe { self.context.FillRectangle(&r, self.paint(rgb, a)) };
        for shade in [rect(0.0, 0.0, w, t), rect(0.0, b, w, h), rect(0.0, t, l, b), rect(r, t, w, b)] {
            fill(shade, BACKGROUND, 0.65);
        }
        let thin = d.round().max(1.0);
        for i in 1..3 {
            let (x, y) = ((l + (r - l) * i as f32 / 3.0).round(), (t + (b - t) * i as f32 / 3.0).round());
            fill(rect(x, t, x + thin, b), TEXT, 0.3);
            fill(rect(l, y, r, y + thin), TEXT, 0.3);
        }
        for line in [rect(l, t, r, t + thin), rect(l, b - thin, r, b), rect(l, t, l + thin, b), rect(r - thin, t, r, b)] {
            fill(line, TEXT, 0.9);
        }
        let s = 5.0 * d;
        for (x, y) in [(l, t), (r, t), (l, b), (r, b), ((l + r) / 2.0, t), ((l + r) / 2.0, b), (l, (t + b) / 2.0), (r, (t + b) / 2.0)] {
            fill(rect(x - s, y - s, x + s, y + s), TEXT, 1.0);
        }
    }

    fn notice_box(&self) -> D2D_RECT_F {
        let (w, h, d) = (420.0 * self.dpi, 38.0 * self.dpi, self.dpi);
        let (x, y) = (((self.width - w) / 2.0).round(), (self.height - h - 24.0 * d).round());
        rect(x, y, x + w, y + h)
    }

    pub fn in_notice(&self, x: f32, y: f32) -> bool {
        let r = self.notice_box();
        (r.left..r.right).contains(&x) && (r.top..r.bottom).contains(&y)
    }

    /// A line at the bottom that goes away by itself.
    pub fn notice(&self, text: &str) -> Result<()> {
        self.round_box(self.notice_box(), 19.0, ACCENT, 0.95);
        self.label(text, self.notice_box())
    }

    /// Centre and radius of the previous (-1) or next (1) button.
    pub fn arrow_at(&self, side: i32) -> (f32, f32, f32) {
        let x = 40.0 * self.dpi;
        (if side < 0 { x } else { self.width - x }, self.height / 2.0, 22.0 * self.dpi)
    }

    pub fn arrow(&self, side: i32, hot: bool) {
        let (x, y, r) = self.arrow_at(side);
        let s = side as f32 * 5.0 * self.dpi;
        unsafe {
            self.context.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            let circle = D2D1_ELLIPSE { point: Vector2 { x, y }, radiusX: r, radiusY: r };
            self.context.FillEllipse(&circle, self.paint(SURFACE, if hot { 0.95 } else { 0.6 }));
            let ink = self.paint(TEXT, if hot { 1.0 } else { 0.75 });
            let tip = Vector2 { x: x + s * 0.7, y };
            for dy in [-1.0, 1.0] {
                let end = Vector2 { x: x - s * 0.5, y: y + dy * s.abs() * 1.2 };
                self.context.DrawLine(end, tip, ink, 2.0 * self.dpi, None);
            }
            self.context.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::metadata::Orientation::*;

    /// The matrix must put every pixel where the `image` crate's own orientation code puts it.
    #[test]
    fn turns_match_exif() {
        let (w, h) = (3u32, 2u32);
        let source = image::RgbaImage::from_fn(w, h, |x, y| image::Rgba([x as u8, y as u8, 0, 255]));
        for o in [NoTransforms, Rotate90, Rotate180, Rotate270, FlipHorizontal, FlipVertical, Rotate90FlipH, Rotate270FlipH] {
            let mut want = image::DynamicImage::ImageRgba8(source.clone());
            want.apply_orientation(o);
            let want = want.into_rgba8();
            let place = Placement { width: w as f32, height: h as f32, turn: o.into(), left: 0.0, top: 0.0 };
            let m = place.matrix();
            for (x, y, pixel) in source.enumerate_pixels() {
                let (cx, cy) = (x as f32 + 0.5, y as f32 + 0.5);
                let (tx, ty) = (cx * m.m11 + cy * m.m21 + m.m31, cx * m.m12 + cy * m.m22 + m.m32);
                assert_eq!(want.get_pixel(tx as u32, ty as u32), pixel, "{o:?} at {x},{y}");
            }
        }
    }
}
