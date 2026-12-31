// Copyright (C) 2026 Dan1el0sky
// SPDX-License-Identifier: GPL-3.0-only

//! The window behind the gear, with every setting: the everyday ones, what shows on screen,
//! separate settings on battery, and updates and tools.

use std::sync::mpsc::Receiver;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::canvas::{Canvas, Font, Palette};
use crate::motion::Spring;
use crate::panel::{numeric, value_text};
use crate::shared::*;
use crate::ui::{Stepper, Ui};
use crate::window::{Dirty, Scene};
use crate::{cameras, power};

pub const WIDTH: f32 = 400.0;
pub const HEIGHT: f32 = 478.0;
const ROW: f32 = 40.0;
const TOP: f32 = 110.0;

const CLOSE: u32 = 1;
const SIGN_IN: u32 = 4;
const SEPARATE: u32 = 5;
const TEST: u32 = 6;
const SETUP: u32 = 7;
const PLAYING: u32 = 8;
const UPDATING: u32 = 9;
const TICKING: u32 = 11;
/// The tabs: this plus the tab's place.
const TAB: u32 = 20;
const TABS: [&str; 4] = ["General", "Popup", "On battery", "More"];
const CHECK_UPDATES: u32 = 30;
/// Steppers: the left button, with the right one after it. The camera's comes first, then one pair
/// for each setting.
const CAMERA_ROW: u32 = 40;
const SETTING_ROWS: u32 = 100;

const BATTERY_SETTINGS: [(usize, &str); 5] = [
    (BATTERY_EVERY, "Check when idle for"),
    (BATTERY_WARN, "Warning countdown"),
    (BATTERY_ACTION, "If you walk away"),
    (BATTERY_SHOW, "Show the popup"),
    (BATTERY_DIM, "Dim the screen"),
];

/// What the update button says, and what pressing it asks for, if anything.
fn version_label() -> String {
    match dev_build() {
        Some((pull_request, build)) => format!("v{VERSION} development, PR {pull_request} build {build}"),
        None => format!("v{VERSION}"),
    }
}

fn update_button(state: &State) -> (String, Option<usize>) {
    if state.updating == UPDATE_DOWNLOADING {
        return ("Downloading the update...".into(), None);
    }
    if state.update != 0 {
        let label = match state.updating {
            UPDATE_FAILED => "Update failed. Try again".into(),
            _ => format!("Update to {}", offer_text(state.update, state.update_build)),
        };
        return (label, Some(CMD_UPDATE));
    }
    let (label, command) = match state.check {
        CHECK_RUNNING => ("Checking...", None),
        CHECK_CURRENT if dev_build().is_some() => ("You have the latest build", Some(CMD_CHECK_UPDATE)),
        CHECK_CURRENT => ("You have the latest version", Some(CMD_CHECK_UPDATE)),
        CHECK_FAILED => ("Could not check. Try again", Some(CMD_CHECK_UPDATE)),
        _ if dev_build().is_some() => ("Check for development updates", Some(CMD_CHECK_UPDATE)),
        _ => ("Check for updates now", Some(CMD_CHECK_UPDATE)),
    };
    (label.into(), command)
}

/// How long ago GitHub last answered. Both times are in seconds since 1970.
fn last_checked(then: u64, now: u64) -> String {
    let ago = now.saturating_sub(then);
    let (number, unit) = match ago {
        _ if then == 0 => return "Not checked yet".into(),
        0..=59 => return "Last checked just now".into(),
        60..=3599 => (ago / 60, "minute"),
        3600..=86_399 => (ago / 3600, "hour"),
        _ => (ago / 86_400, "day"),
    };
    format!("Last checked {number} {unit}{} ago", if number == 1 { "" } else { "s" })
}

fn seconds_since_1970() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// The settings as the tray program has them, with changes just sent laid over them.
pub struct Values {
    state: State,
    /// A value sent and not yet reflected back, and until when to show it.
    pending: [Option<(u32, u64)>; COUNT],
    autostart: Option<(bool, u64)>,
    now: u64,
    /// What each action list offers on this PC.
    actions: Vec<u32>,
}

/// How long a change is shown before the tray program's word is taken again.
const PENDING_MS: u64 = 1000;

impl Values {
    pub fn new() -> Values {
        Values {
            state: State { settings: DEFAULTS, ..State::default() },
            pending: [None; COUNT],
            autostart: None,
            now: 0,
            actions: power::actions(),
        }
    }

    pub fn update(&mut self, state: State, now: u64) {
        self.state = state;
        self.now = now;
        for (i, pending) in self.pending.iter_mut().enumerate() {
            if pending.is_some_and(|(value, until)| now >= until || state.settings[i] == value) {
                *pending = None;
            }
        }
        if self.autostart.is_some_and(|(on, until)| now >= until || (state.autostart != 0) == on) {
            self.autostart = None;
        }
    }

    pub fn get(&self, setting: usize) -> u32 {
        self.pending[setting].map_or(self.state.settings[setting], |p| p.0)
    }

    pub fn on_battery(&self) -> bool {
        self.state.on_battery != 0
    }

    pub fn signs_in(&self) -> bool {
        self.autostart.map_or(self.state.autostart != 0, |p| p.0)
    }

    pub fn toggle_sign_in(&mut self) {
        self.autostart = Some((!self.signs_in(), self.now + PENDING_MS));
        crate::send(CMD_AUTOSTART, 0);
    }

    pub fn set(&mut self, setting: usize, value: u32) {
        self.pending[setting] = Some((value, self.now + PENDING_MS));
        crate::send(CMD_SET + setting, value);
    }

    pub fn flip(&mut self, setting: usize) {
        let on = self.get(setting) == 0;
        self.set(setting, on.into());
    }

    fn choices(&self, setting: usize) -> Vec<u32> {
        if setting == ACTION || setting == BATTERY_ACTION {
            self.actions.clone()
        } else {
            CHOICES[setting].to_vec()
        }
    }

    /// Where the current value is in its list, and whether it is at either end.
    pub fn ends(&self, setting: usize) -> (bool, bool) {
        let choices = self.choices(setting);
        let at = choices.iter().position(|&v| v == self.get(setting)).unwrap_or(0);
        (at == 0, at + 1 == choices.len())
    }

    /// One step along the list, if there is one.
    pub fn step(&mut self, setting: usize, direction: i32) {
        let choices = self.choices(setting);
        let at = choices.iter().position(|&v| v == self.get(setting)).unwrap_or(0) as i32;
        if let Some(&next) = choices.get((at + direction) as usize) {
            self.set(setting, next);
        }
    }

    pub fn text(&self, setting: usize) -> String {
        value_text(setting, self.get(setting))
    }
}

pub struct Settings {
    ui: Ui,
    values: Values,
    tab: u32,
    /// Slides under the tab showing.
    marker: Spring,
    /// How far the tab's contents have arrived, and which way they came from.
    enter: Spring,
    way: f32,
    /// How bright the battery rows are: they fade in when separate settings are turned on.
    live: Spring,
    cameras: Vec<Pick>,
    listing: Option<Receiver<Vec<Pick>>>,
    pick: Option<Pick>,
    closing: bool,
    changed: bool,
    last: Option<State>,
    /// The "last checked" line, which changes as time passes.
    checked: String,
}

impl Settings {
    pub fn new() -> Settings {
        Settings {
            listing: Some(cameras::list()),
            pick: camera_pick(),
            ..Settings::with(Vec::new())
        }
    }

    /// Without asking for the cameras, for previews.
    pub fn with(cameras: Vec<Pick>) -> Settings {
        Settings {
            ui: Ui::default(),
            values: Values::new(),
            tab: 0,
            marker: Spring::new(0.0, 520.0, 40.0),
            enter: Spring::new(1.0, 260.0, 30.0),
            way: 1.0,
            live: Spring::new(0.0, 260.0, 32.0),
            cameras,
            listing: None,
            pick: None,
            closing: false,
            changed: true,
            last: None,
            checked: String::new(),
        }
    }

    #[cfg(feature = "preview")]
    pub fn show_tab(&mut self, tab: u32) {
        self.tab = tab;
        self.marker.snap(tab as f32);
    }

    fn turn_to(&mut self, tab: u32) {
        if tab != self.tab {
            self.way = if tab > self.tab { 1.0 } else { -1.0 };
            self.tab = tab;
            self.enter.snap(0.0);
            self.enter.t = 1.0;
        }
    }

    /// Where the pick is in "Automatic, then every camera". None for one that is not plugged in.
    fn camera_at(&self) -> Option<usize> {
        match &self.pick {
            None => Some(0),
            Some(pick) => self.cameras.iter().position(|c| c == pick).map(|i| i + 1),
        }
    }

    fn camera_name(&self) -> String {
        match &self.pick {
            None => "Automatic".into(),
            // Only once the list is in can one be known to be missing.
            Some(pick) if self.listing.is_none() && self.camera_at().is_none() => format!("{} (not connected)", pick.name),
            Some(pick) => pick.name.clone(),
        }
    }

    fn camera_ends(&self) -> (bool, bool) {
        match self.camera_at() {
            Some(at) => (at == 0, at == self.cameras.len()),
            // From a camera that is gone, left is back to Automatic.
            None => (false, self.cameras.is_empty()),
        }
    }

    fn step_camera(&mut self, direction: i32) {
        let next = match self.camera_at() {
            Some(at) => at as i32 + direction,
            None if direction < 0 => 0,
            None => 1,
        };
        if next < 0 || next as usize > self.cameras.len() {
            return;
        }
        self.pick = (next > 0).then(|| self.cameras[next as usize - 1].clone());
        save_camera_pick(self.pick.as_ref());
    }

    fn label(c: &mut Canvas, p: &Palette, middle: f32, label: &str) {
        c.text(label, Font::Body, 24.0, middle, p.sub);
    }

    /// A setting's name, and its value between two buttons.
    fn setting_row(&mut self, c: &mut Canvas, p: &Palette, top: f32, setting: usize, label: &str, live: bool) {
        let middle = top + ROW / 2.0;
        Self::label(c, p, middle, label);
        let value = self.values.text(setting);
        let stepper = Stepper {
            id: SETTING_ROWS + 2 * setting as u32,
            name: label,
            value: &value,
            from: 214.0,
            to: 380.0,
            middle,
            ends: self.values.ends(setting),
            number: numeric(setting),
            live,
        };
        self.ui.stepper(c, p, stepper);
    }

    fn switch_row(&mut self, c: &mut Canvas, p: &Palette, top: f32, id: u32, label: &str, on: bool) {
        self.ui.toggle(c, p, id, [16.0, top, WIDTH - 32.0, ROW], label, on);
    }

    fn general(&mut self, c: &mut Canvas, p: &Palette) {
        self.setting_row(c, p, TOP, EVERY, "Check when idle for", true);
        self.setting_row(c, p, TOP + ROW, WARN, "Warning countdown", true);
        self.setting_row(c, p, TOP + 2.0 * ROW, ACTION, "If you walk away", true);
        self.setting_row(c, p, TOP + 3.0 * ROW, DISTANCE, "Sitting distance", true);

        // Camera names are long, so the picker has a line of its own.
        Self::label(c, p, TOP + 4.0 * ROW + ROW / 2.0, "Camera");
        let top = TOP + 5.0 * ROW;
        c.fill(24.0, top + 2.0, WIDTH - 48.0, 34.0, 8.0, p.raise.alpha(0.6));
        let value = self.camera_name();
        let stepper = Stepper { id: CAMERA_ROW, name: "Camera", value: &value, from: 27.0, to: WIDTH - 27.0, middle: top + 19.0, ends: self.camera_ends(), number: false, live: true };
        self.ui.stepper(c, p, stepper);

        let on = self.values.get(GAMING) != 0;
        self.switch_row(c, p, TOP + 6.0 * ROW, PLAYING, "Pause while gaming", on);
        let on = self.values.signs_in();
        self.switch_row(c, p, TOP + 7.0 * ROW, SIGN_IN, "Start with Windows", on);
    }

    fn popup(&mut self, c: &mut Canvas, p: &Palette) {
        self.setting_row(c, p, TOP, SHOW, "Show the popup", true);
        self.setting_row(c, p, TOP + ROW, DIM, "Dim the screen", true);

        let video = TOP + 2.0 * ROW;
        c.fill(24.0, video + 6.0, WIDTH - 48.0, 1.0, 0.0, p.line);
        c.text("While a video plays", Font::SmallBold, 24.0, video + 22.0, p.sub);
        let top = video + 30.0;
        self.setting_row(c, p, top, VIDEO, "Check when idle for", true);
        self.setting_row(c, p, top + ROW, VIDEO_SHOW, "Show the popup", true);
        self.setting_row(c, p, top + 2.0 * ROW, VIDEO_DIM, "Dim the screen", true);

        let rest = top + 3.0 * ROW;
        c.fill(24.0, rest + 6.0, WIDTH - 48.0, 1.0, 0.0, p.line);
        self.setting_row(c, p, rest + 10.0, OTHERS, "Show on external displays", true);
        let on = self.values.get(SOUND) != 0;
        self.switch_row(c, p, rest + 10.0 + ROW, TICKING, "Sound in the last 3 seconds", on);
    }

    fn battery(&mut self, c: &mut Canvas, p: &Palette) {
        let separate = self.values.get(BATTERY) != 0;
        self.switch_row(c, p, TOP, SEPARATE, "Use separate settings on battery", separate);
        c.fill(24.0, TOP + ROW + 4.0, WIDTH - 48.0, 1.0, 0.0, p.line);
        let fade = c.fade;
        // Readable even when off, so that what would apply can be seen.
        c.fade = fade * (0.55 + 0.45 * self.live.v.clamp(0.0, 1.0));
        for (n, (setting, label)) in BATTERY_SETTINGS.into_iter().enumerate() {
            self.setting_row(c, p, TOP + (n + 1) as f32 * ROW + 8.0, setting, label, separate);
        }
        c.fade = fade;

        let note = match (separate, self.values.on_battery()) {
            (false, _) => "Off: battery works the same as plugged in",
            (true, true) => "You are on battery, so these apply now",
            (true, false) => "You are plugged in. These apply on battery.",
        };
        c.text(note, Font::Small, (WIDTH - c.measure(note, Font::Small)) / 2.0, TOP + 6.0 * ROW + 36.0, p.mute);
    }

    fn more(&mut self, c: &mut Canvas, p: &Palette) {
        let on = self.values.get(UPDATES) != 0;
        self.switch_row(c, p, TOP, UPDATING, "Check for updates daily", on);
        let (label, command) = update_button(&self.values.state);
        let fade = c.fade;
        c.fade = if command.is_some() { fade } else { fade * 0.6 };
        self.ui.button(c, p, CHECK_UPDATES, [24.0, TOP + 48.0, WIDTH - 48.0, 34.0], &label);
        c.fade = fade;
        c.text(&self.checked, Font::Small, (WIDTH - c.measure(&self.checked, Font::Small)) / 2.0, TOP + 98.0, p.mute);

        c.fill(24.0, TOP + 120.0, WIDTH - 48.0, 1.0, 0.0, p.line);
        self.ui.button(c, p, TEST, [24.0, TOP + 134.0, WIDTH - 48.0, 34.0], "Test the camera");
        self.ui.button(c, p, SETUP, [24.0, TOP + 176.0, WIDTH - 48.0, 34.0], "Run setup again");
    }

    fn act(&mut self, id: u32) {
        self.changed = true;
        match id {
            CLOSE => self.closing = true,
            SIGN_IN => self.values.toggle_sign_in(),
            PLAYING => self.values.flip(GAMING),
            UPDATING => self.values.flip(UPDATES),
            SEPARATE => self.values.flip(BATTERY),
            TICKING => self.values.flip(SOUND),
            CHECK_UPDATES => {
                if let (_, Some(command)) = update_button(&self.values.state) {
                    crate::send(command, 0);
                }
            }
            TEST => crate::open_beside("nodoff-camera-test.exe", &[]),
            SETUP => {
                crate::open_beside("nodoff-panel.exe", &["--setup"]);
                self.closing = true;
            }
            id if (TAB..TAB + TABS.len() as u32).contains(&id) => self.turn_to(id - TAB),
            id if id / 2 == CAMERA_ROW / 2 => self.step_camera(if id % 2 == 0 { -1 } else { 1 }),
            id if (SETTING_ROWS..SETTING_ROWS + 2 * COUNT as u32).contains(&id) => {
                self.values.step(((id - SETTING_ROWS) / 2) as usize, if id % 2 == 0 { -1 } else { 1 });
            }
            _ => {}
        }
    }
}

impl Scene for Settings {
    fn size(&self) -> (f32, f32) {
        (WIDTH, HEIGHT)
    }

    fn advance(&mut self, _dt: f32, state: State, now: u64) {
        if let Some(cameras) = self.listing.as_ref().and_then(|r| r.try_recv().ok()) {
            self.cameras = cameras;
            self.listing = None;
            self.changed = true;
        }
        self.values.update(state, now);
        // The countdown ticking by is not something this window shows.
        let shown = State { since: 0, until: 0, mode: 0, camera: 0, hint: 0, asked: 0, why: 0, ..state };
        if self.last != Some(shown) {
            self.last = Some(shown);
            self.changed = true;
        }
        let checked = last_checked(state.checked_at, seconds_since_1970());
        if self.checked != checked {
            self.checked = checked;
            self.changed = true;
        }
        self.marker.t = self.tab as f32;
        self.live.t = if self.values.get(BATTERY) != 0 { 1.0 } else { 0.0 };
        if self.tab != 2 {
            // Nothing to fade while it is not on screen.
            self.live.snap(self.live.t);
        }
    }

    fn step(&mut self) {
        self.ui.step();
        self.marker.step();
        self.enter.step();
        self.live.step();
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
        if let Some(id) = self.ui.key(key, shift) {
            self.act(id);
        }
    }

    fn news(&mut self) -> Option<String> {
        self.ui.news()
    }

    fn close(&mut self) {
        self.closing = true;
    }

    fn closing(&self) -> bool {
        self.closing
    }

    fn dirty(&mut self) -> Dirty {
        let settled = self.marker.settled() && self.enter.settled() && self.live.settled();
        if std::mem::take(&mut self.changed) || self.ui.moving() || !settled {
            Dirty::All
        } else {
            Dirty::Nothing
        }
    }

    fn draw(&mut self, c: &mut Canvas, p: &Palette) {
        self.ui.begin();
        c.text("Settings", Font::Title, 24.0, 32.0, p.text);
        self.ui.close(c, p, CLOSE, WIDTH - 30.0, 32.0);

        // The tabs, with a marker that slides under the one showing.
        c.fill(24.0, 60.0, WIDTH - 48.0, 34.0, 10.0, p.raise);
        if p.contrast {
            c.outline(24.0, 60.0, WIDTH - 48.0, 34.0, 10.0, 1.0, p.text);
        }
        let each = (WIDTH - 48.0 - 6.0) / TABS.len() as f32;
        c.fill(27.0 + self.marker.v * each, 63.0, each, 28.0, 8.0, p.text);
        for (i, label) in TABS.into_iter().enumerate() {
            let x = 27.0 + i as f32 * each;
            let (hover, _) = self.ui.area(TAB + i as u32, [x, 63.0, each, 28.0]);
            let picked = if self.tab == i as u32 { ", selected" } else { "" };
            self.ui.stop(TAB + i as u32, [x, 63.0, each, 28.0], format!("{label}, tab{picked}"));
            let color = if self.tab == i as u32 { p.panel } else { p.mute.mix(p.text, hover) };
            c.text(label, Font::SmallBold, x + (each - c.measure(label, Font::SmallBold)) / 2.0, 77.0, color);
        }

        let dx = (1.0 - self.enter.v) * 16.0 * self.way;
        c.shift(dx);
        c.fade = self.enter.v.clamp(0.0, 1.0);
        match self.tab {
            0 => self.general(c, p),
            1 => self.popup(c, p),
            2 => self.battery(c, p),
            _ => self.more(c, p),
        }
        c.fade = 1.0;
        c.shift(-dx);

        self.ui.ring(c, p);

        // In the corner, so anyone can tell which build they have.
        let version = version_label();
        c.text(&version, Font::Small, WIDTH - 14.0 - c.measure(&version, Font::Small), HEIGHT - 14.0, p.mute);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_how_long_ago_it_last_checked() {
        assert_eq!(last_checked(0, 500), "Not checked yet");
        assert_eq!(last_checked(1000, 1059), "Last checked just now");
        assert_eq!(last_checked(1000, 1060), "Last checked 1 minute ago");
        assert_eq!(last_checked(1000, 8200), "Last checked 2 hours ago");
        assert_eq!(last_checked(1000, 1000 + 3 * 86_400), "Last checked 3 days ago");
    }

    #[test]
    fn the_update_button_asks_then_offers() {
        let state = State::default();
        assert_eq!(update_button(&state).1, Some(CMD_CHECK_UPDATE));
        assert_eq!(update_button(&State { check: CHECK_RUNNING, ..state }).1, None);
        let found = State { update: 1_004_000, ..state };
        assert_eq!(update_button(&found), ("Update to 1.4.0".into(), Some(CMD_UPDATE)));
        assert_eq!(update_button(&State { updating: UPDATE_DOWNLOADING, ..found }).1, None);
    }

    #[test]
    fn an_unplugged_camera_can_still_be_stepped_away_from() {
        let webcam = Pick { infrared: false, name: "Webcam".into() };
        let mut settings = Settings::with(vec![webcam.clone()]);
        assert_eq!((settings.camera_at(), settings.camera_ends()), (Some(0), (true, false)));
        settings.pick = Some(webcam);
        assert_eq!((settings.camera_at(), settings.camera_ends()), (Some(1), (false, true)));
        settings.pick = Some(Pick { infrared: true, name: "Gone".into() });
        assert_eq!((settings.camera_at(), settings.camera_ends()), (None, (false, false)));
        assert_eq!(settings.camera_name(), "Gone (not connected)");
    }
}
