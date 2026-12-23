//! Background work: decoding pictures ahead of time, listing folders, playing animations. Results reach the window
//! as `Message`s, with a posted WM_WAKE to say there are some.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, SyncSender, sync_channel};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Shell::StrCmpLogicalW;
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};
use windows::core::PCWSTR;

use crate::decode::{self, Decoded, Frames, Turn};
use crate::gpu::{Device, Texture};
use crate::hdr::Screen;

pub const WM_WAKE: u32 = WM_APP;

/// A picture ready to draw.
pub struct Picture {
    pub texture: Texture,
    pub size: (f32, f32),
    pub turn: Turn,
    pub animated: bool,
    pub hdr: bool,
    pub decode_time: Duration,
}

#[derive(Clone, PartialEq)]
pub struct Entry {
    pub path: PathBuf,
    pub modified: Option<SystemTime>,
}

pub enum Message {
    Loaded { path: PathBuf, result: Result<Picture, String> },
    Listing { folder: PathBuf, files: Vec<Entry> },
    Update(crate::update::State),
    /// Chosen in the Open dialog.
    Open(PathBuf),
    Details { path: PathBuf, rows: Vec<(&'static str, String)> },
    Saved { original: PathBuf, result: Result<PathBuf, String> },
    Copied { path: PathBuf, result: Result<Decoded, String> },
}

#[derive(Default)]
struct Queue {
    wanted: Vec<PathBuf>,
    /// Being decoded, or decoded and not yet collected by the window.
    busy: Vec<PathBuf>,
}

pub struct Loader {
    queue: Arc<(Mutex<Queue>, Condvar)>,
    pub device: Arc<OnceLock<Device>>,
    window: Arc<AtomicIsize>,
    send: Sender<Message>,
}

impl Loader {
    pub fn new(send: Sender<Message>, device: Arc<OnceLock<Device>>) -> Self {
        let loader = Loader { queue: Default::default(), device, window: Default::default(), send };
        // decoders use more threads themselves; a few files at once keep up with a held arrow key
        for _ in 0..4 {
            let (queue, device, post) = (loader.queue.clone(), loader.device.clone(), loader.poster());
            std::thread::spawn(move || {
                loop {
                    let path = next(&queue);
                    post(load(path, &device));
                }
            });
        }
        loader
    }

    /// From now on messages also wake this window.
    pub fn attach(&self, hwnd: HWND) {
        self.window.store(hwnd.0 as isize, Ordering::SeqCst);
    }

    pub fn poster(&self) -> impl Fn(Message) + Send + use<> {
        let (send, window) = (self.send.clone(), self.window.clone());
        move |message| {
            let _ = send.send(message);
            let hwnd = window.load(Ordering::SeqCst);
            if hwnd != 0 {
                let _ = unsafe { PostMessageW(Some(HWND(hwnd as _)), WM_WAKE, WPARAM(0), LPARAM(0)) };
            }
        }
    }

    /// Replaces what should be decoded next, most urgent first.
    pub fn want(&self, paths: Vec<PathBuf>) {
        let (queue, ready) = &*self.queue;
        queue.lock().unwrap().wanted = paths;
        ready.notify_all();
    }

    /// The window has taken this result; the file may be decoded again.
    pub fn collected(&self, path: &Path) {
        self.queue.0.lock().unwrap().busy.retain(|p| p != path);
    }

    /// Lists the pictures of a folder, in Explorer's name order.
    pub fn list(&self, folder: PathBuf) {
        let post = self.poster();
        std::thread::spawn(move || {
            let files = list(&folder);
            post(Message::Listing { folder, files });
        });
    }

    /// Decodes once more, for the clipboard.
    pub fn copy(&self, path: PathBuf) {
        let post = self.poster();
        std::thread::spawn(move || {
            let result = decode::decode_file(&path, &|| Screen::SDR);
            post(Message::Copied { path, result });
        });
    }

    pub fn play(&self, path: PathBuf) -> Player {
        let (send, frames) = sync_channel(3);
        let device = self.device.clone();
        std::thread::spawn(move || play(&path, &device, &send));
        Player { frames, due: Instant::now() }
    }
}

fn next(queue: &(Mutex<Queue>, Condvar)) -> PathBuf {
    let (queue, ready) = queue;
    let mut queue = queue.lock().unwrap();
    loop {
        let Queue { wanted, busy } = &mut *queue;
        if let Some(i) = wanted.iter().position(|p| !busy.contains(p)) {
            let path = wanted.remove(i);
            busy.push(path.clone());
            return path;
        }
        queue = ready.wait(queue).unwrap();
    }
}

fn load(path: PathBuf, device: &OnceLock<Device>) -> Message {
    let start = Instant::now();
    let result = decode::decode_file(&path, &|| device.wait().screen()).and_then(|d| {
        let decode_time = start.elapsed();
        let texture = device.wait().upload(&d.pixels).map_err(|_| "The picture does not fit in graphics memory.")?;
        Ok(Picture { texture, size: d.size, turn: d.turn, animated: d.animated, hdr: d.hdr, decode_time })
    });
    Message::Loaded { path, result }
}

pub fn list(folder: &Path) -> Vec<Entry> {
    let Ok(dir) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut files: Vec<(Vec<u16>, Entry)> = dir
        .flatten()
        .filter(|e| decode::is_picture(Path::new(&e.file_name())))
        .filter_map(|e| {
            let meta = e.metadata().ok()?; // comes with the listing on Windows: no extra disk access
            let name = e.file_name().to_string_lossy().encode_utf16().chain([0]).collect();
            (!meta.is_dir()).then(|| (name, Entry { path: e.path(), modified: meta.modified().ok() }))
        })
        .collect();
    files.sort_by(|a, b| unsafe { StrCmpLogicalW(PCWSTR(a.0.as_ptr()), PCWSTR(b.0.as_ptr())) }.cmp(&0));
    files.into_iter().map(|f| f.1).collect()
}

/// An animation being played: a thread stays a few frames ahead, so memory use does not depend on its length.
pub struct Player {
    frames: Receiver<(Texture, Duration)>,
    due: Instant,
}

impl Player {
    /// The frame to show now, if it is time for a new one, and how long to wait before asking again.
    pub fn poll(&mut self) -> (Option<Texture>, Duration) {
        let now = Instant::now();
        let mut current = None;
        while self.due <= now {
            match self.frames.try_recv() {
                Ok((texture, delay)) => {
                    current = Some(texture);
                    self.due += delay;
                }
                Err(_) => {
                    self.due = now; // the decoder is behind: carry on from here
                    return (current, Duration::from_millis(5));
                }
            }
        }
        (current, self.due - now)
    }
}

fn play(path: &Path, device: &OnceLock<Device>, send: &SyncSender<(Texture, Duration)>) {
    let Ok(bytes) = std::fs::read(path) else {
        return;
    };
    let device = device.wait();
    loop {
        let Some(frames) = Frames::new(&bytes) else {
            return;
        };
        let mut any = false;
        for (pixels, delay) in frames {
            let Ok(texture) = device.upload(&pixels) else {
                return;
            };
            if send.send((texture, delay)).is_err() {
                return; // another picture is shown now
            }
            any = true;
        }
        if !any {
            return;
        }
    }
}
