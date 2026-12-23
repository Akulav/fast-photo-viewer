//! Drawing: Direct3D 11 textures, scaled and blended by Direct2D on the graphics card, text by DirectWrite.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::{ERROR_SUCCESS, HMODULE, HWND};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::{HMONITOR, MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
use windows::core::{Interface, Result, w};
use windows_numerics::{Matrix3x2, Vector2};

use crate::decode::{Pixels, Turn};
use crate::hdr::{self, Screen};

/// The largest texture every Direct3D 11 card takes; larger pictures become several.
const MAX_SIDE: u32 = 16384;

/// Dark theme colours shared by Akulav's apps.
pub const BACKGROUND: u32 = 0x0a0c11;
pub const SURFACE: u32 = 0x13161d;
pub const TEXT: u32 = 0xf2f4f8;
pub const TEXT_DIM: u32 = 0x868d9c;
pub const RAISED: u32 = 0x262b36;
pub const ACCENT: u32 = 0x2d6fe8;

fn color(rgb: u32, a: f32) -> D2D1_COLOR_F {
    let c = |shift: u32| (rgb >> shift & 255) as f32 / 255.0;
    D2D1_COLOR_F { r: c(16), g: c(8), b: c(0), a }
}

pub fn rect(left: f32, top: f32, right: f32, bottom: f32) -> D2D_RECT_F {
    D2D_RECT_F { left, top, right, bottom }
}

/// The graphics device. Its methods may be called from any thread, so the decoding threads upload their own pictures.
pub struct Device {
    d3d: ID3D11Device,
    /// The window, to know which screen it is on.
    window: AtomicIsize,
    /// What that screen can show, once somebody asked.
    screen: Mutex<Option<Screen>>,
    hdr: AtomicBool,
}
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
    /// Half floats of light, for an HDR screen.
    pub wide: bool,
}
unsafe impl Send for Texture {}

impl Texture {
    pub fn bytes(&self) -> u64 {
        self.width as u64 * self.height as u64 * if self.wide { 8 } else { 4 }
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
        Ok(Device {
            d3d: device.unwrap(),
            window: AtomicIsize::new(0),
            screen: Mutex::new(None),
            hdr: AtomicBool::new(true),
        })
    }

    /// Tells the window, and whether HDR is wanted.
    pub fn set_window(&self, hwnd: HWND, hdr: bool) {
        self.window.store(hwnd.0 as isize, Ordering::Relaxed);
        self.hdr.store(hdr, Ordering::Relaxed);
    }

    /// The screen to make pictures for.
    pub fn screen(&self) -> Screen {
        if !self.hdr.load(Ordering::Relaxed) {
            return Screen::SDR;
        }
        *self.screen.lock().unwrap().get_or_insert_with(|| screen_of(HWND(self.window.load(Ordering::Relaxed) as _)))
    }

    /// Looks again. True if pictures made for the old screen are wrong now.
    pub fn screen_changed(&self) -> bool {
        let now = screen_of(HWND(self.window.load(Ordering::Relaxed) as _));
        let before = self.screen.lock().unwrap().replace(now);
        self.hdr.load(Ordering::Relaxed) && before.is_some_and(|b| b != now)
    }

    pub fn upload(&self, pixels: &Pixels) -> Result<Texture> {
        let (width, height) = (pixels.width, pixels.height);
        let pixel = if pixels.wide { 8 } else { 4 };
        let mut tiles = Vec::new();
        for y in (0..height).step_by(MAX_SIDE as usize) {
            for x in (0..width).step_by(MAX_SIDE as usize) {
                let (w, h) = ((width - x).min(MAX_SIDE), (height - y).min(MAX_SIDE));
                let desc = D3D11_TEXTURE2D_DESC {
                    Width: w,
                    Height: h,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: if pixels.wide { DXGI_FORMAT_R16G16B16A16_FLOAT } else { DXGI_FORMAT_R8G8B8A8_UNORM },
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                    ..Default::default()
                };
                let offset = (y as usize * width as usize + x as usize) * pixel;
                let data = D3D11_SUBRESOURCE_DATA {
                    pSysMem: pixels.rgba[offset..].as_ptr().cast(),
                    SysMemPitch: width * pixel as u32,
                    SysMemSlicePitch: 0,
                };
                let mut texture = None;
                unsafe { self.d3d.CreateTexture2D(&desc, Some(&data), Some(&mut texture))? };
                tiles.push(Tile { x, y, width: w, height: h, texture: texture.unwrap() });
            }
        }
        Ok(Texture { tiles, width, height, transparent: pixels.transparent, wide: pixels.wide })
    }
}

/// Asks Windows whether this window's screen is in HDR mode, how bright it gets and how bright white is on it.
fn screen_of(hwnd: HWND) -> Screen {
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    let Some(desc) = output(monitor) else {
        return Screen::SDR;
    };
    if desc.ColorSpace != DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020 {
        return Screen::SDR;
    }
    let white = white_level(&desc.DeviceName).unwrap_or(200.0);
    // some screens don't say; most HDR ones manage 400 nits
    let peak = if desc.MaxLuminance > 80.0 { desc.MaxLuminance } else { 400.0 };
    if peak < white * 1.1 { Screen::SDR } else { Screen { headroom: peak / white, white: white / 80.0 } }
}

fn output(monitor: HMONITOR) -> Option<DXGI_OUTPUT_DESC1> {
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let adapters = (0..).map_while(|i| factory.EnumAdapters1(i).ok());
        adapters
            .flat_map(|a| (0..).map_while(move |i| a.EnumOutputs(i).ok()))
            .filter_map(|o| o.cast::<IDXGIOutput6>().ok()?.GetDesc1().ok())
            .find(|d| d.Monitor == monitor)
    }
}

/// The "SDR content brightness" slider in Windows' display settings, in nits.
fn white_level(screen: &[u16; 32]) -> Option<f32> {
    unsafe {
        let (mut paths, mut modes) = (0, 0);
        let sizes = GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut paths, &mut modes);
        (sizes == ERROR_SUCCESS).then_some(())?;
        let mut path = vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize];
        let mut mode = vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize];
        let (p, m) = (path.as_mut_ptr(), mode.as_mut_ptr());
        let found = QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut paths, p, &mut modes, m, None);
        (found == ERROR_SUCCESS).then_some(())?;
        path[..paths as usize].iter().find_map(|p| {
            let mut name = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
            name.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
            name.header.size = size_of_val(&name) as u32;
            (name.header.adapterId, name.header.id) = (p.sourceInfo.adapterId, p.sourceInfo.id);
            (DisplayConfigGetDeviceInfo(&mut name.header) == 0 && name.viewGdiDeviceName == *screen).then_some(())?;
            let mut white = DISPLAYCONFIG_SDR_WHITE_LEVEL::default();
            white.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL;
            white.header.size = size_of_val(&white) as u32;
            (white.header.adapterId, white.header.id) = (p.targetInfo.adapterId, p.targetInfo.id);
            (DisplayConfigGetDeviceInfo(&mut white.header) == 0).then(|| white.SDRWhiteLevel as f32 / 1000.0 * 80.0)
        })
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
    /// Behind the picture.
    pub background: u32,
    /// Set while the window is composed in HDR: how bright white is.
    white: Option<f32>,
}

fn bitmap_properties(
    format: DXGI_FORMAT,
    alpha: D2D1_ALPHA_MODE,
    options: D2D1_BITMAP_OPTIONS,
) -> D2D1_BITMAP_PROPERTIES1 {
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
            let dxgi: IDXGIDevice1 = device.d3d.cast()?;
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
            let swapchain = factory.CreateSwapChainForHwnd(&device.d3d, hwnd, &desc, None, None)?;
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
            let mut canvas = Canvas {
                context,
                swapchain,
                write,
                brush,
                checker,
                width: width as f32,
                height: height as f32,
                dpi,
                background: BACKGROUND,
                white: None,
            };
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
            self.format(),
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

    fn format(&self) -> DXGI_FORMAT {
        if self.white.is_some() { DXGI_FORMAT_R16G16B16A16_FLOAT } else { DXGI_FORMAT_B8G8R8A8_UNORM }
    }

    /// Switches the window to HDR and back; `white` as in `Screen`. Normal pictures keep the smaller, faster format.
    pub fn compose_hdr(&mut self, white: Option<f32>) -> Result<()> {
        if self.white == white {
            return Ok(());
        }
        let other_format = self.white.is_some() != white.is_some();
        self.white = white;
        if other_format {
            let space = if white.is_some() {
                DXGI_COLOR_SPACE_RGB_FULL_G10_NONE_P709
            } else {
                DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709
            };
            unsafe {
                self.context.SetTarget(None);
                let (w, h) = (self.width as u32, self.height as u32);
                self.swapchain.ResizeBuffers(0, w, h, self.format(), DXGI_SWAP_CHAIN_FLAG(0))?;
                self.swapchain.cast::<IDXGISwapChain3>()?.SetColorSpace1(space)?;
            }
            self.attach()?;
        }
        Ok(())
    }

    /// A theme colour as the window needs it now.
    fn color(&self, rgb: u32, a: f32) -> D2D1_COLOR_F {
        let c = color(rgb, a);
        match self.white {
            Some(white) => D2D1_COLOR_F {
                r: hdr::linear(c.r) * white,
                g: hdr::linear(c.g) * white,
                b: hdr::linear(c.b) * white,
                a,
            },
            None => c,
        }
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
            self.context.Clear(Some(&self.color(self.background, 1.0)));
        }
    }

    pub fn end(&self) -> Result<()> {
        unsafe {
            self.context.EndDraw(None, None)?;
            self.swapchain.Present(1, DXGI_PRESENT(0)).ok()
        }
    }

    pub fn picture(&self, texture: &Texture, place: &Placement) -> Result<()> {
        self.bitmap(texture, place, texture.transparent)
    }

    /// Like a picture, but see-through parts show what is behind.
    pub fn icon(&self, texture: &Texture, place: &Placement) -> Result<()> {
        self.bitmap(texture, place, false)
    }

    fn bitmap(&self, texture: &Texture, place: &Placement, checker: bool) -> Result<()> {
        let (sx, sy) = (place.width / texture.width as f32, place.height / texture.height as f32);
        let mode = if sx >= 4.0 || (sx - 1.0).abs() < 1e-4 {
            D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR // exact pixels
        } else {
            D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC
        };
        let format = if texture.wide { DXGI_FORMAT_R16G16B16A16_FLOAT } else { DXGI_FORMAT_R8G8B8A8_UNORM };
        let props = bitmap_properties(format, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_BITMAP_OPTIONS_NONE);
        unsafe {
            if checker {
                let turned = place.turn.quarters % 2 == 1;
                let (w, h) = if turned { (place.height, place.width) } else { (place.width, place.height) };
                let area = rect(place.left, place.top, place.left + w, place.top + h);
                if self.white.is_some() {
                    self.context.FillRectangle(&area, self.paint(RAISED, 1.0)); // the checker's colours are not light
                } else {
                    self.context.FillRectangle(&area, &self.checker);
                }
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
        unsafe { self.brush.SetColor(&self.color(rgb, a)) };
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
                self.context.DrawTextLayout(
                    Vector2 { x, y },
                    &layout,
                    self.paint(rgb, 1.0),
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                );
                let mut metrics = DWRITE_TEXT_METRICS::default();
                layout.GetMetrics(&mut metrics)?;
                y += (metrics.height + 8.0 * self.dpi).round();
            }
        }
        Ok(())
    }

    /// A two-column list on a card in the middle: the keys, or a picture's details.
    pub fn list(&self, rows: &[(&str, &str)], column: f32) -> Result<()> {
        let d = self.dpi;
        let (width, pad) = (460.0 * d, 24.0 * d);
        let line = (26.0 * d).min((self.height - 2.0 * pad) / rows.len() as f32); // closer together in a low window
        let height = rows.len() as f32 * line + 2.0 * pad;
        let (x, y) = (((self.width - width) / 2.0).round(), ((self.height - height) / 2.0).round());
        unsafe {
            self.context.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            let card =
                D2D1_ROUNDED_RECT { rect: rect(x, y, x + width, y + height), radiusX: 16.0 * d, radiusY: 16.0 * d };
            self.context.FillRoundedRectangle(&card, self.paint(SURFACE, 0.96));
            self.context.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED);
            for (i, (key, what)) in rows.iter().enumerate() {
                let y = y + pad + i as f32 * line;
                let key = self.layout(key, 14.0, true, column * d)?;
                let what = self.layout(what, 14.0, false, width - pad * 2.0 - column * d)?;
                what.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                self.context.DrawTextLayout(
                    Vector2 { x: x + pad, y },
                    &key,
                    self.paint(TEXT, 1.0),
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                );
                let at = Vector2 { x: x + pad + column * d, y };
                self.context.DrawTextLayout(at, &what, self.paint(TEXT_DIM, 1.0), D2D1_DRAW_TEXT_OPTIONS_CLIP);
            }
        }
        Ok(())
    }

    /// A rounded box, smooth edges.
    pub fn round_box(&self, r: D2D_RECT_F, radius: f32, rgb: u32, a: f32) {
        let radius = radius * self.dpi;
        unsafe {
            self.context.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            let shape = D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius };
            self.context.FillRoundedRectangle(&shape, self.paint(rgb, a));
            self.context.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED);
        }
    }

    /// Text in the middle of a box.
    pub fn label(&self, text: &str, r: D2D_RECT_F) -> Result<()> {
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
        for line in [rect(l, t, r, t + thin), rect(l, b - thin, r, b), rect(l, t, l + thin, b), rect(r - thin, t, r, b)]
        {
            fill(line, TEXT, 0.9);
        }
        let s = 5.0 * d;
        for (x, y) in [
            (l, t),
            (r, t),
            (l, b),
            (r, b),
            ((l + r) / 2.0, t),
            ((l + r) / 2.0, b),
            (l, (t + b) / 2.0),
            (r, (t + b) / 2.0),
        ] {
            fill(rect(x - s, y - s, x + s, y + s), TEXT, 1.0);
        }
    }

    /// Text with its top-left corner at a point. Returns its height.
    #[allow(clippy::too_many_arguments)]
    pub fn text(&self, text: &str, x: f32, y: f32, width: f32, size: f32, bold: bool, rgb: u32) -> Result<f32> {
        let layout = self.layout(text, size, bold, width)?;
        let mut metrics = DWRITE_TEXT_METRICS::default();
        let at = Vector2 { x: x.round(), y: y.round() };
        unsafe {
            layout.GetMetrics(&mut metrics)?;
            self.context.DrawTextLayout(at, &layout, self.paint(rgb, 1.0), D2D1_DRAW_TEXT_OPTIONS_NONE);
        }
        Ok(metrics.height)
    }

    fn metrics(&self, text: &str, size: f32, bold: bool, width: f32) -> Result<DWRITE_TEXT_METRICS> {
        let mut metrics = DWRITE_TEXT_METRICS::default();
        unsafe { self.layout(text, size, bold, width)?.GetMetrics(&mut metrics)? };
        Ok(metrics)
    }

    /// How wide a line of text is.
    pub fn measure(&self, text: &str, size: f32, bold: bool) -> Result<f32> {
        Ok(self.metrics(text, size, bold, 10000.0)?.width.ceil())
    }

    /// How high a text is, wrapped to a width.
    pub fn measure_height(&self, text: &str, size: f32, width: f32) -> Result<f32> {
        Ok(self.metrics(text, size, false, width)?.height.ceil())
    }

    /// One of Windows' own symbols, in the middle of a box.
    pub fn symbol(&self, symbol: &str, r: D2D_RECT_F, size: f32, rgb: u32) -> Result<()> {
        unsafe {
            let layout = self.layout(symbol, size, false, r.right - r.left)?;
            let all = DWRITE_TEXT_RANGE { startPosition: 0, length: symbol.encode_utf16().count() as u32 };
            layout.SetFontFamilyName(w!("Segoe MDL2 Assets"), all)?;
            layout.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
            let mut metrics = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut metrics)?;
            let at = Vector2 { x: r.left, y: ((r.top + r.bottom - metrics.height) / 2.0).round() };
            self.context.DrawTextLayout(at, &layout, self.paint(rgb, 1.0), D2D1_DRAW_TEXT_OPTIONS_NONE);
        }
        Ok(())
    }

    pub fn circle(&self, x: f32, y: f32, radius: f32, rgb: u32) {
        unsafe {
            self.context.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            let circle = D2D1_ELLIPSE { point: Vector2 { x, y }, radiusX: radius, radiusY: radius };
            self.context.FillEllipse(&circle, self.paint(rgb, 1.0));
            self.context.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED);
        }
    }

    /// A thin outline around a box.
    pub fn outline(&self, r: D2D_RECT_F, radius: f32, rgb: u32) {
        let radius = radius * self.dpi;
        unsafe {
            self.context.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            let shape = D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius };
            self.context.DrawRoundedRectangle(&shape, self.paint(rgb, 1.0), 1.5 * self.dpi, None);
            self.context.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED);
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

    /// Draws in a hidden window, then reads what Windows would be given: light up to three times white must arrive.
    #[test]
    fn hdr_reaches_the_screen() {
        use windows::Win32::UI::WindowsAndMessaging::*;
        let style = WS_OVERLAPPEDWINDOW;
        let hwnd = unsafe {
            CreateWindowExW(Default::default(), w!("STATIC"), None, style, 0, 0, 64, 64, None, None, None, None)
        };
        let device = Device::new().unwrap();
        let mut canvas = Canvas::new(&device, hwnd.unwrap(), 32, 32, 1.0).unwrap();
        let screen = Screen { headroom: 4.0, white: 2.0 };
        let pixels =
            hdr::develop(16, 16, screen, |y, line| line.fill(if y < 8 { [2.0, 1.0, 0.5, 1.0] } else { [0.25; 4] }));
        let texture = device.upload(&Pixels { transparent: false, ..pixels }).unwrap();
        let read = |canvas: &Canvas, format| unsafe {
            let back: ID3D11Texture2D = canvas.swapchain.GetBuffer(0).unwrap();
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            back.GetDesc(&mut desc);
            assert_eq!(desc.Format, format);
            (desc.Usage, desc.BindFlags, desc.CPUAccessFlags, desc.MiscFlags) =
                (D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32, 0);
            let mut copy = None;
            device.d3d.CreateTexture2D(&desc, None, Some(&mut copy)).unwrap();
            let (copy, context) = (copy.unwrap(), device.d3d.GetImmediateContext().unwrap());
            context.CopyResource(&copy, &back);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            context.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut map)).unwrap();
            // the pixel at 16, 12: in the picture's upper half
            let row = map.pData.cast::<u8>().add(12 * map.RowPitch as usize);
            let pixel = if format == DXGI_FORMAT_R16G16B16A16_FLOAT {
                std::slice::from_raw_parts(row.cast::<half::f16>().add(16 * 4), 4).iter().map(|h| h.to_f32()).collect()
            } else {
                std::slice::from_raw_parts(row.add(16 * 4), 4).iter().map(|v| *v as f32).collect::<Vec<_>>()
            };
            context.Unmap(&copy, 0);
            pixel
        };
        let place = Placement { width: 16.0, height: 16.0, turn: Turn::default(), left: 8.0, top: 8.0 };
        canvas.compose_hdr(Some(screen.white)).unwrap();
        canvas.begin();
        canvas.picture(&texture, &place).unwrap();
        unsafe { canvas.context.EndDraw(None, None).unwrap() };
        let got = read(&canvas, DXGI_FORMAT_R16G16B16A16_FLOAT);
        assert!(got.iter().zip([4.0, 2.0, 1.0]).all(|(a, b)| (a - b).abs() < 0.02), "{got:?}");
        // and back to a normal picture
        canvas.compose_hdr(None).unwrap();
        canvas.begin();
        unsafe { canvas.context.EndDraw(None, None).unwrap() };
        assert_eq!(read(&canvas, DXGI_FORMAT_B8G8R8A8_UNORM)[..3], [0x11 as f32, 0x0c as f32, 0x0a as f32]);
    }

    /// The matrix must put every pixel where the `image` crate's own orientation code puts it.
    #[test]
    fn turns_match_exif() {
        let (w, h) = (3u32, 2u32);
        let source = image::RgbaImage::from_fn(w, h, |x, y| image::Rgba([x as u8, y as u8, 0, 255]));
        for o in
            [NoTransforms, Rotate90, Rotate180, Rotate270, FlipHorizontal, FlipVertical, Rotate90FlipH, Rotate270FlipH]
        {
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
