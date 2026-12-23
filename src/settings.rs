//! The settings page. `draw` paints it and returns everything that can be pressed, so there is one layout, not two.

use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::core::Result;

use crate::decode::EXTENSIONS;
use crate::gpu::{self, ACCENT, Canvas, Placement, RAISED, SURFACE, TEXT, TEXT_DIM, Texture, rect};
use crate::hdr::Screen;
use crate::shell::{EVERYDAY, Preferences};
use crate::update::{State, VERSION};

const HEART: u32 = 0xff5c7a;
const GREEN: u32 = 0x3ecf8e;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tab {
    Viewing,
    Default,
    Updates,
    About,
}

const TABS: [(Tab, &str, &str); 4] = [
    (Tab::Viewing, "\u{E7B3}", "Viewing"),
    (Tab::Default, "\u{E8FB}", "Default app"),
    (Tab::Updates, "\u{E895}", "Updates"),
    (Tab::About, "\u{EB52}", "About"),
];

impl Tab {
    /// The tab above (-1) or below (1).
    pub fn step(self, by: isize) -> Self {
        let at = TABS.iter().position(|t| t.0 == self).unwrap() as isize;
        TABS[(at + by).rem_euclid(TABS.len() as isize) as usize].0
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Tab(Tab),
    Close,
    Hdr,
    WheelZooms(bool),
    FullScreen,
    Black(bool),
    MakeDefault,
    AutoUpdate,
    Update,
    Notes,
    Author,
    Project,
}

pub struct Page<'a> {
    pub tab: Tab,
    /// Under the mouse, or reached with Tab.
    pub hot: Option<Action>,
    pub preferences: Preferences,
    pub screen: Screen,
    pub not_default: &'a [&'a str],
    pub update: &'a State,
    pub icon: Option<&'a Texture>,
}

pub type Spot = (D2D_RECT_F, Action);

pub fn hit(spots: &[Spot], x: f32, y: f32) -> Option<Action> {
    spots.iter().find(|(r, _)| (r.left..r.right).contains(&x) && (r.top..r.bottom).contains(&y)).map(|s| s.1)
}

struct Painter<'a> {
    canvas: &'a Canvas,
    page: &'a Page<'a>,
    spots: Vec<Spot>,
    /// The content's edges, and where the next row goes.
    left: f32,
    right: f32,
    y: f32,
}

pub fn draw(canvas: &Canvas, page: &Page) -> Result<Vec<Spot>> {
    let d = canvas.dpi;
    canvas.round_box(rect(0.0, 0.0, canvas.width, canvas.height), 0.0, gpu::BACKGROUND, 1.0);
    let side = 184.0 * d;
    canvas.round_box(rect(0.0, 0.0, side, canvas.height), 0.0, SURFACE, 1.0);
    let left = side + 28.0 * d;
    let right = (canvas.width - 28.0 * d).min(left + 620.0 * d);
    let mut p = Painter { canvas, page, spots: Vec::new(), left, right, y: 24.0 * d };

    canvas.text("Settings", 20.0 * d, 20.0 * d, side, 20.0, true, TEXT)?;
    for (i, (tab, symbol, name)) in TABS.into_iter().enumerate() {
        let top = (68.0 + 42.0 * i as f32) * d;
        let area = rect(10.0 * d, top, side - 10.0 * d, top + 38.0 * d);
        let (open, hot) = (page.tab == tab, page.hot == Some(Action::Tab(tab)));
        if open || hot {
            canvas.round_box(area, 9.0, RAISED, if open { 1.0 } else { 0.5 });
        }
        let ink = if open { TEXT } else { TEXT_DIM };
        canvas.symbol(
            symbol,
            rect(area.left + 4.0 * d, area.top, area.left + 36.0 * d, area.bottom),
            15.0,
            if open { ACCENT } else { ink },
        )?;
        canvas.text(name, area.left + 42.0 * d, area.top + 9.0 * d, side, 14.0, open, ink)?;
        p.spots.push((area, Action::Tab(tab)));
    }
    let foot = rect(10.0 * d, canvas.height - 46.0 * d, side - 10.0 * d, canvas.height - 12.0 * d);
    if page.hot == Some(Action::Author) {
        canvas.round_box(foot, 9.0, RAISED, 0.5);
    }
    p.signature(20.0 * d, foot.top + 8.0 * d, 13.0)?;
    p.spots.push((foot, Action::Author));

    let close = rect(canvas.width - 46.0 * d, 14.0 * d, canvas.width - 14.0 * d, 46.0 * d);
    if page.hot == Some(Action::Close) {
        canvas.round_box(close, 9.0, RAISED, 1.0);
    }
    canvas.symbol("\u{E711}", close, 13.0, TEXT_DIM)?;
    p.spots.push((close, Action::Close));

    match page.tab {
        Tab::Viewing => p.viewing()?,
        Tab::Default => p.default_app()?,
        Tab::Updates => p.updates()?,
        Tab::About => p.about()?,
    }
    Ok(p.spots)
}

impl Painter<'_> {
    fn d(&self) -> f32 {
        self.canvas.dpi
    }

    /// "Made by Akulav" and a red heart. Returns where it ends.
    fn signature(&self, x: f32, y: f32, size: f32) -> Result<()> {
        let words = "Made by Akulav";
        self.canvas.text(words, x, y, 400.0 * self.d(), size, true, TEXT)?;
        let width = self.canvas.measure(words, size, true)?;
        self.canvas.text("♥", x + width + size * 0.4 * self.d(), y, 60.0 * self.d(), size, true, HEART)?;
        Ok(())
    }

    fn title(&mut self, title: &str) -> Result<()> {
        self.canvas.text(title, self.left, 20.0 * self.d(), self.right - self.left, 20.0, true, TEXT)?;
        self.y = 62.0 * self.d();
        Ok(())
    }

    /// A card with a title and an explanation; `room` is left free on the right. Returns the card.
    fn card(&mut self, title: &str, detail: &str, room: f32) -> Result<D2D_RECT_F> {
        let d = self.d();
        let width = self.right - self.left - (32.0 + room) * d;
        let height = self.canvas.measure_height(detail, 13.0, width)? + 52.0 * d;
        let area = rect(self.left, self.y, self.right, self.y + height.round());
        self.canvas.round_box(area, 12.0, SURFACE, 1.0);
        self.canvas.text(title, self.left + 16.0 * d, self.y + 13.0 * d, width, 14.0, true, TEXT)?;
        self.canvas.text(detail, self.left + 16.0 * d, self.y + 35.0 * d, width, 13.0, false, TEXT_DIM)?;
        self.y = area.bottom + 8.0 * d;
        Ok(area)
    }

    fn ring(&self, area: D2D_RECT_F, radius: f32, action: Action) {
        if self.page.hot == Some(action) {
            let o = 3.0 * self.d();
            let ring = rect(area.left - o, area.top - o, area.right + o, area.bottom + o);
            self.canvas.outline(ring, radius + 3.0, TEXT_DIM);
        }
    }

    fn switch(&mut self, card: D2D_RECT_F, on: bool, action: Action) {
        let d = self.d();
        let y = (card.top + card.bottom) / 2.0;
        let area = rect(card.right - 60.0 * d, y - 12.0 * d, card.right - 16.0 * d, y + 12.0 * d);
        self.ring(area, 12.0, action);
        self.canvas.round_box(area, 12.0, if on { ACCENT } else { RAISED }, 1.0);
        let x = if on { area.right - 12.0 * d } else { area.left + 12.0 * d };
        self.canvas.circle(x, y, 8.0 * d, if on { TEXT } else { TEXT_DIM });
        self.spots.push((card, action)); // the whole card can be pressed
    }

    /// Two choices next to each other.
    fn choice(&mut self, card: D2D_RECT_F, names: [&str; 2], first: bool, actions: [Action; 2]) -> Result<()> {
        let d = self.d();
        let y = (card.top + card.bottom) / 2.0;
        let (each, right) = (92.0 * d, card.right - 16.0 * d);
        let whole = rect(right - each * 2.0, y - 16.0 * d, right, y + 16.0 * d);
        self.canvas.round_box(whole, 10.0, RAISED, 1.0);
        for i in 0..2 {
            let left = whole.left + each * i as f32;
            let area = rect(left, whole.top, left + each, whole.bottom);
            if (i == 0) == first {
                self.canvas.round_box(area, 10.0, ACCENT, 1.0);
            }
            self.ring(area, 10.0, actions[i]);
            self.canvas.label(names[i], area)?;
            self.spots.push((area, actions[i]));
        }
        Ok(())
    }

    fn button(&mut self, text: &str, left: f32, top: f32, accent: bool, action: Action) -> Result<f32> {
        let d = self.d();
        let area = rect(left, top, left + self.canvas.measure(text, 13.0, true)? + 36.0 * d, top + 34.0 * d);
        self.ring(area, 10.0, action);
        self.canvas.round_box(area, 10.0, if accent { ACCENT } else { RAISED }, 1.0);
        self.canvas.label(text, area)?;
        self.spots.push((area, action));
        Ok(area.right + 10.0 * d)
    }

    fn viewing(&mut self) -> Result<()> {
        self.title("Viewing")?;
        let choices = self.page.preferences;
        let screen = self.page.screen;
        let detail = match (choices.hdr, screen.is_hdr()) {
            (true, true) => format!("On. This screen gets {:.1} times brighter than white.", screen.headroom),
            (true, false) => {
                "This screen isn’t in HDR mode, so bright parts are toned down to fit. Turn HDR on in Windows’ display settings if your screen has it."
                    .into()
            }
            (false, _) => "Off. Bright parts are toned down to fit.".into(),
        };
        let card = self.card("HDR pictures", &detail, 60.0)?;
        self.switch(card, choices.hdr, Action::Hdr);
        let card = self.card("Mouse wheel", "With Ctrl it does the other one.", 200.0)?;
        self.choice(
            card,
            ["Zoom", "Next"],
            choices.wheel_zooms,
            [Action::WheelZooms(true), Action::WheelZooms(false)],
        )?;
        let card = self.card("Start in full screen", "Esc closes the app then.", 60.0)?;
        self.switch(card, choices.full_screen, Action::FullScreen);
        let card = self.card("Background", "What is around the picture.", 200.0)?;
        self.choice(card, ["Dark", "Black"], !choices.black, [Action::Black(false), Action::Black(true)])
    }

    fn default_app(&mut self) -> Result<()> {
        self.title("Default app")?;
        let d = self.d();
        let missing = self.page.not_default;
        let left = EVERYDAY.iter().filter(|e| missing.contains(e)).count();
        let detail = if left == 0 {
            "Your everyday photos open with Fast Photo Viewer."
        } else {
            "Opens this app’s page in Windows. Click each type there and pick Fast Photo Viewer; it gets its tick here. Windows gives a button for all at once only to browsers."
        };
        let (top, width) = (self.y, self.right - self.left - 32.0 * d);
        let under = top + self.canvas.measure_height(detail, 13.0, width)? + 46.0 * d;
        let (mut x, mut y) = (self.left + 16.0 * d, under);
        let start = x;
        let mut chips = Vec::new();
        for extension in EVERYDAY {
            let width = self.canvas.measure(extension, 13.0, true)? + 40.0 * d;
            if x + width > self.right - 16.0 * d {
                (x, y) = (start, y + 36.0 * d);
            }
            chips.push((rect(x, y, x + width, y + 28.0 * d), *extension));
            x += width + 8.0 * d;
        }
        let buttons = y + 42.0 * d;
        let bottom = if left == 0 { y + 44.0 * d } else { buttons + 50.0 * d };
        self.canvas.round_box(rect(self.left, top, self.right, bottom), 12.0, SURFACE, 1.0);
        self.canvas.text("Everyday photos", start, top + 13.0 * d, width, 14.0, true, TEXT)?;
        self.canvas.text(detail, start, top + 35.0 * d, width, 13.0, false, TEXT_DIM)?;
        for (area, extension) in chips {
            let ours = !missing.contains(&extension);
            self.canvas.round_box(area, 14.0, RAISED, 1.0);
            let tick = rect(area.left + 6.0 * d, area.top, area.left + 26.0 * d, area.bottom);
            if ours {
                self.canvas.symbol("\u{E73E}", tick, 11.0, GREEN)?;
            } else {
                self.canvas.circle(tick.left + 10.0 * d, (area.top + area.bottom) / 2.0, 3.0 * d, TEXT_DIM);
            }
            let ink = if ours { TEXT } else { TEXT_DIM };
            self.canvas.text(extension, area.left + 28.0 * d, area.top + 5.0 * d, 200.0 * d, 13.0, true, ink)?;
        }
        if left > 0 {
            self.button("Make default", start, buttons, true, Action::MakeDefault)?;
        }
        self.y = bottom + 8.0 * d;
        let (all, ours) = (EXTENSIONS.len(), EXTENSIONS.len() - missing.len());
        let card = self.card("All picture types", &format!("{ours} of {all} open with this app."), 150.0)?;
        if left == 0 {
            let top = (card.top + card.bottom) / 2.0 - 17.0 * d;
            let width = self.canvas.measure("Windows’ list", 13.0, true)? + 36.0 * d;
            self.button("Windows’ list", card.right - 16.0 * d - width, top, false, Action::MakeDefault)?;
        }
        Ok(())
    }

    fn updates(&mut self) -> Result<()> {
        self.title("Updates")?;
        let d = self.d();
        let (detail, button, accent) = match self.page.update {
            State::Unknown => ("Not checked yet today.".into(), "Check now".into(), false),
            State::Checking => ("Asking GitHub…".into(), String::new(), false),
            State::Current => ("This is the newest version.".into(), "Check again".into(), false),
            State::Available(v) => (format!("Version {v} is available."), format!("Update to {v}"), true),
            State::Downloading(v, percent) => (format!("Downloading version {v}: {percent}%"), String::new(), false),
            State::Ready(_) | State::Installing => ("Installing…".into(), String::new(), false),
            State::Failed(e) => (e.clone(), "Try again".into(), false),
        };
        let width = if button.is_empty() { 0.0 } else { self.canvas.measure(&button, 13.0, true)? + 36.0 * d };
        let card = self.card(&format!("Version {VERSION}"), &detail, width / d + 16.0)?;
        if let State::Downloading(_, percent) = self.page.update {
            let (left, right) = (card.left + 16.0 * d, card.right - 16.0 * d);
            let (top, bottom) = (card.bottom - 10.0 * d, card.bottom - 6.0 * d);
            self.canvas.round_box(rect(left, top, right, bottom), 2.0, RAISED, 1.0);
            self.canvas.round_box(
                rect(left, top, left + (right - left) * *percent as f32 / 100.0, bottom),
                2.0,
                ACCENT,
                1.0,
            );
        }
        if !button.is_empty() {
            let top = (card.top + card.bottom) / 2.0 - 17.0 * d;
            self.button(&button, card.right - 16.0 * d - width, top, accent, Action::Update)?;
        }
        let card = self.card(
            "Check once a day",
            "Asks GitHub for the newest version number. Nothing is installed without you.",
            60.0,
        )?;
        self.switch(card, self.page.preferences.auto_update, Action::AutoUpdate);
        let (left, y) = (self.left, self.y + 8.0 * d);
        self.button("What’s new", left, y, false, Action::Notes)?;
        Ok(())
    }

    fn about(&mut self) -> Result<()> {
        let d = self.d();
        let (left, width) = (self.left, self.right - self.left);
        let top = 40.0 * d;
        if let Some(icon) = self.page.icon {
            let place = Placement { width: 88.0 * d, height: 88.0 * d, turn: Default::default(), left, top };
            self.canvas.icon(icon, &place)?;
        }
        let x = left + 108.0 * d;
        self.canvas.text("Fast Photo Viewer", x, top + 4.0 * d, width, 24.0, true, TEXT)?;
        self.canvas.text(&format!("Version {VERSION}"), x, top + 38.0 * d, width, 14.0, false, TEXT_DIM)?;
        self.signature(x, top + 60.0 * d, 16.0)?;
        self.y = top + 112.0 * d;
        self.card(
            "Open a photo and see it",
            "No ads, no telemetry, no account. Written in Rust, drawn by your graphics card.",
            0.0,
        )?;
        self.card(
            "Thanks to",
            "image, zune-jpeg, heifer, jxl-oxide, resvg, moxcms, rayon, half and windows-rs. Each keeps its own licence.",
            0.0,
        )?;
        let y = self.y + 8.0 * d;
        let next = self.button("Akulav on GitHub", left, y, true, Action::Author)?;
        self.button("Project page", next, y, false, Action::Project)?;
        self.canvas.text("© 2026 Akulav. Source-available.", left, y + 48.0 * d, width, 12.0, false, TEXT_DIM)?;
        Ok(())
    }
}
