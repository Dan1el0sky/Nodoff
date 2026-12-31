// Copyright (C) 2026 Dan1el0sky
// SPDX-License-Identifier: GPL-3.0-only

//! End-to-end tests: the real programs, built with `--features harness`, in a made-up world.
//!
//! - A fake person: `fake-camera` stands in for the camera helper and says who is there.
//! - A fake PC: asked to sleep, hibernate, lock or turn its screen off, it only writes that down.
//! - Fake monitors: placed far off the real screen. The dimming sheets on them are real windows.
//! - A fake GitHub: a folder with the releases.
//!
//! The test build has its own names and data folder, so an installed Nodoff is left alone.
//! Run with `cargo test --features harness`.
#![cfg(feature = "harness")]
// Not all of what the programs share is used from here.
#![allow(unused_imports)]

#[allow(dead_code)]
#[path = "../src/shared.rs"]
mod shared;

use std::cell::OnceCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::thread::sleep;
use std::time::{Duration, Instant};

use shared::*;
use windows::core::{BOOL, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Security::Cryptography::{BCryptHash, BCRYPT_SHA256_ALG_HANDLE};
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::WindowsAndMessaging::*;

const DOWNLOADS: &str = "https://github.com/Dan1el0sky/Nodoff/releases/download/";

/// The programs under test, side by side as installed, with the fake camera in the camera's place.
fn programs() -> &'static Path {
    static FOLDER: OnceLock<PathBuf> = OnceLock::new();
    FOLDER.get_or_init(|| {
        let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("programs-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        for (from, to) in [
            (env!("CARGO_BIN_EXE_nodoff"), "nodoff.exe"),
            (env!("CARGO_BIN_EXE_nodoff-panel"), "nodoff-panel.exe"),
            (env!("CARGO_BIN_EXE_nodoff-update"), "nodoff-update.exe"),
            (env!("CARGO_BIN_EXE_nodoff-camera-test"), "nodoff-camera-test.exe"),
            (env!("CARGO_BIN_EXE_fake-camera"), "nodoff-camera.exe"),
        ] {
            std::fs::copy(from, folder.join(to)).unwrap();
        }
        folder
    })
}

fn find(class: PCWSTR) -> Option<HWND> {
    unsafe { FindWindowW(class, PCWSTR::null()) }.ok()
}

fn close_windows() {
    for class in [PANEL_CLASS, SETTINGS_CLASS, SETUP_CLASS, TEST_CLASS] {
        if let Some(window) = find(class) {
            unsafe {
                let _ = PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
    }
}

/// Where each dimming sheet is and how dark, by the left edge of its screen.
fn dimming() -> BTreeMap<i32, u8> {
    unsafe extern "system" fn each(window: HWND, list: LPARAM) -> BOOL {
        unsafe {
            let mut name = [0u16; 64];
            let length = GetClassNameW(window, &mut name) as usize;
            if String::from_utf16_lossy(&name[..length]) == "NodoffTestDim" {
                let (mut area, mut alpha) = (RECT::default(), 0u8);
                let _ = GetWindowRect(window, &mut area);
                if GetLayeredWindowAttributes(window, None, Some(&mut alpha), None).is_ok() {
                    (*(list.0 as *mut BTreeMap<i32, u8>)).insert(area.left, alpha);
                }
            }
        }
        true.into()
    }
    let mut found = BTreeMap::new();
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut found as *mut _ as isize));
    }
    found
}

/// One made-up PC with someone, or no one, in front of it.
struct Pc {
    root: PathBuf,
    world: BTreeMap<String, String>,
    settings: BTreeMap<&'static str, u32>,
    app: Option<Child>,
    windows: Vec<Child>,
    shared: OnceCell<Shared>,
    _one_at_a_time: MutexGuard<'static, ()>,
}

impl Pc {
    fn new() -> Pc {
        static ONE: Mutex<()> = Mutex::new(());
        static NUMBER: AtomicU32 = AtomicU32::new(0);
        let one_at_a_time = ONE.lock().unwrap_or_else(|p| p.into_inner());
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
        assert!(find(APP_CLASS).is_none(), "a test copy of Nodoff is still running");
        let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("pc-{}-{}", std::process::id(), NUMBER.fetch_add(1, SeqCst)));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Nodoff")).unwrap();
        // The quickest choices there are, and no update checks unless a test is about them.
        let settings = KEYS.iter().copied().zip(DEFAULTS).collect::<BTreeMap<_, _>>();
        let mut pc = Pc { root, world: BTreeMap::new(), settings, app: None, windows: Vec::new(), shared: OnceCell::new(), _one_at_a_time: one_at_a_time };
        pc.setting("every", 15).setting("video", 60).setting("warn", 5).setting("updates", 0);
        pc.set("person", "nobody");
        pc
    }

    fn data(&self) -> PathBuf {
        self.root.join("Nodoff")
    }

    fn set(&mut self, key: &str, value: impl ToString) -> &mut Pc {
        self.world.insert(key.into(), value.to_string());
        let text: String = self.world.iter().map(|(k, v)| format!("{k}={v}\n")).collect();
        let new = self.data().join("world.new");
        std::fs::write(&new, text).unwrap();
        // A program may be reading it this very moment.
        let started = Instant::now();
        while std::fs::rename(&new, self.data().join("world.txt")).is_err() {
            assert!(started.elapsed() < Duration::from_secs(5), "cannot write the world");
            sleep(Duration::from_millis(5));
        }
        self
    }

    fn setting(&mut self, key: &'static str, value: u32) -> &mut Pc {
        self.settings.insert(key, value);
        self
    }

    fn write_settings(&self) {
        let text: String = self.settings.iter().map(|(k, v)| format!("{k}={v}\n")).collect();
        std::fs::write(self.data().join("settings.txt"), text).unwrap();
    }

    fn command_line(&self, program: &str) -> Command {
        let mut command = Command::new(programs().join(program));
        command.env("LOCALAPPDATA", &self.root);
        command
    }

    /// Someone who never stops typing: nothing is checked unless asked for.
    fn typing(&mut self) -> &mut Pc {
        self.set("input_at", u64::MAX / 2)
    }

    fn key_press(&mut self) {
        self.set("input_at", now_ms());
    }

    fn start(&mut self) -> &mut Pc {
        self.write_settings();
        self.launch()
    }

    /// Starts Nodoff as it is, without writing settings first.
    fn launch(&mut self) -> &mut Pc {
        self.app = Some(self.command_line("nodoff.exe").spawn().unwrap());
        self.until("Nodoff to start", 10, |_| find(APP_CLASS).is_some());
        self
    }

    fn signals(&self) -> Vec<String> {
        std::fs::read_to_string(self.data().join("signals.log")).unwrap_or_default().lines().map(String::from).collect()
    }

    /// How many signals begin like this.
    fn count(&self, start: &str) -> usize {
        self.signals().iter().filter(|s| s.starts_with(start)).count()
    }

    /// What the fake PC was asked to do, in order.
    fn asked(&self) -> Vec<String> {
        let ours = ["suspend", "hibernate", "lock", "screen-off own", "screen-off everyone"];
        self.signals().into_iter().filter(|s| ours.contains(&s.as_str())).collect()
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.data().join("nodoff.log")).unwrap_or_default()
    }

    fn logged(&self, what: &str) -> bool {
        self.log().contains(what)
    }

    fn until(&mut self, what: &str, seconds: u64, mut done: impl FnMut(&mut Pc) -> bool) {
        let end = Instant::now() + Duration::from_secs(seconds);
        while !done(self) {
            if Instant::now() > end {
                panic!(
                    "waited {seconds} s for {what}\n--- log ---\n{}--- signals ---\n{}\n--- world ---\n{:?}",
                    self.log(),
                    self.signals().join("\n"),
                    self.world
                );
            }
            sleep(Duration::from_millis(50));
        }
    }

    fn until_logged(&mut self, what: &str, seconds: u64) {
        self.until(what, seconds, |pc| pc.logged(what));
    }

    fn until_signal(&mut self, start: &str, seconds: u64) {
        self.until(start, seconds, |pc| pc.count(start) > 0);
    }

    /// Lets time pass, for showing that something does not happen.
    fn wait(&self, seconds: u64) {
        sleep(Duration::from_secs(seconds));
    }

    fn state(&self) -> State {
        self.shared.get_or_init(|| Shared::open().expect("Nodoff's shared state")).read()
    }

    fn post(&self, message: u32, w: usize, l: isize) {
        let window = find(APP_CLASS).expect("Nodoff is running");
        unsafe {
            let _ = PostMessageW(Some(window), message, WPARAM(w), LPARAM(l));
        }
    }

    /// What the panel or the tray menu would ask.
    fn command(&self, command: usize, value: u32) {
        self.post(WM_FROM_PANEL, command, value as isize);
    }

    /// What Windows would say about the lid, the screen, locking or devices.
    fn windows_says(&self, what: usize, on: bool) {
        self.post(fake::WM_FAKE, what, on.into());
    }

    /// Opens one of the panel program's windows and waits until it has arrived.
    fn open(&mut self, arguments: &[&str], class: PCWSTR) -> HWND {
        let child = self.command_line("nodoff-panel.exe").args(arguments).spawn().unwrap();
        self.windows.push(child);
        self.until("the window", 10, |_| find(class).is_some());
        sleep(Duration::from_millis(1200));
        find(class).unwrap()
    }

    /// Clicks at a point of a window `width` units wide, in the units it is drawn in.
    fn click(&self, window: HWND, width: f32, x: f32, y: f32) {
        const MARGIN: f32 = 24.0;
        let mut area = RECT::default();
        unsafe { GetClientRect(window, &mut area) }.unwrap();
        let scale = area.right as f32 / (width + 2.0 * MARGIN);
        let (x, y) = (((x + MARGIN) * scale) as i32, ((y + MARGIN) * scale) as i32);
        let at = LPARAM((y << 16 | x & 0xffff) as isize);
        unsafe {
            let _ = PostMessageW(Some(window), WM_LBUTTONDOWN, WPARAM(1), at);
            sleep(Duration::from_millis(80));
            let _ = PostMessageW(Some(window), WM_LBUTTONUP, WPARAM(0), at);
        }
        sleep(Duration::from_millis(500));
    }

    /// Presses a key in a window, as the keyboard would.
    fn press(&self, window: HWND, key: usize) {
        unsafe {
            let _ = PostMessageW(Some(window), WM_KEYDOWN, WPARAM(key), LPARAM(0));
        }
        sleep(Duration::from_millis(300));
    }

    fn saved(&self, file: &str) -> String {
        std::fs::read_to_string(self.data().join(file)).unwrap_or_default()
    }
}

impl Drop for Pc {
    fn drop(&mut self) {
        close_windows();
        if find(APP_CLASS).is_some() {
            self.command(CMD_QUIT, 0);
        }
        for child in self.app.iter_mut().chain(&mut self.windows) {
            let end = Instant::now() + Duration::from_secs(10);
            while matches!(child.try_wait(), Ok(None)) && Instant::now() < end {
                sleep(Duration::from_millis(50));
            }
            let _ = child.kill();
            let _ = child.wait();
        }
        // The island and any window Nodoff opened itself notice that it has gone.
        let end = Instant::now() + Duration::from_secs(10);
        while Instant::now() < end && ([PANEL_CLASS, SETTINGS_CLASS, SETUP_CLASS, TEST_CLASS].iter().any(|&c| find(c).is_some()) || !dimming().is_empty()) {
            close_windows();
            sleep(Duration::from_millis(100));
        }
    }
}

// ---------------------------------------------------------------- walking away and staying

#[test]
fn walking_away_warns_and_then_sleeps() {
    let mut pc = Pc::new();
    pc.start();
    pc.until_logged("showing the warning", 15);
    let warned = Instant::now();
    pc.until("the warning state", 5, |pc| pc.state().mode == WARNING);
    pc.until_signal("suspend", 15);
    assert!(warned.elapsed() >= Duration::from_secs(4), "the countdown was cut short");
    assert_eq!(pc.asked(), ["suspend"]);
    // The first look: 2.5 s, faces of 55 and up, the detail a picture needs.
    assert!(pc.signals().iter().any(|s| s.starts_with("camera 2500 0 55 5")), "{:?}", pc.signals());
}

#[test]
fn someone_there_is_left_alone_and_the_pc_kept_awake() {
    let mut pc = Pc::new();
    pc.set("person", "face").start();
    pc.until_logged("check: face", 15);
    pc.until_signal("stay-awake", 10);
    pc.wait(3);
    assert!(pc.asked().is_empty());
    assert!(!pc.logged("showing the warning"));
}

#[test]
fn stepping_back_during_the_warning_cancels_it() {
    let mut pc = Pc::new();
    pc.setting("warn", 10).start();
    pc.until_logged("showing the warning", 15);
    pc.set("person", "face");
    pc.until_logged("warning scan: face", 15);
    pc.wait(8);
    assert!(pc.asked().is_empty(), "{:?}", pc.asked());
}

#[test]
fn a_key_press_during_the_warning_cancels_it() {
    let mut pc = Pc::new();
    pc.start();
    pc.until_logged("showing the warning", 15);
    pc.key_press();
    pc.until_logged("warning cancelled", 5);
    pc.wait(7);
    assert!(pc.asked().is_empty());
}

#[test]
fn a_key_press_during_the_first_look_cancels_it() {
    let mut pc = Pc::new();
    pc.start();
    pc.until("the camera", 10, |pc| pc.count("camera 2500") > 0);
    pc.key_press();
    pc.until_logged("cancelled", 5);
    pc.wait(3);
    assert!(!pc.logged("showing the warning"));
}

#[test]
fn typing_keeps_the_camera_off() {
    let mut pc = Pc::new();
    pc.typing().start();
    pc.wait(5);
    assert_eq!(pc.count("camera"), 0);
    assert_eq!(pc.state().mode, WATCHING);
}

#[test]
fn a_dark_or_covered_camera_never_sleeps() {
    let mut pc = Pc::new();
    pc.set("person", "dark").start();
    pc.until_logged("could not check, so staying awake", 15);
    pc.until("the unavailable state", 3, |pc| pc.state().mode == UNAVAILABLE);
    assert_eq!(pc.state().why, WHY_DARK);
    pc.wait(8);
    assert!(pc.asked().is_empty());
}

#[test]
fn a_camera_error_never_sleeps() {
    for failure in ["error", "crash"] {
        let mut pc = Pc::new();
        pc.set("person", failure).start();
        pc.until_logged("could not check, so staying awake", 15);
        pc.wait(8);
        assert!(pc.asked().is_empty(), "{failure}");
    }
}

#[test]
fn a_camera_failing_during_the_warning_stops_it() {
    let mut pc = Pc::new();
    pc.setting("warn", 10).start();
    pc.until_logged("showing the warning", 15);
    pc.set("person", "error");
    pc.until_logged("warning scan: could not check", 15);
    pc.wait(8);
    assert!(pc.asked().is_empty());
}

#[test]
fn a_stuck_camera_helper_is_given_up_on() {
    let mut pc = Pc::new();
    pc.set("person", "hang").start();
    pc.until_logged("helper did not finish", 40);
    assert!(pc.asked().is_empty());
}

#[test]
fn a_camera_in_use_elsewhere_is_left_alone() {
    let mut pc = Pc::new();
    pc.set("camera_user", "meeting.exe").start();
    pc.until_logged("camera in use by meeting.exe", 15);
    pc.until("to say so", 3, |pc| pc.state().why == WHY_IN_USE);
    pc.wait(3);
    assert_eq!(pc.count("camera"), 0);
    assert!(pc.asked().is_empty());
}

#[test]
fn someone_too_far_or_half_in_view_is_asked_to_move() {
    for (person, hint, words) in [("far", HINT_CLOSER, "asking to come closer"), ("partial", HINT_MOVE_IN, "asking to move into view")] {
        let mut pc = Pc::new();
        pc.setting("warn", 10).set("person", person).start();
        pc.until_logged(words, 15);
        pc.until("the hint", 5, |pc| pc.state().hint == hint);
    }
}

// ---------------------------------------------------------------- what happens when nobody is there

#[test]
fn hibernates_when_chosen() {
    let mut pc = Pc::new();
    pc.setting("action", ACTION_HIBERNATE).set("hibernate", 1).start();
    pc.until_signal("hibernate", 20);
    pc.wait(1);
    assert_eq!(pc.asked(), ["hibernate"]);
}

#[test]
fn locks_when_chosen_and_stops_checking_until_unlocked() {
    let mut pc = Pc::new();
    pc.setting("action", ACTION_LOCK).start();
    pc.until_signal("lock", 20);
    pc.until_logged("locked", 5);
    let looks = pc.count("camera");
    pc.wait(20);
    assert_eq!(pc.count("camera"), looks, "it looked while locked");
    pc.windows_says(fake::LOCKED, false);
    pc.until("a check after unlocking", 30, |pc| pc.count("camera") > looks);
}

#[test]
fn turns_the_screen_off_when_chosen() {
    let mut pc = Pc::new();
    pc.setting("action", ACTION_SCREEN_OFF).start();
    pc.until_signal("screen-off own", 20);
    pc.until_logged("screen off: not checking", 5);
    pc.wait(4);
    assert_eq!(pc.asked(), ["screen-off own"]);
}

#[test]
fn a_modern_standby_pc_sleeps_by_turning_its_screen_off() {
    let mut pc = Pc::new();
    pc.set("sleep", "modern").start();
    pc.until_signal("screen-off own", 20);
    pc.wait(5);
    assert_eq!(pc.asked(), ["screen-off own"]);
}

#[test]
fn a_screen_that_stays_on_is_asked_for_through_every_window() {
    let mut pc = Pc::new();
    pc.set("sleep", "modern").set("ignores_own_window", 1).start();
    pc.until_signal("screen-off everyone", 25);
    assert_eq!(pc.asked(), ["screen-off own", "screen-off everyone"]);
}

#[test]
fn a_refused_sleep_falls_back_to_the_screen() {
    let mut pc = Pc::new();
    pc.set("refuses_to_sleep", 1).start();
    pc.until_signal("screen-off own", 20);
    assert_eq!(pc.asked(), ["suspend", "screen-off own"]);
}

#[test]
fn a_refused_hibernation_falls_back_to_sleep() {
    let mut pc = Pc::new();
    pc.setting("action", ACTION_HIBERNATE).set("hibernate", 1).set("refuses_to_sleep", 1).start();
    pc.until_signal("screen-off own", 20);
    assert_eq!(pc.asked(), ["hibernate", "suspend", "screen-off own"]);
}

#[test]
fn a_choice_the_pc_cannot_do_becomes_sleep() {
    let mut pc = Pc::new();
    // No hibernation on this one.
    pc.setting("action", ACTION_HIBERNATE).start();
    assert_eq!(pc.state().settings[ACTION], ACTION_SLEEP);
    pc.until_signal("suspend", 20);
    assert_eq!(pc.asked(), ["suspend"]);
}

#[test]
fn battery_settings_apply_only_on_battery() {
    for (battery, expected) in [(1, "lock"), (0, "suspend")] {
        let mut pc = Pc::new();
        pc.setting("battery", 1).setting("battery_every", 15).setting("battery_warn", 5).setting("battery_action", ACTION_LOCK);
        pc.set("battery", battery).start();
        pc.until_signal(expected, 20);
        assert_eq!(pc.asked(), [expected]);
    }
}

// ---------------------------------------------------------------- which camera

#[test]
fn sitting_distance_decides_the_smallest_face() {
    for (distance, smallest) in [(0, 80), (2, 40)] {
        let mut pc = Pc::new();
        pc.setting("distance", distance).set("person", "face").start();
        pc.until_signal(&format!("camera 2500 0 {smallest} 5"), 15);
    }
}

#[test]
fn the_picked_camera_is_asked_for_by_name() {
    let mut pc = Pc::new();
    std::fs::write(pc.data().join("camera.txt"), "webcam\tFake webcam\n").unwrap();
    pc.set("person", "face").start();
    pc.until_signal("camera 2500 0 55 5 --webcam --name Fake webcam", 15);
}

#[test]
fn a_closed_lid_pauses_until_a_camera_is_plugged_in() {
    let mut pc = Pc::new();
    pc.typing().start();
    pc.windows_says(fake::LID_CLOSED, true);
    pc.until("paused", 5, |pc| pc.state().lid_paused());
    pc.set("input_at", 0);
    pc.wait(4);
    assert_eq!(pc.count("camera 2500"), 0, "it looked under a closed lid");

    // A webcam is plugged in: it carries on, and only with cameras outside the PC.
    pc.set("external_camera", 1).set("person", "face");
    pc.windows_says(fake::DEVICES_CHANGED, false);
    pc.until_logged("using the camera plugged in", 10);
    pc.until("a check with it", 25, |pc| pc.signals().iter().any(|s| s.starts_with("camera 2500") && s.ends_with("--external")));

    pc.set("external_camera", 0);
    pc.windows_says(fake::DEVICES_CHANGED, false);
    pc.until_logged("that camera is gone", 10);
    pc.windows_says(fake::LID_CLOSED, false);
    pc.until("watching again", 5, |pc| !pc.state().lid_paused());
}

// ---------------------------------------------------------------- when it holds back

#[test]
fn nothing_is_checked_while_the_screen_is_off() {
    let mut pc = Pc::new();
    pc.typing().start();
    pc.windows_says(fake::SCREEN_ON, false);
    pc.until_logged("screen off: not checking", 5);
    pc.set("input_at", 0);
    pc.wait(5);
    assert_eq!(pc.count("camera"), 0);
    pc.windows_says(fake::SCREEN_ON, true);
    pc.until_logged("screen on", 5);
}

#[test]
fn pausing_stops_the_checks_and_resuming_brings_them_back() {
    let mut pc = Pc::new();
    pc.typing().start();
    pc.command(CMD_PAUSE, 0);
    pc.until("paused", 5, |pc| pc.state().mode == PAUSED);
    let state = pc.state();
    assert!((state.until - state.since).abs_diff(3_600_000) < 5_000, "an hour");
    pc.set("input_at", 0);
    pc.wait(4);
    assert_eq!(pc.count("camera"), 0);
    pc.command(CMD_PAUSE, 0);
    pc.until_logged("resumed", 5);
    pc.until_signal("camera 2500", 20);

    // A length of its own, then one with no end.
    pc.command(CMD_PAUSE, 30);
    pc.until_logged("paused for 30 minutes", 5);
    pc.until("half an hour", 5, |pc| pc.state().mode == PAUSED && (pc.state().until - pc.state().since).abs_diff(1_800_000) < 5_000);
    pc.command(CMD_PAUSE, PAUSE_FOREVER);
    pc.until_logged("paused until resumed", 5);
    pc.wait(3);
    let state = pc.state();
    assert!(state.mode == PAUSED && !state.lid_paused() && state.until - state.since > ENDLESS_MS, "until resumed");
    pc.command(CMD_PAUSE, 0);
    pc.until("watching again", 5, |pc| pc.state().mode != PAUSED);
}

#[test]
fn a_game_in_front_pauses_it() {
    let mut pc = Pc::new();
    pc.set("game", 1).start();
    pc.until_logged("a game is in front: paused", 10);
    let looks = pc.count("camera");
    pc.until("paused for the game", 5, |pc| pc.state().mode == PAUSED && pc.state().gaming == 1);
    pc.wait(10);
    assert_eq!(pc.count("camera"), looks);
    pc.set("game", 0);
    pc.until_logged("no game in front any more", 10);
}

#[test]
fn the_game_pause_can_be_turned_off() {
    let mut pc = Pc::new();
    pc.setting("gaming", 0).set("game", 1).set("person", "face").start();
    pc.until_logged("check: face", 15);
    assert!(!pc.logged("a game is in front"));
}

#[test]
fn a_video_uses_the_longer_wait() {
    let mut pc = Pc::new();
    pc.set("video", 1).start();
    pc.wait(8);
    assert_eq!(pc.count("camera"), 0, "a video gets 60 s here, not 15");
    assert_eq!(pc.state().screen_kept_on, 1);
    pc.set("video", 0);
    pc.until_signal("camera 2500", 15);
}

#[test]
fn check_now_looks_once_and_never_sleeps() {
    let mut pc = Pc::new();
    pc.typing().start();
    pc.command(CMD_CHECK, 0);
    pc.until_logged("check now: nobody", 10);
    pc.until("the result", 3, |pc| pc.state().mode == NOBODY);
    pc.wait(8);
    assert!(pc.asked().is_empty());
}

// ---------------------------------------------------------------- the program itself

#[test]
fn a_change_is_kept_and_a_wrong_one_ignored() {
    let mut pc = Pc::new();
    pc.typing().start();
    pc.command(CMD_SET + WARN, 20);
    pc.until("the new value", 5, |pc| pc.saved("settings.txt").contains("warn=20"));
    assert_eq!(pc.state().settings[WARN], 20);
    pc.command(CMD_SET + WARN, 7);
    pc.command(CMD_AUTOSTART, 0);
    pc.until("starting with Windows", 5, |pc| pc.state().autostart == 1);
    assert_eq!(pc.state().settings[WARN], 20);
    pc.command(CMD_AUTOSTART, 0);
    pc.until("not starting with Windows", 5, |pc| pc.state().autostart == 0);
}

#[test]
fn starting_it_again_opens_the_settings_of_the_first() {
    let mut pc = Pc::new();
    pc.typing().start();
    let status = pc.command_line("nodoff.exe").status().unwrap();
    assert!(status.success());
    pc.until("the settings window", 10, |_| find(SETTINGS_CLASS).is_some());
}

#[test]
fn quit_ends_the_running_copy() {
    let mut pc = Pc::new();
    pc.typing().start();
    let status = pc.command_line("nodoff.exe").arg("--quit").status().unwrap();
    assert!(status.success());
    assert!(find(APP_CLASS).is_none());
    assert!(pc.logged("stopped"));
}

#[test]
fn the_camera_test_holds_off_checks() {
    let mut pc = Pc::new();
    pc.typing().start();
    pc.command(CMD_TEST, 0);
    pc.until("the camera test", 10, |_| find(TEST_CLASS).is_some());
    pc.until_signal("camera 600000 100 55 5 --show", 10);
    pc.set("input_at", 0);
    pc.wait(5);
    assert_eq!(pc.count("camera 2500"), 0);
    close_windows();
    pc.until_signal("camera 2500", 20);
}

#[test]
fn the_first_start_walks_through_setup() {
    const WIDTH: f32 = 520.0;
    let mut pc = Pc::new();
    // No settings file: this is the first run. Nothing is checked while setup is open.
    pc.launch();
    pc.until("setup", 10, |_| find(SETUP_CLASS).is_some());
    pc.until("the settings file", 5, |pc| pc.saved("settings.txt").contains("every=30"));
    pc.until("starting with Windows", 5, |pc| pc.state().autostart == 1);
    let window = find(SETUP_CLASS).unwrap();
    sleep(Duration::from_millis(1500));
    assert_eq!(pc.count("camera 2500"), 0);

    // Set up, then the camera step: its live picture, and picking the second camera.
    pc.click(window, WIDTH, 436.0, 570.0);
    pc.until("the live picture", 10, |pc| pc.signals().iter().any(|s| s.contains("--show")));
    pc.click(window, WIDTH, 100.0, 471.0);
    pc.until("the pick", 5, |pc| pc.saved("camera.txt") == "webcam\tFake webcam\n");

    // Timing: one step longer between checks, then the warning.
    pc.click(window, WIDTH, 436.0, 570.0);
    pc.click(window, WIDTH, 472.0, 144.0);
    pc.until("every 60 s", 5, |pc| pc.saved("settings.txt").contains("every=60"));
    pc.click(window, WIDTH, 472.0, 192.0);
    pc.until("a 20 s warning", 5, |pc| pc.saved("settings.txt").contains("warn=20"));

    // The last step: sign-in off, and Finish.
    pc.click(window, WIDTH, 436.0, 570.0);
    pc.click(window, WIDTH, 460.0, 464.0);
    pc.until("not starting with Windows", 5, |pc| pc.state().autostart == 0);
    pc.click(window, WIDTH, 436.0, 570.0);
    pc.until("setup to close", 5, |_| find(SETUP_CLASS).is_none());
}

// ---------------------------------------------------------------- the panel and settings windows

#[test]
fn the_tray_panel_buttons_work() {
    const WIDTH: f32 = 340.0;
    let mut pc = Pc::new();
    pc.typing().start();
    let panel = pc.open(&[], PANEL_CLASS);

    // Plus on "Check when idle for".
    pc.click(panel, WIDTH, 310.0, 144.0);
    pc.until("every 30 s", 5, |pc| pc.saved("settings.txt").contains("every=30"));
    // Minus on it again.
    pc.click(panel, WIDTH, 194.0, 144.0);
    pc.until("every 15 s", 5, |pc| pc.saved("settings.txt").contains("every=15"));
    // Check now.
    pc.click(panel, WIDTH, 170.0, 324.0);
    pc.until_logged("check now: nobody", 10);
    pc.wait(3);
    // Pause, choosing how long, and resume.
    pc.click(panel, WIDTH, 60.0, 324.0);
    pc.click(panel, WIDTH, 109.0, 324.0);
    pc.until_logged("paused for 1 hour", 5);
    pc.click(panel, WIDTH, 60.0, 324.0);
    pc.until_logged("resumed", 5);
    // Quit asks first.
    pc.click(panel, WIDTH, 279.0, 324.0);
    pc.wait(1);
    assert!(!pc.logged("stopped"), "one click must not quit");
    pc.click(panel, WIDTH, 279.0, 324.0);
    pc.until_logged("stopped", 10);
    pc.until("Nodoff to be gone", 10, |_| find(APP_CLASS).is_none());
}

#[test]
fn the_settings_window_changes_settings() {
    const WIDTH: f32 = 400.0;
    let mut pc = Pc::new();
    pc.typing().start();
    let window = pc.open(&["--settings"], SETTINGS_CLASS);
    let row = |n: u32| 130.0 + 40.0 * n as f32;
    let expect = |pc: &mut Pc, line: &str| pc.until(line, 5, |pc| pc.saved("settings.txt").lines().any(|l| l == line));
    let tab = |n: u32| 70.0 + 87.0 * n as f32;

    // Check when idle for, and the warning: plus.
    pc.click(window, WIDTH, 366.0, row(0));
    expect(&mut pc, "every=30");
    pc.click(window, WIDTH, 366.0, row(1));
    expect(&mut pc, "warn=10");
    // If you walk away: the next choice.
    pc.click(window, WIDTH, 366.0, row(2));
    expect(&mut pc, "action=2");
    // Sitting distance.
    pc.click(window, WIDTH, 366.0, row(3));
    expect(&mut pc, "distance=2");
    // Camera: from Automatic to the first one, on the line under its name.
    pc.click(window, WIDTH, 359.0, row(5));
    pc.until("the camera", 5, |pc| pc.saved("camera.txt") == "ir\tFake infrared camera\n");
    // Pause while gaming.
    pc.click(window, WIDTH, 356.0, row(6));
    expect(&mut pc, "gaming=0");
    // Start with Windows: the whole row is the switch.
    pc.click(window, WIDTH, 100.0, row(7));
    pc.until("starting with Windows", 5, |pc| pc.state().autostart == 1);

    // What shows on screen.
    pc.click(window, WIDTH, tab(1), 77.0);
    pc.click(window, WIDTH, 366.0, row(0));
    expect(&mut pc, "show=1");
    // External displays, then the sound.
    pc.click(window, WIDTH, 228.0, 370.0);
    expect(&mut pc, "other_displays=0");
    pc.click(window, WIDTH, 356.0, 410.0);
    expect(&mut pc, "sound=1");

    // The battery tab: separate settings start as copies, then one of them.
    pc.click(window, WIDTH, tab(2), 77.0);
    pc.click(window, WIDTH, 356.0, row(0));
    expect(&mut pc, "battery=1");
    expect(&mut pc, "battery_every=30");
    expect(&mut pc, "battery_warn=10");
    pc.click(window, WIDTH, 366.0, 178.0);
    expect(&mut pc, "battery_every=60");

    // Check for updates daily.
    pc.click(window, WIDTH, tab(3), 77.0);
    pc.click(window, WIDTH, 356.0, row(0));
    expect(&mut pc, "updates=1");

    // Close.
    pc.click(window, WIDTH, 370.0, 32.0);
    pc.until("the window to close", 5, |_| find(SETTINGS_CLASS).is_none());
}

#[test]
fn the_settings_window_starts_the_camera_test() {
    let mut pc = Pc::new();
    pc.typing().start();
    let window = pc.open(&["--settings"], SETTINGS_CLASS);
    // The More tab, then its button.
    pc.click(window, 400.0, 331.0, 77.0);
    pc.click(window, 400.0, 200.0, 261.0);
    pc.until("the camera test", 10, |_| find(TEST_CLASS).is_some());
}

// ---------------------------------------------------------------- keyboard, screen readers, sizes

const ENTER: usize = 0x0D;
const ESCAPE: usize = 0x1B;
const RIGHT: usize = 0x27;
const DOWN: usize = 0x28;

#[test]
fn the_settings_window_works_by_keyboard() {
    let mut pc = Pc::new();
    pc.typing().start();
    let window = pc.open(&["--settings"], SETTINGS_CLASS);
    // Past Close and the four tabs to the first setting.
    for _ in 0..6 {
        pc.press(window, DOWN);
    }
    pc.until_signal("say Check when idle for, 15 s", 5);
    pc.press(window, RIGHT);
    pc.until("every 30 s", 5, |pc| pc.saved("settings.txt").contains("every=30"));
    pc.until_signal("say Check when idle for, 30 s", 5);
    pc.press(window, ESCAPE);
    pc.until("the window to close", 5, |_| find(SETTINGS_CLASS).is_none());
}

#[test]
fn the_tray_panel_works_by_keyboard() {
    let mut pc = Pc::new();
    pc.typing().start();
    let panel = pc.open(&[], PANEL_CLASS);
    pc.until_signal("say Nodoff. Ready.", 5);
    // Past the gear and Close to the first setting.
    for _ in 0..3 {
        pc.press(panel, DOWN);
    }
    pc.press(panel, RIGHT);
    pc.until("every 30 s", 5, |pc| pc.saved("settings.txt").contains("every=30"));
    // Down to Pause; Enter offers the lengths, starting on an hour.
    for _ in 0..3 {
        pc.press(panel, DOWN);
    }
    pc.press(panel, ENTER);
    pc.until_signal("say Pause 1 hour, button", 5);
    pc.press(panel, ENTER);
    pc.until_logged("paused for 1 hour", 5);
    pc.wait(1);
    pc.press(panel, ENTER);
    pc.until_logged("resumed", 5);
}

#[test]
fn windows_text_size_enlarges_the_windows() {
    let width = |percent: u32| {
        let mut pc = Pc::new();
        pc.set("text_scale", percent).typing().start();
        let window = pc.open(&["--settings"], SETTINGS_CLASS);
        let mut area = RECT::default();
        unsafe { GetClientRect(window, &mut area) }.unwrap();
        area.right
    };
    assert!(width(125) > width(100));
}

#[test]
fn the_warning_is_read_to_a_screen_reader() {
    let mut pc = Pc::new();
    pc.start();
    pc.until_signal("say Sleeping in ", 25);
    assert!(pc.signals().iter().any(|s| s.ends_with("seconds. Press a key or move the mouse to stay.")), "{:?}", pc.signals());
}

#[test]
fn high_contrast_still_works() {
    let mut pc = Pc::new();
    pc.set("high_contrast", 1).setting("warn", 5).start();
    pc.until_signal("suspend", 30);
}

// ---------------------------------------------------------------- external displays

const LAPTOP: i32 = 20_000;
const MONITOR: i32 = 22_000;

/// A laptop screen and a monitor beside it, which Windows calls the main one.
fn two_screens(pc: &mut Pc) -> &mut Pc {
    pc.set("screens", format!("{LAPTOP},l;{MONITOR},m"))
}

/// What the popup says on the screen at `left`, or "-".
fn popup(pc: &Pc, left: i32) -> String {
    let start = format!("{left} popup=");
    pc.saved("screens.txt")
        .lines()
        .find_map(|l| Some(l.strip_prefix(&start)?.rsplit_once(" target=")?.0.to_string()))
        .unwrap_or_else(|| "-".into())
}

/// The darkest each screen gets while something is watched for.
fn darkest(pc: &mut Pc, what: &str, mut done: impl FnMut(&mut Pc) -> bool) -> (u8, u8) {
    let mut most = (0, 0);
    pc.until(what, 25, |pc| {
        let now = dimming();
        // What was on the screens once the moment has come does not count.
        if done(pc) {
            return true;
        }
        most.0 = most.0.max(now.get(&LAPTOP).copied().unwrap_or(0));
        most.1 = most.1.max(now.get(&MONITOR).copied().unwrap_or(0));
        false
    });
    most
}

#[test]
fn the_warning_reaches_every_screen() {
    let mut pc = Pc::new();
    two_screens(&mut pc).setting("warn", 10).start();
    pc.until("the laptop's popup", 15, |pc| popup(pc, LAPTOP) == "Sleeping soon");
    assert_eq!(popup(&pc, MONITOR), "Look at the laptop");
    // 45% black, out of 255.
    pc.until("both screens dimmed", 8, |_| dimming().values().filter(|&&a| a >= 100).count() == 2);
    pc.set("person", "face");
    pc.until("both screens back", 15, |_| dimming().values().all(|&a| a == 0));
}

#[test]
fn every_check_can_reach_the_external_screen() {
    let mut pc = Pc::new();
    two_screens(&mut pc).setting("dim", 2).setting("show", 1).setting("other_displays", 1).set("person", "face").typing().start();
    pc.command(CMD_CHECK, 0);
    let (mut laptop, mut monitor) = (String::new(), String::new());
    let dim = darkest(&mut pc, "the check to end", |pc| {
        for (seen, left) in [(&mut laptop, LAPTOP), (&mut monitor, MONITOR)] {
            let now = popup(pc, left);
            if now != "-" && seen.is_empty() {
                *seen = now;
            }
        }
        pc.logged("check now: face") && dimming().is_empty()
    });
    assert_eq!(laptop, "Looking for you");
    assert_eq!(monitor, "Look at the laptop");
    assert!(dim.0 > 20 && dim.1 > 20, "{dim:?}");
}

#[test]
fn the_external_screen_can_be_kept_for_the_warning() {
    let mut pc = Pc::new();
    two_screens(&mut pc).setting("dim", 2).setting("other_displays", 0).setting("warn", 10).start();
    let mut popped = false;
    // Up to the warning: only the laptop takes part.
    let before = darkest(&mut pc, "the warning", |pc| {
        // The popup is read first: one seen while the warning has still not started came too early.
        let seen = popup(pc, MONITOR) != "-";
        let warning = pc.logged("showing the warning");
        popped |= seen && !warning;
        warning
    });
    assert!(before.0 > 20, "the laptop dims for the check: {before:?}");
    assert_eq!(before.1, 0, "the monitor stays as it was");
    assert!(!popped, "no popup on the monitor during a check");
    pc.until("the monitor to join", 8, |pc| popup(pc, MONITOR) == "Look at the laptop" && dimming().get(&MONITOR).is_some_and(|&a| a >= 100));
}

#[test]
fn a_plug_in_camera_leaves_the_laptop_screen_out_of_the_popup() {
    let mut pc = Pc::new();
    two_screens(&mut pc).set("external_camera", 1).setting("warn", 10).start();
    pc.until("the popup on the main screen", 15, |pc| popup(pc, MONITOR) == "Sleeping soon");
    assert_eq!(popup(&pc, LAPTOP), "-");
}

#[test]
fn dimming_and_the_popup_can_be_turned_off() {
    let mut pc = Pc::new();
    two_screens(&mut pc).setting("dim", 0).setting("show", 0).setting("warn", 10).start();
    let dim = darkest(&mut pc, "the warning", |pc| {
        let seen = popup(pc, LAPTOP) != "-";
        assert!(!seen || pc.logged("showing the warning"), "a popup during the check");
        popup(pc, LAPTOP) == "Sleeping soon"
    });
    pc.wait(2);
    assert_eq!(dim, (0, 0));
    assert!(dimming().is_empty(), "no sheets at all");
}

#[test]
fn a_check_asked_for_is_shown_even_when_checks_are_silent() {
    let mut pc = Pc::new();
    two_screens(&mut pc).setting("dim", 0).setting("show", 0).set("person", "face").typing().start();
    pc.command(CMD_CHECK, 0);
    pc.until("the answer", 10, |pc| popup(pc, LAPTOP) == "There you are");
}

#[test]
fn a_chime_sounds_with_five_seconds_left_when_wanted() {
    for (sound, chimes) in [(0, 0), (1, 1)] {
        let mut pc = Pc::new();
        pc.setting("sound", sound).setting("warn", 10).start();
        pc.until("the warning", 30, |pc| pc.logged("showing the warning"));
        pc.wait(2);
        assert_eq!(pc.count("chime"), 0, "eight seconds left, sound={sound}");
        pc.until_signal("suspend", 30);
        pc.wait(1);
        assert_eq!(pc.count("chime"), chimes, "sound={sound}");
    }
}

// ---------------------------------------------------------------- updates

/// Puts a release on the fake GitHub. The installer is the fake program, which only says it ran.
struct GitHub(PathBuf);

impl GitHub {
    fn on(pc: &mut Pc) -> GitHub {
        let folder = pc.root.join("github");
        std::fs::create_dir_all(&folder).unwrap();
        pc.set("github", folder.display()).set("update_after_ms", 0);
        GitHub(folder)
    }

    fn asset(&self, name: &str, tag: &str) -> String {
        let bytes = std::fs::read(programs().join("nodoff-camera.exe")).unwrap();
        std::fs::write(self.0.join(name), &bytes).unwrap();
        let mut hash = [0u8; 32];
        unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, &bytes, &mut hash) }.ok().unwrap();
        let hex: String = hash.iter().map(|b| format!("{b:02x}")).collect();
        format!(r#"{{"name":"{name}","browser_download_url":"{DOWNLOADS}{tag}/{name}","size":{},"digest":"sha256:{hex}"}}"#, bytes.len())
    }

    fn release(&self, version: &str) {
        let asset = self.asset(&format!("Nodoff-Setup-{version}.exe"), &format!("v{version}"));
        std::fs::write(self.0.join("latest.json"), format!(r#"{{"tag_name":"v{version}","assets":[{asset}]}}"#)).unwrap();
    }

    fn builds(&self, names: &[&str]) {
        let assets: Vec<String> = names.iter().map(|n| self.asset(n, "dev-builds")).collect();
        std::fs::write(self.0.join("dev-builds.json"), format!(r#"{{"assets":[{}]}}"#, assets.join(","))).unwrap();
    }
}

fn checks(pc: &Pc) -> usize {
    pc.signals().iter().filter(|s| s.starts_with("github") && s.ends_with("/releases/latest")).count()
}

#[test]
fn a_newer_release_is_announced_once_and_installed_when_asked() {
    let mut pc = Pc::new();
    let github = GitHub::on(&mut pc);
    github.release("99.0.0");
    pc.setting("updates", 1).typing().start();
    pc.until_signal("notification 99.0.0", 15);
    assert_eq!(pc.state().update, 99_000_000);
    pc.wait(3);
    assert_eq!(pc.count("notification"), 1);
    assert_eq!(pc.count("installer ran"), 0, "nothing is installed unasked");
    pc.command(CMD_UPDATE, 0);
    pc.until_signal("installer ran Nodoff-Setup-99.0.0.exe /SILENT /SUPPRESSMSGBOXES /NORESTART", 20);
}

#[test]
fn a_download_that_does_not_match_is_not_run() {
    let mut pc = Pc::new();
    let github = GitHub::on(&mut pc);
    github.release("99.0.0");
    // Swapped after GitHub worked out its checksum.
    std::fs::write(github.0.join("Nodoff-Setup-99.0.0.exe"), b"something else").unwrap();
    pc.setting("updates", 1).typing().start();
    pc.until_signal("notification", 15);
    pc.command(CMD_UPDATE, 0);
    pc.until("the failure", 20, |pc| pc.state().updating == UPDATE_FAILED);
    assert_eq!(pc.count("installer ran"), 0);
}

#[test]
fn the_same_or_an_older_release_is_not_offered() {
    for version in [VERSION, "0.9.0"] {
        let mut pc = Pc::new();
        GitHub::on(&mut pc).release(version);
        pc.setting("updates", 1).typing().start();
        pc.until("a check", 15, |pc| !pc.saved("update.txt").is_empty());
        pc.wait(2);
        assert_eq!((pc.state().update, pc.count("notification")), (0, 0), "{version}");
    }
}

#[test]
fn it_asks_once_a_day_and_sooner_after_a_failure() {
    let mut pc = Pc::new();
    GitHub::on(&mut pc).release(VERSION);
    pc.setting("updates", 1).typing().start();
    pc.until("the first check", 15, |pc| checks(pc) == 1);
    pc.wait(3);
    assert_eq!(checks(&pc), 1, "once is enough for a day");
    let github = pc.world["github"].clone();
    // A day on, GitHub cannot be reached.
    pc.set("github", pc.root.join("nowhere").display()).set("clock_ahead", 86_401);
    pc.until("the next day's check", 10, |pc| checks(pc) == 2);
    pc.wait(3);
    assert_eq!(checks(&pc), 2);
    // An hour later it tries again.
    pc.set("github", github).set("clock_ahead", 86_401 + 3_601);
    pc.until("the retry", 10, |pc| checks(pc) == 3);
}

#[test]
fn with_daily_checks_off_nothing_goes_online() {
    let mut pc = Pc::new();
    GitHub::on(&mut pc).release("99.0.0");
    pc.typing().start();
    pc.wait(5);
    assert_eq!(pc.count("github"), 0);
    assert_eq!(pc.state().update, 0);
}

#[test]
fn the_check_button_answers() {
    let mut pc = Pc::new();
    let github = GitHub::on(&mut pc);
    github.release(VERSION);
    pc.typing().start();
    pc.command(CMD_CHECK_UPDATE, 0);
    pc.until("latest version", 15, |pc| pc.state().check == CHECK_CURRENT);
    assert!(pc.state().checked_at > 0);
    pc.until("the answer to go", 40, |pc| pc.state().check == CHECK_NONE);

    let folder = pc.world["github"].clone();
    pc.set("github", pc.root.join("nowhere").display());
    pc.command(CMD_CHECK_UPDATE, 0);
    pc.until("could not check", 15, |pc| pc.state().check == CHECK_FAILED);

    pc.set("github", folder);
    github.release("99.0.0");
    pc.command(CMD_CHECK_UPDATE, 0);
    pc.until("the offer", 15, |pc| pc.state().update == 99_000_000);
    // The window says it, so there is no notification as well.
    assert_eq!(pc.count("notification"), 0);
}

#[test]
fn a_released_copy_never_sees_pull_request_builds() {
    let mut pc = Pc::new();
    let github = GitHub::on(&mut pc);
    github.release(VERSION);
    github.builds(&["Nodoff-Dev-Setup-99.0.0-pr3-b50.exe"]);
    pc.setting("updates", 1).typing().start();
    pc.until("a check", 15, |pc| !pc.saved("update.txt").is_empty());
    pc.wait(2);
    assert_eq!(pc.state().update, 0);
    assert_eq!(pc.signals().iter().filter(|s| s.contains("dev-builds")).count(), 0);
}

#[test]
fn a_development_build_ignores_the_release_of_its_own_number() {
    let mut pc = Pc::new();
    let github = GitHub::on(&mut pc);
    github.release(VERSION);
    github.builds(&[&format!("Nodoff-Dev-Setup-{VERSION}-pr3-b12.exe")]);
    pc.set("dev_build", 12).set("dev_pr", 3).typing().start();
    pc.command(CMD_CHECK_UPDATE, 0);
    pc.until("latest build", 15, |pc| pc.state().check == CHECK_CURRENT);
    assert_eq!(pc.state().update, 0);
}

#[test]
fn a_development_build_is_offered_later_builds() {
    let mut pc = Pc::new();
    let github = GitHub::on(&mut pc);
    github.release(VERSION);
    let newer = format!("Nodoff-Dev-Setup-{VERSION}-pr3-b13.exe");
    github.builds(&[&format!("Nodoff-Dev-Setup-{VERSION}-pr3-b12.exe"), &newer]);
    pc.setting("updates", 1).set("dev_build", 12).set("dev_pr", 3).typing().start();
    pc.until_signal(&format!("notification {VERSION} build 13"), 15);
    assert_eq!(pc.state().update_build, 13);
    pc.command(CMD_UPDATE, 0);
    pc.until_signal(&format!("installer ran {newer}"), 20);
}

#[test]
fn a_development_build_is_offered_a_higher_release() {
    let mut pc = Pc::new();
    let github = GitHub::on(&mut pc);
    github.release("99.0.0");
    github.builds(&[&format!("Nodoff-Dev-Setup-{VERSION}-pr3-b13.exe")]);
    pc.setting("updates", 1).set("dev_build", 12).set("dev_pr", 3).typing().start();
    pc.until_signal("notification 99.0.0", 15);
    assert_eq!(pc.state().update_build, 0);
    pc.command(CMD_UPDATE, 0);
    pc.until_signal("installer ran Nodoff-Setup-99.0.0.exe", 20);
}
