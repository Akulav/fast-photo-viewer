//! Windows things around the picture: recycle bin, clipboard, dialogs, Explorer, the remembered window position.

use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{HANDLE, HWND};
use windows::Win32::System::Com::*;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::{CF_DIB, CF_HDROP};
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, Result, w};

use crate::decode::{Decoded, EXTENSIONS, Turn};

/// Moves the file to the recycle bin; Windows asks first only where there is none. True if it is gone.
pub fn recycle(hwnd: HWND, path: &Path) -> bool {
    let from: Vec<u16> = path.as_os_str().encode_wide().chain([0, 0]).collect();
    let mut op = SHFILEOPSTRUCTW {
        hwnd,
        wFunc: FO_DELETE,
        pFrom: PCWSTR(from.as_ptr()),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING).0 as u16,
        ..Default::default()
    };
    unsafe { SHFileOperationW(&mut op) == 0 && !op.fAnyOperationsAborted.as_bool() }
}

pub fn show_in_folder(path: &Path) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let item = ILCreateFromPathW(&HSTRING::from(path));
        if !item.is_null() {
            let _ = SHOpenFolderAndSelectItems(item, None, 0);
            ILFree(Some(item));
        }
    }
}

pub fn open_dialog(hwnd: HWND) -> Option<PathBuf> {
    let pattern = EXTENSIONS.iter().map(|e| format!("*.{e}")).collect::<Vec<_>>().join(";");
    let pattern = HSTRING::from(pattern);
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let filters = [
            COMDLG_FILTERSPEC { pszName: w!("Pictures"), pszSpec: PCWSTR(pattern.as_ptr()) },
            COMDLG_FILTERSPEC { pszName: w!("All files"), pszSpec: w!("*.*") },
        ];
        dialog.SetFileTypes(&filters).ok()?;
        dialog.Show(Some(hwnd)).ok()?;
        let name = dialog.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = name.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(name.0 as _));
        path
    }
}

pub fn open_page(address: &str) {
    unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(address), None, None, SW_SHOWNORMAL) };
}

/// The name of our file type in the registry, the same as in the setup script.
const PROG_ID: &str = "Akulav.FastPhotoViewer";

/// The picture types that open in another app, or where Windows still asks.
pub fn not_default() -> Vec<&'static str> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let apps = CoCreateInstance(&ApplicationAssociationRegistration, None, CLSCTX_INPROC_SERVER);
        let Ok::<IApplicationAssociationRegistration, _>(apps) = apps else {
            return EXTENSIONS.to_vec();
        };
        let ours = |extension: &&str| {
            let extension = HSTRING::from(format!(".{extension}"));
            let Ok(name) = apps.QueryCurrentDefault(&extension, AT_FILEEXTENSION, AL_EFFECTIVE) else {
                return false;
            };
            let ours = name.to_string().is_ok_and(|n| n == PROG_ID);
            CoTaskMemFree(Some(name.0 as _));
            ours
        };
        EXTENSIONS.iter().copied().filter(|e| !ours(e)).collect()
    }
}

/// Opens the app's page in Settings > Default apps. Only browsers get a button for everything there; other apps are
/// chosen type by type. Windows signs each choice and ignores or undoes any made elsewhere, and its "open with" question
/// offers apps that ask for it no more than "Just once".
pub fn windows_page() {
    register();
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
    open_page("ms-settings:defaultapps?registeredAppUser=Fast%20Photo%20Viewer");
}

/// The types photos come in.
pub const EVERYDAY: &[&str] = &["jpg", "jpeg", "png", "webp", "gif", "bmp", "tif", "tiff", "heic", "avif"];

/// What the user chose on the settings page.
#[derive(Clone, Copy, Debug)]
pub struct Preferences {
    pub hdr: bool,
    /// The wheel zooms; otherwise it goes to the next picture.
    pub wheel_zooms: bool,
    pub full_screen: bool,
    pub black: bool,
    pub auto_update: bool,
}

impl Preferences {
    const NAMES: [PCWSTR; 5] = [w!("Hdr"), w!("WheelZooms"), w!("FullScreen"), w!("Black"), w!("AutoUpdate")];

    pub fn load() -> Self {
        let get = |i: usize, default: bool| read_number(Self::NAMES[i]).map_or(default, |v| v != 0);
        Preferences {
            hdr: get(0, true),
            wheel_zooms: get(1, true),
            full_screen: get(2, false),
            black: get(3, false),
            auto_update: get(4, true),
        }
    }

    pub fn save(self) {
        let values = [self.hdr, self.wheel_zooms, self.full_screen, self.black, self.auto_update];
        Self::NAMES.into_iter().zip(values).for_each(|(name, value)| write_number(name, value as u32));
    }
}

/// What the setup writes, for a copy that was moved or built from source.
fn register() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let (exe, class) = (exe.display(), format!("Software\\Classes\\{PROG_ID}"));
    let capabilities = "Software\\Akulav\\Fast Photo Viewer\\Capabilities";
    write(&class, "", "Picture");
    write(&format!("{class}\\DefaultIcon"), "", &format!("{exe},0"));
    write(&format!("{class}\\shell\\open\\command"), "", &format!("\"{exe}\" \"%1\""));
    write(capabilities, "ApplicationName", "Fast Photo Viewer");
    write(capabilities, "ApplicationDescription", "A fast photo viewer, made by Akulav");
    for e in EXTENSIONS {
        write(&format!("{capabilities}\\FileAssociations"), &format!(".{e}"), PROG_ID);
        write(&format!("Software\\Classes\\.{e}\\OpenWithProgids"), PROG_ID, "");
    }
    write("Software\\RegisteredApplications", "Fast Photo Viewer", capabilities);
}

fn write(key: &str, name: &str, text: &str) {
    let data: Vec<u16> = text.encode_utf16().chain([0]).collect();
    let (key, name) = (HSTRING::from(key), HSTRING::from(name));
    let size = size_of_val(&data[..]) as u32;
    let _ = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, &key, &name, REG_SZ.0, Some(data.as_ptr().cast()), size) };
}

/// Copies the file (for Explorer, chats, mail) and the picture itself (for editors), turned as seen.
pub fn copy(hwnd: HWND, path: &Path, picture: Option<(&Decoded, Turn)>) -> Result<()> {
    // DROPFILES: offset of the names, a point and a flag we leave at 0, "the names are UTF-16"
    let mut files: Vec<u8> = [20u32, 0, 0, 0, 1].iter().flat_map(|v| v.to_le_bytes()).collect();
    files.extend(path.as_os_str().encode_wide().chain([0, 0]).flat_map(u16::to_le_bytes));
    unsafe {
        OpenClipboard(Some(hwnd))?;
        let done = (|| {
            EmptyClipboard()?;
            put(CF_HDROP.0 as u32, &files)?;
            if let Some((picture, turn)) = picture {
                put(CF_DIB.0 as u32, &dib(picture, turn))?;
            }
            Ok(())
        })();
        let _ = CloseClipboard();
        done
    }
}

unsafe fn put(format: u32, data: &[u8]) -> Result<()> {
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE, data.len())?;
        let target = GlobalLock(memory);
        if target.is_null() {
            return Err(windows::core::Error::from_thread());
        }
        std::ptr::copy_nonoverlapping(data.as_ptr(), target.cast(), data.len());
        let _ = GlobalUnlock(memory);
        SetClipboardData(format, Some(HANDLE(memory.0)))?; // the clipboard owns it now
        Ok(())
    }
}

/// A 32-bit bottom-up bitmap; transparent parts become white.
fn dib(picture: &Decoded, turn: Turn) -> Vec<u8> {
    let (w, h) = (picture.pixels.width as usize, picture.pixels.height as usize);
    let (tw, th) = if turn.quarters % 2 == 1 { (h, w) } else { (w, h) };
    let mut out = Vec::with_capacity(40 + w * h * 4);
    let size = (w * h * 4) as u32;
    for v in [40, tw as u32, th as u32, 1 | 32 << 16, 0, size, 0, 0, 0, 0] {
        out.extend(v.to_le_bytes());
    }
    let source = picture.pixels.rgba.as_chunks::<4>().0;
    for y in (0..th).rev() {
        for x in 0..tw {
            let (sx, sy) = turn.source(x, y, w, h);
            let [r, g, b, a] = source[sy * w + sx];
            let white = 255 - a;
            out.extend([b.saturating_add(white), g.saturating_add(white), r.saturating_add(white), 255]);
        }
    }
    out
}

const KEY: PCWSTR = w!("Software\\Akulav\\Fast Photo Viewer");
const WINDOW: PCWSTR = w!("Window");
pub const LAST_CHECK: PCWSTR = w!("LastUpdateCheck");
pub const LATEST: PCWSTR = w!("LatestVersion");

pub fn read_number(name: PCWSTR) -> Option<u32> {
    let (mut value, mut size) = (0u32, 4u32);
    let target = Some((&raw mut value).cast());
    let read = unsafe { RegGetValueW(HKEY_CURRENT_USER, KEY, name, RRF_RT_REG_DWORD, None, target, Some(&mut size)) };
    read.is_ok().then_some(value)
}

pub fn write_number(name: PCWSTR, value: u32) {
    let _ = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, KEY, name, REG_DWORD.0, Some((&raw const value).cast()), 4) };
}

pub fn read_text(name: PCWSTR) -> Option<String> {
    let mut text = [0u16; 64];
    let mut size = size_of_val(&text) as u32;
    let target = Some(text.as_mut_ptr().cast());
    let read = unsafe { RegGetValueW(HKEY_CURRENT_USER, KEY, name, RRF_RT_REG_SZ, None, target, Some(&mut size)) };
    read.is_ok().then(|| String::from_utf16_lossy(&text[..(size as usize / 2).saturating_sub(1)]))
}

pub fn write_text(name: PCWSTR, text: &str) {
    write(&unsafe { KEY.to_string() }.unwrap_or_default(), &unsafe { name.to_string() }.unwrap_or_default(), text);
}

pub fn save_placement(hwnd: HWND) {
    let size = size_of::<WINDOWPLACEMENT>() as u32;
    let mut place = WINDOWPLACEMENT { length: size, ..Default::default() };
    unsafe {
        if GetWindowPlacement(hwnd, &mut place).is_ok() {
            let _ =
                RegSetKeyValueW(HKEY_CURRENT_USER, KEY, WINDOW, REG_BINARY.0, Some((&raw const place).cast()), size);
        }
    }
}

pub fn load_placement() -> Option<WINDOWPLACEMENT> {
    let mut size = size_of::<WINDOWPLACEMENT>() as u32;
    let mut place = WINDOWPLACEMENT::default();
    let read = unsafe {
        let target = Some((&raw mut place).cast());
        RegGetValueW(HKEY_CURRENT_USER, KEY, WINDOW, RRF_RT_REG_BINARY, None, target, Some(&mut size))
    };
    (read.is_ok() && size == size_of::<WINDOWPLACEMENT>() as u32 && place.length == size).then_some(place)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::metadata::Orientation::*;

    /// What is copied must look like what is shown.
    #[test]
    fn copies_turned() {
        let source = image::RgbaImage::from_fn(3, 2, |x, y| image::Rgba([x as u8 * 10, y as u8 * 10, 7, 255]));
        for o in
            [NoTransforms, Rotate90, Rotate180, Rotate270, FlipHorizontal, FlipVertical, Rotate90FlipH, Rotate270FlipH]
        {
            let mut want = image::DynamicImage::ImageRgba8(source.clone());
            want.apply_orientation(o);
            let want = want.into_rgba8();
            let pixels = crate::decode::Pixels {
                width: 3,
                height: 2,
                rgba: source.as_raw().clone(),
                wide: false,
                transparent: false,
            };
            let picture = Decoded { pixels, size: (3.0, 2.0), turn: o.into(), animated: false, hdr: false };
            let data = dib(&picture, o.into());
            let (w, h) = want.dimensions();
            assert_eq!(data[4..12], [w.to_le_bytes(), h.to_le_bytes()].concat());
            for (x, y, p) in want.enumerate_pixels() {
                let at = 40 + ((h - 1 - y) * w + x) as usize * 4;
                assert_eq!(data[at..at + 4], [p[2], p[1], p[0], 255], "{o:?} at {x},{y}");
            }
        }
    }
}
