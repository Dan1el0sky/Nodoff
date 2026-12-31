// Copyright (C) 2026 Dan1el0sky
// SPDX-License-Identifier: GPL-3.0-only

//! The panel that pops out of the tray: status, the everyday settings, pause, check now, quit.
//! Everything else is behind the gear.

use crate::canvas::{Canvas, Font, Palette, Seg};
use crate::motion::{lerp, sweep, Finder, Odo, Spring, Swap, STEP};
use crate::shared::*;

pub const WIDTH: f32 = 340.0;
pub const HEIGHT: f32 = 518.0;
/// Transparent room around the panel for its shadow.
pub const MARGIN: f32 = 24.0;

const ROW_COUNT: usize = 7;
const LABELS: [&str; ROW_COUNT] = ["Check for you every", "Check for you every", "Warning countdown", "Dim the screen", "Show the popup", "Dim the screen", "Show the popup"];
/// The setting on each row. The last three sit under "While a video plays".
const ORDER: [usize; ROW_COUNT] = [EVERY, WARN, SHOW, DIM, VIDEO, VIDEO_SHOW, VIDEO_DIM];
const VIDEO_ROW: usize = 4;
/// Room for the video heading.
const HEADING: f32 = 30.0;
const ROWS: f32 = 102.0;
const ROW: f32 = 40.0;
const FOOT_Y: f32 = 474.0;
const FOOT_W: f32 = 104.67;
const GEAR: usize = 2 * ROW_COUNT;
const PAUSE: usize = GEAR + 1;
const CHECK: usize = GEAR + 2;
const QUIT: usize = GEAR + 3;
const CLOSE: usize = GEAR + 4;
const UPDATE: usize = GEAR + 5;
const UPDATE_BOX: [f32; 4] = [40.0, 430.0, 260.0, 26.0];

/// Where a row starts.
fn row_top(row: usize) -> f32 {
    ROWS + row as f32 * ROW + if row >= VIDEO_ROW { HEADING } else { 0.0 }
}

struct Button {
    rect: [f32; 4],
    press: Spring,
    hover: Spring,
}

/// Parts of the panel that can be repainted on their own. Painting everything, shadow included,
/// costs far more, so it only happens while the panel opens and closes.
pub const HEAD: u8 = 1;
pub const ROWS_PART: u8 = 2;
pub const FOOT: u8 = 4;
pub const ALL: u8 = 8;

/// What a click asks of the tray program.
pub type Command = (usize, u32);

pub fn seconds(s: u32) -> String {
    if s >= 120 && s % 60 == 0 {
        format!("{} min", s / 60)
    } else {
        format!("{s} s")
    }
}

fn countdown(ms: u64) -> String {
    match ms.div_ceil(1000).max(1) {
        s if s >= 120 => format!("{} min", s.div_ceil(60)),
        s => format!("{s} s"),
    }
}

/// Settings whose values are words: they cross-fade with arrows, where numbers roll with − and +.
fn worded(setting: usize) -> bool {
    matches!(setting, SHOW | DIM | VIDEO_SHOW | VIDEO_DIM)
}

/// How a setting's value reads.
pub fn value_text(setting: usize, value: u32) -> String {
    match setting {
        DIM | VIDEO_DIM => ["Never", "Warning only", "Every check"][value.min(2) as usize].into(),
        SHOW | VIDEO_SHOW | OTHERS => ["Warning only", "Every check"][value.min(1) as usize].into(),
        _ => seconds(value),
    }
}

/// Title, subtitle and whether a countdown follows the subtitle.
pub fn words(state: &State, active: bool) -> (&'static str, &'static str, bool) {
    let counting = state.until > state.since;
    match state.mode {
        LOOKING => ("Looking for you", "Camera on", false),
        CLOSER => ("Looking closer", "Camera on", false),
        FOUND => ("There you are", "Face seen just now", false),
        NOBODY | WARNING if state.hint == HINT_CLOSER && counting => ("Come closer", action_words(state.get(ACTION)).0, true),
        NOBODY | WARNING if state.hint == HINT_MOVE_IN && counting => ("Move into view", action_words(state.get(ACTION)).0, true),
        NOBODY if state.hint == HINT_CLOSER => ("Come closer", "Too far away to count", false),
        NOBODY if state.hint == HINT_MOVE_IN => ("Move into view", "Under half your face shows", false),
        NOBODY if counting => ("Nobody seen", "Trying again in", true),
        NOBODY => ("Nobody seen", "No face in front of the camera", false),
        WARNING => ("Still nobody", action_words(state.get(ACTION)).0, true),
        PAUSED if state.gaming != 0 => ("Paused", "While you play", false),
        PAUSED if !counting => ("Lid is closed", "Plug in a webcam to keep checking", false),
        PAUSED => ("Paused", "Resumes in", true),
        UNAVAILABLE => ("Camera unavailable", "Staying awake", false),
        _ if active => ("Watching", "Camera off while you're active", false),
        _ if !counting => ("Watching", "Just a moment", false),
        _ if state.screen_kept_on != 0 => ("Watching", "Screen kept on, next in", true),
        _ => ("Watching", "Next check in", true),
    }
}

pub fn remaining(state: &State, now: u64) -> u64 {
    state.until.saturating_sub(now)
}

pub struct Panel {
    open: Spring,
    closing: bool,
    age: f32,
    acc: f32,
    pub finder: Finder,
    title: Swap,
    pre: Swap,
    num: Odo,
    values: [Odo; COUNT],
    words: [Swap; COUNT],
    total: Odo,
    pause_word: Swap,
    fill: Spring,
    travel: Spring,
    spin: Spring,
    row_y: Spring,
    row_on: Spring,
    nudges: [Spring; COUNT],
    buttons: Vec<Button>,
    hovered: Option<usize>,
    pressed: Option<usize>,
    state: State,
    /// A change sent to the tray program and not yet reflected back, with the seconds left to wait.
    pending: [Option<(u32, f32)>; COUNT],
    last_mode: u32,
    drawn_fill: f32,
    drawn_key: u64,
    /// Set until the opening motion has been drawn in its final place.
    arriving: bool,
}

impl Panel {
    pub fn new() -> Panel {
        let mut buttons = Vec::new();
        let button = |x: f32, y: f32, w: f32, h: f32| Button {
            rect: [x, y, w, h],
            press: Spring::new(1.0, 700.0, 30.0),
            hover: Spring::new(0.0, 600.0, 46.0),
        };
        for x in [180.0, 296.0] {
            for row in 0..ROW_COUNT {
                buttons.push(button(x, row_top(row) + 6.0, 28.0, 28.0));
            }
        }
        buttons.push(button(264.0, 12.0, 28.0, 28.0));
        for i in 0..3 {
            buttons.push(button(8.0 + i as f32 * (FOOT_W + 4.0), FOOT_Y, FOOT_W, 36.0));
        }
        buttons.push(button(298.0, 12.0, 28.0, 28.0));
        buttons.push(button(UPDATE_BOX[0], UPDATE_BOX[1], UPDATE_BOX[2], UPDATE_BOX[3]));
        let mut panel = Panel {
            open: Spring::new(0.45, 1500.0, 74.0),
            closing: false,
            age: 0.0,
            acc: 0.0,
            finder: Finder::new(),
            title: Swap::new(Font::Title),
            pre: Swap::new(Font::Small),
            num: Odo::new(Font::Small),
            values: std::array::from_fn(|_| Odo::new(Font::Body)),
            words: std::array::from_fn(|_| Swap::new(Font::Body)),
            total: Odo::new(Font::SmallBold),
            pause_word: Swap::new(Font::Body),
            fill: Spring::new(0.0, 170.0, 24.0),
            travel: Spring::new(0.0, 170.0, 24.0),
            spin: Spring::new(0.0, 90.0, 17.0),
            row_y: Spring::new(ROWS, 520.0, 40.0),
            row_on: Spring::new(0.0, 300.0, 34.0),
            nudges: [Spring::new(0.0, 700.0, 18.0); COUNT],
            buttons,
            hovered: None,
            pressed: None,
            state: State::default(),
            pending: [None; COUNT],
            last_mode: u32::MAX,
            drawn_fill: -1.0,
            drawn_key: 0,
            arriving: true,
        };
        panel.open.t = 1.0;
        panel.finder.punch.u = 2.6;
        panel
    }

    /// Whether the update button is there to be pressed. The lid notice goes first.
    fn offers_update(&self) -> bool {
        self.state.update != 0 && self.state.updating != UPDATE_DOWNLOADING && !self.state.lid_paused()
    }

    pub fn close(&mut self) {
        if !self.closing {
            self.closing = true;
            self.open.t = 0.0;
        }
    }

    pub fn done(&self) -> bool {
        self.closing && self.open.v < 0.02
    }

    /// The value in effect, which on battery may be the battery's own.
    fn setting(&self, i: usize) -> u32 {
        let slot = self.state.slot(i);
        self.pending[slot].map_or(self.state.settings[slot], |p| p.0)
    }

    fn set_value(&mut self, i: usize, direction: f32) {
        let text = value_text(i, self.setting(i));
        if worded(i) {
            self.words[i].set(&text);
        } else {
            self.values[i].set(&text, direction);
        }
    }

    fn sleeps_after(&self) -> String {
        // The wait without input, about 3 s for the first look, then the warning.
        let video = if self.state.screen_kept_on != 0 { self.setting(VIDEO) } else { 0 };
        match self.setting(EVERY).max(video) + 3 + self.setting(WARN) {
            s if s >= 90 => format!("{} min", (s + 30) / 60),
            s => format!("{s} s"),
        }
    }

    /// Takes in the latest state, then moves everything on by `dt` seconds.
    pub fn advance(&mut self, dt: f32, state: State, now: u64, active: bool) {
        self.state = state;
        for (i, pending) in self.pending.iter_mut().enumerate() {
            if let Some((value, wait)) = pending {
                *wait -= dt;
                if *wait <= 0.0 || state.settings[i] == *value {
                    *pending = None;
                }
            }
        }
        let active = active && state.mode == WATCHING;
        let (head, sub, counting) = words(&state, active);
        let left = remaining(&state, now);
        self.title.set(head);
        self.pre.set(sub);
        let number = if counting { countdown(left) } else { String::new() };
        let ticked = !number.is_empty() && number != self.num.text();
        self.num.set(&number, -1.0);
        for i in ORDER {
            self.set_value(i, 1.0);
        }
        let total = self.sleeps_after();
        self.total.set(&total, 1.0);
        self.pause_word.set(if state.mode == PAUSED && state.until > state.since { "Resume" } else { "Pause 1 h" });

        if state.mode != self.last_mode {
            match state.mode {
                FOUND => self.finder.punch.u += 9.0,
                WARNING => self.finder.punch.u += 7.0,
                LOOKING => self.spin.t += 360.0,
                _ => {}
            }
            self.last_mode = state.mode;
        } else if state.mode == WARNING && ticked {
            self.finder.punch.u += 4.0;
        }
        self.finder.think(&state, now);

        let looking = state.camera != 0 && state.mode != WARNING;
        self.travel.t = if looking { 1.0 } else { 0.0 };
        let duration = state.until.saturating_sub(state.since);
        self.fill.t = if looking || active || state.mode == FOUND {
            1.0
        } else if counting && duration > 0 {
            (left as f32 / duration as f32).min(1.0)
        } else {
            0.0
        };
        // The arrow keeps turning while the camera is on, then settles upright.
        if state.camera != 0 {
            self.spin.t += 300.0 * dt;
        } else {
            self.spin.t = (self.spin.t / 360.0 - 0.001).ceil() * 360.0;
        }
        if self.age == 0.0 {
            // Nothing should visibly travel into place while the panel is still arriving.
            self.fill.snap(self.fill.t);
        }

        self.acc += dt;
        while self.acc >= STEP {
            self.acc -= STEP;
            self.step();
        }
    }

    fn step(&mut self) {
        self.age += STEP;
        self.open.step();
        self.finder.step();
        self.title.step();
        self.pre.step();
        self.num.step();
        self.values.iter_mut().for_each(Odo::step);
        self.words.iter_mut().for_each(Swap::step);
        self.total.step();
        self.pause_word.step();
        for s in [&mut self.fill, &mut self.travel, &mut self.spin, &mut self.row_y, &mut self.row_on] {
            s.step();
        }
        self.nudges.iter_mut().for_each(Spring::step);
        for b in &mut self.buttons {
            b.press.step();
            b.hover.step();
        }
    }

    /// Which parts of the next frame would differ from the last one drawn.
    pub fn changed(&self) -> u8 {
        if self.arriving || !self.open.settled() {
            return ALL;
        }
        let busy = |b: &Button| !b.press.settled() || !b.hover.settled();
        let mut parts = 0;
        if busy(&self.buttons[CLOSE])
            || busy(&self.buttons[GEAR])
            || self.finder.moving()
            || !self.travel.settled()
            || self.title.moving()
            || self.pre.moving()
            || self.num.moving()
            // The line that counts down only needs a frame when it has moved a visible amount.
            || (self.fill.v * 300.0 - self.drawn_fill).abs() > 0.6
        {
            parts |= HEAD;
        }
        if !self.row_on.settled()
            || (self.row_on.v > 0.01 && !self.row_y.settled())
            || self.nudges.iter().any(|s| !s.settled())
            || self.buttons[..GEAR].iter().any(busy)
            || busy(&self.buttons[UPDATE])
            || self.values.iter().any(Odo::moving)
            || self.words.iter().any(Swap::moving)
            || self.total.moving()
        {
            parts |= ROWS_PART;
        }
        if !self.spin.settled() || self.pause_word.moving() || self.buttons[PAUSE..=QUIT].iter().any(busy) {
            parts |= FOOT;
        }
        if self.key() != self.drawn_key {
            parts |= HEAD | ROWS_PART | FOOT;
        }
        parts
    }

    fn key(&self) -> u64 {
        u64::from(self.state.mode)
            | u64::from(self.state.camera) << 8
            | u64::from(self.state.on_battery) << 16
            | u64::from(self.state.get(ACTION)) << 24
            | u64::from(self.state.lid_paused()) << 32
            | u64::from(self.state.update) << 33
            | u64::from(self.state.updating) << 60
            ^ u64::from(self.state.update_build).rotate_left(40)
    }

    fn at(&self, x: f32, y: f32) -> Option<usize> {
        self.buttons.iter().enumerate().position(|(i, b)| {
            let [bx, by, w, h] = b.rect;
            (i != UPDATE || self.offers_update()) && x >= bx && x < bx + w && y >= by && y < by + h
        })
    }

    /// The mouse is at (x, y) in the panel, or has left.
    pub fn hover(&mut self, at: Option<(f32, f32)>) {
        let button = at.and_then(|(x, y)| self.at(x, y));
        if button != self.hovered {
            if let Some(old) = self.hovered {
                self.buttons[old].hover.t = 0.0;
                self.buttons[old].press.t = 1.0;
            }
            if let Some(new) = button {
                self.buttons[new].hover.t = 1.0;
            }
            self.hovered = button;
        }
        let top = at.and_then(|(x, y)| {
            let row = (0..ROW_COUNT).find(|&row| y >= row_top(row) && y < row_top(row) + ROW)?;
            (x >= 8.0 && x < WIDTH - 8.0).then(|| row_top(row))
        });
        match top {
            Some(top) => {
                if self.row_on.v < 0.05 {
                    self.row_y.snap(top);
                }
                self.row_y.t = top;
                self.row_on.t = 1.0;
            }
            None => self.row_on.t = 0.0,
        }
    }

    pub fn press(&mut self, x: f32, y: f32) {
        self.pressed = self.at(x, y);
        if let Some(i) = self.pressed {
            self.buttons[i].press.t = if i <= GEAR || i == CLOSE { 0.8 } else { 0.94 };
        }
        // Outside the panel, in the shadow: close, as a click elsewhere would.
        if x < 0.0 || y < 0.0 || x > WIDTH || y > HEIGHT {
            self.close();
        }
    }

    pub fn release(&mut self, x: f32, y: f32) -> Option<Command> {
        let pressed = self.pressed.take()?;
        self.buttons[pressed].press.t = 1.0;
        if self.at(x, y) != Some(pressed) {
            return None;
        }
        // A click too quick to be seen still gets its little bounce.
        if self.buttons[pressed].press.v > 0.97 {
            self.buttons[pressed].press.u -= if pressed <= GEAR { 4.0 } else { 1.5 };
        }
        match pressed {
            i if i < GEAR => self.change(ORDER[i % ROW_COUNT], if i < ROW_COUNT { -1 } else { 1 }),
            GEAR => {
                crate::open_settings();
                self.close();
                None
            }
            PAUSE => Some((CMD_PAUSE, 0)),
            CHECK => Some((CMD_CHECK, 0)),
            UPDATE => Some((CMD_UPDATE, 0)),
            QUIT => {
                self.close();
                Some((CMD_QUIT, 0))
            }
            CLOSE => {
                self.close();
                None
            }
            _ => None,
        }
    }

    fn change(&mut self, i: usize, direction: i32) -> Option<Command> {
        // On battery the value may come from a list of its own, with other choices.
        let choices = CHOICES[self.state.slot(i)];
        let at = choices.iter().position(|&v| v == self.setting(i)).unwrap_or(0) as i32;
        let Some(&next) = choices.get((at + direction) as usize) else {
            // Already at the end: a small nudge says so.
            self.nudges[i].u += direction as f32 * 220.0;
            return None;
        };
        let slot = self.state.slot(i);
        self.pending[slot] = Some((next, 1.0));
        self.set_value(i, direction as f32);
        let total = self.sleeps_after();
        self.total.set(&total, direction as f32);
        Some((CMD_SET + slot, next))
    }

    /// Scale, and offset of the window's content, for the current point of the opening motion.
    pub fn transform(&self, dpi: f32) -> (f32, f32, f32) {
        let o = self.open.v;
        let k = 0.97 + 0.03 * o;
        let x = MARGIN + 0.86 * WIDTH * (1.0 - k);
        let y = MARGIN + HEIGHT * (1.0 - k) + (1.0 - o) * 10.0;
        (dpi * k, dpi * x, dpi * y)
    }

    pub fn alpha(&self) -> f32 {
        (self.open.v * 1.35).clamp(0.0, 1.0)
    }

    /// Draws the parts asked for. With ALL the canvas must have been cleared.
    pub fn draw(&mut self, c: &mut Canvas, p: &Palette, light: bool, parts: u8) {
        if parts & (ALL | HEAD) != 0 {
            self.drawn_fill = self.fill.v * 300.0;
        }
        self.drawn_key = self.key();
        if parts & ALL != 0 {
            self.arriving = !self.open.settled();
            shadow(c, WIDTH, HEIGHT, 12.0, if light { 0.007 } else { 0.028 });
            c.fill(0.0, 0.0, WIDTH, HEIGHT, 12.0, p.panel);
            c.outline(0.5, 0.5, WIDTH - 1.0, HEIGHT - 1.0, 11.5, 1.0, p.line);
            self.head(c, p);
            self.rows(c, p);
            self.foot(c, p);
            return;
        }
        // Each region lies inside the rounded corners, so repainting it leaves the edges alone.
        for (part, x, y, w, h) in [(HEAD, 12.0, 12.0, 316.0, 85.0), (ROWS_PART, 1.0, 97.0, 338.0, 369.0), (FOOT, 8.0, 466.0, 324.0, 44.0)] {
            if parts & part != 0 {
                c.clip(x, y, w, h);
                c.fill(x, y, w, h, 0.0, p.panel);
                match part {
                    HEAD => self.head(c, p),
                    ROWS_PART => self.rows(c, p),
                    _ => self.foot(c, p),
                }
                c.unclip();
            }
        }
    }

    fn head(&self, c: &mut Canvas, p: &Palette) {
        self.finder.draw(c, p, 20.0, 20.0, 56.0);
        let title = if self.state.lid_paused() { p.amber } else { p.text };
        self.title.draw(c, 92.0, 38.0, title);
        self.pre.draw(c, 92.0, 60.0, p.mute);
        let after = 92.0 + c.measure(self.pre.current(), Font::Small) + 4.0;
        self.num.draw(c, after, 60.0, p.mute);

        let close = &self.buttons[CLOSE];
        let (x, y) = (close.rect[0] + 14.0, close.rect[1] + 14.0);
        let hover = close.hover.v.clamp(0.0, 1.0);
        c.zoom(close.press.v, x, y);
        c.fill(x - 14.0, y - 14.0, 28.0, 28.0, 14.0, p.raise.alpha(hover));
        let color = p.mute.mix(p.text, hover);
        c.stroke(&[Seg::Move(x - 4.0, y - 4.0), Seg::Line(x + 4.0, y + 4.0)], 1.5, color);
        c.stroke(&[Seg::Move(x + 4.0, y - 4.0), Seg::Line(x - 4.0, y + 4.0)], 1.5, color);
        c.zoom(1.0, 0.0, 0.0);

        let gear = &self.buttons[GEAR];
        let (x, y) = (gear.rect[0] + 14.0, gear.rect[1] + 14.0);
        let hover = gear.hover.v.clamp(0.0, 1.0);
        c.zoom(gear.press.v, x, y);
        c.fill(x - 14.0, y - 14.0, 28.0, 28.0, 14.0, p.raise.alpha(hover));
        gear_icon(c, x, y, hover * 45.0, p.mute.mix(p.text, hover));
        c.zoom(1.0, 0.0, 0.0);

        // The line: counting down, or sweeping while the camera looks.
        c.fill(20.0, 92.0, 300.0, 2.0, 1.0, p.line);
        let (at, speed, _) = sweep(self.finder.camera_age());
        let m = self.travel.v.clamp(0.0, 1.0);
        let dash = 0.14 + 0.2 * speed;
        let width = lerp(self.fill.v.clamp(0.0, 1.0), dash, m);
        if width > 0.003 {
            let color = p.sub.mix(p.amber, self.finder.warm()).mix(p.lamp, self.finder.lamp());
            c.fill(20.0 + at * (1.0 - dash) * m * 300.0, 92.0, width * 300.0, 2.0, 1.0, color);
        }

    }

    fn rows(&self, c: &mut Canvas, p: &Palette) {
        if self.row_on.v > 0.01 {
            c.fill(8.0, self.row_y.v, WIDTH - 16.0, ROW, 8.0, p.raise.alpha(0.65 * self.row_on.v));
        }

        let video = row_top(VIDEO_ROW) - HEADING;
        c.fill(20.0, video + 6.0, WIDTH - 40.0, 1.0, 0.0, p.line);
        c.text("While a video plays", Font::SmallBold, 20.0, video + 20.0, p.sub);

        for (row, &i) in ORDER.iter().enumerate() {
            let middle = row_top(row) + ROW / 2.0;
            c.text(LABELS[i], Font::Body, 20.0, middle, p.sub);
            let nudge = self.nudges[i].v;
            for (b, plus) in [(row, false), (ROW_COUNT + row, true)] {
                let button = &self.buttons[b];
                let (x, y) = (button.rect[0] + 14.0 + nudge, button.rect[1] + 14.0);
                let hover = button.hover.v.clamp(0.0, 1.0);
                c.zoom(button.press.v, x, y);
                c.fill(x - 14.0, y - 14.0, 28.0, 28.0, 14.0, p.line.alpha(hover));
                let choices = CHOICES[self.state.slot(i)];
                let at = choices.iter().position(|&v| v == self.setting(i)).unwrap_or(0);
                let end = if plus { at + 1 == choices.len() } else { at == 0 };
                let color = p.mute.mix(p.text, hover).alpha(if end { 0.35 } else { 1.0 });
                if worded(i) {
                    let way = if plus { 1.0 } else { -1.0 };
                    c.stroke(&[Seg::Move(x - 1.75 * way, y - 3.5), Seg::Line(x + 1.75 * way, y), Seg::Line(x - 1.75 * way, y + 3.5)], 1.5, color);
                } else {
                    c.stroke(&[Seg::Move(x - 3.5, y), Seg::Line(x + 3.5, y)], 1.5, color);
                    if plus {
                        c.stroke(&[Seg::Move(x, y - 3.5), Seg::Line(x, y + 3.5)], 1.5, color);
                    }
                }
                c.zoom(1.0, 0.0, 0.0);
            }
            let text = if worded(i) { self.words[i].current() } else { self.values[i].text() };
            let left = 252.0 + nudge - c.measure(text, Font::Body) / 2.0;
            if worded(i) {
                self.words[i].draw(c, left, middle, p.text);
            } else {
                self.values[i].draw(c, left, middle, p.text);
            }
        }

        c.fill(0.0, 420.0, WIDTH, 1.0, 0.0, p.line);
        if self.state.lid_paused() {
            // No promise of sleep while nothing is being checked.
            let note = "Not checking while the lid is closed";
            let x = (WIDTH - c.measure(note, Font::Small)) / 2.0;
            c.text(note, Font::Small, x, 443.0, p.amber);
            c.fill(0.0, 465.0, WIDTH, 1.0, 0.0, p.line);
            return;
        }
        if self.state.update != 0 {
            self.update_button(c, p);
            c.fill(0.0, 465.0, WIDTH, 1.0, 0.0, p.line);
            return;
        }
        let before = format!("{} about", action_words(self.state.get(ACTION)).1);
        let after_text = if self.state.on_battery != 0 && self.state.settings[BATTERY] != 0 {
            "after you leave, on battery"
        } else {
            "after you leave"
        };
        let a = c.measure(&before, Font::Small);
        let b = c.measure(self.total.text(), Font::SmallBold);
        let x = (WIDTH - a - b - c.measure(after_text, Font::Small) - 8.0) / 2.0;
        c.text(&before, Font::Small, x, 443.0, p.mute);
        self.total.draw(c, x + a + 4.0, 443.0, p.text);
        c.text(after_text, Font::Small, x + a + b + 8.0, 443.0, p.mute);

        c.fill(0.0, 465.0, WIDTH, 1.0, 0.0, p.line);
    }

    fn update_button(&self, c: &mut Canvas, p: &Palette) {
        let button = &self.buttons[UPDATE];
        let [x, y, w, h] = button.rect;
        let hover = button.hover.v.clamp(0.0, 1.0);
        let label = match self.state.updating {
            UPDATE_DOWNLOADING => "Downloading the update...".into(),
            UPDATE_FAILED => "Update failed. Try again".into(),
            _ => format!("Update to {}", offer_text(self.state.update, self.state.update_build)),
        };
        c.zoom(button.press.v, x + w / 2.0, y + h / 2.0);
        c.fill(x, y, w, h, h / 2.0, p.raise.alpha(0.6 + 0.4 * hover));
        c.text(&label, Font::SmallBold, x + (w - c.measure(&label, Font::SmallBold)) / 2.0, y + h / 2.0, p.text);
        c.zoom(1.0, 0.0, 0.0);
    }

    fn foot(&self, c: &mut Canvas, p: &Palette) {
        for i in 0..3 {
            let button = &self.buttons[PAUSE + i];
            let [x, y, w, h] = button.rect;
            let hover = button.hover.v.clamp(0.0, 1.0);
            let color = p.sub.mix(p.text, hover);
            c.zoom(button.press.v, x + w / 2.0, y + h / 2.0);
            c.fill(x, y, w, h, 8.0, p.raise.alpha(hover));
            let label = match i {
                0 => self.pause_word.current(),
                1 => "Check now",
                _ => "Quit",
            };
            let left = x + (w - 24.0 - c.measure(label, Font::Body)) / 2.0;
            let top = y + h / 2.0 - 8.0;
            match i {
                0 => self.pause_icon(c, left, top, color),
                1 => self.spin_icon(c, left, top, color),
                _ => {
                    c.stroke(&[Seg::Move(left + 8.0, top + 2.0), Seg::Line(left + 8.0, top + 7.5)], 1.5, color);
                    c.stroke(&[Seg::Move(left + 4.5, top + 4.2), Seg::Arc(5.5, left + 11.5, top + 4.2, false, true)], 1.5, color);
                }
            }
            if i == 0 {
                self.pause_word.draw(c, left + 24.0, y + h / 2.0, color);
            } else {
                c.text(label, Font::Body, left + 24.0, y + h / 2.0, color);
            }
            c.zoom(1.0, 0.0, 0.0);
        }
    }

    /// Two bars that fold into a triangle when paused.
    fn pause_icon(&self, c: &mut Canvas, x: f32, y: f32, color: crate::canvas::Rgba) {
        const BARS: [[f32; 8]; 2] =
            [[4.5, 3.5, 6.0, 3.5, 6.0, 12.5, 4.5, 12.5], [10.0, 3.5, 11.5, 3.5, 11.5, 12.5, 10.0, 12.5]];
        const PLAY: [[f32; 8]; 2] =
            [[5.0, 3.5, 8.5, 5.75, 8.5, 10.25, 5.0, 12.5], [8.5, 5.75, 12.0, 8.0, 12.0, 8.0, 8.5, 10.25]];
        // With the lid closed the button still says Pause, so it keeps its bars.
        let t = if self.state.lid_paused() { 0.0 } else { self.finder.paused() };
        for (bar, play) in BARS.iter().zip(PLAY) {
            let at = |i: usize| (x + lerp(bar[i * 2], play[i * 2], t), y + lerp(bar[i * 2 + 1], play[i * 2 + 1], t));
            let (a, b, d, e) = (at(0), at(1), at(2), at(3));
            let path = [
                Seg::Move(a.0, a.1),
                Seg::Line(b.0, b.1),
                Seg::Line(d.0, d.1),
                Seg::Line(e.0, e.1),
                Seg::Line(a.0, a.1),
            ];
            c.solid(&path, color);
            c.stroke(&path, 1.5, color);
        }
    }

    fn spin_icon(&self, c: &mut Canvas, x: f32, y: f32, color: crate::canvas::Rgba) {
        let (sin, cos) = self.spin.v.to_radians().sin_cos();
        let turn = |px: f32, py: f32| {
            let (dx, dy) = (px - 8.0, py - 8.0);
            (x + 8.0 + dx * cos - dy * sin, y + 8.0 + dx * sin + dy * cos)
        };
        let (a, b) = (turn(13.5, 8.0), turn(11.8, 4.0));
        c.stroke(&[Seg::Move(a.0, a.1), Seg::Arc(5.5, b.0, b.1, true, true)], 1.5, color);
        let (d, e, f) = (turn(13.5, 2.0), turn(13.5, 5.0), turn(10.5, 5.0));
        c.stroke(&[Seg::Move(d.0, d.1), Seg::Line(e.0, e.1), Seg::Line(f.0, f.1)], 1.5, color);
    }
}

/// A cog, turned by `degrees`.
pub fn gear_icon(c: &mut Canvas, x: f32, y: f32, degrees: f32, color: crate::canvas::Rgba) {
    let at = |angle: f32, r: f32| {
        let (sin, cos) = (angle + degrees).to_radians().sin_cos();
        (x + r * cos, y + r * sin)
    };
    for tooth in 0..8 {
        let angle = tooth as f32 * 45.0;
        let (a, b) = (at(angle, 5.2), at(angle, 7.0));
        c.stroke(&[Seg::Move(a.0, a.1), Seg::Line(b.0, b.1)], 2.2, color);
    }
    c.circle(x, y, 4.6, 1.5, color);
    c.circle(x, y, 1.5, 1.2, color);
}

/// A soft shadow made of a few faint rounded rectangles.
pub fn shadow(c: &mut Canvas, width: f32, height: f32, radius: f32, strength: f32) {
    let black = crate::canvas::Rgba(0.0, 0.0, 0.0, strength);
    for i in 1..=10 {
        let grow = i as f32 * 2.0;
        c.fill(-grow, 6.0 - grow, width + 2.0 * grow, height + 2.0 * grow, radius + grow, black);
    }
}
