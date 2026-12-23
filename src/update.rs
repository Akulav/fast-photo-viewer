//! Updates from this project's GitHub releases: once a day (a setting) or on demand. Nothing is downloaded before the
//! user asks for it, and a setup only runs if its SHA-256 matches the release's checksum file.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::ptr::null;

use windows::Win32::Networking::WinHttp::*;
use windows::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};
use windows::core::{HSTRING, PCWSTR, w};

use crate::shell;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const RELEASES: &str = "/Akulav/fast-photo-viewer/releases";
const DAY: u32 = 24 * 3600;

#[derive(Clone, PartialEq)]
pub enum State {
    Unknown,
    Checking,
    Current,
    Available(String),
    Downloading(String, u32),
    /// The checked setup, ready to run.
    Ready(PathBuf),
    Installing,
    Failed(String),
}

type Res<T> = Result<T, String>;

fn offline<E>(_: E) -> String {
    "Can’t reach GitHub. Check your internet connection and try again.".into()
}

/// A WinHTTP handle, closed when dropped.
struct Handle(*mut c_void);

impl Handle {
    fn new(handle: *mut c_void) -> Res<Self> {
        if handle.is_null() { Err(offline(())) } else { Ok(Handle(handle)) }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

struct Response {
    request: Handle,
    // closed after the request
    _connection: Handle,
    _session: Handle,
}

/// Asks github.com over HTTPS. The request says nothing but the app's name.
fn request(verb: PCWSTR, path: &str, follow: bool) -> Res<Response> {
    unsafe {
        let agent = w!("fast-photo-viewer");
        let session = Handle::new(WinHttpOpen(agent, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, None, None, 0))?;
        WinHttpSetTimeouts(session.0, 10_000, 10_000, 15_000, 15_000).map_err(offline)?;
        let connection = Handle::new(WinHttpConnect(session.0, w!("github.com"), 443, 0))?;
        let path = HSTRING::from(path);
        let request =
            Handle::new(WinHttpOpenRequest(connection.0, verb, &path, None, None, null(), WINHTTP_FLAG_SECURE))?;
        if !follow {
            let never = WINHTTP_OPTION_REDIRECT_POLICY_NEVER.to_ne_bytes();
            WinHttpSetOption(Some(request.0), WINHTTP_OPTION_REDIRECT_POLICY, Some(&never)).map_err(offline)?;
        }
        WinHttpSendRequest(request.0, None, None, 0, 0, 0).map_err(offline)?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut()).map_err(offline)?;
        Ok(Response { request, _connection: connection, _session: session })
    }
}

impl Response {
    fn number(&self, header: u32) -> Option<u32> {
        let (mut value, mut size) = (0u32, 4u32);
        let level = header | WINHTTP_QUERY_FLAG_NUMBER;
        let target = Some((&raw mut value).cast());
        unsafe { WinHttpQueryHeaders(self.request.0, level, None, target, &mut size, std::ptr::null_mut()).ok()? };
        Some(value)
    }

    fn location(&self) -> Option<String> {
        let mut text = [0u16; 1024];
        let mut size = size_of_val(&text) as u32;
        let target = Some(text.as_mut_ptr().cast());
        let none = std::ptr::null_mut();
        unsafe { WinHttpQueryHeaders(self.request.0, WINHTTP_QUERY_LOCATION, None, target, &mut size, none).ok()? };
        Some(String::from_utf16_lossy(&text[..size as usize / 2]))
    }

    fn body(&self, limit: usize, mut progress: impl FnMut(u32)) -> Res<Vec<u8>> {
        if self.number(WINHTTP_QUERY_STATUS_CODE) != Some(200) {
            return Err("GitHub doesn’t have this file. Try again later.".into());
        }
        let total = self.number(WINHTTP_QUERY_CONTENT_LENGTH).unwrap_or(0) as usize;
        let mut data = Vec::new();
        let mut piece = vec![0u8; 1 << 16];
        loop {
            let mut read = 0;
            let size = piece.len() as u32;
            unsafe { WinHttpReadData(self.request.0, piece.as_mut_ptr().cast(), size, &mut read).map_err(offline)? };
            if read == 0 {
                break;
            }
            data.extend(&piece[..read as usize]);
            if data.len() > limit {
                return Err("The download is larger than expected.".into());
            }
            if let Some(percent) = (data.len() * 100).checked_div(total) {
                progress(percent as u32);
            }
        }
        if data.len() < total { Err(offline(())) } else { Ok(data) }
    }
}

/// "1.10.2" as numbers. Anything else is not a version of ours.
fn numbers(version: &str) -> Option<[u32; 3]> {
    let mut parts = version.split('.').map(|p| p.bytes().all(|b| b.is_ascii_digit()).then(|| p.parse().ok())?);
    let numbers = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(numbers)
}

fn newer(version: &str) -> bool {
    numbers(version) > numbers(VERSION)
}

/// `…/releases/latest` sends browsers on to `…/releases/tag/vX.Y.Z`: that address is the answer.
fn version_in(location: &str) -> Option<String> {
    let version = location.rsplit_once("/releases/tag/v")?.1;
    numbers(version).map(|_| version.into())
}

pub fn check() -> State {
    let latest = request(w!("HEAD"), &format!("{RELEASES}/latest"), false)
        .and_then(|r| r.location().as_deref().and_then(version_in).ok_or_else(|| offline(())));
    match latest {
        Ok(version) => {
            shell::write_number(shell::LAST_CHECK, now());
            shell::write_text(shell::LATEST, &version);
            known(&version)
        }
        Err(e) => State::Failed(e),
    }
}

fn known(version: &str) -> State {
    if newer(version) { State::Available(version.into()) } else { State::Current }
}

fn now() -> u32 {
    std::time::UNIX_EPOCH.elapsed().map_or(0, |t| t.as_secs() as u32)
}

pub fn automatic() -> bool {
    shell::Preferences::load().auto_update
}

/// The daily check. An update found earlier is reported again without asking GitHub.
pub fn daily() -> State {
    if !automatic() {
        return State::Unknown;
    }
    let last = shell::read_number(shell::LAST_CHECK).unwrap_or(0);
    if now().abs_diff(last) > DAY {
        return check();
    }
    shell::read_text(shell::LATEST).map_or(State::Unknown, |v| known(&v))
}

/// Only a copy put there by the setup can be replaced by it.
pub fn installed_in() -> Option<PathBuf> {
    let folder = std::env::current_exe().ok()?.parent()?.to_path_buf();
    folder.join("unins000.exe").exists().then_some(folder)
}

pub fn page(version: &str) -> String {
    format!("https://github.com{RELEASES}/tag/v{version}")
}

/// Downloads the setup and checks it.
pub fn download(version: &str, progress: impl FnMut(u32)) -> Res<PathBuf> {
    let (name, sums) = (
        format!("fast-photo-viewer-{version}-windows-x64-setup.exe"),
        format!("fast-photo-viewer-{version}-SHA256SUMS.txt"),
    );
    let get = |file: &str| request(w!("GET"), &format!("{RELEASES}/download/v{version}/{file}"), true);
    let sums = get(&sums)?.body(1 << 16, |_| {})?;
    let expected =
        checksum_of(&String::from_utf8_lossy(&sums), &name).ok_or("The release has no checksum for its setup.")?;
    let setup = get(&name)?.body(200 << 20, progress)?;
    if sha256(&setup) != expected {
        return Err("The download is damaged, so it was not installed. Try again.".into());
    }
    let path = std::env::temp_dir().join(name);
    std::fs::write(&path, setup).map_err(|e| e.to_string())?;
    Ok(path)
}

/// Starts the setup over the installed copy. It closes this app and starts the new one with the same picture.
pub fn install(setup: &Path, open: Option<&Path>) -> Res<()> {
    let folder = installed_in().ok_or("This copy was not installed by the setup.")?;
    let argument = |name: &str, path: &Path| {
        let mut a = std::ffi::OsString::from(name);
        a.push(path);
        a
    };
    let mut command = std::process::Command::new(setup);
    command.args(["/SILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/LAUNCH=1"]).arg(argument("/DIR=", &folder));
    if let Some(path) = open {
        command.arg(argument("/OPEN=", path));
    }
    command.spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// A line of `sha256sum`: the hash, two spaces, the name.
fn checksum_of(sums: &str, name: &str) -> Option<String> {
    sums.lines()
        .find_map(|l| l.trim_end().split_once("  ").filter(|(_, n)| *n == name).map(|(hash, _)| hash.to_lowercase()))
}

fn sha256(data: &[u8]) -> String {
    let mut hash = [0u8; 32];
    let status = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, data, &mut hash) };
    if status.is_err() {
        return String::new(); // equals no checksum
    }
    hash.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(numbers("1.10.0") > numbers("1.9.9"));
        assert!(!newer(VERSION) && newer("999.0.0"));
        for bad in ["", "1.2", "1.2.3.4", "1.2.x", "1.2.3-beta", "+1.2.3", "1..3"] {
            assert_eq!(numbers(bad), None, "{bad}");
        }
    }

    #[test]
    fn latest_release_address() {
        let page = "https://github.com/Akulav/fast-photo-viewer/releases/tag/v1.2.3";
        assert_eq!(version_in(page).as_deref(), Some("1.2.3"));
        assert_eq!(version_in("https://github.com/Akulav/fast-photo-viewer/releases"), None);
        assert_eq!(version_in("https://example.com/releases/tag/v1.2.3/../../x"), None);
    }

    #[test]
    fn checksums() {
        assert_eq!(sha256(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        let sums = "AA11  a-setup.exe\nbb22  a.zip\n";
        assert_eq!(checksum_of(sums, "a-setup.exe").as_deref(), Some("aa11"));
        assert_eq!(checksum_of(sums, "setup.exe"), None);
    }
}
