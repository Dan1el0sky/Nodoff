// Copyright (C) 2026 Dan1el0sky
// SPDX-License-Identifier: GPL-3.0-only
// The test build swaps the calls to Windows for fakes, which leaves their imports unused.
#![cfg_attr(feature = "harness", allow(unused_imports, dead_code))]

//! Nodoff: the tray icon and the loop that sleeps the PC when nobody is in front of it.
//! It stays small on purpose: the camera runs in nodoff-camera.exe and every window in
//! nodoff-panel.exe, both of which exit when done.
//!
//! --quit ends a running copy and waits until it has gone, for the installer.
//! --dry-run does everything except put the PC to sleep. With it, --cycle runs one round
//! at once and --ignore-input keeps a key press from ending it, both for testing.
#![windows_subsystem = "windows"]

mod game;
mod power;
mod shared;
mod tray;
mod updates;

use std::io::{BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU64, Ordering::SeqCst};
use std::sync::{Mutex, OnceLock};
use std::thread::{sleep, Thread};
use std::time::Duration;

use shared::*;
use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, ERROR_SUCCESS, HWND, LPARAM, WPARAM};
use windows::Win32::System::Power::{CallNtPowerInformation, GetSystemPowerStatus, SystemExecutionState, SYSTEM_POWER_STATUS};
use windows::Win32::System::Shutdown::LockWorkStation;
use windows::Win32::System::Registry::*;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::{CreateMutexW, OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, FindWindowW, GetWindowThreadProcessId, IsIconic, PostMessageW, HWND_BROADCAST, SC_MONITORPOWER, WM_APP, WM_CLOSE, WM_SYSCOMMAND,
};

/// How long "There you are" stays before it goes.
const FOUND_MS: u64 = 750;
/// How long the first look may take. A face ends it early.
const FIRST_LOOK_MS: u64 = 2500;
/// How often Windows' timeouts are held back while someone is there. Far below the shortest one.
const STAY_EVERY_MS: u64 = 30_000;
const SHORTEST_SCAN_MS: u64 = 1500;
/// The longest single run of the camera helper.
const LONGEST_SCAN_MS: u64 = 9500;
const HELPER_TIMEOUT_MS: u64 = 25_000;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// Posted to the tray window when the icon needs to change.
pub const WM_STATE_CHANGED: u32 = WM_APP + 3;

pub struct App {
    state: Mutex<State>,
    shared: Shared,
    pub window: AtomicIsize,
    check_now: AtomicBool,
    update_wanted: AtomicBool,
    check_wanted: AtomicBool,
    lid_closed: AtomicBool,
    /// How many times the lid has moved: a look begun before the last one is dropped.
    lid_moves: AtomicU32,
    /// While the lid is closed: a camera plugged in from outside can carry on.
    other_camera: AtomicBool,
    /// When to ask about that next, or 0.
    probe_at: AtomicU64,
    /// 0 unknown, 1 on, 2 off.
    screen: AtomicU32,
    /// How many times the screen has gone off.
    screen_offs: AtomicU32,
    paused_until: AtomicU64,
    locked: AtomicBool,
    pub quit: AtomicBool,
    worker: OnceLock<Thread>,
    island: Mutex<Option<Child>>,
    dry_run: bool,
    ignore_input: bool,
}

static APP: OnceLock<App> = OnceLock::new();

pub fn app() -> &'static App {
    APP.get().expect("set up in main")
}

impl App {
    pub fn state(&self) -> State {
        *self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn publish(&self, change: impl FnOnce(&mut State)) {
        let (before, after) = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let before = *state;
            change(&mut state);
            self.shared.write(*state);
            (before, *state)
        };
        if before.mode != after.mode || before.camera != after.camera || before.lid_paused() != after.lid_paused() {
            let window = HWND(self.window.load(SeqCst) as *mut _);
            unsafe {
                let _ = PostMessageW(Some(window), WM_STATE_CHANGED, WPARAM(0), LPARAM(0));
            }
        }
    }

    /// Enters a mode, with a countdown of `lasts` milliseconds (0 for none).
    fn show(&self, mode: u32, camera: bool, lasts: u64) {
        let now = now_ms();
        self.publish(|s| {
            s.mode = mode;
            s.camera = camera.into();
            s.gaming = 0;
            s.since = now;
            // A pause until restart is a countdown that never ends.
            s.until = now.saturating_add(lasts);
        });
    }

    /// The camera sees someone it cannot count, or has stopped seeing them.
    fn hint(&self, hint: u32) {
        if self.state().hint != hint {
            if hint != HINT_NONE {
                log(if hint == HINT_CLOSER { "asking to come closer" } else { "asking to move into view" });
            }
            self.publish(|s| s.hint = hint);
        }
    }

    /// Back to doing nothing in particular.
    fn rest(&self) {
        self.publish(|s| s.asked = 0);
        self.hint(HINT_NONE);
        if self.lid_blocks() {
            // Paused with no end: it lasts as long as the lid stays shut.
            return self.show(PAUSED, false, 0);
        }
        match self.paused_until.load(SeqCst).saturating_sub(now_ms()) {
            0 => self.show(WATCHING, false, 0),
            left => self.show(PAUSED, false, left),
        }
    }

    /// The lid is closed and there is no camera it does not cover.
    fn lid_blocks(&self) -> bool {
        self.lid_closed.load(SeqCst) && !self.other_camera.load(SeqCst)
    }

    /// The lid moved, or Windows is saying how it is at startup.
    pub fn lid(&self, closed: bool) {
        let changed = self.lid_closed.swap(closed, SeqCst) != closed;
        log(if closed { "lid closed: paused unless a camera is plugged in" } else { "lid open" });
        if changed {
            // Until asked, assume there is none. The asking is left to the worker thread.
            self.lid_moves.fetch_add(1, SeqCst);
            self.other_camera.store(false, SeqCst);
            self.probe_at.store(if closed { now_ms() } else { 0 }, SeqCst);
            self.rest();
            if let Some(worker) = self.worker.get() {
                worker.unpark();
            }
        }
    }

    /// Something was plugged in or out. It comes in bursts, so the asking waits a moment.
    pub fn devices_changed(&self) {
        if self.lid_closed.load(SeqCst) {
            self.probe_at.store(now_ms() + 2000, SeqCst);
        }
    }

    /// Windows says the screen went on or off.
    pub fn screen(&self, on: bool) {
        let now = if on { 1 } else { 2 };
        if !on {
            self.screen_offs.fetch_add(1, SeqCst);
        }
        if self.screen.swap(now, SeqCst) != now {
            log(if on { "screen on" } else { "screen off: not checking" });
            if let Some(worker) = self.worker.get() {
                worker.unpark();
            }
        }
    }

    fn screen_off(&self) -> bool {
        self.screen.load(SeqCst) == 2
    }

    /// Windows says the session was locked or unlocked.
    pub fn lock(&self, locked: bool) {
        if self.locked.swap(locked, SeqCst) != locked {
            log(if locked { "locked" } else { "unlocked" });
            if let Some(worker) = self.worker.get() {
                worker.unpark();
            }
        }
    }

    /// Once Nodoff has locked the PC there is nothing left for it to do until it is unlocked.
    fn done_until_unlocked(&self) -> bool {
        self.locked.load(SeqCst) && self.state().get(ACTION) == ACTION_LOCK
    }

    pub fn is_paused(&self) -> bool {
        now_ms() < self.paused_until.load(SeqCst)
    }

    /// Something from the panel or the tray menu.
    pub fn command(&self, command: usize, value: u32) {
        match command {
            CMD_CHECK => self.check_now.store(true, SeqCst),
            CMD_PAUSE => {
                let resume = value == 0 && self.is_paused();
                let minutes = if value == 0 { 60 } else { value };
                let until = match minutes {
                    _ if resume => 0,
                    PAUSE_FOREVER => u64::MAX,
                    minutes => now_ms() + u64::from(minutes) * 60_000,
                };
                self.paused_until.store(until, SeqCst);
                self.rest();
                log(&match minutes {
                    _ if resume => "resumed".into(),
                    PAUSE_FOREVER => "paused until resumed".into(),
                    60 => "paused for 1 hour".into(),
                    120 => "paused for 2 hours".into(),
                    minutes => format!("paused for {minutes} minutes"),
                });
            }
            CMD_QUIT => self.quit.store(true, SeqCst),
            CMD_TEST => {
                let _ = Command::new(beside_exe("nodoff-camera-test.exe")).spawn();
            }
            CMD_AUTOSTART => {
                set_autostart(!autostart_is_on());
                self.publish(|s| s.autostart = autostart_is_on().into());
            }
            c if (CMD_SET..CMD_SET + COUNT).contains(&c) && CHOICES[c - CMD_SET].contains(&value) => {
                self.publish(|s| {
                    if c - CMD_SET == BATTERY && value == 1 && s.settings[BATTERY] == 0 {
                        start_battery_settings(&mut s.settings);
                    }
                    s.settings[c - CMD_SET] = value;
                });
                save_settings(self.state().settings);
            }
            CMD_OPEN => open_window("--settings"),
            CMD_UPDATE => self.update_wanted.store(true, SeqCst),
            CMD_CHECK_UPDATE => self.check_wanted.store(true, SeqCst),
            _ => {}
        }
        if let Some(worker) = self.worker.get() {
            worker.unpark();
        }
    }

    /// A command that should end whatever the loop is waiting for.
    fn interrupted(&self) -> bool {
        self.quit.load(SeqCst) || self.check_now.load(SeqCst) || self.is_paused() || self.lid_blocks() || self.screen_off() || camera_window_open()
    }
}

fn main() {
    if std::env::args().any(|a| a == "--quit") {
        return quit_running_copy();
    }
    // Only one copy at a time.
    let _mutex = unsafe { CreateMutexW(None, false, ONE_COPY) };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        // Starting it again, from the Start menu say, asks the running copy for its settings.
        return open_settings_of_running_copy();
    }
    let Some(shared) = Shared::create() else { return };
    let dry_run = std::env::args().any(|a| a == "--dry-run");

    let first_run = !data_dir().join("settings.txt").exists();
    let mut settings = load_settings();
    offered_actions_only(&mut settings);
    if first_run && !dry_run {
        set_autostart(true);
        save_settings(settings);
    }
    let state = State { settings, autostart: autostart_is_on().into(), ..Default::default() };
    shared.write(state);
    let _ = APP.set(App {
        state: Mutex::new(state),
        shared,
        window: AtomicIsize::new(0),
        check_now: AtomicBool::new(false),
        update_wanted: AtomicBool::new(false),
        check_wanted: AtomicBool::new(false),
        lid_closed: AtomicBool::new(false),
        lid_moves: AtomicU32::new(0),
        other_camera: AtomicBool::new(false),
        probe_at: AtomicU64::new(0),
        screen: AtomicU32::new(0),
        screen_offs: AtomicU32::new(0),
        paused_until: AtomicU64::new(0),
        locked: AtomicBool::new(false),
        quit: AtomicBool::new(false),
        worker: OnceLock::new(),
        island: Mutex::new(None),
        dry_run,
        ignore_input: dry_run && std::env::args().any(|a| a == "--ignore-input"),
    });
    log(if dry_run { "started (dry run: never sleeps)" } else { "started" });
    if let Some((pull_request, build)) = dev_build() {
        log(&format!("development build {build} of pull request {pull_request}"));
    }
    let mut watching = None;
    tray::run(|| {
        // The first start walks through the camera and the timing.
        if first_run && !dry_run {
            open_window("--setup");
        }
        let worker = std::thread::spawn(watch_over);
        let _ = app().worker.set(worker.thread().clone());
        watching = Some(worker);
    });
    if let Some(worker) = watching {
        app().quit.store(true, SeqCst);
        worker.thread().unpark();
        let _ = worker.join();
    }
    close_island();
    log("stopped");
}

fn watch_over() {
    let app = app();
    let mut checker = Checker { hung: None };
    // Starting up is silent: no window, and the camera stays off until you have been idle.
    let mut last_check = now_ms().saturating_sub(u64::from(app.state().get(EVERY)) * 1000);
    let mut last_tick = now_ms();
    // Unused memory goes back once things are quiet: after starting, and after each look.
    let mut trim_at = Some(now_ms() + 5000);
    // Whether a game is in front, and when that was last asked.
    let mut games = game::Games::default();
    let (mut gaming, mut asked_games) = (false, 0);
    let mut updates = updates::Updates::load();
    // Whether the last look saw someone, and when Windows' timeouts were last held back for them.
    let (mut seen, mut stayed_at) = (false, 0);
    // For testing: go through one whole round at once, without waiting to be idle.
    if app.dry_run && std::env::args().any(|a| a == "--cycle") {
        seen = cycle(&mut checker, false);
        last_check = now_ms();
        last_tick = last_check;
        trim_at = Some(last_check + 3000);
    }

    while !app.quit.load(SeqCst) {
        std::thread::park_timeout(Duration::from_secs(1));
        // A long gap means the laptop was asleep: give the person a full interval.
        let now = now_ms();
        if now - last_tick > 10_000 {
            last_check = now;
            seen = false;
        }
        last_tick = now;
        app.publish(|s| s.on_battery = on_battery().into());
        if trim_at.is_some_and(|at| now >= at) {
            trim_memory();
            trim_at = None;
        }

        look_after_updates(&mut updates, gaming);

        let due = app.probe_at.load(SeqCst);
        if due != 0 && now >= due && app.probe_at.compare_exchange(due, 0, SeqCst, SeqCst).is_ok() {
            let found = external_camera();
            if app.lid_closed.load(SeqCst) && app.other_camera.swap(found, SeqCst) != found {
                log(if found { "lid closed: using the camera plugged in" } else { "that camera is gone: paused" });
                last_check = now_ms();
                app.rest();
            }
            last_tick = now_ms();
        }

        if app.check_now.swap(false, SeqCst) {
            if app.lid_blocks() {
                log("check now: the lid is closed and no camera is plugged in");
                app.rest();
                continue;
            }
            seen = single_look(&mut checker);
            stayed_at = 0;
            last_check = now_ms();
            last_tick = last_check;
            trim_at = Some(last_check + 3000);
            continue;
        }
        if camera_window_open() {
            // Nobody gets put to sleep while trying out what the camera sees.
            last_check = now;
            app.rest();
            continue;
        }
        if app.lid_blocks() || app.screen_off() || app.done_until_unlocked() {
            // A full interval after it opens or lights up again.
            last_check = now;
            seen = false;
            continue;
        }
        if app.is_paused() {
            seen = false;
            let state = app.state();
            if state.mode != PAUSED || state.until <= state.since {
                app.rest();
            }
            continue;
        }

        // Asked every couple of seconds, which is often enough and costs next to nothing.
        if app.state().get(GAMING) == 0 {
            gaming = false;
        } else if now - asked_games >= 2000 {
            asked_games = now;
            #[cfg(not(feature = "harness"))]
            let playing = games.playing();
            #[cfg(feature = "harness")]
            let playing = (fake::yes("game"), &mut games).0;
            if playing != gaming {
                log(if playing { "a game is in front: paused" } else { "no game in front any more" });
                gaming = playing;
            }
        }
        if gaming {
            // A full interval after the game is left.
            last_check = now;
            seen = false;
            if app.state().gaming == 0 {
                app.publish(|s| {
                    (s.mode, s.camera, s.gaming) = (PAUSED, 0, 1);
                    (s.since, s.until) = (now, now);
                });
            }
            continue;
        }

        // Someone was there at the last look, so Windows is not to turn the screen off or sleep on
        // them for sitting still. A locked PC is left to Windows.
        if app.locked.load(SeqCst) {
            seen = false;
        } else if seen && now - stayed_at >= STAY_EVERY_MS {
            power::stay_awake();
            stayed_at = now;
        }

        let kept_on = screen_kept_on();
        let state = app.state();
        let check_every = u64::from(state.get(EVERY)) * 1000;
        let every = if kept_on { u64::from(state.get(VIDEO)) * 1000 } else { check_every };
        // `last_check` can be later than `now`: asking about cameras, above, takes a moment.
        let left = check_every.saturating_sub(idle_ms()).max(every.saturating_sub(now.saturating_sub(last_check)));
        app.publish(|s| {
            s.mode = WATCHING;
            s.camera = 0;
            s.gaming = 0;
            s.screen_kept_on = kept_on.into();
            s.since = (now + left).saturating_sub(every);
            s.until = now + left;
        });
        if left > 0 {
            continue;
        }

        seen = cycle(&mut checker, kept_on);
        stayed_at = 0;
        last_check = now_ms();
        last_tick = last_check;
        trim_at = Some(last_check + 3000);
    }
}

/// Asks for a newer release now and then, passes on what was found, and installs it when told.
fn look_after_updates(updates: &mut updates::Updates, gaming: bool) {
    let app = app();
    let wanted = app.state().get(UPDATES) != 0;
    if app.update_wanted.swap(false, SeqCst) && updates.version != 0 {
        log("downloading the update");
        let started = updates.install();
        app.publish(|s| (s.updating, s.check) = (if started { UPDATE_DOWNLOADING } else { UPDATE_FAILED }, CHECK_NONE));
    }
    if app.check_wanted.swap(false, SeqCst) {
        log("asked to check for updates");
        let shows = updates.check_now();
        if shows != CHECK_NONE {
            app.publish(|s| (s.check, s.updating) = (shows, 0));
        }
    }
    if wanted {
        updates.offer_anyway = false;
    }
    match updates.tick(wanted && !gaming && !app.screen_off()) {
        updates::News::Found(version, build) => {
            log(&format!("version {} is available", offer_text(version, build)));
            app.publish(|s| (s.update, s.update_build) = (version, build));
            tray::announce(HWND(app.window.load(SeqCst) as *mut _));
        }
        updates::News::Failed => {
            log("the update did not work");
            app.publish(|s| s.updating = UPDATE_FAILED);
        }
        updates::News::Button(shows) => {
            match shows {
                CHECK_CURRENT => log("no newer version"),
                CHECK_FAILED => log("could not ask GitHub for updates"),
                _ => {}
            }
            app.publish(|s| s.check = shows);
        }
        updates::News::None => {}
    }
    if app.state().checked_at != updates.checked {
        app.publish(|s| s.checked_at = updates.checked);
    }
    // Turned off, nothing is offered either, unless the button was used.
    let offered = if wanted || updates.offer_anyway { updates.version } else { 0 };
    let build = if offered != 0 { updates.build } else { 0 };
    if (app.state().update, app.state().update_build) != (offered, build) {
        app.publish(|s| (s.update, s.update_build, s.updating) = (offered, build, 0));
    }
}

/// One look on request: shows the result and never sleeps. It was asked for, so the popup says
/// how it went even where checks are otherwise silent.
fn single_look(checker: &mut Checker) -> bool {
    let app = app();
    let kept_on = screen_kept_on();
    app.publish(|s| (s.screen_kept_on, s.asked) = (kept_on.into(), 1));
    app.hint(HINT_NONE);
    let moves = app.lid_moves.load(SeqCst);
    app.show(LOOKING, true, 0);
    ensure_island();
    let seen = checker.look("check now", FIRST_LOOK_MS, 0, &mut || app.quit.load(SeqCst) || app.lid_moves.load(SeqCst) != moves);
    let found = matches!(seen, Seen::Face);
    match seen {
        Seen::Face => hold(FOUND, FOUND_MS),
        Seen::Nobody => hold(NOBODY, 1700),
        Seen::Unknown => hold(UNAVAILABLE, 3000),
        Seen::Stopped => {}
    }
    app.rest();
    found
}

/// Leaves a result on screen for a moment.
fn hold(mode: u32, ms: u64) {
    let app = app();
    app.show(mode, false, 0);
    wait(ms, &|| app.quit.load(SeqCst) || app.check_now.load(SeqCst));
    // Cleared here: the loop would only get round to it up to a second later.
    app.rest();
}

/// One look. If nobody is there, the warning, with the camera still scanning, and then sleep.
/// Ends early when someone is seen or input arrives. True if it ended on someone being there.
fn cycle(checker: &mut Checker, video: bool) -> bool {
    let app = app();
    let started = now_ms();
    // A video has its own say on what appears and whether the screen dims.
    app.publish(|s| s.screen_kept_on = video.into());
    app.hint(HINT_NONE);
    let warn = u64::from(app.state().get(WARN)) * 1000;
    let action = app.state().get(ACTION);
    let show = app.state().show_checks();
    let dims = app.state().dim() == 2;
    // A lid that moves changes which camera may look, so what was begun is dropped.
    let moves = app.lid_moves.load(SeqCst);
    let cancelled = || (!app.ignore_input && idle_ms() < now_ms() - started) || app.interrupted() || app.lid_moves.load(SeqCst) != moves;
    let stop = |what: &str| {
        app.rest();
        log(what);
        false
    };
    let found = || {
        hold(FOUND, FOUND_MS);
        true
    };

    app.show(LOOKING, true, 0);
    if show || dims {
        ensure_island();
    }
    match checker.look("check", FIRST_LOOK_MS, 0, &mut || cancelled()) {
        Seen::Face if show => return found(),
        Seen::Face => {
            app.rest();
            return true;
        }
        Seen::Unknown => {
            hold(UNAVAILABLE, 3000);
            return false;
        }
        Seen::Stopped => return stop("input: cancelled"),
        Seen::Nobody if cancelled() => return stop("input: cancelled"),
        Seen::Nobody => {}
    }

    log("nobody there: showing the warning and still scanning");
    app.show(WARNING, true, warn);
    let warned = now_ms();
    ensure_island();
    loop {
        let left = warn.saturating_sub(now_ms() - warned);
        if left < 500 {
            break;
        }
        // Watches until the very end, so stepping back in at the last moment still counts.
        // Opening the camera means this finishes a little after the countdown does.
        // Long enough for the several pictures that "nobody" takes, even right at the end.
        let watch = left.clamp(SHORTEST_SCAN_MS, LONGEST_SCAN_MS);
        let seen = checker.look("warning scan", watch, 150, &mut || {
            ensure_island();
            cancelled()
        });
        match seen {
            // Only a clear "nobody" goes on to sleep: a face or a camera error stops it.
            Seen::Face => return found(),
            Seen::Unknown => {
                hold(UNAVAILABLE, 3000);
                return false;
            }
            Seen::Stopped => return stop("warning cancelled"),
            Seen::Nobody if cancelled() => return stop("warning cancelled"),
            Seen::Nobody => {}
        }
    }
    if now_ms() - warned > warn + 5000 {
        return stop("the warning ran far too long (slept through it?): not sleeping");
    }
    app.publish(|s| s.camera = 0);
    if !wait(warn.saturating_sub(now_ms() - warned), &cancelled) {
        return stop("warning cancelled");
    }
    app.rest();
    act(action, started);
    false
}

/// Does what was chosen for when nobody is there, unless someone touched something just now.
fn act(action: u32, started: u64) {
    let app = app();
    let doing = ["sleeping", "hibernating", "locking", "turning the screen off"][action as usize];
    if app.dry_run {
        return log(&format!("WOULD BE {} NOW", doing.to_uppercase()));
    }
    log(doing);
    sleep(Duration::from_millis(200));
    if idle_ms() < now_ms() - started {
        return log("input at the last moment: staying as it is");
    }
    let own = HWND(app.window.load(SeqCst) as *mut _);
    match action {
        ACTION_LOCK => {
            if !lock_workstation() {
                log("Windows refused to lock");
            }
            return;
        }
        ACTION_HIBERNATE => {
            if power::suspend(true) {
                return;
            }
            log("Windows refused to hibernate: sleeping instead");
        }
        ACTION_SCREEN_OFF => return screen_off_through(own),
        _ => {}
    }
    match power::kind() {
        // An older kind of sleep, asked for directly. Returns once the PC is awake again.
        power::Sleep::Suspend => {
            if !power::suspend(false) {
                log("Windows refused to sleep: turning the screen off");
                screen_off_through(own);
            }
            return;
        }
        // Screen off, which takes a Modern Standby PC into sleep. Where there is no sleep at all,
        // it is what remains.
        power::Sleep::ScreenOff => {}
    }
    // Asked through our own window, so no other program receives a copy that it might act on later.
    let offs = app.screen_offs.load(SeqCst);
    let asked = now_ms();
    screen_off_through(own);
    sleep(Duration::from_secs(3));
    let untouched = now_ms() - asked < 10_000 && idle_ms() >= now_ms() - started;
    if app.screen_offs.load(SeqCst) == offs && untouched {
        log("the screen stayed on: asking every window");
        screen_off_through(HWND_BROADCAST);
        sleep(Duration::from_secs(3));
    }
}

#[cfg(not(feature = "harness"))]
fn lock_workstation() -> bool {
    unsafe { LockWorkStation() }.is_ok()
}

#[cfg(feature = "harness")]
fn lock_workstation() -> bool {
    fake::signal("lock");
    // Windows then says that the session is locked.
    app().lock(true);
    true
}

/// The fake Windows turns its screen off when asked, unless told to ignore it.
#[cfg(feature = "harness")]
fn screen_off_through(window: HWND) {
    let everyone = window == HWND_BROADCAST;
    fake::signal(if everyone { "screen-off everyone" } else { "screen-off own" });
    if !fake::yes("screen_stays_on") && (everyone || !fake::yes("ignores_own_window")) {
        app().screen(false);
    }
}

#[cfg(not(feature = "harness"))]
fn screen_off_through(window: HWND) {
    unsafe {
        let _ = PostMessageW(Some(window), WM_SYSCOMMAND, WPARAM(SC_MONITORPOWER as usize), LPARAM(2));
    }
}

fn on_battery() -> bool {
    #[cfg(feature = "harness")]
    return fake::yes("battery");
    #[cfg(not(feature = "harness"))]
    real_on_battery()
}

#[cfg(not(feature = "harness"))]
fn real_on_battery() -> bool {
    let mut status = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut status) }.is_ok() && status.ACLineStatus == 0
}

/// Starts the settings or setup window, which takes the foreground.
fn open_window(flag: &str) {
    if let Ok(child) = Command::new(beside_exe("nodoff-panel.exe")).arg(flag).spawn() {
        unsafe {
            let _ = AllowSetForegroundWindow(child.id());
        }
    }
}

fn open_settings_of_running_copy() {
    unsafe {
        if let Ok(window) = FindWindowW(APP_CLASS, PCWSTR::null()) {
            let mut id = 0;
            GetWindowThreadProcessId(window, Some(&mut id));
            let _ = AllowSetForegroundWindow(id);
            let _ = PostMessageW(Some(window), WM_FROM_PANEL, WPARAM(CMD_OPEN), LPARAM(0));
        }
    }
}

/// Asks the copy that is running to quit, and waits for it to end.
fn quit_running_copy() {
    unsafe {
        if let Ok(test) = FindWindowW(TEST_CLASS, PCWSTR::null()) {
            let _ = PostMessageW(Some(test), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
        let Ok(window) = FindWindowW(APP_CLASS, PCWSTR::null()) else { return };
        let mut id = 0;
        GetWindowThreadProcessId(window, Some(&mut id));
        let process = OpenProcess(PROCESS_SYNCHRONIZE, false, id);
        let _ = PostMessageW(Some(window), WM_FROM_PANEL, WPARAM(CMD_QUIT), LPARAM(0));
        if let Ok(process) = process {
            WaitForSingleObject(process, 15_000);
            let _ = CloseHandle(process);
        }
        // Its windows notice and close by themselves; the installer must not find them running.
        let end = now_ms() + 2000;
        while now_ms() < end && [SETTINGS_CLASS, SETUP_CLASS].iter().any(|&class| FindWindowW(class, PCWSTR::null()).is_ok()) {
            sleep(Duration::from_millis(50));
        }
        sleep(Duration::from_millis(200));
    }
}

/// False if `cancel` became true before the time was up.
fn wait(ms: u64, cancel: &dyn Fn() -> bool) -> bool {
    let end = now_ms() + ms;
    while now_ms() < end {
        if cancel() {
            return false;
        }
        sleep(Duration::from_millis(100));
    }
    !cancel()
}

#[derive(PartialEq)]
enum Seen {
    Face,
    Nobody,
    Unknown,
    /// Ended early because it no longer mattered.
    Stopped,
}

struct Checker {
    /// A helper that did not finish in time. No new one starts while it lives.
    hung: Option<Child>,
}

impl Checker {
    fn look(&mut self, label: &str, watch_ms: u64, gap_ms: u64, meanwhile: &mut dyn FnMut() -> bool) -> Seen {
        let (seen, detail) = self.run(watch_ms, gap_ms, meanwhile);
        let word = match seen {
            Seen::Face => "face",
            Seen::Nobody => "nobody",
            Seen::Unknown => "could not check, so staying awake",
            Seen::Stopped => "stopped",
        };
        log(&format!("{label}: {word} [{detail}]"));
        seen
    }

    fn run(&mut self, watch_ms: u64, gap_ms: u64, meanwhile: &mut dyn FnMut() -> bool) -> (Seen, String) {
        if let Some(child) = &mut self.hung {
            if matches!(child.try_wait(), Ok(None)) {
                return (Seen::Unknown, "previous check is still stuck".into());
            }
            self.hung = None;
        }
        // Until the helper says otherwise, a look that fails has no reason to give.
        app().publish(|s| s.why = WHY_OTHER);
        if let Some(program) = camera_user() {
            app().publish(|s| s.why = WHY_IN_USE);
            return (Seen::Unknown, format!("camera in use by {program}"));
        }

        let started = now_ms();
        let spawned = Command::new(beside_exe("nodoff-camera.exe"))
            .args([watch_ms.to_string(), gap_ms.to_string(), SMALLEST[app().state().get(DISTANCE) as usize].to_string()])
            .arg(DETAIL_NEEDED.to_string())
            .args(camera_args(camera_pick().as_ref()))
            // A camera under a closed lid sees nobody, so it is not to be used.
            .args(app().lid_closed.load(SeqCst).then_some("--external"))
            .stdout(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
        let mut child = match spawned {
            Ok(child) => child,
            Err(error) => return (Seen::Unknown, format!("cannot start the helper: {error}")),
        };
        // The helper reports as it watches, so its lines are read while it runs.
        let (send, lines) = std::sync::mpsc::channel();
        let reader = child.stdout.take().map(|stdout| {
            std::thread::spawn(move || {
                BufReader::new(stdout).lines().map_while(Result::ok).for_each(|line| drop(send.send(line)));
            })
        });
        let (mut output, mut used) = (String::new(), "");
        let mut take = |line: String| {
            if let Some(side) = line.strip_prefix("USING ") {
                let (at, words) = if side == "outside" { (CAMERA_PLUGGED_IN, " from=plug-in") } else { (CAMERA_BUILT_IN, " from=built-in") };
                used = words;
                return app().publish(|s| s.camera_at = at);
            }
            match line.strip_prefix("SAW ") {
                Some("far") => app().hint(HINT_CLOSER),
                Some("partial") => app().hint(HINT_MOVE_IN),
                Some(_) => app().hint(HINT_NONE),
                None => output = line,
            }
        };
        let status = loop {
            lines.try_iter().for_each(&mut take);
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if now_ms() - started < HELPER_TIMEOUT_MS => {
                    if meanwhile() {
                        // Ending the helper releases the camera at once.
                        let _ = child.kill();
                        sleep(Duration::from_millis(200));
                        if matches!(child.try_wait(), Ok(None)) {
                            self.hung = Some(child);
                        }
                        return (Seen::Stopped, format!("after {}ms", now_ms() - started));
                    }
                    sleep(Duration::from_millis(100));
                }
                _ => {
                    let _ = child.kill();
                    self.hung = Some(child);
                    return (Seen::Unknown, "helper did not finish".into());
                }
            }
        };
        if let Some(reader) = reader {
            let _ = reader.join();
        }
        lines.try_iter().for_each(&mut take);
        if status.code() == Some(12) {
            app().publish(|s| s.why = WHY_DARK);
        }
        let seen = match status.code() {
            Some(10) => Seen::Face,
            Some(11) => Seen::Nobody,
            // Too dark to tell (12) counts as not knowing, like any failure: never as nobody.
            _ => Seen::Unknown,
        };
        (seen, format!("{}{used} took={}ms", output.trim(), now_ms() - started))
    }
}

/// Whether a camera is plugged in from outside, asked of the helper so that the tray program
/// stays small. No camera is opened. Without an answer it counts as no.
fn external_camera() -> bool {
    let spawned = Command::new(beside_exe("nodoff-camera.exe")).arg("--probe").creation_flags(CREATE_NO_WINDOW).spawn();
    let Ok(mut child) = spawned else { return false };
    let started = now_ms();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.code() == Some(10),
            Ok(None) if now_ms() - started < 10_000 && !app().quit.load(SeqCst) => sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                return false;
            }
        }
    }
}

/// Starts the island unless it is already up. It closes itself when there is nothing to show.
fn ensure_island() {
    let mut island = app().island.lock().unwrap_or_else(|p| p.into_inner());
    if island.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None))) {
        return;
    }
    *island = Command::new(beside_exe("nodoff-panel.exe")).arg("--island").spawn().ok();
}

/// Collects the island's process, ending it if it is somehow still there.
fn close_island() {
    if let Some(mut child) = app().island.lock().unwrap_or_else(|p| p.into_inner()).take() {
        if matches!(child.try_wait(), Ok(None)) {
            let _ = child.kill();
        }
        let _ = child.wait();
    }
}

/// The camera test and the setup screen show the camera: no checks, and no sleep, meanwhile.
/// Minimised, they are out of the way and no longer count.
fn camera_window_open() -> bool {
    unsafe {
        [TEST_CLASS, SETUP_CLASS]
            .iter()
            .any(|&class| FindWindowW(class, PCWSTR::null()).is_ok_and(|window| !IsIconic(window).as_bool()))
    }
}

/// Whether some program is asking Windows to keep the display on, as video players do.
fn screen_kept_on() -> bool {
    #[cfg(feature = "harness")]
    return fake::yes("video");
    #[cfg(not(feature = "harness"))]
    real_screen_kept_on()
}

#[cfg(not(feature = "harness"))]
fn real_screen_kept_on() -> bool {
    const ES_DISPLAY_REQUIRED: u32 = 0x2;
    let mut state = 0u32;
    let status = unsafe {
        CallNtPowerInformation(SystemExecutionState, None, 0, Some((&mut state as *mut u32).cast()), 4)
    };
    status.is_ok() && state & ES_DISPLAY_REQUIRED != 0
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// The program using a camera right now, according to Windows' privacy records.
fn camera_user() -> Option<String> {
    #[cfg(feature = "harness")]
    return fake::get("camera_user");
    #[cfg(not(feature = "harness"))]
    real_camera_user()
}

#[cfg(not(feature = "harness"))]
fn real_camera_user() -> Option<String> {
    const WEBCAM: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\CapabilityAccessManager\\ConsentStore\\webcam";
    let non_packaged = format!("{WEBCAM}\\NonPackaged");
    active_program(WEBCAM).or_else(|| active_program(&non_packaged))
}

fn active_program(path: &str) -> Option<String> {
    let mut key = HKEY::default();
    let path = wide(path);
    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(path.as_ptr()), None, KEY_READ, &mut key) != ERROR_SUCCESS {
            return None;
        }
    }
    let mut found = None;
    for index in 0.. {
        let mut name = [0u16; 512];
        let mut len = name.len() as u32;
        let listed = unsafe {
            RegEnumKeyExW(key, index, Some(PWSTR(name.as_mut_ptr())), &mut len, None, None, None, None)
        };
        if listed != ERROR_SUCCESS {
            break;
        }
        let program = String::from_utf16_lossy(&name[..len as usize]);
        if program.ends_with("nodoff-camera.exe") {
            continue;
        }
        let time = |value: PCWSTR| {
            let mut data = 0u64;
            let mut size = 8u32;
            let read = unsafe {
                RegGetValueW(key, PCWSTR(name.as_ptr()), value, RRF_RT_REG_QWORD, None, Some((&mut data as *mut u64).cast()), Some(&mut size))
            };
            (read == ERROR_SUCCESS).then_some(data)
        };
        // In use: it has a start time and no stop time yet.
        if time(w!("LastUsedTimeStop")) == Some(0) && time(w!("LastUsedTimeStart")) > Some(0) {
            found = Some(program.rsplit('#').next().unwrap_or(&program).to_string());
            break;
        }
    }
    unsafe {
        let _ = RegCloseKey(key);
    }
    found
}

#[cfg(not(feature = "harness"))]
const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
#[cfg(not(feature = "harness"))]
const RUN_NAME: PCWSTR = w!("Nodoff");

#[cfg(feature = "harness")]
fn autostart_is_on() -> bool {
    data_dir().join("run-key").exists()
}

#[cfg(feature = "harness")]
fn set_autostart(on: bool) {
    let path = data_dir().join("run-key");
    let _ = if on { std::fs::write(path, "") } else { std::fs::remove_file(path) };
}

#[cfg(not(feature = "harness"))]
fn autostart_is_on() -> bool {
    unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_NAME, RRF_RT_REG_SZ, None, None, None) == ERROR_SUCCESS }
}

/// Starts with Windows at sign-in, through the current user's Run key.
#[cfg(not(feature = "harness"))]
fn set_autostart(on: bool) {
    let mut key = HKEY::default();
    unsafe {
        // Created when missing: a new account may have no startup list yet.
        let opened = RegCreateKeyExW(HKEY_CURRENT_USER, RUN_KEY, None, None, REG_OPTION_NON_VOLATILE, KEY_SET_VALUE, None, &mut key, None);
        if opened != ERROR_SUCCESS {
            return log("could not open the startup list");
        }
        if on {
            let exe = std::env::current_exe().unwrap_or_default();
            let command = wide(&format!("\"{}\"", exe.display()));
            let bytes = std::slice::from_raw_parts(command.as_ptr().cast::<u8>(), command.len() * 2);
            let _ = RegSetValueExW(key, RUN_NAME, None, REG_SZ, Some(bytes));
        } else {
            let _ = RegDeleteValueW(key, RUN_NAME);
        }
        let _ = RegCloseKey(key);
    }
}

fn load_settings() -> [u32; COUNT] {
    let text = std::fs::read_to_string(data_dir().join("settings.txt")).unwrap_or_default();
    let mut settings = DEFAULTS;
    for (name, value) in text.lines().filter_map(|line| line.split_once('=')) {
        if let (Some(index), Ok(value)) = (KEYS.iter().position(|k| *k == name), value.trim().parse()) {
            if CHOICES[index].contains(&value) {
                settings[index] = value;
            }
        }
    }
    settings
}

/// A choice this PC cannot carry out, the default on a PC that has no sleep say, becomes sleep, or
/// turning the screen off where there is none. So the windows never promise what will not happen.
fn offered_actions_only(settings: &mut [u32; COUNT]) {
    let offered = power::actions();
    let fallback = if offered.contains(&ACTION_SLEEP) { ACTION_SLEEP } else { ACTION_SCREEN_OFF };
    for i in [ACTION, BATTERY_ACTION] {
        if !offered.contains(&settings[i]) {
            settings[i] = fallback;
        }
    }
}

fn save_settings(settings: [u32; COUNT]) {
    let text: String = KEYS.iter().zip(settings).map(|(k, v)| format!("{k}={v}\n")).collect();
    if std::fs::write(data_dir().join("settings.txt"), text).is_err() {
        log("could not save the settings");
    }
}

pub fn beside_exe(name: &str) -> PathBuf {
    let mut path = std::env::current_exe().unwrap_or_default();
    path.set_file_name(name);
    path
}

fn log(message: &str) {
    let path = data_dir().join("nodoff.log");
    // Start over rather than grow without limit.
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > 200_000) {
        let _ = std::fs::remove_file(&path);
    }
    let t = unsafe { GetLocalTime() };
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "{:02}/{:02} {:02}:{:02}:{:02}  {message}", t.wDay, t.wMonth, t.wHour, t.wMinute, t.wSecond);
    }
}
