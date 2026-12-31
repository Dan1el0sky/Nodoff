// Copyright (C) 2026 Dan1el0sky
// SPDX-License-Identifier: GPL-3.0-only

//! The first-run setup: welcome, camera, timing, and where Nodoff lives. One viewfinder travels
//! through all four: the logo, then the frame round your face, then the icon by the clock.

use std::sync::mpsc::Receiver;
use std::sync::Arc;

use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Input::KeyboardAndMouse::VK_RETURN;

use crate::cameras::{self, Feed, Frame};
use crate::canvas::{cover, Canvas, Font, Palette, Rgba, Seg};
use crate::motion::{sweep, Spring};
use crate::panel::numeric;
use crate::settings::Values;
use crate::shared::*;
use crate::ui::{fit, Stepper, Ui};
use crate::window::{Dirty, Scene};

pub const WIDTH: f32 = 520.0;
pub const HEIGHT: f32 = 600.0;
const STEPS: usize = 4;
/// Where the camera's picture goes.
const VIEW: [f32; 4] = [40.0, 90.0, 440.0, 248.0];
/// The picture and the line under it: all that changes while the camera runs.
const LIVE: [f32; 4] = [32.0, 84.0, 456.0, 292.0];
/// Where the icon sits in the drawn taskbar.
const TRAY_ICON: [f32; 4] = [322.0, 143.0, 22.0, 22.0];

const CLOSE: u32 = 1;
const BACK: u32 = 2;
const NEXT: u32 = 3;
const SIGN_IN: u32 = 4;
const TIMING: u32 = 10;
const CAMERAS: u32 = 40;
/// With more cameras than fit as a list, a single picker: this button, and the one after it.
const PICKER: u32 = 50;
const LISTED: usize = 3;
/// How long there has to be nothing to see before it counts as covered. Cameras start out black.
const COVERED_AFTER: f32 = 1.5;
const TIMING_ROWS: [(usize, &str); 4] =
    [(EVERY, "Check when idle for"), (WARN, "Warning countdown"), (ACTION, "If you walk away"), (DISTANCE, "Sitting distance")];

pub struct Setup {
    ui: Ui,
    values: Values,
    step: usize,
    /// How far the current step has arrived, and which way it came from.
    enter: Spring,
    way: f32,
    /// The viewfinder's x, y, width and height, and how much of its dot shows.
    frame: [Spring; 4],
    dot: Spring,
    age: f32,
    cameras: Vec<Pick>,
    listing: Option<Receiver<Vec<Pick>>>,
    listed: bool,
    pick: Option<Pick>,
    /// False in previews, which never open a camera.
    live: bool,
    feed: Option<Feed>,
    picture: Option<Arc<Frame>>,
    /// Seconds for which the picture has had nothing in it.
    unseen: f32,
    closing: bool,
    changed: bool,
    /// A new picture or a new line under it.
    fresh: bool,
    last: Option<State>,
    /// The line under the picture as last drawn; a camera failing or going quiet changes it.
    said: &'static str,
}

impl Setup {
    pub fn new() -> Setup {
        Setup { listing: Some(cameras::list()), listed: false, live: true, pick: camera_pick(), ..Setup::with(Vec::new(), None) }
    }

    /// Without any camera, for previews.
    pub fn with(cameras: Vec<Pick>, picture: Option<Arc<Frame>>) -> Setup {
        let target = [190.0, 66.0, 140.0, 140.0];
        Setup {
            ui: Ui::default(),
            values: Values::new(),
            step: 0,
            enter: Spring::new(0.0, 260.0, 30.0),
            way: 1.0,
            frame: std::array::from_fn(|i| Spring::new(target[i], 210.0, 24.0)),
            dot: Spring::new(1.0, 300.0, 34.0),
            age: 0.0,
            cameras,
            listing: None,
            listed: true,
            pick: None,
            live: false,
            feed: None,
            picture,
            unseen: 0.0,
            closing: false,
            changed: true,
            fresh: false,
            last: None,
            said: "",
        }
    }

    pub fn go_to(&mut self, step: usize) {
        self.way = if step > self.step { 1.0 } else { -1.0 };
        self.step = step;
        self.enter.snap(0.0);
        self.enter.t = 1.0;
        self.changed = true;
    }

    /// The place of the pick in "Automatic, then every camera".
    fn chosen(&self) -> usize {
        self.pick.as_ref().and_then(|pick| self.cameras.iter().position(|c| c == pick)).map_or(0, |i| i + 1)
    }

    fn choose(&mut self, index: usize) {
        let pick = (index > 0).then(|| self.cameras.get(index - 1).cloned()).flatten();
        if pick != self.pick {
            self.pick = pick;
            save_camera_pick(self.pick.as_ref());
            // The next pass opens the new one.
            self.feed = None;
            self.picture = None;
        }
    }

    /// Where the viewfinder belongs right now.
    fn target(&self) -> [f32; 4] {
        match self.step {
            0 => [190.0, 66.0, 140.0, 140.0],
            1 => self.face_box().unwrap_or([VIEW[0] + 16.0, VIEW[1] + 16.0, VIEW[2] - 32.0, VIEW[3] - 32.0]),
            // Beside the title.
            2 => [40.0, 53.0, 34.0, 34.0],
            _ => TRAY_ICON,
        }
    }

    /// The face in the picture, in window units, a little larger than the detector's box.
    fn face_box(&self) -> Option<[f32; 4]> {
        let picture = self.picture.as_ref()?;
        let [fx, fy, fw, fh] = picture.face?;
        let (k, left, top) = cover((picture.width as f32, picture.height as f32), (VIEW[0], VIEW[1], VIEW[2], VIEW[3]));
        let grow = 0.12 * fw * k;
        let x0 = (left + fx * k - grow).max(VIEW[0] + 6.0);
        let y0 = (top + fy * k - grow).max(VIEW[1] + 6.0);
        let x1 = (left + (fx + fw) * k + grow).min(VIEW[0] + VIEW[2] - 6.0);
        let y1 = (top + (fy + fh) * k + grow).min(VIEW[1] + VIEW[3] - 6.0);
        (x1 > x0 && y1 > y0).then_some([x0, y0, x1 - x0, y1 - y0])
    }

    fn covered(&self) -> bool {
        self.unseen >= COVERED_AFTER
    }

    /// Drawn over the picture: a camera struck through, and what to do about it.
    fn cover_notice(&self, c: &mut Canvas, p: &Palette) {
        let [x, y, w, h] = VIEW;
        c.fill(x, y, w, h, 14.0, Rgba(0.06, 0.06, 0.07, 0.94));
        let (white, faint) = (Rgba(1.0, 1.0, 1.0, 1.0), Rgba(1.0, 1.0, 1.0, 0.65));
        let (cx, cy) = (x + w / 2.0, y + h / 2.0 - 30.0);
        c.stroke(
            &[
                Seg::Move(cx - 26.0, cy - 16.0),
                Seg::Line(cx - 13.0, cy - 16.0),
                Seg::Line(cx - 8.0, cy - 24.0),
                Seg::Line(cx + 8.0, cy - 24.0),
                Seg::Line(cx + 13.0, cy - 16.0),
                Seg::Line(cx + 26.0, cy - 16.0),
                Seg::Quad(cx + 34.0, cy - 16.0, cx + 34.0, cy - 8.0),
                Seg::Line(cx + 34.0, cy + 18.0),
                Seg::Quad(cx + 34.0, cy + 26.0, cx + 26.0, cy + 26.0),
                Seg::Line(cx - 26.0, cy + 26.0),
                Seg::Quad(cx - 34.0, cy + 26.0, cx - 34.0, cy + 18.0),
                Seg::Line(cx - 34.0, cy - 8.0),
                Seg::Quad(cx - 34.0, cy - 16.0, cx - 26.0, cy - 16.0),
            ],
            2.5,
            white,
        );
        c.circle(cx, cy + 5.0, 11.0, 2.5, white);
        c.stroke(&[Seg::Move(cx - 36.0, cy - 30.0), Seg::Line(cx + 36.0, cy + 36.0)], 3.5, p.amber);
        for (text, font, down, color) in [("Uncover your camera", Font::Title, 66.0, white), ("Or add some light, if the room is dark.", Font::Body, 92.0, faint)] {
            c.text(text, font, cx - c.measure(text, font) / 2.0, cy + down, color);
        }
    }

    /// What the camera step says under the picture, and whether it is good news.
    fn verdict(&self) -> (&'static str, bool) {
        if self.listed && self.cameras.is_empty() {
            return ("No camera found. Nodoff needs one.", false);
        }
        if self.feed.as_ref().is_some_and(Feed::failed) {
            return ("This camera could not be read", false);
        }
        let fresh = self.picture.as_ref().filter(|f| !self.live || f.at.elapsed().as_secs() < 2);
        match fresh {
            None => ("Starting the camera. Allow it if asked.", false),
            Some(f) if f.face.is_none() && f.dark && self.covered() => ("Camera covered, or the room is very dark", false),
            Some(f) if f.face.is_none() => ("Looking for your face", false),
            Some(f) if f.kind == 1 => ("Sees you", true),
            Some(f) if f.kind == 2 => ("Come a little closer", false),
            Some(_) => ("Move into view", false),
        }
    }

    fn footer(&mut self, c: &mut Canvas, p: &Palette) {
        // Four steps, taken in order.
        let left = (WIDTH - 4.0 * 20.0 - 3.0 * 6.0) / 2.0;
        for i in 0..STEPS {
            let color = if i <= self.step { p.text } else { p.line };
            c.fill(left + i as f32 * 26.0, HEIGHT - 31.0, 20.0, 3.0, 1.5, color);
        }
        if self.step > 0 {
            self.ui.quiet(c, p, BACK, [24.0, HEIGHT - 48.0, 80.0, 36.0], "Back");
        }
        let label = ["Get started", "Continue", "Continue", "Finish"][self.step];
        self.ui.primary(c, p, NEXT, [WIDTH - 144.0, HEIGHT - 48.0, 120.0, 36.0], label);
    }

    fn welcome(&mut self, c: &mut Canvas, p: &Palette) {
        let centred = |c: &mut Canvas, text: &str, font: Font, y: f32, color: Rgba| {
            c.text(text, font, (WIDTH - c.measure(text, font)) / 2.0, y, color);
        };
        centred(c, "Your PC nods off", Font::Large, 268.0, p.text);
        centred(c, "when you walk away", Font::Large, 302.0, p.text);
        centred(c, "When you stop typing, Nodoff takes a quick look.", Font::Body, 358.0, p.sub);
        let then = match self.values.get(ACTION) {
            ACTION_HIBERNATE => "hibernates",
            ACTION_LOCK => "locks",
            ACTION_SCREEN_OFF => "turns the screen off",
            _ => "sleeps",
        };
        centred(c, &format!("If nobody is there, it warns you first, then {then}."), Font::Body, 382.0, p.sub);
        centred(c, "Camera pictures are never saved or sent anywhere.", Font::Body, 424.0, p.mute);
    }

    fn camera(&mut self, c: &mut Canvas, p: &Palette) {
        c.text("Pick a camera", Font::Large, 40.0, 52.0, p.text);
        let [x, y, w, h] = VIEW;
        c.fill(x, y, w, h, 14.0, Rgba(0.0, 0.0, 0.0, 1.0));
        if let Some(picture) = &self.picture {
            c.picture(&picture.pixels, (picture.width, picture.height), x, y, w, h, 14.0);
        }
        if self.covered() {
            self.cover_notice(c, p);
        }

        let (verdict, good) = self.verdict();
        c.fill(42.0, 358.0, 8.0, 8.0, 4.0, if good { p.good } else { p.amber });
        c.text(verdict, Font::SmallBold, 58.0, 362.0, p.text);

        let chosen = self.chosen();
        if self.cameras.len() > LISTED {
            c.fill(32.0, 382.0, WIDTH - 64.0, 34.0, 8.0, p.raise);
            let name = chosen.checked_sub(1).map_or("Automatic", |i| &self.cameras[i].name);
            let ends = (chosen == 0, chosen == self.cameras.len());
            let stepper = Stepper { id: PICKER, name: "Camera", value: name, from: 35.0, to: WIDTH - 35.0, middle: 399.0, ends, number: false, live: true };
            self.ui.stepper(c, p, stepper);
            return;
        }
        for index in 0..=self.cameras.len() {
            let top = 382.0 + index as f32 * 36.0;
            let (hover, size) = self.ui.area(CAMERAS + index as u32, [32.0, top, WIDTH - 64.0, 34.0]);
            let named = index.checked_sub(1).map_or("Automatic", |i| &self.cameras[i].name);
            let picked = if index == chosen { ", chosen" } else { "" };
            self.ui.stop(CAMERAS + index as u32, [32.0, top, WIDTH - 64.0, 34.0], format!("{named}, camera{picked}"));
            c.zoom(size.max(0.98), WIDTH / 2.0, top + 17.0);
            c.fill(32.0, top, WIDTH - 64.0, 34.0, 8.0, p.raise.alpha(if index == chosen { 1.0 } else { hover * 0.6 }));
            c.circle(52.0, top + 17.0, 7.0, 1.5, if index == chosen { p.text } else { p.mute });
            if index == chosen {
                c.fill(48.5, top + 13.5, 7.0, 7.0, 3.5, p.text);
            }
            let (name, kind) = match index.checked_sub(1).map(|i| &self.cameras[i]) {
                None => ("Automatic".to_string(), "infrared if there is one"),
                Some(camera) => (fit(c, &camera.name, 300.0), if camera.infrared { "infrared" } else { "webcam" }),
            };
            c.text(&name, Font::Body, 72.0, top + 17.0, p.text);
            c.text(kind, Font::Small, WIDTH - 46.0 - c.measure(kind, Font::Small), top + 17.0, p.mute);
            c.zoom(1.0, 0.0, 0.0);
        }
    }

    fn timing(&mut self, c: &mut Canvas, p: &Palette) {
        c.text("Set your timing", Font::Large, 88.0, 70.0, p.text);
        for (row, (setting, label)) in TIMING_ROWS.into_iter().enumerate() {
            let middle = 144.0 + row as f32 * 48.0;
            c.text(label, Font::Body, 40.0, middle, p.sub);
            let value = self.values.text(setting);
            let ends = self.values.ends(setting);
            let stepper = Stepper { id: TIMING + 2 * row as u32, name: label, value: &value, from: 318.0, to: 486.0, middle, ends, number: numeric(setting), live: true };
            self.ui.stepper(c, p, stepper);
        }
        c.fill(40.0, 340.0, WIDTH - 80.0, 1.0, 0.0, p.line);
        // The wait without input, about 3 s for the first look, then the warning.
        let total = self.values.get(EVERY) + 3 + self.values.get(WARN);
        let total = if total >= 90 { format!("{} min", (total + 30) / 60) } else { format!("{total} s") };
        let line = format!("{} about {total} after you leave", action_words(self.values.get(ACTION)).1);
        c.text(&line, Font::Title, 40.0, 378.0, p.text);
        c.text("A key press or a mouse move during the warning cancels it.", Font::Body, 40.0, 412.0, p.mute);
        c.text("Change any of this later from the icon by the clock.", Font::Body, 40.0, 434.0, p.mute);
    }

    fn finish(&mut self, c: &mut Canvas, p: &Palette) {
        c.text("You're all set", Font::Large, 40.0, 52.0, p.text);
        c.text("Nodoff now waits by the clock.", Font::Body, 40.0, 88.0, p.mute);
        // A piece of taskbar, with the icon where it will be.
        c.fill(40.0, 126.0, WIDTH - 80.0, 56.0, 12.0, p.raise);
        let middle = 154.0;
        c.stroke(&[Seg::Move(290.0, middle + 2.5), Seg::Line(295.0, middle - 2.5), Seg::Line(300.0, middle + 2.5)], 1.5, p.sub);
        c.circle(TRAY_ICON[0] + 11.0, middle, 17.0, 1.0, p.line);
        for r in [3.0f32, 7.0, 11.0] {
            let a = r * 0.72;
            c.stroke(&[Seg::Move(370.0 - a, 159.0 - a), Seg::Arc(r, 370.0 + a, 159.0 - a, true, false)], 1.5, p.sub);
        }
        c.solid(&[Seg::Move(392.0, middle - 3.0), Seg::Line(396.0, middle - 3.0), Seg::Line(401.0, middle - 7.0), Seg::Line(401.0, middle + 7.0), Seg::Line(396.0, middle + 3.0), Seg::Line(392.0, middle + 3.0)], p.sub);
        let now = unsafe { GetLocalTime() };
        let time = format!("{:02}:{:02}", now.wHour, now.wMinute);
        c.text(&time, Font::Small, 462.0 - c.measure(&time, Font::Small), middle, p.text);

        for (i, (title, detail)) in [
            ("Click its icon", "for what it is doing and the everyday settings."),
            ("Press the gear", "for the popup, battery, camera and more."),
            ("Right-click", "to check now, pause, test the camera or quit."),
            ("Not there?", "Look under the ^ arrow and drag it onto the taskbar."),
        ]
        .into_iter()
        .enumerate()
        {
            let y = 224.0 + i as f32 * 46.0;
            c.text(title, Font::SmallBold, 40.0, y, p.text);
            c.text(detail, Font::Body, 40.0, y + 19.0, p.mute);
        }
        c.fill(40.0, 430.0, WIDTH - 80.0, 1.0, 0.0, p.line);
        let on = self.values.signs_in();
        self.ui.toggle(c, p, SIGN_IN, [32.0, 444.0, WIDTH - 64.0, 40.0], "Start with Windows", on);
    }

    fn act(&mut self, id: u32) {
        self.changed = true;
        match id {
            CLOSE => self.closing = true,
            BACK => self.go_to(self.step.saturating_sub(1)),
            NEXT if self.step + 1 < STEPS => self.go_to(self.step + 1),
            NEXT => self.closing = true,
            SIGN_IN => self.values.toggle_sign_in(),
            10..=17 => {
                let setting = TIMING_ROWS[(id - TIMING) as usize / 2].0;
                self.values.step(setting, if id % 2 == 0 { -1 } else { 1 });
            }
            40..=43 => self.choose((id - CAMERAS) as usize),
            PICKER => self.choose(self.chosen().saturating_sub(1)),
            id if id == PICKER + 1 => self.choose((self.chosen() + 1).min(self.cameras.len())),
            _ => {}
        }
    }

    /// The four corners, and on the first and last steps the dot.
    fn viewfinder(&self, c: &mut Canvas, p: &Palette) {
        let [x, y, w, h] = self.frame.map(|s| s.v);
        let side = w.min(h).max(1.0);
        let over_video = self.step == 1;
        let (arm, round) = (side * 0.22, side * 0.11);
        let width = if over_video { (side * 0.03).clamp(2.0, 3.5) } else { (side * 0.065).clamp(1.6, 9.0) };
        let color = match (over_video, self.verdict()) {
            (false, _) => p.text,
            (true, (_, true)) => Rgba(1.0, 1.0, 1.0, 1.0),
            (true, _) => Rgba(1.0, 1.0, 1.0, 0.75),
        };
        for (cx, cy, sx, sy) in [(x, y, 1.0, 1.0), (x + w, y, -1.0, 1.0), (x + w, y + h, -1.0, -1.0), (x, y + h, 1.0, -1.0)] {
            c.stroke(
                &[
                    Seg::Move(cx, cy + sy * arm),
                    Seg::Line(cx, cy + sy * round),
                    Seg::Quad(cx, cy, cx + sx * round, cy),
                    Seg::Line(cx + sx * arm, cy),
                ],
                width,
                color,
            );
        }
        let dot = self.dot.v.clamp(0.0, 1.0);
        if dot > 0.01 {
            let (mx, my, r) = (x + w / 2.0, y + h / 2.0, side * 0.13 * dot);
            // The welcome screen shows it looking, twice across and back.
            if self.step == 0 && self.age < 5.4 {
                let (at, _, _) = sweep(self.age);
                let beam = y + side * (0.14 + 0.72 * at);
                c.stroke(&[Seg::Move(x + side * 0.12, beam), Seg::Line(x + side * 0.88, beam)], side * 0.022, p.lamp.alpha(dot * 0.8));
            }
            // White by the clock, as the tray icon is while the camera is off.
            let ink = if self.step == 0 { p.lamp } else { p.text };
            c.fill(mx - r, my - r, 2.0 * r, 2.0 * r, r, ink.alpha(dot));
        }
    }
}

impl Scene for Setup {
    fn size(&self) -> (f32, f32) {
        (WIDTH, HEIGHT)
    }

    fn advance(&mut self, dt: f32, state: State, now: u64) {
        self.age += dt;
        if let Some(cameras) = self.listing.as_ref().and_then(|r| r.try_recv().ok()) {
            self.cameras = cameras;
            self.listing = None;
            self.listed = true;
            self.changed = true;
        }
        self.values.update(state, now);
        let shown = State { since: 0, until: 0, mode: 0, camera: 0, hint: 0, asked: 0, why: 0, ..state };
        if self.last != Some(shown) {
            self.last = Some(shown);
            self.changed = true;
        }

        // The camera is only on while its step shows.
        if self.live && self.step == 1 {
            let feed = self.feed.get_or_insert_with(|| Feed::start(self.pick.as_ref()));
            let newest = feed.frame();
            if newest.as_ref().map(|f| f.at) != self.picture.as_ref().map(|f| f.at) {
                self.picture = newest;
                self.fresh = true;
            }
        } else if self.feed.is_some() {
            self.feed = None;
            self.picture = None;
        }

        let nothing = self.step == 1
            && self.picture.as_ref().is_some_and(|f| f.face.is_none() && f.dark && (!self.live || f.at.elapsed().as_secs() < 2));
        let was = self.covered();
        self.unseen = if nothing { self.unseen + dt } else { 0.0 };
        if was != self.covered() {
            self.fresh = true;
        }

        let said = self.verdict().0;
        if self.step == 1 && said != self.said {
            self.said = said;
            self.fresh = true;
        }

        let target = self.target();
        for (spring, target) in self.frame.iter_mut().zip(target) {
            spring.t = target;
        }
        // Only the live view hides the dot, so that the face shows.
        self.dot.t = if self.step == 1 { 0.0 } else { 1.0 };
        self.enter.t = 1.0;
    }

    fn step(&mut self) {
        self.ui.step();
        self.enter.step();
        self.frame.iter_mut().for_each(Spring::step);
        self.dot.step();
    }

    fn hover(&mut self, at: Option<(f32, f32)>) {
        self.ui.hover(at);
    }

    fn press(&mut self, x: f32, y: f32) -> bool {
        self.ui.press(x, y)
    }

    fn release(&mut self, x: f32, y: f32) {
        if let Some(id) = self.ui.release(x, y) {
            self.act(id);
        }
    }

    fn wheel(&mut self, x: f32, y: f32, up: bool) {
        if let Some(id) = self.ui.wheel(x, y, up) {
            self.act(id);
        }
    }

    fn key(&mut self, key: u16, shift: bool) {
        self.changed = true;
        // Enter on a fresh screen goes on, as its main button would.
        let id = if key == VK_RETURN.0 && !self.ui.focused() { Some(NEXT) } else { self.ui.key(key, shift) };
        if let Some(id) = id {
            self.act(id);
        }
    }

    fn news(&mut self) -> Option<String> {
        self.ui.news()
    }

    fn still(&mut self) {
        // Past the welcome screen's look around.
        self.age = 100.0;
    }

    fn close(&mut self) {
        self.closing = true;
    }

    fn closing(&self) -> bool {
        self.closing
    }

    fn dirty(&mut self) -> Dirty {
        let moving = self.frame.iter().any(|s| !s.settled());
        let fresh = std::mem::take(&mut self.fresh);
        let all = std::mem::take(&mut self.changed)
            || self.ui.moving()
            || !self.enter.settled()
            || !self.dot.settled()
            || (self.step == 0 && self.age < 5.6)
            || (self.step != 1 && moving);
        if all {
            return Dirty::All;
        }
        if self.step != 1 || !(fresh || moving) {
            return Dirty::Nothing;
        }
        // The viewfinder on its way here from another step is still outside the picture.
        let [x, y, w, h] = self.frame.map(|s| s.v);
        let [left, top, width, height] = LIVE;
        if x - 4.0 >= left && y - 4.0 >= top && x + w + 4.0 <= left + width && y + h + 4.0 <= top + height {
            Dirty::Part(LIVE)
        } else {
            Dirty::All
        }
    }

    fn idle_ms(&self) -> u32 {
        // Quick enough to show each frame of the live view as it comes.
        if self.step == 1 {
            30
        } else {
            200
        }
    }

    fn rest(&mut self) {
        if self.feed.take().is_some() {
            self.picture = None;
            self.changed = true;
        }
    }

    fn draw(&mut self, c: &mut Canvas, p: &Palette) {
        self.ui.begin();
        let arrived = self.enter.v.clamp(0.0, 1.0);
        let dx = (1.0 - self.enter.v) * 28.0 * self.way;
        c.shift(dx);
        c.fade = arrived;
        match self.step {
            0 => self.welcome(c, p),
            1 => self.camera(c, p),
            2 => self.timing(c, p),
            _ => self.finish(c, p),
        }
        c.fade = 1.0;
        c.shift(-dx);
        self.viewfinder(c, p);
        self.footer(c, p);
        self.ui.close(c, p, CLOSE, WIDTH - 30.0, 30.0);
        self.ui.ring(c, p);
    }
}
