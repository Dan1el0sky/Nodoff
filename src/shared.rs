// Copyright (C) 2026 Dan1el0sky
// SPDX-License-Identifier: GPL-3.0-only

//! What Nodoff's programs have in common: names, the state they share and a few Windows helpers.
#![allow(dead_code)]

use std::path::PathBuf;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows::Win32::System::Memory::{
    CreateFileMappingW, MapViewOfFile, OpenFileMappingW, SetProcessWorkingSetSizeEx, FILE_MAP_ALL_ACCESS, FILE_MAP_READ, PAGE_READWRITE,
};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::System::SystemInformation::{GetTickCount, GetTickCount64};
use windows::Win32::System::Threading::GetCurrentProcess;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows::Win32::UI::WindowsAndMessaging::WM_APP;

/// The names other programs find Nodoff by. The test build has its own, so that testing never
/// touches an installed copy.
#[cfg(not(feature = "harness"))]
mod names {
    use windows::core::{w, PCWSTR};
    pub const APP_CLASS: PCWSTR = w!("NodoffApp");
    pub const PANEL_CLASS: PCWSTR = w!("NodoffPanel");
    pub const TEST_CLASS: PCWSTR = w!("NodoffCameraTest");
    pub const SETTINGS_CLASS: PCWSTR = w!("NodoffSettings");
    pub const SETUP_CLASS: PCWSTR = w!("NodoffSetup");
    pub const DIM_CLASS: PCWSTR = w!("NodoffDim");
    pub const MAPPING: PCWSTR = w!("Local\\NodoffState");
    pub const ONE_COPY: PCWSTR = w!("Local\\Nodoff");
}
#[cfg(feature = "harness")]
mod names {
    use windows::core::{w, PCWSTR};
    pub const APP_CLASS: PCWSTR = w!("NodoffTestApp");
    pub const PANEL_CLASS: PCWSTR = w!("NodoffTestPanel");
    pub const TEST_CLASS: PCWSTR = w!("NodoffTestCameraTest");
    pub const SETTINGS_CLASS: PCWSTR = w!("NodoffTestSettings");
    pub const SETUP_CLASS: PCWSTR = w!("NodoffTestSetup");
    pub const DIM_CLASS: PCWSTR = w!("NodoffTestDim");
    pub const MAPPING: PCWSTR = w!("Local\\NodoffTestState");
    pub const ONE_COPY: PCWSTR = w!("Local\\NodoffTest");
}
pub use names::*;

/// The test build's stand-in for the world outside: what the fake camera sees, how the fake PC
/// sleeps and which screens it has are read from `world.txt` in the data folder, and what Nodoff
/// asks of it is written to `signals.log`. None of this is in the released programs.
#[cfg(feature = "harness")]
pub mod fake {
    use std::io::Write;

    /// Posted to the tray window in place of Windows' own notices: wparam is one of the values
    /// below, lparam 1 or 0.
    pub const WM_FAKE: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 20;
    pub const LID_CLOSED: usize = 1;
    pub const SCREEN_ON: usize = 2;
    pub const LOCKED: usize = 3;
    pub const DEVICES_CHANGED: usize = 4;

    pub fn get(key: &str) -> Option<String> {
        let text = std::fs::read_to_string(super::data_dir().join("world.txt")).ok()?;
        text.lines().find_map(|line| Some(line.strip_prefix(key)?.strip_prefix('=')?.to_string()))
    }

    pub fn number(key: &str) -> u64 {
        get(key).and_then(|v| v.parse().ok()).unwrap_or(0)
    }

    pub fn yes(key: &str) -> bool {
        number(key) != 0
    }

    pub fn signal(line: &str) {
        let path = super::data_dir().join("signals.log");
        if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
            let _ = file.write_all(format!("{line}\n").as_bytes());
        }
    }
}

/// Sent by the panel to the tray program: wparam is a CMD_ value, lparam its argument.
pub const WM_FROM_PANEL: u32 = WM_APP + 1;
pub const CMD_CHECK: usize = 1;
pub const CMD_PAUSE: usize = 2;
pub const CMD_QUIT: usize = 3;
pub const CMD_AUTOSTART: usize = 4;
pub const CMD_TEST: usize = 5;
/// CMD_SET + setting index, lparam = seconds.
pub const CMD_SET: usize = 10;
/// Open the settings window: sent when Nodoff is started while already running.
pub const CMD_OPEN: usize = 6;
/// Download and install the newer release.
pub const CMD_UPDATE: usize = 7;
/// Ask GitHub for a newer release now.
pub const CMD_CHECK_UPDATE: usize = 8;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// A development build, made for a pull request: its number and the build's. None in a release.
pub fn dev_build() -> Option<(u32, u32)> {
    // The test says which kind it is, so one test build covers both.
    #[cfg(feature = "harness")]
    if fake::yes("dev_build") {
        return Some((fake::number("dev_pr") as u32, fake::number("dev_build") as u32));
    }
    let number = |text: Option<&str>| text.and_then(|t| t.parse::<u32>().ok()).filter(|&n| n > 0);
    number(option_env!("NODOFF_BUILD")).map(|build| (number(option_env!("NODOFF_PR")).unwrap_or(0), build))
}

/// Whether what is on offer is worth moving to from what is running. A release counts when its
/// number is higher. A development build (`build` above 0) only counts to another development
/// build, and among equal numbers the later build wins.
pub fn is_newer(version: u32, build: u32, running: u32, running_build: Option<u32>) -> bool {
    match running_build {
        _ if version == 0 => false,
        None => build == 0 && version > running,
        Some(at) => version > running || version == running && build > at,
    }
}

/// How an update on offer reads.
pub fn offer_text(version: u32, build: u32) -> String {
    match build {
        0 => version_text(version),
        _ => format!("{} build {build}", version_text(version)),
    }
}
pub const UPDATE_DOWNLOADING: u32 = 1;
pub const UPDATE_FAILED: u32 = 2;
/// What the "check for updates now" button has to say. CHECK_NONE: nothing, it can be pressed.
pub const CHECK_NONE: u32 = 0;
pub const CHECK_RUNNING: u32 = 1;
pub const CHECK_CURRENT: u32 = 2;
pub const CHECK_FAILED: u32 = 3;

/// "1.2.3", with or without a leading v, as one number that compares like a version.
pub fn version_number(text: &str) -> Option<u32> {
    let mut parts = text.strip_prefix('v').unwrap_or(text).split('.').map(|p| p.parse::<u32>().ok().filter(|&n| n < 1000));
    let (major, minor, patch) = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then(|| major * 1_000_000 + minor * 1000 + patch)
}

pub fn version_text(number: u32) -> String {
    format!("{}.{}.{}", number / 1_000_000, number / 1000 % 1000, number % 1000)
}

#[cfg(test)]
mod version_tests {
    use super::*;

    #[test]
    fn a_release_is_newer_only_by_its_number() {
        let (old, new) = (1_003_000, 1_003_001);
        assert!(is_newer(new, 0, old, None));
        assert!(!is_newer(old, 0, old, None));
        // A released copy never moves to a development build.
        assert!(!is_newer(new, 7, old, None));
    }

    #[test]
    fn a_development_build_moves_to_later_builds_and_higher_releases() {
        let (old, new) = (1_003_000, 1_003_001);
        assert!(is_newer(new, 0, old, Some(5)));
        assert!(is_newer(new, 1, old, Some(5)));
        assert!(is_newer(old, 6, old, Some(5)));
        // The release of the very number being tried is not news.
        assert!(!is_newer(old, 0, old, Some(5)));
        assert!(!is_newer(old, 5, old, Some(5)));
        assert!(!is_newer(old, 4, new, Some(5)));
        assert!(!is_newer(0, 0, old, Some(5)));
    }

    #[test]
    fn versions_compare_as_numbers() {
        assert!(version_number("v1.10.0") > version_number("1.9.9"));
        assert_eq!(version_number("v1.2.3").map(version_text).as_deref(), Some("1.2.3"));
        assert_eq!(version_number("1.2"), None);
        assert_eq!(version_number("1.2.3-beta"), None);
    }
}

/// Where settings and logs live: %LOCALAPPDATA%\Nodoff, made if missing.
pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map_or_else(std::env::temp_dir, PathBuf::from);
    let folder = base.join("Nodoff");
    let _ = std::fs::create_dir_all(&folder);
    folder
}

/// A camera picked by name. Without one Nodoff chooses for itself.
#[derive(Clone, PartialEq)]
pub struct Pick {
    pub infrared: bool,
    pub name: String,
}

pub fn camera_pick() -> Option<Pick> {
    let text = std::fs::read_to_string(data_dir().join("camera.txt")).ok()?;
    let (kind, name) = text.trim_end_matches(['\r', '\n']).split_once('\t')?;
    Some(Pick { infrared: kind == "ir", name: name.to_string() })
}

pub fn save_camera_pick(pick: Option<&Pick>) {
    let path = data_dir().join("camera.txt");
    let _ = match pick {
        Some(pick) => std::fs::write(path, format!("{}\t{}\n", if pick.infrared { "ir" } else { "webcam" }, pick.name)),
        None => std::fs::remove_file(path),
    };
}

/// The camera helper's arguments for a pick.
pub fn camera_args(pick: Option<&Pick>) -> Vec<String> {
    pick.map_or_else(Vec::new, |p| vec![if p.infrared { "--ir" } else { "--webcam" }.into(), "--name".into(), p.name.clone()])
}

/// The smallest face that counts for the distance in the settings file.
pub fn smallest_face() -> u32 {
    let text = std::fs::read_to_string(data_dir().join("settings.txt")).unwrap_or_default();
    let at = text.lines().find_map(|line| line.strip_prefix("distance=")?.trim().parse::<usize>().ok());
    SMALLEST[at.filter(|&i| i < SMALLEST.len()).unwrap_or(1)]
}

pub const WATCHING: u32 = 0;
pub const LOOKING: u32 = 1;
pub const FOUND: u32 = 2;
pub const NOBODY: u32 = 3;
pub const CLOSER: u32 = 4;
pub const WARNING: u32 = 5;
pub const PAUSED: u32 = 6;
pub const UNAVAILABLE: u32 = 7;

/// Faces shorter than these, in camera pixels, are too far away to count. One for each distance:
/// close by, normal, far back.
pub const SMALLEST: [u32; 3] = [80, 55, 40];

/// The share of a picture, in thousandths, that has to hold fine detail for it to count as showing
/// something. Anything covering the lens is out of focus and has next to none.
pub const DETAIL_NEEDED: u64 = 5;

/// What to ask of someone the camera sees but cannot count.
pub const CAMERA_BUILT_IN: u32 = 1;
pub const CAMERA_PLUGGED_IN: u32 = 2;

pub const HINT_NONE: u32 = 0;
pub const HINT_CLOSER: u32 = 1;
pub const HINT_MOVE_IN: u32 = 2;

pub const EVERY: usize = 0;
pub const VIDEO: usize = 1;
pub const WARN: usize = 2;
/// 0 never dims the screen, 1 during the warning, 2 during every check too.
pub const DIM: usize = 3;
/// Whether the island shows each check, not only the warning.
pub const SHOW: usize = 4;
/// DIM and SHOW again, for while a video keeps the screen on.
pub const VIDEO_DIM: usize = 5;
pub const VIDEO_SHOW: usize = 6;
/// What happens when nobody is there: an ACTION_ value.
pub const ACTION: usize = 7;
/// Whether the BATTERY_ settings replace their namesakes while on battery.
pub const BATTERY: usize = 8;
pub const BATTERY_EVERY: usize = 9;
pub const BATTERY_WARN: usize = 10;
pub const BATTERY_SHOW: usize = 11;
pub const BATTERY_DIM: usize = 12;
pub const BATTERY_ACTION: usize = 13;
/// Index into SMALLEST.
pub const DISTANCE: usize = 14;
/// Stop looking while a game is in front.
pub const GAMING: usize = 15;
/// Whether to ask GitHub for newer releases.
pub const UPDATES: usize = 16;
/// Whether the screens without the popup join every check, or only the warning.
pub const OTHERS: usize = 17;
pub const COUNT: usize = 18;
pub const DEFAULTS: [u32; COUNT] = [30, 120, 10, 1, 1, 1, 0, 0, 0, 60, 10, 0, 1, 0, 1, 1, 1, 1];
pub const KEYS: [&str; COUNT] = [
    "every", "video", "warn", "dim", "show", "video_dim", "video_show", "action", "battery", "battery_every",
    "battery_warn", "battery_show", "battery_dim", "battery_action", "distance", "gaming", "updates", "other_displays",
];
pub const CHOICES: [&[u32]; COUNT] = [
    &[15, 30, 60, 120], &[60, 120, 300], &[5, 10, 20], &[0, 1, 2], &[0, 1], &[0, 1, 2], &[0, 1], &[0, 1, 2, 3],
    &[0, 1], &[15, 30, 60, 120, 300], &[5, 10, 20], &[0, 1], &[0, 1, 2], &[0, 1, 2, 3], &[0, 1, 2], &[0, 1], &[0, 1], &[0, 1],
];

pub const ACTION_SLEEP: u32 = 0;
pub const ACTION_HIBERNATE: u32 = 1;
pub const ACTION_LOCK: u32 = 2;
pub const ACTION_SCREEN_OFF: u32 = 3;

/// "Sleeping in" and "Sleeps", for each action.
pub fn action_words(action: u32) -> (&'static str, &'static str) {
    match action {
        ACTION_HIBERNATE => ("Hibernating in", "Hibernates"),
        ACTION_LOCK => ("Locking in", "Locks"),
        ACTION_SCREEN_OFF => ("Screen off in", "Screen off"),
        _ => ("Sleeping in", "Sleeps"),
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq)]
pub struct State {
    pub mode: u32,
    pub camera: u32,
    /// Start and end of the current countdown, in GetTickCount64 milliseconds.
    pub since: u64,
    pub until: u64,
    pub settings: [u32; COUNT],
    pub autostart: u32,
    pub screen_kept_on: u32,
    pub hint: u32,
    pub on_battery: u32,
    /// A game is in front, and that is why it is paused.
    pub gaming: u32,
    /// Where the camera last used is: a CAMERA_ value.
    pub camera_at: u32,
    /// A newer release, as version_number gives it, or 0.
    pub update: u32,
    /// Its build number if it is a development build, or 0.
    pub update_build: u32,
    /// An UPDATE_ value while installing it, or 0.
    pub updating: u32,
    /// A CHECK_ value, after the button was pressed.
    pub check: u32,
    /// When GitHub last answered, in seconds since 1970, or 0.
    pub checked_at: u64,
}

impl State {
    /// Paused because the lid is closed and no camera is plugged in from outside: the one pause
    /// that has no end and no game behind it.
    pub fn lid_paused(&self) -> bool {
        self.mode == PAUSED && self.gaming == 0 && self.until <= self.since
    }

    /// Where a setting is really kept: on battery some have their own.
    pub fn slot(&self, setting: usize) -> usize {
        if self.on_battery == 0 || self.settings[BATTERY] == 0 {
            return setting;
        }
        match setting {
            EVERY => BATTERY_EVERY,
            WARN => BATTERY_WARN,
            SHOW => BATTERY_SHOW,
            DIM => BATTERY_DIM,
            ACTION => BATTERY_ACTION,
            other => other,
        }
    }

    /// The setting in effect now.
    pub fn get(&self, setting: usize) -> u32 {
        self.settings[self.slot(setting)]
    }

    /// How much to dim, going by whether a video is playing.
    pub fn dim(&self) -> u32 {
        self.get(if self.screen_kept_on != 0 { VIDEO_DIM } else { DIM })
    }

    /// Whether checks are shown, going by whether a video is playing.
    pub fn show_checks(&self) -> bool {
        self.get(if self.screen_kept_on != 0 { VIDEO_SHOW } else { SHOW }) != 0
    }
}

pub struct Shared(*mut State);
// One process writes, others read; a torn read only affects one frame.
unsafe impl Send for Shared {}
unsafe impl Sync for Shared {}

impl Shared {
    pub fn create() -> Option<Shared> {
        unsafe {
            let size = size_of::<State>() as u32;
            let mapping = CreateFileMappingW(INVALID_HANDLE_VALUE, None, PAGE_READWRITE, 0, size, MAPPING).ok()?;
            let view = MapViewOfFile(mapping, FILE_MAP_ALL_ACCESS, 0, 0, size as usize);
            (!view.Value.is_null()).then(|| Shared(view.Value.cast()))
        }
    }

    pub fn open() -> Option<Shared> {
        unsafe {
            let mapping = OpenFileMappingW(FILE_MAP_READ.0, false, MAPPING).ok()?;
            let view = MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, size_of::<State>());
            (!view.Value.is_null()).then(|| Shared(view.Value.cast()))
        }
    }

    pub fn read(&self) -> State {
        unsafe { std::ptr::read_volatile(self.0) }
    }

    pub fn write(&self, state: State) {
        unsafe { std::ptr::write_volatile(self.0, state) }
    }
}

/// Hands back the memory that is not in use right now, for Windows to give to something else.
/// Whatever is touched again comes back, so this is only worth doing before a quiet spell.
pub fn trim_memory() {
    unsafe {
        let _ = SetProcessWorkingSetSizeEx(GetCurrentProcess(), usize::MAX, usize::MAX, Default::default());
    }
}

pub fn now_ms() -> u64 {
    unsafe { GetTickCount64() }
}

/// Milliseconds since the last key press, click or mouse move.
pub fn idle_ms() -> u64 {
    // The fake person last touched the keyboard when the test says so.
    #[cfg(feature = "harness")]
    return now_ms().saturating_sub(fake::number("input_at"));
    #[cfg(not(feature = "harness"))]
    real_idle_ms()
}

#[cfg(not(feature = "harness"))]
fn real_idle_ms() -> u64 {
    let mut info = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    unsafe {
        if !GetLastInputInfo(&mut info).as_bool() {
            return 0;
        }
        u64::from(GetTickCount().wrapping_sub(info.dwTime))
    }
}

/// True if Windows is set to light for the given value ("AppsUseLightTheme" or "SystemUsesLightTheme").
pub fn light_theme(value: PCWSTR) -> bool {
    let mut data = 0u32;
    let mut size = 4u32;
    unsafe {
        let _ = RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            value,
            RRF_RT_REG_DWORD,
            None,
            Some((&mut data as *mut u32).cast()),
            Some(&mut size),
        );
    }
    data == 1
}
