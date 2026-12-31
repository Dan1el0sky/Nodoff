// Copyright (C) 2026 Dan1el0sky
// SPDX-License-Identifier: GPL-3.0-only

//! The panel that pops out of the tray: status, the three everyday settings, pause, check now,
//! quit. Everything else is behind the gear.

use windows::Win32::UI::Input::KeyboardAndMouse::{VIRTUAL_KEY, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SPACE, VK_TAB, VK_UP};

use crate::canvas::{Canvas, Font, Palette, Seg};
use crate::motion::{lerp, sweep, Finder, Odo, Spring, Swap, STEP};
use crate::power;
use crate::shared::*;
use crate::ui::step_mark;

pub const WIDTH: f32 = 340.0;
pub const HEIGHT: f32 = 354.0;
/// Transparent room around the panel for its shadow.
pub const MARGIN: f32 = 24.0;

const ROW_COUNT: usize = 3;
/// The setting on each row, and its name.
const ORDER: [usize; ROW_COUNT] = [EVERY, WARN, ACTION];
const LABELS: [&str; ROW_COUNT] = ["Check when idle for", "Warning countdown", "If you walk away"];
const ROWS: f32 = 126.0;
/// The middle of the heading over the rows: clear of the line above and of the first row.
const HEADING: f32 = 116.0;
const ROW: f32 = 40.0;
/// The line under the rows, the middle of what is said below it, and the line under that.
const RULE: f32 = ROWS + ROW_COUNT as f32 * ROW + 8.0;
const NOTICE: f32 = RULE + 23.0;
const FOOT_RULE: f32 = RULE + 45.0;
const FOOT_Y: f32 = FOOT_RULE + 9.0;
const FOOT_W: f32 = 104.67;
/// The pauses on offer take the place of the three buttons: where each starts, and its width.
const CHIPS: [(f32, f32); 4] = [(8.0, 70.0), (82.0, 54.0), (140.0, 54.0), (198.0, 134.0)];
const GEAR: usize = 2 * ROW_COUNT;
const PAUSE: usize = GEAR + 1;
const CHECK: usize = GEAR + 2;
const QUIT: usize = GEAR + 3;
const CLOSE: usize = GEAR + 4;
const UPDATE: usize = GEAR + 5;
const CHIP: usize = GEAR + 6;
const UPDATE_BOX: [f32; 4] = [40.0, NOTICE - 13.0, 260.0, 26.0];
/// How long "Quit now?" waits for the second press.
const SURE_MS: u64 = 3000;

/// Where a row starts.
fn row_top(row: usize) -> f32 {
    ROWS + row as f32 * ROW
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
    if s >= 60 && s % 60 == 0 {
        format!("{} min", s / 60)
    } else {
        format!("{s} s")
    }
}

/// Settings whose values are numbers: they roll, with − and +. The others are words, which
/// cross-fade with arrows.
pub fn numeric(setting: usize) -> bool {
    matches!(setting, EVERY | VIDEO | WARN | BATTERY_EVERY | BATTERY_WARN)
}

pub fn action_name(action: u32) -> &'static str {
    ["Sleep", "Hibernate", "Lock", "Screen off"][action.min(3) as usize]
}

/// How a setting's value reads.
pub fn value_text(setting: usize, value: u32) -> String {
    match setting {
        DIM | VIDEO_DIM | BATTERY_DIM => ["Never", "Warning only", "Every check"][value.min(2) as usize].into(),
        SHOW | VIDEO_SHOW | BATTERY_SHOW | OTHERS => ["Warning only", "Every check"][value.min(1) as usize].into(),
        ACTION | BATTERY_ACTION => action_name(value).into(),
        DISTANCE => ["Close", "Normal", "Far"][value.min(2) as usize].into(),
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
        NOBODY if state.hint == HINT_MOVE_IN => ("Move into view", "Only part of your face is in view", false),
        NOBODY if counting => ("Nobody seen", "Trying again in", true),
        NOBODY => ("Nobody seen", "No face in front of the camera", false),
        WARNING => ("Still nobody", action_words(state.get(ACTION)).0, true),
        PAUSED if state.gaming != 0 => ("Paused", "While you play", false),
        PAUSED if !counting => ("Lid is closed", "Plug in a webcam to keep checking", false),
        PAUSED if state.until.saturating_sub(state.since) > ENDLESS_MS => ("Paused", "Until you resume", false),
        PAUSED => ("Paused", "Resumes in", true),
        UNAVAILABLE => {
            let (title, line) = unavailable_words(state.why);
            (title, line, false)
        }
        _ if active => ("Ready", "Camera off while you're active", false),
        _ if !counting => ("Ready", "Camera off", false),
        _ if state.screen_kept_on != 0 => ("Ready", "Screen kept on. Next check in", true),
        _ => ("Ready", "Camera off. Next check in", true),
    }
}

pub fn remaining(state: &State, now: u64) -> u64 {
    state.until.saturating_sub(now)
}

/// What stands between the two lines above the buttons.
#[derive(Clone, Copy, PartialEq)]
enum Notice {
    /// "Sleeps about 43 s after you leave".
    Sentence,
    Lid,
    Update,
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
    quit_word: Swap,
    fill: Spring,
    travel: Spring,
    spin: Spring,
    row_y: Spring,
    row_on: Spring,
    nudges: [Spring; COUNT],
    /// Fades in what is said under the rows, and the buttons, when either changes.
    notice_in: Spring,
    foot_in: Spring,
    notice: Notice,
    buttons: Vec<Button>,
    hovered: Option<usize>,
    pressed: Option<usize>,
    /// Where the keyboard is, as a button's place, or a row's. None until it is used.
    focus: Option<usize>,
    drawn_focus: Option<usize>,
    /// What a screen reader was last told.
    told: Option<String>,
    state: State,
    now: u64,
    /// A change sent to the tray program and not yet reflected back, and until when to show it.
    pending: [Option<(u32, u64)>; COUNT],
    /// The pauses are on offer in place of the buttons.
    choosing: bool,
    /// Until when a second press of Quit quits.
    sure_until: u64,
    /// What this PC can do when nobody is there.
    actions: Vec<u32>,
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
        for (x, w) in CHIPS {
            buttons.push(button(x, FOOT_Y, w, 36.0));
        }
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
            quit_word: Swap::new(Font::Body),
            fill: Spring::new(0.0, 170.0, 24.0),
            travel: Spring::new(0.0, 170.0, 24.0),
            spin: Spring::new(0.0, 90.0, 17.0),
            row_y: Spring::new(ROWS, 520.0, 40.0),
            row_on: Spring::new(0.0, 300.0, 34.0),
            nudges: [Spring::new(0.0, 700.0, 18.0); COUNT],
            notice_in: Spring::new(1.0, 260.0, 32.0),
            foot_in: Spring::new(1.0, 260.0, 32.0),
            notice: Notice::Sentence,
            buttons,
            hovered: None,
            pressed: None,
            focus: None,
            drawn_focus: None,
            told: None,
            state: State::default(),
            now: 0,
            pending: [None; COUNT],
            choosing: false,
            sure_until: 0,
            actions: power::actions(),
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

    fn choices(&self, i: usize) -> Vec<u32> {
        match self.state.slot(i) {
            ACTION | BATTERY_ACTION => self.actions.clone(),
            slot => CHOICES[slot].to_vec(),
        }
    }

    fn set_value(&mut self, i: usize, direction: f32) {
        let text = value_text(i, self.setting(i));
        if numeric(i) {
            self.values[i].set(&text, direction);
        } else {
            self.words[i].set(&text);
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

    /// Whether Resume is on offer rather than Pause.
    fn paused(&self) -> bool {
        self.state.mode == PAUSED && self.state.gaming == 0 && self.state.until > self.state.since
    }

    /// Takes in the latest state, then moves everything on by `dt` seconds.
    pub fn advance(&mut self, dt: f32, state: State, now: u64, active: bool) {
        self.state = state;
        self.now = now;
        for (i, pending) in self.pending.iter_mut().enumerate() {
            if pending.is_some_and(|(value, until)| now >= until || state.settings[i] == value) {
                *pending = None;
            }
        }
        let active = active && state.mode == WATCHING;
        let (head, sub, counting) = words(&state, active);
        let left = remaining(&state, now);
        self.title.set(head);
        self.pre.set(sub);
        let number = if counting { countdown_text(left) } else { String::new() };
        let ticked = !number.is_empty() && number != self.num.text();
        self.num.set(&number, -1.0);
        for i in ORDER {
            self.set_value(i, 1.0);
        }
        let total = self.sleeps_after();
        self.total.set(&total, 1.0);
        self.pause_word.set(if self.paused() { "Resume" } else { "Pause" });
        self.quit_word.set(if now < self.sure_until { "Quit now?" } else { "Quit" });

        let notice = match () {
            _ if state.lid_paused() => Notice::Lid,
            _ if state.update != 0 => Notice::Update,
            _ => Notice::Sentence,
        };
        if notice != self.notice {
            self.notice = notice;
            self.notice_in.snap(0.0);
            self.notice_in.t = 1.0;
        }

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
            self.notice_in.snap(1.0);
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
        self.quit_word.step();
        for s in [&mut self.fill, &mut self.travel, &mut self.spin, &mut self.row_y, &mut self.row_on, &mut self.notice_in, &mut self.foot_in] {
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
            || !self.notice_in.settled()
            || self.values.iter().any(Odo::moving)
            || self.words.iter().any(Swap::moving)
            || self.total.moving()
        {
            parts |= ROWS_PART;
        }
        if !self.spin.settled()
            || !self.foot_in.settled()
            || self.pause_word.moving()
            || self.quit_word.moving()
            || self.buttons[PAUSE..=QUIT].iter().chain(&self.buttons[CHIP..]).any(busy)
        {
            parts |= FOOT;
        }
        if self.key_of_look() != self.drawn_key || self.focus != self.drawn_focus {
            parts |= HEAD | ROWS_PART | FOOT;
        }
        parts
    }

    /// What has to be painted afresh when it changes, in one number.
    fn key_of_look(&self) -> u64 {
        u64::from(self.state.mode)
            | u64::from(self.state.camera) << 8
            | u64::from(self.state.slot(EVERY) != EVERY) << 16
            | u64::from(self.state.get(ACTION)) << 24
            | u64::from(self.state.lid_paused()) << 32
            | u64::from(self.choosing) << 34
            | u64::from(self.state.update) << 36
            | u64::from(self.state.updating) << 62
            ^ u64::from(self.state.update_build).rotate_left(40)
    }

    /// Whether a button can be pressed as things stand.
    fn there(&self, i: usize) -> bool {
        match i {
            UPDATE => self.offers_update(),
            PAUSE | CHECK | QUIT => !self.choosing,
            i if i >= CHIP => self.choosing,
            _ => true,
        }
    }

    fn at(&self, x: f32, y: f32) -> Option<usize> {
        self.buttons.iter().enumerate().position(|(i, b)| {
            let [bx, by, w, h] = b.rect;
            self.there(i) && x >= bx && x < bx + w && y >= by && y < by + h
        })
    }

    /// The row the mouse is over, if any.
    fn row_at(x: f32, y: f32) -> Option<usize> {
        let row = (0..ROW_COUNT).find(|&row| y >= row_top(row) && y < row_top(row) + ROW)?;
        (x >= 8.0 && x < WIDTH - 8.0).then_some(row)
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
        match at.and_then(|(x, y)| Self::row_at(x, y)).map(row_top) {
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

    /// The places the keyboard goes through, in order. A row stands for its two buttons.
    fn stops(&self) -> Vec<usize> {
        let mut stops: Vec<usize> = vec![GEAR, CLOSE];
        stops.extend(0..ROW_COUNT);
        stops.extend(self.offers_update().then_some(UPDATE));
        if self.choosing {
            stops.extend(CHIP..CHIP + PAUSES.len());
        } else {
            stops.extend([PAUSE, CHECK, QUIT]);
        }
        stops
    }

    pub fn key(&mut self, key: u16, shift: bool) -> Option<Command> {
        let stops = self.stops();
        let at = self.focus.and_then(|f| stops.iter().position(|&s| s == f));
        let row = self.focus.filter(|&f| f < ROW_COUNT);
        let way: i32 = match VIRTUAL_KEY(key) {
            VK_ESCAPE if self.choosing => {
                self.choose(false);
                self.focus = self.focus.map(|_| PAUSE);
                return None;
            }
            VK_ESCAPE => {
                self.close();
                return None;
            }
            VK_TAB if shift => -1,
            VK_TAB | VK_DOWN => 1,
            VK_UP => -1,
            side @ (VK_LEFT | VK_RIGHT) => {
                let way = if side == VK_RIGHT { 1 } else { -1 };
                if let Some(row) = row {
                    return self.change(ORDER[row], way);
                }
                way
            }
            VK_RETURN | VK_SPACE => {
                let button = stops[at?];
                if row.is_some() {
                    return None;
                }
                let command = self.act(button);
                // Onto the usual length, and back again after one is picked.
                if button == PAUSE && self.choosing {
                    self.focus = Some(CHIP + 1);
                } else if button >= CHIP {
                    self.focus = Some(PAUSE);
                }
                return command;
            }
            _ => return None,
        };
        let next = match at {
            Some(at) => (at as i32 + way).rem_euclid(stops.len() as i32) as usize,
            None if way > 0 => 0,
            None => stops.len() - 1,
        };
        self.focus = Some(stops[next]);
        None
    }

    /// What a screen reader should be told: first how things stand, then the place the keyboard is
    /// on whenever that or its value changes.
    pub fn news(&mut self) -> Option<String> {
        let now = match self.focus {
            None if self.told.is_some() => return None,
            None => format!("Nodoff. {}. {} {}", self.title.current(), self.pre.current(), self.num.text()).trim_end().to_string(),
            Some(row) if row < ROW_COUNT => format!("{}, {}", LABELS[row], value_text(ORDER[row], self.setting(ORDER[row]))),
            Some(GEAR) => "Settings, button".into(),
            Some(CLOSE) => "Close, button".into(),
            Some(UPDATE) => format!("Update to {}, button", offer_text(self.state.update, self.state.update_build)),
            Some(PAUSE) => format!("{}, button", self.pause_word.current()),
            Some(CHECK) => "Check now, button".into(),
            Some(QUIT) if self.now < self.sure_until => "Quit now? Press again to quit".into(),
            Some(QUIT) => "Quit, button".into(),
            Some(chip) => format!("Pause {}, button", PAUSES.get(chip.wrapping_sub(CHIP))?.2.to_lowercase()),
        };
        if self.told.as_ref() == Some(&now) {
            return None;
        }
        self.told = Some(now.clone());
        Some(now)
    }

    /// The outline round the keyboard's place, if it is one of `places`.
    fn ring(&self, c: &mut Canvas, p: &Palette, places: &[usize]) {
        let Some(at) = self.focus.filter(|f| places.contains(f)) else { return };
        let [x, y, w, h] = if at < ROW_COUNT { [8.0, row_top(at), WIDTH - 16.0, ROW] } else { self.buttons[at].rect };
        c.outline(x, y, w, h, 8.0, 2.0, p.text);
    }

    pub fn press(&mut self, x: f32, y: f32) {
        self.focus = None;
        self.pressed = self.at(x, y);
        if let Some(i) = self.pressed {
            self.buttons[i].press.t = if i <= GEAR || i == CLOSE { 0.8 } else { 0.94 };
        } else if self.choosing {
            // A click beside the pauses takes the offer back.
            self.choose(false);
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
        self.act(pressed)
    }

    /// One notch of the mouse wheel over a row: up is more.
    pub fn wheel(&mut self, x: f32, y: f32, up: bool) -> Option<Command> {
        let row = Self::row_at(x, y)?;
        self.change(ORDER[row], if up { 1 } else { -1 })
    }

    fn choose(&mut self, choosing: bool) {
        self.choosing = choosing;
        self.foot_in.snap(0.0);
        self.foot_in.t = 1.0;
        // What was under the mouse is gone.
        if let Some(old) = self.hovered.take() {
            self.buttons[old].hover.snap(0.0);
        }
    }

    fn act(&mut self, i: usize) -> Option<Command> {
        // A click too quick to be seen still gets its little bounce.
        if self.buttons[i].press.v > 0.97 {
            self.buttons[i].press.u -= if i <= GEAR { 4.0 } else { 1.5 };
        }
        match i {
            i if i < GEAR => self.change(ORDER[i % ROW_COUNT], if i < ROW_COUNT { -1 } else { 1 }),
            GEAR => {
                crate::open_settings();
                self.close();
                None
            }
            PAUSE if self.paused() => Some((CMD_PAUSE, 0)),
            PAUSE => {
                self.choose(true);
                None
            }
            CHECK => Some((CMD_CHECK, 0)),
            UPDATE => Some((CMD_UPDATE, 0)),
            QUIT if self.now < self.sure_until => {
                self.close();
                Some((CMD_QUIT, 0))
            }
            // Quitting leaves the PC unwatched until it is started again, so it is asked twice.
            QUIT => {
                self.sure_until = self.now + SURE_MS;
                self.quit_word.set("Quit now?");
                None
            }
            CLOSE => {
                self.close();
                None
            }
            i if i >= CHIP => {
                self.choose(false);
                Some((CMD_PAUSE, PAUSES[i - CHIP].0))
            }
            _ => None,
        }
    }

    fn change(&mut self, i: usize, direction: i32) -> Option<Command> {
        // On battery the value may come from a list of its own, with other choices.
        let choices = self.choices(i);
        let at = choices.iter().position(|&v| v == self.setting(i)).unwrap_or(0) as i32;
        let Some(&next) = choices.get((at + direction) as usize) else {
            // Already at the end: a small nudge says so.
            self.nudges[i].u += direction as f32 * 220.0;
            return None;
        };
        let slot = self.state.slot(i);
        self.pending[slot] = Some((next, self.now + 1000));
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
        self.drawn_key = self.key_of_look();
        self.drawn_focus = self.focus;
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
        for (part, x, y, w, h) in [(HEAD, 12.0, 12.0, 316.0, 85.0), (ROWS_PART, 1.0, 97.0, 338.0, FOOT_RULE - 96.0), (FOOT, 8.0, FOOT_RULE + 1.0, 324.0, 44.0)] {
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
        // Less than this would only be a stray dot.
        if width > 0.01 {
            let color = p.sub.mix(p.amber, self.finder.warm()).mix(p.lamp, self.finder.lamp());
            c.fill(20.0 + at * (1.0 - dash) * m * 300.0, 92.0, width * 300.0, 2.0, 1.0, color);
        }
        self.ring(c, p, &[GEAR, CLOSE]);
    }

    fn rows(&self, c: &mut Canvas, p: &Palette) {
        // Which values these rows change.
        let battery = self.state.slot(EVERY) != EVERY;
        let (heading, color) = if battery { ("Settings on battery", p.amber) } else { ("Quick settings", p.sub) };
        c.text(heading, Font::SmallBold, 20.0, HEADING, color);

        if self.row_on.v > 0.01 {
            c.fill(8.0, self.row_y.v + 2.0, WIDTH - 16.0, ROW - 4.0, 8.0, p.raise.alpha(0.65 * self.row_on.v));
        }

        for (row, &i) in ORDER.iter().enumerate() {
            let middle = row_top(row) + ROW / 2.0;
            c.text(LABELS[row], Font::Body, 20.0, middle, p.sub);
            let nudge = self.nudges[i].v;
            let choices = self.choices(i);
            let at = choices.iter().position(|&v| v == self.setting(i)).unwrap_or(0);
            for (b, plus) in [(row, false), (ROW_COUNT + row, true)] {
                let button = &self.buttons[b];
                let (x, y) = (button.rect[0] + 14.0 + nudge, button.rect[1] + 14.0);
                let hover = button.hover.v.clamp(0.0, 1.0);
                c.zoom(button.press.v, x, y);
                c.fill(x - 14.0, y - 14.0, 28.0, 28.0, 14.0, p.line.alpha(hover));
                let end = if plus { at + 1 == choices.len() } else { at == 0 };
                let color = p.mute.mix(p.text, hover).alpha(if end { 0.35 } else { 1.0 });
                step_mark(c, x, y, if plus { 1.0 } else { -1.0 }, numeric(i), color);
                c.zoom(1.0, 0.0, 0.0);
            }
            let text = if numeric(i) { self.values[i].text() } else { self.words[i].current() };
            let left = 252.0 + nudge - c.measure(text, Font::Body) / 2.0;
            if numeric(i) {
                self.values[i].draw(c, left, middle, p.text);
            } else {
                self.words[i].draw(c, left, middle, p.text);
            }
        }

        c.fill(0.0, RULE, WIDTH, 1.0, 0.0, p.line);
        let fade = c.fade;
        c.fade = fade * self.notice_in.v.clamp(0.0, 1.0);
        match self.notice {
            // No promise of sleep while nothing is being checked.
            Notice::Lid => {
                let note = "Not checking while the lid is closed";
                let x = (WIDTH - c.measure(note, Font::Small)) / 2.0;
                c.text(note, Font::Small, x, NOTICE, p.amber);
            }
            Notice::Update => self.update_button(c, p),
            Notice::Sentence => {
                let before = format!("{} about", action_words(self.setting(ACTION)).1);
                let after = "after you leave";
                let a = c.measure(&before, Font::Small);
                let b = c.measure(self.total.text(), Font::SmallBold);
                let x = (WIDTH - a - b - c.measure(after, Font::Small) - 8.0) / 2.0;
                c.text(&before, Font::Small, x, NOTICE, p.mute);
                self.total.draw(c, x + a + 4.0, NOTICE, p.text);
                c.text(after, Font::Small, x + a + b + 8.0, NOTICE, p.mute);
            }
        }
        c.fade = fade;
        c.fill(0.0, FOOT_RULE, WIDTH, 1.0, 0.0, p.line);
        self.ring(c, p, &[0, 1, 2, UPDATE]);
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
        let fade = c.fade;
        c.fade = fade * self.foot_in.v.clamp(0.0, 1.0);
        if self.choosing {
            for (i, (_, label, _)) in PAUSES.iter().enumerate() {
                let button = &self.buttons[CHIP + i];
                let [x, y, w, h] = button.rect;
                let hover = button.hover.v.clamp(0.0, 1.0);
                c.zoom(button.press.v, x + w / 2.0, y + h / 2.0);
                c.fill(x, y, w, h, 8.0, p.raise.alpha(0.6 + 0.4 * hover));
                if p.contrast {
                    c.outline(x, y, w, h, 8.0, 1.0, p.text);
                }
                c.text(label, Font::Body, x + (w - c.measure(label, Font::Body)) / 2.0, y + h / 2.0, p.sub.mix(p.text, hover));
                c.zoom(1.0, 0.0, 0.0);
            }
        } else {
            for i in 0..3 {
                self.foot_button(c, p, i);
            }
        }
        c.fade = fade;
        self.ring(c, p, &[PAUSE, CHECK, QUIT, CHIP, CHIP + 1, CHIP + 2, CHIP + 3]);
    }

    fn foot_button(&self, c: &mut Canvas, p: &Palette, i: usize) {
        let button = &self.buttons[PAUSE + i];
        let [x, y, w, h] = button.rect;
        let hover = button.hover.v.clamp(0.0, 1.0);
        let sure = i == 2 && self.now < self.sure_until;
        let color = if sure { p.amber } else { p.sub.mix(p.text, hover) };
        c.zoom(button.press.v, x + w / 2.0, y + h / 2.0);
        c.fill(x, y, w, h, 8.0, p.raise.alpha(hover));
        let label = match i {
            0 => self.pause_word.current(),
            1 => "Check now",
            _ => self.quit_word.current(),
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
        match i {
            0 => self.pause_word.draw(c, left + 24.0, y + h / 2.0, color),
            1 => c.text(label, Font::Body, left + 24.0, y + h / 2.0, color),
            _ => self.quit_word.draw(c, left + 24.0, y + h / 2.0, color),
        }
        c.zoom(1.0, 0.0, 0.0);
    }

    /// Two bars that fold into a triangle when paused.
    fn pause_icon(&self, c: &mut Canvas, x: f32, y: f32, color: crate::canvas::Rgba) {
        const BARS: [[f32; 8]; 2] =
            [[4.5, 3.5, 6.0, 3.5, 6.0, 12.5, 4.5, 12.5], [10.0, 3.5, 11.5, 3.5, 11.5, 12.5, 10.0, 12.5]];
        const PLAY: [[f32; 8]; 2] =
            [[5.0, 3.5, 8.5, 5.75, 8.5, 10.25, 5.0, 12.5], [8.5, 5.75, 12.0, 8.0, 12.0, 8.0, 8.5, 10.25]];
        // The icon matches the word: bars while the button says Pause.
        let t = if self.paused() { self.finder.paused() } else { 0.0 };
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_read_the_same_everywhere() {
        assert_eq!([seconds(30), seconds(60), seconds(300)], ["30 s", "1 min", "5 min"]);
        let left = [45_000, 600_000, 3_600_000, 5_400_000].map(countdown_text);
        assert_eq!(left, ["45 s", "10 min", "1 h", "1 h 30 min"]);
    }
}
