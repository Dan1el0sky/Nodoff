// Copyright (C) 2026 Dan1el0sky
// SPDX-License-Identifier: GPL-3.0-only

//! The window behind the gear: what to do when nobody is there, separate settings on battery,
//! which camera, how far away counts, when external displays join in, starting at sign-in, and updates.

use std::sync::mpsc::Receiver;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::canvas::{Canvas, Font, Palette};
use crate::motion::Spring;
use crate::panel::{seconds, value_text};
use crate::shared::*;
use crate::ui::Ui;
use crate::window::{Dirty, Scene};
use crate::{cameras, power};

pub const WIDTH: f32 = 400.0;
pub const HEIGHT: f32 = 608.0;
const ROW: f32 = 40.0;
const TOP: f32 = 110.0;

const CLOSE: u32 = 1;
const GENERAL: u32 = 2;
const ON_BATTERY: u32 = 3;
const SIGN_IN: u32 = 4;
const SEPARATE: u32 = 5;
const TEST: u32 = 6;
const SETUP: u32 = 7;
const PLAYING: u32 = 8;
const UPDATING: u32 = 9;
const CHECK_UPDATES: u32 = 30;
/// Arrow pairs: the left one, with the right one after it.
const ACTION_ROW: u32 = 10;
const CAMERA_ROW: u32 = 12;
const DISTANCE_ROW: u32 = 14;
const DISPLAYS_ROW: u32 = 16;
/// Then one pair for each battery row.
const BATTERY_ROWS: u32 = 20;
const BATTERY_SETTINGS: [(usize, &str); 5] = [
    (BATTERY_EVERY, "Check for you every"),
    (BATTERY_WARN, "Warning countdown"),
    (BATTERY_ACTION, "If you walk away"),
    (BATTERY_SHOW, "Show the popup"),
    (BATTERY_DIM, "Dim the screen"),
];

pub fn action_name(action: u32) -> &'static str {
    ["Sleep", "Hibernate", "Lock", "Screen off"][action.min(3) as usize]
}

pub fn distance_name(distance: u32) -> &'static str {
    ["Close", "Normal", "Far"][distance.min(2) as usize]
}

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
    pending: [Option<(u32, f32)>; COUNT],
    autostart: Option<(bool, f32)>,
    /// What each action list offers on this PC.
    actions: Vec<u32>,
}

impl Values {
    pub fn new() -> Values {
        Values {
            state: State { settings: DEFAULTS, ..State::default() },
            pending: [None; COUNT],
            autostart: None,
            actions: power::actions(),
        }
    }

    pub fn update(&mut self, dt: f32, state: State) {
        self.state = state;
        for (i, pending) in self.pending.iter_mut().enumerate() {
            if let Some((value, wait)) = pending {
                *wait -= dt;
                if *wait <= 0.0 || state.settings[i] == *value {
                    *pending = None;
                }
            }
        }
        if let Some((on, wait)) = &mut self.autostart {
            *wait -= dt;
            if *wait <= 0.0 || (state.autostart != 0) == *on {
                self.autostart = None;
            }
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
        self.autostart = Some((!self.signs_in(), 1.0));
        crate::send(CMD_AUTOSTART, 0);
    }

    pub fn set(&mut self, setting: usize, value: u32) {
        self.pending[setting] = Some((value, 1.0));
        crate::send(CMD_SET + setting, value);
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
        let value = self.get(setting);
        match setting {
            ACTION | BATTERY_ACTION => action_name(value).into(),
            DISTANCE => distance_name(value).into(),
            BATTERY_SHOW => value_text(SHOW, value),
            OTHERS => value_text(OTHERS, value),
            BATTERY_DIM => value_text(DIM, value),
            _ => seconds(value),
        }
    }
}

pub struct Settings {
    ui: Ui,
    values: Values,
    /// 0 is the general tab, 1 the battery one; the marker slides between them.
    tab: u32,
    marker: Spring,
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
    pub fn show_battery(&mut self) {
        self.tab = 1;
        self.marker.snap(1.0);
    }

    fn camera_name(&self) -> String {
        self.pick.as_ref().map_or_else(|| "Automatic".into(), |p| p.name.clone())
    }

    /// Where the pick is in "Automatic, then every camera".
    fn camera_at(&self) -> usize {
        self.pick.as_ref().and_then(|p| self.cameras.iter().position(|c| c == p)).map_or(0, |i| i + 1)
    }

    fn step_camera(&mut self, direction: i32) {
        let next = self.camera_at() as i32 + direction;
        if next < 0 || next as usize > self.cameras.len() {
            return;
        }
        self.pick = (next > 0).then(|| self.cameras[next as usize - 1].clone());
        save_camera_pick(self.pick.as_ref());
    }

    fn row(&mut self, c: &mut Canvas, p: &Palette, row: usize, label: &str) -> f32 {
        let middle = TOP + row as f32 * ROW + ROW / 2.0;
        c.text(label, Font::Body, 24.0, middle, p.sub);
        middle
    }
}

impl Scene for Settings {
    fn size(&self) -> (f32, f32) {
        (WIDTH, HEIGHT)
    }

    fn advance(&mut self, dt: f32, state: State, _now: u64) {
        if let Some(cameras) = self.listing.as_ref().and_then(|r| r.try_recv().ok()) {
            self.cameras = cameras;
            self.listing = None;
            self.changed = true;
        }
        self.values.update(dt, state);
        // The countdown ticking by is not something this window shows.
        let shown = State { since: 0, until: 0, mode: 0, camera: 0, hint: 0, ..state };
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
    }

    fn step(&mut self) {
        self.ui.step();
        self.marker.step();
    }

    fn hover(&mut self, at: Option<(f32, f32)>) {
        self.ui.hover(at);
    }

    fn press(&mut self, x: f32, y: f32) -> bool {
        self.ui.press(x, y)
    }

    fn release(&mut self, x: f32, y: f32) {
        let Some(id) = self.ui.release(x, y) else { return };
        self.changed = true;
        let way = if id % 2 == 0 { -1 } else { 1 };
        match id {
            CLOSE => self.closing = true,
            GENERAL => self.tab = 0,
            ON_BATTERY => self.tab = 1,
            SIGN_IN => self.values.toggle_sign_in(),
            PLAYING => {
                let on = self.values.get(GAMING) == 0;
                self.values.set(GAMING, on.into());
            }
            UPDATING => {
                let on = self.values.get(UPDATES) == 0;
                self.values.set(UPDATES, on.into());
            }
            SEPARATE => {
                let on = self.values.get(BATTERY) == 0;
                self.values.set(BATTERY, on.into());
            }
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
            10 | 11 => self.values.step(ACTION, way),
            12 | 13 => self.step_camera(way),
            14 | 15 => self.values.step(DISTANCE, way),
            16 | 17 => self.values.step(OTHERS, way),
            20..=29 => self.values.step(BATTERY_SETTINGS[(id - BATTERY_ROWS) as usize / 2].0, way),
            _ => {}
        }
    }

    fn close(&mut self) {
        self.closing = true;
    }

    fn closing(&self) -> bool {
        self.closing
    }

    fn dirty(&mut self) -> Dirty {
        if std::mem::take(&mut self.changed) || self.ui.moving() || !self.marker.settled() {
            Dirty::All
        } else {
            Dirty::Nothing
        }
    }

    fn draw(&mut self, c: &mut Canvas, p: &Palette) {
        self.ui.begin();
        c.text("Settings", Font::Title, 24.0, 32.0, p.text);
        self.ui.close(c, p, CLOSE, WIDTH - 30.0, 32.0);

        // The two tabs, with a marker that slides under the one showing.
        c.fill(24.0, 60.0, WIDTH - 48.0, 34.0, 10.0, p.raise);
        let half = (WIDTH - 48.0 - 6.0) / 2.0;
        c.fill(27.0 + self.marker.v * half, 63.0, half, 28.0, 8.0, p.text);
        for (id, i, label) in [(GENERAL, 0, "General"), (ON_BATTERY, 1, "On battery")] {
            let x = 27.0 + i as f32 * half;
            let (hover, _) = self.ui.area(id, [x, 63.0, half, 28.0]);
            let color = if self.tab == i { p.panel } else { p.mute.mix(p.text, hover) };
            c.text(label, Font::SmallBold, x + (half - c.measure(label, Font::SmallBold)) / 2.0, 77.0, color);
        }

        if self.tab == 0 {
            let middle = self.row(c, p, 0, "If you walk away");
            let value = self.values.text(ACTION);
            self.ui.arrows(c, p, ACTION_ROW, &value, 214.0, 380.0, middle, self.values.ends(ACTION));

            let middle = self.row(c, p, 1, "Camera");
            let (value, at) = (self.camera_name(), self.camera_at());
            self.ui.arrows(c, p, CAMERA_ROW, &value, 110.0, 380.0, middle, (at == 0, at == self.cameras.len()));

            let middle = self.row(c, p, 2, "Sitting distance");
            let value = self.values.text(DISTANCE);
            self.ui.arrows(c, p, DISTANCE_ROW, &value, 214.0, 380.0, middle, self.values.ends(DISTANCE));

            let middle = self.row(c, p, 3, "Show on external displays");
            let value = self.values.text(OTHERS);
            self.ui.arrows(c, p, DISPLAYS_ROW, &value, 214.0, 380.0, middle, self.values.ends(OTHERS));

            let middle = self.row(c, p, 4, "Pause while gaming");
            self.ui.toggle(c, p, PLAYING, WIDTH - 64.0, middle, self.values.get(GAMING) != 0);

            let middle = self.row(c, p, 5, "Start with Windows");
            self.ui.toggle(c, p, SIGN_IN, WIDTH - 64.0, middle, self.values.signs_in());

            let middle = self.row(c, p, 6, "Check for updates daily");
            self.ui.toggle(c, p, UPDATING, WIDTH - 64.0, middle, self.values.get(UPDATES) != 0);

            let y = TOP + 7.0 * ROW + 10.0;
            c.fill(24.0, y, WIDTH - 48.0, 1.0, 0.0, p.line);

            let (label, command) = update_button(&self.values.state);
            let fade = c.fade;
            c.fade = if command.is_some() { fade } else { fade * 0.6 };
            self.ui.button(c, p, CHECK_UPDATES, [24.0, y + 12.0, WIDTH - 48.0, 34.0], &label);
            c.fade = fade;
            c.text(&self.checked, Font::Small, (WIDTH - c.measure(&self.checked, Font::Small)) / 2.0, y + 60.0, p.mute);

            self.ui.button(c, p, TEST, [24.0, y + 76.0, WIDTH - 48.0, 34.0], "Test the camera");
            self.ui.button(c, p, SETUP, [24.0, y + 118.0, WIDTH - 48.0, 34.0], "Run setup again");
        } else {
            let separate = self.values.get(BATTERY) != 0;
            let middle = self.row(c, p, 0, "Use separate settings on battery");
            self.ui.toggle(c, p, SEPARATE, WIDTH - 64.0, middle, separate);
            c.fill(24.0, TOP + ROW, WIDTH - 48.0, 1.0, 0.0, p.line);
            let fade = c.fade;
            c.fade = if separate { fade } else { fade * 0.35 };
            for (n, (setting, label)) in BATTERY_SETTINGS.into_iter().enumerate() {
                let middle = self.row(c, p, n + 1, label);
                let value = self.values.text(setting);
                let ends = if separate { self.values.ends(setting) } else { (true, true) };
                self.ui.arrows(c, p, BATTERY_ROWS + 2 * n as u32, &value, 214.0, 380.0, middle, ends);
            }
            c.fade = fade;
            if !separate {
                // Nothing to press while the panel's settings are used on battery too.
                self.ui.forget(BATTERY_ROWS..BATTERY_ROWS + 10);
            }
        }

        let note = match (self.tab, self.values.get(BATTERY) != 0, self.values.on_battery()) {
            (0, ..) => "For timing and popups, click the tray icon",
            (_, false, _) => "Off: battery works the same as plugged in",
            (_, true, true) => "You are on battery, so these apply now",
            (_, true, false) => "You are plugged in. These apply on battery.",
        };
        c.text(note, Font::Small, (WIDTH - c.measure(note, Font::Small)) / 2.0, HEIGHT - 32.0, p.mute);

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
}
