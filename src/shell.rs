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

/// Settings > Default apps, at this program's page.
pub fn default_apps() {
    let page = w!("ms-settings:defaultapps?registeredAppUser=Fast%20Photo%20Viewer");
    unsafe { ShellExecuteW(None, w!("open"), page, None, None, SW_SHOWNORMAL) };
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
            let (sx, sy) = match turn.quarters % 4 {
                0 => (x, y),
                1 => (y, h - 1 - x),
                2 => (w - 1 - x, h - 1 - y),
                _ => (w - 1 - y, x),
            };
            let sx = if turn.mirror { w - 1 - sx } else { sx };
            let [r, g, b, a] = source[sy * w + sx];
            let white = 255 - a;
            out.extend([b.saturating_add(white), g.saturating_add(white), r.saturating_add(white), 255]);
        }
    }
    out
}

const KEY: PCWSTR = w!("Software\\Akulav\\Fast Photo Viewer");
const WINDOW: PCWSTR = w!("Window");

pub fn save_placement(hwnd: HWND) {
    let size = size_of::<WINDOWPLACEMENT>() as u32;
    let mut place = WINDOWPLACEMENT { length: size, ..Default::default() };
    unsafe {
        if GetWindowPlacement(hwnd, &mut place).is_ok() {
            let _ = RegSetKeyValueW(HKEY_CURRENT_USER, KEY, WINDOW, REG_BINARY.0, Some((&raw const place).cast()), size);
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
        for o in [NoTransforms, Rotate90, Rotate180, Rotate270, FlipHorizontal, FlipVertical, Rotate90FlipH, Rotate270FlipH] {
            let mut want = image::DynamicImage::ImageRgba8(source.clone());
            want.apply_orientation(o);
            let want = want.into_rgba8();
            let pixels =
                crate::decode::Pixels { width: 3, height: 2, rgba: source.as_raw().clone(), transparent: false };
            let picture = Decoded { pixels, size: (3.0, 2.0), turn: o.into(), animated: false };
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
