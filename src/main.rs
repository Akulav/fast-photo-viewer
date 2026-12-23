//! Fast Photo Viewer: the window, the keys and the mouse. See docs/ARCHITECTURE.md.
#![windows_subsystem = "windows"]

mod decode;
mod edit;
mod gpu;
mod hdr;
mod loader;
mod settings;
mod shell;
mod update;

use std::cell::RefCell;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::Ime::ImmDisableIME;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

use edit::{Area, Grip};
use gpu::{Canvas, Device, Placement, Texture};
use hdr::Screen;
use loader::{Entry, Loader, Message, Picture, Player, WM_WAKE};
use settings::{Action, Page, Spot, Tab};
use shell::Preferences;
use update::State;

const NAME: &str = "Fast Photo Viewer";
/// Graphics memory for the picture and its neighbours.
const CACHE_BYTES: u64 = 1 << 30;
const MAX_ZOOM: f32 = 64.0;

const TIMER_FRAME: usize = 1;
const TIMER_CURSOR: usize = 2;
const TIMER_NOTICE: usize = 3;
const TIMER_DEFAULTS: usize = 4;

const KEYS: &[(&str, &str)] = &[
    ("← →  Space", "Previous, next picture"),
    ("Home  End", "First, last picture"),
    ("Wheel  + −", "Zoom (Ctrl and wheel: next picture)"),
    ("Double click", "Whole picture or 100%"),
    ("0  1", "Whole picture, 100%"),
    ("Drag", "Move a zoomed picture"),
    ("R  Shift R", "Turn right, left"),
    ("C", "Crop"),
    ("Ctrl S", "Save the turned or cropped copy"),
    ("F  F11", "Full screen"),
    ("Ctrl C", "Copy"),
    ("Ctrl O", "Open"),
    ("I", "Details: size, date, camera"),
    ("E", "Show in folder"),
    ("Delete", "Move to the recycle bin"),
    ("S", "Settings, updates"),
    ("Esc", "Leave full screen, close"),
];

/// Everything a key or the right-click menu can do.
#[derive(Clone, Copy, PartialEq)]
#[repr(usize)]
enum Command {
    Next = 1,
    Previous,
    First,
    Last,
    ZoomIn,
    ZoomOut,
    Fit,
    Actual,
    TurnRight,
    TurnLeft,
    Crop,
    Save,
    FullScreen,
    Copy,
    Open,
    ShowInFolder,
    Delete,
    Details,
    Keys,
    Settings,
    Escape,
}

/// The menu: `None` is a separator.
const MENU: &[Option<(Command, PCWSTR)>] = &[
    Some((Command::Open, w!("Open…\tCtrl+O"))),
    Some((Command::Copy, w!("Copy\tCtrl+C"))),
    Some((Command::ShowInFolder, w!("Show in folder\tE"))),
    None,
    Some((Command::TurnRight, w!("Turn right\tR"))),
    Some((Command::TurnLeft, w!("Turn left\tShift+R"))),
    Some((Command::Crop, w!("Crop…\tC"))),
    Some((Command::Save, w!("Save turned copy\tCtrl+S"))),
    Some((Command::FullScreen, w!("Full screen\tF"))),
    None,
    Some((Command::Delete, w!("Delete\tDel"))),
    None,
    Some((Command::Details, w!("Details\tI"))),
    Some((Command::Keys, w!("Keys\tF1"))),
    Some((Command::Settings, w!("Settings and updates…\tS"))),
];

#[derive(Clone, Copy)]
struct View {
    /// Show the whole picture, whatever the window size. Otherwise `scale` and the offset count.
    fit: bool,
    scale: f32,
    /// The picture's centre, from the window's centre.
    x: f32,
    y: f32,
}

const FIT: View = View { fit: true, scale: 1.0, x: 0.0, y: 0.0 };

/// The line at the bottom of the window.
enum Notice {
    Update(String),
    /// The picture was turned: offer to save it.
    Turned,
    Text(String),
}

/// Cropping: the selection, and the drag that is changing it (what, from where, and the selection before).
struct Crop {
    area: Area,
    drag: Option<(Grip, (f32, f32), Area)>,
}

/// What is on screen: the current file, or the one before while the current one is still being decoded.
struct Shown {
    path: PathBuf,
    picture: Rc<Result<Picture, String>>,
}

struct App {
    hwnd: HWND,
    canvas: Canvas,
    loader: Loader,
    messages: Receiver<Message>,
    files: Vec<Entry>,
    index: usize,
    /// 1 when going forward, -1 backward: which neighbour to decode first.
    direction: isize,
    cache: Vec<(PathBuf, Rc<Result<Picture, String>>)>,
    shown: Option<Shown>,
    player: Option<Player>,
    /// The animation frame on screen.
    frame: Option<Texture>,
    view: View,
    turned: u8,
    mouse: (f32, f32),
    mouse_inside: bool,
    dragging: bool,
    /// The previous (-1) or next (1) button if the mouse is near (`.1`: on it).
    arrow: Option<(i32, bool)>,
    fullscreen: Option<WINDOWPLACEMENT>,
    cursor_hidden: bool,
    keys: bool,
    /// The open page of the settings.
    settings: Option<Tab>,
    /// What can be pressed on it, and what is under the mouse or reached with Tab.
    spots: Vec<Spot>,
    hot: Option<Action>,
    icon: Option<Texture>,
    preferences: Preferences,
    /// What `I` shows.
    details: Option<Vec<(&'static str, String)>>,
    /// Wheel movement that did not make a whole step yet.
    wheel: i32,
    not_default: Vec<&'static str>,
    update: State,
    notice: Option<Notice>,
    crop: Option<Crop>,
    saving: bool,
    started: Instant,
    report_time: bool,
    browse: Option<Browse>,
}

/// `--browse`: goes through a folder as fast as it can, for measuring.
struct Browse {
    asked: Instant,
    times: Vec<f64>,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Runs with the app's state, unless Windows is calling back into the window from inside such a call. Anything that
/// shows other windows (dialogs, menus) or resizes this one must therefore run outside of it.
fn with<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|app| app.try_borrow_mut().ok()?.as_mut().map(f))
}

impl App {
    fn current(&self) -> Option<&Path> {
        self.files.get(self.index).map(|e| e.path.as_path())
    }

    fn open(&mut self, path: &Path) {
        let path = std::path::absolute(path).unwrap_or(path.into());
        self.index = 0;
        if path.is_dir() {
            self.files = loader::list(&path);
        } else {
            if let Some(folder) = path.parent() {
                self.loader.list(folder.into());
            }
            self.files = vec![Entry { path, modified: None }];
        }
        self.cache.clear();
        self.refresh();
    }

    fn go(&mut self, index: isize, direction: isize) {
        if !self.files.is_empty() {
            self.index = index.rem_euclid(self.files.len() as isize) as usize;
            self.direction = direction;
            self.refresh();
        }
    }

    fn step(&mut self, by: isize) {
        self.go(self.index as isize + by, by);
    }

    /// Shows the current file if it is decoded, and decides what to keep in memory and what to decode next.
    fn refresh(&mut self) {
        let Some(current) = self.current().map(Path::to_path_buf) else {
            self.cache.clear();
            (self.shown, self.player, self.frame) = (None, None, None);
            self.loader.want(Vec::new());
            return self.update();
        };
        let cached = |cache: &[(PathBuf, Rc<Result<Picture, String>>)], path: &Path| {
            cache.iter().find(|c| c.0 == path).map(|c| c.1.clone())
        };
        if let Some(picture) = cached(&self.cache, &current) {
            self.show(current.clone(), picture);
        }

        let mut keep: Vec<PathBuf> = Vec::new();
        let mut wanted = Vec::new();
        let mut bytes = 0;
        for offset in [0, 1, -1, 2, -2] {
            let index = (self.index as isize + offset * self.direction).rem_euclid(self.files.len() as isize);
            let path = &self.files[index as usize].path;
            if keep.contains(path) {
                continue;
            }
            keep.push(path.clone());
            match cached(&self.cache, path).as_deref() {
                Some(Ok(picture)) => bytes += picture.texture.bytes(),
                Some(Err(_)) => {}
                None => {
                    wanted.push(path.clone());
                    if offset == 0 {
                        break; // the picture asked for gets the whole processor
                    }
                }
            }
            if bytes > CACHE_BYTES {
                break;
            }
        }
        if keep.len() > 1 || wanted.is_empty() {
            self.cache.retain(|c| keep.contains(&c.0));
        }
        self.loader.want(wanted);
        self.update();
    }

    fn show(&mut self, path: PathBuf, picture: Rc<Result<Picture, String>>) {
        if let Some(shown) = &self.shown {
            if Rc::ptr_eq(&shown.picture, &picture) {
                return;
            }
            let size = |p: &Result<Picture, String>| p.as_ref().ok().map(|p| p.size);
            // the same file saved again stays zoomed in where it was
            if shown.path != path || size(&shown.picture) != size(&picture) {
                (self.view, self.turned, self.dragging, self.crop) = (FIT, 0, false, None);
                self.notice.take_if(|n| matches!(n, Notice::Turned));
            }
        }
        self.details.take_if(|_| self.shown.as_ref().is_some_and(|s| s.path != path));
        self.frame = None;
        self.player = matches!(&*picture, Ok(p) if p.animated).then(|| self.loader.play(path.clone()));
        if self.player.is_some() {
            unsafe { SetTimer(Some(self.hwnd), TIMER_FRAME, 10, None) };
        }
        self.shown = Some(Shown { path, picture });
    }

    fn receive(&mut self, message: Message) {
        match message {
            Message::Loaded { path, result } => {
                self.loader.collected(&path);
                self.cache.retain(|c| c.0 != path);
                self.cache.push((path, Rc::new(result)));
                self.refresh();
            }
            Message::Listing { folder, mut files } => {
                let Some(current) = self.current().map(Path::to_path_buf) else {
                    return;
                };
                if current.parent() != Some(&folder) {
                    return; // another folder was opened meanwhile
                }
                // files saved again since the last listing, and those that could not be read, get another try
                let old = std::mem::take(&mut self.files);
                self.cache.retain(|(path, picture)| {
                    let modified = |list: &[Entry]| list.iter().find(|e| e.path == *path).and_then(|e| e.modified);
                    let (before, now) = (modified(&old), modified(&files));
                    picture.is_ok() && (before.is_none() || before == now)
                });
                let same = |e: &Entry| e.path.as_os_str().eq_ignore_ascii_case(current.as_os_str());
                match files.iter().position(same) {
                    Some(i) => self.index = i,
                    // a file without a known extension was opened on purpose; anything else is gone
                    None if current.exists() => {
                        files.insert(0, Entry { path: current, modified: None });
                        self.index = 0;
                    }
                    None => self.index = self.index.min(files.len().saturating_sub(1)),
                }
                self.files = files;
                self.refresh();
            }
            Message::Update(state) => {
                let busy = matches!(self.update, State::Downloading(..) | State::Installing);
                if busy && matches!(state, State::Available(_) | State::Current) {
                    return; // the daily check, late
                }
                if let (State::Available(version), State::Unknown, false) =
                    (&state, &self.update, self.settings.is_some())
                {
                    self.notify(Notice::Update(version.clone()));
                }
                self.update = state;
                self.update();
            }
            Message::Open(path) => self.open(&path),
            Message::Details { path, rows } => {
                if self.current() == Some(&path) {
                    self.details = Some(rows);
                    self.update();
                }
            }
            Message::Saved { original, result } => {
                self.saving = false;
                match result {
                    Ok(path) => {
                        if self.current() == Some(&original) {
                            self.open(&path);
                        }
                        let name = path.file_name().unwrap_or_default().to_string_lossy();
                        self.notify(Notice::Text(format!("Saved as {name}")));
                    }
                    Err(e) => self.notify(Notice::Text(format!("Not saved. {e}"))),
                }
            }
            Message::Copied { path, result } => {
                let picture = result.as_ref().ok().map(|d| (d, self.turn(d.turn)));
                let _ = shell::copy(self.hwnd, &path, picture);
            }
        }
    }

    fn turn(&self, own: decode::Turn) -> decode::Turn {
        own.then(self.turned)
    }

    fn picture(&self) -> Option<&Picture> {
        self.shown.as_ref()?.picture.as_ref().as_ref().ok()
    }

    /// The picture's size as seen (turned), at 100%.
    fn size(&self) -> (f32, f32) {
        let Some(p) = self.picture() else {
            return (1.0, 1.0);
        };
        if self.turn(p.turn).quarters % 2 == 1 { (p.size.1, p.size.0) } else { p.size }
    }

    fn fit_scale(&self) -> f32 {
        let (w, h) = self.size();
        // while cropping, room to grab the edges, and for the line at the bottom
        let (side, above) = if self.crop.is_some() { (24.0, 76.0) } else { (0.0, 0.0) };
        let room = |length: f32, margin: f32| (length - 2.0 * margin * self.canvas.dpi).max(1.0);
        (room(self.canvas.width, side) / w).min(room(self.canvas.height, above) / h).min(1.0)
    }

    fn scale(&self) -> f32 {
        if self.view.fit { self.fit_scale() } else { self.view.scale }
    }

    /// Where the picture's top-left corner is, and its scale. Whole pixels, so 100% is exactly the picture's own.
    fn origin(&self) -> (f32, f32, f32) {
        let ((w, h), scale) = (self.size(), self.scale());
        let left = ((self.canvas.width - w * scale) / 2.0 + self.view.x).round();
        let top = ((self.canvas.height - h * scale) / 2.0 + self.view.y).round();
        (left, top, scale)
    }

    fn notify(&mut self, notice: Notice) {
        self.notice = Some(notice);
        unsafe { SetTimer(Some(self.hwnd), TIMER_NOTICE, 8000, None) };
        self.update();
    }

    /// Can this picture be saved turned or cropped? Says why not.
    fn editable(&mut self) -> bool {
        let shown = self.shown.as_ref().is_some_and(|s| Some(s.path.as_path()) == self.current());
        let animated = match self.picture() {
            Some(p) if shown => p.animated,
            _ => return false,
        };
        if animated {
            self.notify(Notice::Text("Animations can’t be turned or cropped.".into()));
        }
        !animated && !self.saving
    }

    fn start_crop(&mut self) {
        if self.editable() {
            let (w, h) = self.size();
            (self.view, self.arrow, self.notice, self.keys) = (FIT, None, None, false);
            self.crop = Some(Crop { area: [0.0, 0.0, w, h], drag: None });
            self.update();
        }
    }

    /// Saves the selection, or the turned picture, as a new file.
    fn save(&mut self) {
        let area = self.crop.as_ref().map(|c| c.area).filter(|a| *a != [0.0, 0.0, self.size().0, self.size().1]);
        if area.is_none() && self.turned == 0 {
            self.crop = None;
            return self.notify(Notice::Text("Nothing to save: turn (R) or crop (C) first.".into()));
        }
        let Some(path) = self.current().map(Path::to_path_buf) else {
            return;
        };
        if !self.editable() {
            return;
        }
        (self.crop, self.saving) = (None, true);
        self.notify(Notice::Text("Saving…".into()));
        let (post, turned) = (self.loader.poster(), self.turned);
        std::thread::spawn(move || {
            let result = std::panic::catch_unwind(|| edit::save_copy(&path, turned, area));
            let result = result.unwrap_or_else(|_| Err("The picture could not be read.".into()));
            post(Message::Saved { original: path, result });
        });
    }

    /// The mouse in the picture's own coordinates.
    fn in_picture(&self, x: f32, y: f32) -> (f32, f32) {
        let (left, top, scale) = self.origin();
        ((x - left) / scale, (y - top) / scale)
    }

    fn grip(&self, x: f32, y: f32) -> Option<Grip> {
        let (px, py) = self.in_picture(x, y);
        edit::grip_at(self.crop.as_ref()?.area, px, py, 9.0 * self.canvas.dpi / self.scale())
    }

    fn crop_pressed(&mut self, x: f32, y: f32) {
        let (at, grip, size) = (self.in_picture(x, y), self.grip(x, y), self.size());
        let Some(crop) = &mut self.crop else { return };
        let full = crop.area == [0.0, 0.0, size.0, size.1];
        crop.drag = Some(match grip {
            // inside the untouched full selection there is nothing to move: draw a new one
            Some(grip) if !(full && grip == Grip { x: 0, y: 0 }) => (grip, at, crop.area),
            _ => {
                let (x, y) = (at.0.clamp(0.0, size.0), at.1.clamp(0.0, size.1));
                (Grip { x: 1, y: 1 }, at, [x, y, x, y])
            }
        });
        unsafe { SetCapture(self.hwnd) };
    }

    fn crop_dragged(&mut self, x: f32, y: f32) {
        let (at, size) = (self.in_picture(x, y), self.size());
        if let Some(Crop { area, drag: Some((grip, from, before)) }) = &mut self.crop {
            *area = edit::drag(*before, *grip, at.0 - from.0, at.1 - from.1, size);
            let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
        }
    }

    fn crop_released(&mut self) {
        let ((w, h), least) = (self.size(), 4.0 / self.scale());
        if let Some(crop) = &mut self.crop {
            crop.drag = None;
            // a click, not a drag
            if crop.area[2] - crop.area[0] < least.max(1.0) || crop.area[3] - crop.area[1] < least.max(1.0) {
                crop.area = [0.0, 0.0, w, h];
            }
        }
        self.update();
    }

    /// Zooms so that the point `at` of the picture stays where it is.
    fn zoom(&mut self, scale: f32, at: (f32, f32)) {
        let (old, fit) = (self.scale(), self.fit_scale());
        let scale = scale.min(MAX_ZOOM);
        if scale <= fit * 1.001 {
            self.view = FIT;
        } else {
            let (cx, cy) = (at.0 - self.canvas.width / 2.0, at.1 - self.canvas.height / 2.0);
            let k = scale / old;
            self.view = View { fit: false, scale, x: cx - (cx - self.view.x) * k, y: cy - (cy - self.view.y) * k };
            self.clamp();
        }
        self.update();
    }

    /// Keeps the picture from being dragged out of the window; centres what is smaller than it.
    fn clamp(&mut self) {
        let (w, h) = self.size();
        let limit = |side: f32, window: f32| ((side * self.view.scale - window) / 2.0).max(0.0);
        let (lx, ly) = (limit(w, self.canvas.width), limit(h, self.canvas.height));
        self.view.x = self.view.x.clamp(-lx, lx);
        self.view.y = self.view.y.clamp(-ly, ly);
    }

    fn centre(&self) -> (f32, f32) {
        (self.canvas.width / 2.0, self.canvas.height / 2.0)
    }

    /// Redraws and writes the title.
    fn update(&self) {
        let mut title = String::new();
        if let Some(path) = self.current() {
            title += &path.file_name().unwrap_or_default().to_string_lossy();
            if self.picture().is_some() && self.shown.as_ref().is_some_and(|s| s.path == path) {
                let ((w, h), percent) = (self.size(), self.scale() * 100.0);
                title += &format!("  ·  {w:.0} × {h:.0}  ·  {percent:.0}%");
            }
            title += &format!("  ·  {} / {}  –  ", self.index + 1, self.files.len());
        }
        title += NAME;
        unsafe {
            let _ = SetWindowTextW(self.hwnd, &HSTRING::from(title));
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn apply_preferences(&mut self) {
        self.canvas.background = if self.preferences.black { 0 } else { gpu::BACKGROUND };
        self.loader.device.wait().set_window(self.hwnd, self.preferences.hdr);
    }

    fn paint(&mut self) {
        let texture = self.frame.as_ref().or(self.picture().map(|p| &p.texture));
        let white = texture.is_some_and(|t| t.wide).then(|| self.loader.device.wait().screen().white);
        let drawn = self.canvas.compose_hdr(white).and_then(|_| self.draw());
        if let Ok(spots) = drawn {
            self.spots = spots;
        } else if let Err(e) = drawn {
            // The graphics driver was updated or crashed: everything on the card is gone, so start over.
            let restart = self.started.elapsed() > Duration::from_secs(5);
            if let (true, Ok(exe)) = (restart, std::env::current_exe()) {
                let _ = std::process::Command::new(exe).args(self.current()).spawn();
            } else {
                fail(&e);
            }
            std::process::exit(1);
        }
        if self.report_time && self.shown.is_some() {
            self.print_time();
            std::process::exit(0);
        }
        if self.browse.is_some() && self.shown.as_ref().map(|s| s.path.as_path()) == self.current() {
            self.browse_on();
        }
    }

    fn draw(&self) -> windows::core::Result<Vec<Spot>> {
        let canvas = &self.canvas;
        canvas.begin();
        match self.shown.as_ref().map(|s| (&s.path, &*s.picture)) {
            Some((_, Ok(p))) => {
                let (left, top, scale) = self.origin();
                let place =
                    Placement { width: p.size.0 * scale, height: p.size.1 * scale, turn: self.turn(p.turn), left, top };
                canvas.picture(self.frame.as_ref().unwrap_or(&p.texture), &place)?;
            }
            Some((path, Err(e))) => {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                canvas.message(&format!("Can’t show {name}"), e)?;
            }
            None if self.files.is_empty() => {
                canvas.message("Drop a picture here", "or press Ctrl+O to open one. F1 shows all keys.")?;
            }
            None => {}
        }
        if let Some((side, hot)) = self.arrow {
            canvas.arrow(side, hot);
        }
        if self.keys {
            canvas.list(KEYS, 180.0)?;
        } else if let Some(rows) = &self.details {
            canvas.list(&rows.iter().map(|r| (r.0, r.1.as_str())).collect::<Vec<_>>(), 96.0)?;
        }
        let mut spots = Vec::new();
        if let Some(tab) = self.settings {
            let page = Page {
                tab,
                hot: self.hot,
                preferences: self.preferences,
                screen: self.loader.device.wait().screen(),
                not_default: &self.not_default,
                update: &self.update,
                icon: self.icon.as_ref(),
            };
            spots = settings::draw(canvas, &page)?;
        } else if let Some(crop) = &self.crop {
            let (left, top, scale) = self.origin();
            let [l, t, r, b] = crop.area;
            canvas.selection([left + l * scale, top + t * scale, left + r * scale, top + b * scale]);
            let (w, h) = (r.round() - l.round(), b.round() - t.round());
            canvas.notice(&format!("{w:.0} × {h:.0}  ·  Enter saves a copy, Esc cancels"))?;
        } else if let Some(notice) = &self.notice {
            match notice {
                Notice::Update(version) => canvas.notice(&format!("Version {version} is available"))?,
                Notice::Turned => canvas.notice("Ctrl+S saves a turned copy")?,
                Notice::Text(text) => canvas.notice(text)?,
            }
        }
        canvas.end()?;
        Ok(spots)
    }

    /// The next picture, until all were shown; then how long each took to appear.
    fn browse_on(&mut self) {
        let Some(browse) = &mut self.browse else {
            return;
        };
        browse.times.push(browse.asked.elapsed().as_secs_f64() * 1000.0);
        if browse.times.len() > self.files.len() {
            let mut times = browse.times[1..].to_vec();
            let total: f64 = times.iter().sum();
            times.sort_by(f64::total_cmp);
            let (count, middle, worst) = (times.len(), times[times.len() / 2], times[times.len() - 1]);
            let speed = count as f64 / total * 1000.0;
            let _ = writeln!(
                std::io::stdout(),
                "{count} pictures, {speed:.0} per second, each on screen after {middle:.0} ms (middle), {worst:.0} ms (worst)"
            );
            std::process::exit(0);
        }
        browse.asked = Instant::now();
        self.step(1);
    }

    /// `--time`: how long the first picture took, for measuring.
    fn print_time(&self) {
        let mut times = [FILETIME::default(); 4];
        let [created, exited, kernel, user] = &mut times;
        let _ = unsafe { GetProcessTimes(GetCurrentProcess(), created, exited, kernel, user) };
        let ticks = (created.dwHighDateTime as u64) << 32 | created.dwLowDateTime as u64;
        let created = SystemTime::UNIX_EPOCH + Duration::from_nanos((ticks - 116_444_736_000_000_000) * 100);
        let total = created.elapsed().unwrap_or_default().as_secs_f64() * 1000.0;
        // nobody may be listening
        let _ = match &*self.shown.as_ref().unwrap().picture {
            Ok(p) => writeln!(
                std::io::stdout(),
                "on screen {total:.0} ms after launch, decoded in {:.0} ms",
                p.decode_time.as_secs_f64() * 1000.0
            ),
            Err(e) => writeln!(std::io::stdout(), "error: {e}"),
        };
    }

    fn next_frame(&mut self) {
        let Some(player) = &mut self.player else {
            let _ = unsafe { KillTimer(Some(self.hwnd), TIMER_FRAME) };
            return;
        };
        let (frame, wait) = player.poll();
        if frame.is_some() {
            self.frame = frame;
            let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
        }
        unsafe { SetTimer(Some(self.hwnd), TIMER_FRAME, wait.as_millis() as u32, None) };
    }

    fn mouse_moved(&mut self, x: f32, y: f32) {
        let (dx, dy) = (x - self.mouse.0, y - self.mouse.1);
        if self.mouse_inside && (dx, dy) == (0.0, 0.0) {
            return; // Windows also sends this when nothing moved
        }
        self.mouse = (x, y);
        if !self.mouse_inside {
            self.mouse_inside = true;
            let mut track = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: self.hwnd,
                dwHoverTime: 0,
            };
            let _ = unsafe { TrackMouseEvent(&mut track) };
        }
        if self.fullscreen.is_some() {
            self.cursor_hidden = false;
            unsafe { SetTimer(Some(self.hwnd), TIMER_CURSOR, 2000, None) };
        }
        if self.dragging {
            self.view.x += dx;
            self.view.y += dy;
            self.clamp();
            let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
            return;
        }
        if self.crop.is_some() {
            return self.crop_dragged(x, y);
        }
        if self.settings.is_some() {
            let hot = settings::hit(&self.spots, x, y);
            if self.hot != hot {
                self.hot = hot;
                let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
            }
            return;
        }
        self.set_arrow(self.arrow_near(x, y));
    }

    fn arrow_near(&self, x: f32, y: f32) -> Option<(i32, bool)> {
        if self.files.len() < 2 {
            return None;
        }
        [-1, 1].into_iter().find_map(|side| {
            let (cx, cy, r) = self.canvas.arrow_at(side);
            let near = (x - cx).abs() < 3.0 * r;
            near.then(|| (side, (x - cx).hypot(y - cy) <= r))
        })
    }

    fn set_arrow(&mut self, arrow: Option<(i32, bool)>) {
        if self.arrow != arrow {
            self.arrow = arrow;
            let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
        }
    }

    fn show_settings(&mut self, tab: Option<Tab>) {
        (self.settings, self.hot, self.keys, self.notice) = (tab, None, false, None);
        (self.arrow, self.crop, self.details) = (None, None, None);
        if tab.is_some() {
            self.not_default = shell::not_default();
            // the ticks follow what is chosen in Windows' window next to this one
            unsafe { SetTimer(Some(self.hwnd), TIMER_DEFAULTS, 1000, None) };
            if self.icon.is_none() {
                let icon = decode::decode(include_bytes!("../assets/icon.png"), "png", &|| Screen::SDR).ok();
                self.icon = icon.and_then(|i| self.loader.device.wait().upload(&i.pixels).ok());
            }
        }
        self.update();
    }

    /// Something about the screen or the HDR setting changed: HDR pictures are made again for it.
    fn screen_changed(&mut self) {
        self.cache.retain(|c| !matches!(&*c.1, Ok(p) if p.hdr));
        self.refresh();
    }

    fn check_screen(&mut self) {
        let hdr = |c: &(PathBuf, Rc<Result<Picture, String>>)| matches!(&*c.1, Ok(p) if p.hdr);
        // asking Windows takes a few milliseconds: only when somebody cares
        if (self.settings.is_some() || self.cache.iter().any(hdr)) && self.loader.device.wait().screen_changed() {
            self.screen_changed();
        }
    }

    fn show_details(&mut self) {
        if self.details.take().is_some() {
            return self.update();
        }
        let Some(path) = self.current().map(Path::to_path_buf) else {
            return;
        };
        let known = self.picture().filter(|_| self.shown.as_ref().is_some_and(|s| s.path == path));
        let (size, hdr) = (known.map(|_| self.size()), known.is_some_and(|p| p.hdr));
        self.keys = false;
        let post = self.loader.poster();
        std::thread::spawn(move || {
            let rows = edit::details(&path, size, hdr);
            post(Message::Details { path, rows });
        });
    }

    fn check_for_updates(&mut self) {
        self.update = State::Checking;
        let post = self.loader.poster();
        std::thread::spawn(move || post(Message::Update(update::check())));
    }

    fn download_update(&mut self, version: String) {
        self.update = State::Downloading(version.clone(), 0);
        let post = self.loader.poster();
        std::thread::spawn(move || {
            let mut shown = 0;
            let result = update::download(&version, |percent| {
                if percent != shown {
                    shown = percent;
                    post(Message::Update(State::Downloading(version.clone(), percent)));
                }
            });
            post(Message::Update(result.map_or_else(State::Failed, State::Ready)));
        });
    }

    fn removed(&mut self, path: &Path) {
        if let Some(i) = self.files.iter().position(|e| e.path == path) {
            self.files.remove(i);
            self.cache.retain(|c| c.0 != path);
            if self.index > i || self.index >= self.files.len() {
                self.index = self.index.saturating_sub(1);
            }
            self.refresh();
        }
    }
}

/// Does what a button of the settings page says.
fn press(hwnd: HWND, action: Action) {
    let change = |f: &dyn Fn(&mut Preferences)| {
        with(|a| {
            f(&mut a.preferences);
            a.preferences.save();
            a.apply_preferences();
        });
    };
    match action {
        Action::Tab(tab) => {
            with(|a| a.settings = Some(tab));
        }
        Action::Close => {
            with(|a| a.show_settings(None));
        }
        Action::Hdr => {
            change(&|p| p.hdr = !p.hdr);
            with(|a| a.screen_changed());
        }
        Action::WheelZooms(zooms) => change(&|p| p.wheel_zooms = zooms),
        Action::FullScreen => change(&|p| p.full_screen = !p.full_screen),
        Action::Black(black) => change(&|p| p.black = black),
        Action::AutoUpdate => change(&|p| p.auto_update = !p.auto_update),
        Action::MakeDefault => shell::windows_page(),
        Action::Notes => shell::open_page(&update::page(update::VERSION)),
        Action::Author => shell::open_page("https://github.com/Akulav"),
        Action::Project => shell::open_page("https://github.com/Akulav/fast-photo-viewer"),
        Action::Update => match with(|a| a.update.clone()) {
            Some(State::Available(version)) if update::installed_in().is_none() => {
                shell::open_page(&update::page(&version))
            }
            Some(State::Available(version)) => {
                with(|a| a.download_update(version));
            }
            Some(State::Unknown | State::Current | State::Failed(_)) => {
                with(|a| a.check_for_updates());
            }
            _ => {}
        },
    }
    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
}

/// Runs a downloaded update and closes; the setup starts the new version.
fn finish_update(hwnd: HWND) {
    let ready = with(|a| {
        let State::Ready(setup) = &a.update else {
            return None;
        };
        let setup = setup.clone();
        a.update = State::Installing;
        Some((setup, a.current().map(Path::to_path_buf)))
    });
    let Some((setup, open)) = ready.flatten() else {
        return;
    };
    match update::install(&setup, open.as_deref()) {
        Ok(()) => {
            let _ = unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        }
        Err(e) => {
            with(|a| {
                a.update = State::Failed(e);
                a.update();
            });
        }
    }
}

/// Keys while cropping: finish, cancel or turn.
fn crop_key(hwnd: HWND, pressed: VIRTUAL_KEY) {
    match (pressed, key(pressed)) {
        (VK_RETURN, _) | (_, Some(Command::Save)) => {
            with(|a| a.save());
        }
        (VK_ESCAPE, _) | (_, Some(Command::Crop)) => {
            with(|a| {
                a.crop = None;
                a.update();
            });
        }
        (_, Some(command @ (Command::TurnRight | Command::TurnLeft | Command::FullScreen))) => run(hwnd, command),
        _ => {}
    }
}

/// Keys while the settings are open. Everything else waits until they are closed.
fn settings_key(hwnd: HWND, key: VIRTUAL_KEY) {
    match key {
        VK_ESCAPE | VK_S => press(hwnd, Action::Close),
        VK_UP | VK_DOWN => {
            with(|a| {
                a.settings = a.settings.map(|t| t.step(if key == VK_UP { -1 } else { 1 }));
                a.hot = None;
                a.update();
            });
        }
        VK_TAB => {
            let back = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
            with(|a| {
                let count = a.spots.len().max(1);
                let at = a.spots.iter().position(|s| Some(s.1) == a.hot);
                let next = at.map_or(0, |i| (i + if back { count - 1 } else { 1 }) % count);
                a.hot = a.spots.get(next).map(|s| s.1);
                a.update();
            });
        }
        VK_RETURN | VK_SPACE => {
            if let Some(action) = with(|a| a.hot).flatten() {
                press(hwnd, action);
            }
        }
        _ => {}
    }
}

fn run(hwnd: HWND, command: Command) {
    let current = || with(|a| a.current().map(Path::to_path_buf)).flatten();
    match command {
        Command::Open => {
            let Some(post) = with(|a| a.loader.poster()) else { return };
            let owner = hwnd.0 as isize;
            // on a thread of its own, where text input works
            std::thread::spawn(move || {
                if let Some(path) = shell::open_dialog(HWND(owner as _)) {
                    post(Message::Open(path));
                }
            });
        }
        Command::ShowInFolder => {
            if let Some(path) = current() {
                shell::show_in_folder(&path);
            }
        }
        Command::Delete => {
            if let Some(path) = current()
                && shell::recycle(hwnd, &path)
            {
                with(|a| a.removed(&path));
            }
        }
        Command::Settings => {
            with(|a| a.show_settings(Some(Tab::Viewing)));
        }
        Command::FullScreen => toggle_fullscreen(hwnd),
        Command::Escape => {
            if with(|a| std::mem::take(&mut a.keys) | a.details.take().is_some()) == Some(true) {
                with(|a| a.update());
            } else if with(|a| a.fullscreen.is_some() && !a.preferences.full_screen) == Some(true) {
                toggle_fullscreen(hwnd);
            } else {
                let _ = unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) };
            }
        }
        _ => {
            with(|a| match command {
                Command::Next => a.step(1),
                Command::Previous => a.step(-1),
                Command::First => a.go(0, 1),
                Command::Last => a.go(-1, -1),
                Command::ZoomIn => a.zoom(a.scale() * 1.25, a.centre()),
                Command::ZoomOut => a.zoom(a.scale() / 1.25, a.centre()),
                Command::Fit => a.zoom(0.0, a.centre()),
                Command::Actual => a.zoom(1.0, a.centre()),
                Command::TurnRight | Command::TurnLeft => {
                    a.turned = (a.turned + if command == Command::TurnRight { 1 } else { 3 }) % 4;
                    a.view = FIT;
                    if a.crop.is_some() {
                        a.start_crop();
                    } else if a.turned != 0 && a.picture().is_some_and(|p| !p.animated) {
                        a.notify(Notice::Turned);
                    } else {
                        a.notice = None;
                        a.update();
                    }
                }
                Command::Crop => a.start_crop(),
                Command::Save => a.save(),
                Command::Copy => {
                    if let Some(path) = a.current() {
                        a.loader.copy(path.into());
                    }
                }
                Command::Details => a.show_details(),
                Command::Keys => {
                    a.details = None;
                    a.keys = !a.keys;
                    a.update();
                }
                _ => {}
            });
        }
    }
}

fn key(key: VIRTUAL_KEY) -> Option<Command> {
    let down = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) } < 0;
    let (ctrl, shift) = (down(VK_CONTROL), down(VK_SHIFT));
    Some(match key {
        VK_C if ctrl => Command::Copy,
        VK_O if ctrl => Command::Open,
        VK_S if ctrl => Command::Save,
        VK_RIGHT | VK_DOWN | VK_NEXT | VK_SPACE => Command::Next,
        VK_LEFT | VK_UP | VK_PRIOR | VK_BACK => Command::Previous,
        VK_HOME => Command::First,
        VK_END => Command::Last,
        VK_OEM_PLUS | VK_ADD => Command::ZoomIn,
        VK_OEM_MINUS | VK_SUBTRACT => Command::ZoomOut,
        VK_0 | VK_NUMPAD0 => Command::Fit,
        VK_1 | VK_NUMPAD1 => Command::Actual,
        VK_DELETE => Command::Delete,
        VK_F1 => Command::Keys,
        VK_F11 | VK_RETURN => Command::FullScreen,
        VK_ESCAPE => Command::Escape,
        _ if ctrl => return None,
        VK_R if shift => Command::TurnLeft,
        VK_R => Command::TurnRight,
        VK_F => Command::FullScreen,
        VK_E => Command::ShowInFolder,
        VK_I => Command::Details,
        VK_S => Command::Settings,
        VK_C => Command::Crop,
        _ => return None,
    })
}

fn toggle_fullscreen(hwnd: HWND) {
    let Some(before) = with(|a| a.fullscreen.take()) else {
        return;
    };
    unsafe {
        if let Some(place) = before {
            SetWindowLongPtrW(hwnd, GWL_STYLE, (WS_OVERLAPPEDWINDOW | WS_VISIBLE).0 as isize);
            let _ = SetWindowPlacement(hwnd, &place);
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED;
            let _ = SetWindowPos(hwnd, None, 0, 0, 0, 0, flags);
            with(|a| a.cursor_hidden = false);
            let _ = KillTimer(Some(hwnd), TIMER_CURSOR);
        } else {
            let mut place = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
            let mut monitor = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetWindowPlacement(hwnd, &mut place);
            let _ = GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut monitor);
            with(|a| a.fullscreen = Some(place));
            SetWindowLongPtrW(hwnd, GWL_STYLE, (WS_POPUP | WS_VISIBLE).0 as isize);
            let r = monitor.rcMonitor;
            let flags = SWP_NOOWNERZORDER | SWP_FRAMECHANGED;
            let _ = SetWindowPos(hwnd, Some(HWND_TOP), r.left, r.top, r.right - r.left, r.bottom - r.top, flags);
            SetTimer(Some(hwnd), TIMER_CURSOR, 2000, None);
        }
    }
}

fn menu(hwnd: HWND, mut at: POINT) {
    unsafe {
        if at.x == -1 && at.y == -1 {
            at = POINT { x: 24, y: 24 }; // opened with the keyboard
            let _ = ClientToScreen(hwnd, &mut at);
        }
        let Ok(menu) = CreatePopupMenu() else { return };
        for item in MENU {
            let _ = match item {
                Some((command, label)) => AppendMenuW(menu, MF_STRING, *command as usize, *label),
                None => AppendMenuW(menu, MF_SEPARATOR, 0, None),
            };
        }
        let about = HSTRING::from(concat!("Version ", env!("CARGO_PKG_VERSION"), ", made with ♥ by Akulav"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, &about);
        let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, at.x, at.y, None, hwnd, None).0 as usize;
        let _ = DestroyMenu(menu);
        if let Some((command, _)) = MENU.iter().flatten().find(|(c, _)| *c as usize == chosen) {
            run(hwnd, *command);
        }
    }
}

extern "system" fn window_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let (lx, ly) = (lparam.0 as i16 as i32, (lparam.0 >> 16) as i16 as i32);
    let high = (wparam.0 >> 16) as i16;
    match message {
        WM_WAKE => {
            with(|a| {
                while let Ok(message) = a.messages.try_recv() {
                    a.receive(message);
                }
            });
            finish_update(hwnd);
        }
        WM_PAINT => {
            // validate first: anything that changes while drawing asks for another WM_PAINT
            let _ = unsafe { ValidateRect(Some(hwnd), None) };
            with(|a| a.paint());
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_GETMINMAXINFO => {
            // room for the settings
            let scale = unsafe { GetDpiForWindow(hwnd) } as i32;
            let info = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
            info.ptMinTrackSize = POINT { x: 720 * scale / 96, y: 500 * scale / 96 };
        }
        WM_SIZE if wparam.0 != SIZE_MINIMIZED as usize => {
            with(|a| {
                let (width, height) = (lparam.0 as u32 & 0xffff, lparam.0 as u32 >> 16);
                if let Err(e) = a.canvas.resize(width, height) {
                    fail(&e);
                    std::process::exit(1);
                }
                a.clamp();
                a.set_arrow(None);
                a.update();
                a.paint(); // now, so the picture follows the window's edge
            });
        }
        WM_DPICHANGED => {
            with(|a| a.canvas.set_dpi((wparam.0 & 0xffff) as f32 / 96.0));
            let r = unsafe { *(lparam.0 as *const RECT) };
            let flags = SWP_NOZORDER | SWP_NOACTIVATE;
            let _ = unsafe { SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, flags) };
        }
        WM_ACTIVATE if wparam.0 & 0xffff != 0 => {
            // new, changed and deleted files show up when coming back to the window
            with(|a| {
                if a.started.elapsed() > Duration::from_secs(1)
                    && let Some(folder) = a.current().and_then(Path::parent)
                {
                    a.loader.list(folder.into());
                }
                a.check_screen();
                if a.settings.is_some() {
                    a.not_default = shell::not_default(); // maybe back from Windows' page
                    a.update();
                }
            });
            return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
        }
        // another screen, or HDR was switched
        WM_DISPLAYCHANGE | WM_EXITSIZEMOVE => {
            with(|a| a.check_screen());
        }
        WM_KEYDOWN => {
            let pressed = VIRTUAL_KEY(wparam.0 as u16);
            if with(|a| a.settings.is_some()) == Some(true) {
                settings_key(hwnd, pressed);
            } else if with(|a| a.crop.is_some()) == Some(true) {
                crop_key(hwnd, pressed);
            } else if let Some(command) = key(pressed) {
                run(hwnd, command);
            }
        }
        WM_MOUSEWHEEL => {
            let mut at = POINT { x: lx, y: ly };
            let _ = unsafe { ScreenToClient(hwnd, &mut at) };
            let ctrl = wparam.0 & 8 != 0;
            with(|a| {
                if a.crop.is_some() || a.settings.is_some() {
                } else if a.preferences.wheel_zooms != ctrl {
                    a.zoom(a.scale() * 1.25f32.powf(high as f32 / 120.0), (at.x as f32, at.y as f32));
                } else {
                    a.wheel += high as i32;
                    let steps = a.wheel / 120;
                    if steps != 0 {
                        a.wheel -= steps * 120;
                        a.step(-steps as isize);
                    }
                }
            });
        }
        WM_MOUSEMOVE => {
            with(|a| a.mouse_moved(lx as f32, ly as f32));
        }
        WM_MOUSELEAVE => {
            with(|a| {
                a.mouse_inside = false;
                a.set_arrow(None);
            });
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK if with(|a| a.settings.is_some()) == Some(true) => {
            if let Some(action) = with(|a| settings::hit(&a.spots, lx as f32, ly as f32)).flatten() {
                press(hwnd, action);
            }
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK if with(|a| a.crop.is_some()) == Some(true) => {
            with(|a| {
                let (x, y) = (lx as f32, ly as f32);
                // the line at the bottom is also a button; a double click saves too
                if a.canvas.in_notice(x, y) || message == WM_LBUTTONDBLCLK {
                    a.save();
                } else {
                    a.crop_pressed(x, y);
                }
            });
        }
        WM_LBUTTONDOWN if with(|a| a.notice.is_some() && a.canvas.in_notice(lx as f32, ly as f32)) == Some(true) => {
            match with(|a| a.notice.take()).flatten() {
                Some(Notice::Update(_)) => {
                    with(|a| a.show_settings(Some(Tab::Updates)));
                }
                Some(Notice::Turned) => run(hwnd, Command::Save),
                _ => {
                    with(|a| a.update());
                }
            }
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            with(|a| {
                let at = (lx as f32, ly as f32);
                a.mouse = at;
                if let Some((side, true)) = a.arrow_near(at.0, at.1) {
                    a.step(side as isize);
                } else if message == WM_LBUTTONDBLCLK {
                    let scale = if a.view.fit { 1.0 } else { 0.0 };
                    a.zoom(scale, at);
                } else if !a.view.fit {
                    a.dragging = true;
                    unsafe { SetCapture(hwnd) };
                }
            });
        }
        WM_LBUTTONUP | WM_CAPTURECHANGED
            if with(|a| a.crop.as_ref().is_some_and(|c| c.drag.is_some())) == Some(true) =>
        {
            with(|a| a.crop_released());
            let _ = unsafe { ReleaseCapture() };
        }
        WM_LBUTTONUP | WM_CAPTURECHANGED => {
            if with(|a| std::mem::take(&mut a.dragging)) == Some(true) && message == WM_LBUTTONUP {
                let _ = unsafe { ReleaseCapture() };
            }
        }
        WM_XBUTTONDOWN => {
            run(hwnd, if high as u16 == XBUTTON1 { Command::Previous } else { Command::Next });
            return LRESULT(1);
        }
        WM_CONTEXTMENU => menu(hwnd, POINT { x: lx, y: ly }),
        WM_DROPFILES => {
            let drop = HDROP(wparam.0 as _);
            let mut name = vec![0u16; 32768];
            let length = unsafe { DragQueryFileW(drop, 0, Some(&mut name)) } as usize;
            unsafe { DragFinish(drop) };
            let path = PathBuf::from(HSTRING::from_wide(&name[..length]).to_os_string());
            with(|a| a.open(&path));
            let _ = unsafe { SetForegroundWindow(hwnd) };
        }
        WM_TIMER if wparam.0 == TIMER_FRAME => {
            with(|a| a.next_frame());
        }
        WM_TIMER if wparam.0 == TIMER_DEFAULTS => {
            with(|a| match a.settings {
                None => {
                    let _ = unsafe { KillTimer(Some(hwnd), TIMER_DEFAULTS) };
                }
                Some(Tab::Default) => {
                    let now = shell::not_default();
                    if a.not_default != now {
                        a.not_default = now;
                        a.update();
                    }
                }
                _ => {}
            });
        }
        WM_TIMER if wparam.0 == TIMER_NOTICE => {
            let _ = unsafe { KillTimer(Some(hwnd), TIMER_NOTICE) };
            with(|a| {
                a.notice = None;
                a.update();
            });
        }
        WM_TIMER if wparam.0 == TIMER_CURSOR => unsafe {
            let _ = KillTimer(Some(hwnd), TIMER_CURSOR);
            if with(|a| a.cursor_hidden = a.fullscreen.is_some()).is_some() && GetForegroundWindow() == hwnd {
                SetCursor(None);
            }
        },
        WM_SETCURSOR if lparam.0 as u16 as u32 == HTCLIENT && with(|a| a.crop.is_some()) == Some(true) => {
            let mut at = POINT::default();
            unsafe {
                let _ = GetCursorPos(&mut at);
                let _ = ScreenToClient(hwnd, &mut at);
            }
            let shape = match with(|a| a.grip(at.x as f32, at.y as f32)).flatten().map(|g| (g.x, g.y)) {
                Some((0, 0)) => IDC_SIZEALL,
                Some((0, _)) => IDC_SIZENS,
                Some((_, 0)) => IDC_SIZEWE,
                Some((x, y)) if x == y => IDC_SIZENWSE,
                Some(_) => IDC_SIZENESW,
                None => IDC_CROSS,
            };
            unsafe { SetCursor(LoadCursorW(None, shape).ok()) };
            return LRESULT(1);
        }
        WM_SETCURSOR if lparam.0 as u16 as u32 == HTCLIENT && with(|a| a.cursor_hidden) == Some(true) => {
            unsafe { SetCursor(None) };
            return LRESULT(1);
        }
        WM_CLOSE => {
            if with(|a| a.fullscreen.is_none()) == Some(true) {
                shell::save_placement(hwnd);
            }
            let _ = unsafe { DestroyWindow(hwnd) };
        }
        WM_DESTROY => unsafe { PostQuitMessage(0) },
        _ => return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
    LRESULT(0)
}

fn fail(e: &windows::core::Error) {
    let text = HSTRING::from(format!("{NAME} can’t draw on this PC: {}", e.message()));
    unsafe { MessageBoxW(None, &text, &HSTRING::from(NAME), MB_ICONERROR) };
}

fn create_window() -> windows::core::Result<HWND> {
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let background = COLORREF((gpu::BACKGROUND & 0xff) << 16 | gpu::BACKGROUND & 0xff00 | gpu::BACKGROUND >> 16);
        let class = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            hIcon: LoadIconW(Some(instance), PCWSTR(1 as _)).unwrap_or_default(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hbrBackground: CreateSolidBrush(background),
            lpszClassName: w!("FastPhotoViewer"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let (name, d) = (HSTRING::from(NAME), CW_USEDEFAULT);
        let style = WS_OVERLAPPEDWINDOW;
        let hwnd = CreateWindowExW(
            WS_EX_ACCEPTFILES,
            class.lpszClassName,
            &name,
            style,
            d,
            d,
            d,
            d,
            None,
            None,
            Some(instance),
            None,
        )?;
        // a dark title bar in the window's own colour (the colour: Windows 11 only)
        let dark = windows::core::BOOL::from(true);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, (&raw const dark).cast(), 4);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_CAPTION_COLOR, (&raw const background).cast(), 4);
        DragAcceptFiles(hwnd, true);
        Ok(hwnd)
    }
}

fn start() -> windows::core::Result<()> {
    let started = Instant::now();
    // this thread's windows take no text, and loading Windows' text input takes a seventh of the start
    let _ = unsafe { ImmDisableIME(0) };
    let mut args: Vec<_> = std::env::args_os().skip(1).filter(|a| !a.is_empty()).collect();
    let option = args.first().and_then(|a| a.to_str()).unwrap_or_default().to_string();
    let (report_time, browse, settings) = (option == "--time", option == "--browse", option == "--settings");
    if report_time || browse || settings {
        args.remove(0);
    }
    // The file is read and decoded while the graphics driver and the window start.
    let device = Arc::new(OnceLock::new());
    let (send, messages) = channel();
    let loader = Loader::new(send, device.clone());
    let path = args.first().map(PathBuf::from);
    if let Some(path) = &path
        && !path.is_dir()
    {
        loader.want(vec![std::path::absolute(path).unwrap_or(path.clone())]);
    }
    let graphics = std::thread::spawn(Device::new);
    let hwnd = create_window()?;
    let place = shell::load_placement();
    if let Some(mut place) = place {
        place.showCmd = SW_HIDE.0 as u32; // the size now, the window itself once there is something to see
        let _ = unsafe { SetWindowPlacement(hwnd, &place) };
    }
    let mut client = RECT::default();
    unsafe { GetClientRect(hwnd, &mut client)? };
    let dpi = unsafe { GetDpiForWindow(hwnd) } as f32 / 96.0;
    let created = graphics.join().unwrap()?;
    let canvas = Canvas::new(&created, hwnd, client.right as u32, client.bottom as u32, dpi)?;
    let preferences = Preferences::load();
    created.set_window(hwnd, preferences.hdr);
    let _ = device.set(created);

    let mut app = App {
        hwnd,
        canvas,
        loader,
        messages,
        files: Vec::new(),
        index: 0,
        direction: 1,
        cache: Vec::new(),
        shown: None,
        player: None,
        frame: None,
        view: FIT,
        turned: 0,
        mouse: (0.0, 0.0),
        mouse_inside: false,
        dragging: false,
        arrow: None,
        fullscreen: None,
        cursor_hidden: false,
        keys: false,
        settings: None,
        spots: Vec::new(),
        hot: None,
        icon: None,
        preferences,
        details: None,
        wheel: 0,
        not_default: Vec::new(),
        update: State::Unknown,
        notice: None,
        crop: None,
        saving: false,
        started,
        report_time,
        browse: browse.then(|| Browse { asked: started, times: Vec::new() }),
    };
    app.apply_preferences();
    match &path {
        Some(path) => app.open(path),
        None => app.update(),
    }
    // Most pictures are ready within a blink: open the window with the picture in it rather than empty.
    let deadline = Instant::now() + Duration::from_millis(200);
    while app.shown.is_none() && !app.files.is_empty() {
        let Ok(message) = app.messages.recv_timeout(deadline.saturating_duration_since(Instant::now())) else {
            break;
        };
        app.receive(message);
    }
    app.loader.attach(hwnd);
    if settings {
        app.show_settings(Some(Tab::Default)); // the setup's last step
    }
    if !report_time && !browse {
        let post = app.loader.poster();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(1500)); // the picture first
            match update::daily() {
                State::Failed(_) => {} // offline: tomorrow is fine
                state => post(Message::Update(state)),
            }
        });
    }
    APP.with(|slot| *slot.borrow_mut() = Some(app));

    unsafe {
        // what arrived before `attach`
        let _ = PostMessageW(Some(hwnd), WM_WAKE, WPARAM(0), LPARAM(0));
        let maximized = place.is_some_and(|p| p.showCmd == SW_SHOWMAXIMIZED.0 as u32);
        if preferences.full_screen && path.is_some() && !report_time && !browse {
            toggle_fullscreen(hwnd);
        }
        let full = with(|a| a.fullscreen.is_some()) == Some(true);
        let _ = ShowWindow(
            hwnd,
            if full {
                SW_SHOW
            } else if maximized {
                SW_SHOWMAXIMIZED
            } else {
                SW_SHOWNORMAL
            },
        );
        let _ = SetForegroundWindow(hwnd);
        let _ = UpdateWindow(hwnd);
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            DispatchMessageW(&message);
        }
    }
    // no tidying up: Windows does it faster
    std::process::exit(0);
}

fn main() {
    if let Err(e) = start() {
        fail(&e);
    }
}
