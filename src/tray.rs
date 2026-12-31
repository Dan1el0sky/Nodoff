// Copyright (C) 2026 Dan1el0sky
// SPDX-License-Identifier: GPL-3.0-only

//! The tray icon: a viewfinder drawn by hand into a tiny bitmap, so no graphics library stays loaded.

use std::cell::RefCell;
use std::process::{Child, Command};
use std::sync::atomic::Ordering::SeqCst;

use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{RegisterPowerSettingNotification, POWERBROADCAST_SETTING};
use windows::Win32::System::RemoteDesktop::{WTSRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION};
use windows::Win32::System::SystemServices::{GUID_CONSOLE_DISPLAY_STATE, GUID_LIDSWITCH_STATE_CHANGE};
use windows::Win32::UI::HiDpi::{
    GetDpiForSystem, GetSystemMetricsForDpi, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::shared::*;
use crate::{app, beside_exe, WM_STATE_CHANGED};

const WM_TRAY: u32 = WM_APP + 2;
/// Sent by the loop: there is a newer release to tell about.
const WM_ANNOUNCE: u32 = WM_APP + 4;
const ANIMATION: usize = 1;
const HOUSEKEEPING: usize = 2;
const WTS_SESSION_LOCK: u32 = 7;
const WTS_SESSION_UNLOCK: u32 = 8;
const FRAMES: u32 = 7;

/// What the icon looks like, in a 16-unit square.
#[derive(Clone, Copy)]
struct Look {
    half: f32,
    dot: f32,
    pause: f32,
    check: f32,
    alpha: f32,
    frame: [f32; 3],
    centre: [f32; 3],
}

impl Look {
    fn now() -> Look {
        let state = app().state();
        let ink = if light_theme(w!("SystemUsesLightTheme")) { [25.0, 25.0, 27.0] } else { [245.0, 245.0, 246.0] };
        let red = [255.0, 90.0, 95.0];
        let amber = [232.0, 176.0, 75.0];
        let mut look = Look { half: 6.2, dot: 2.0, pause: 0.0, check: 0.0, alpha: 1.0, frame: ink, centre: ink };
        match state.mode {
            LOOKING | CLOSER => (look.half, look.dot) = (5.3, 2.3),
            FOUND => (look.half, look.dot, look.check) = (5.6, 0.0, 1.0),
            NOBODY => (look.dot, look.alpha) = (1.1, 0.7),
            WARNING => (look.frame, look.centre, look.dot) = (amber, amber, 2.4),
            PAUSED => (look.pause, look.alpha) = (1.0, 0.55),
            UNAVAILABLE => look.alpha = 0.5,
            _ => {}
        }
        if state.camera != 0 {
            look.centre = red;
        }
        look
    }

    fn towards(self, to: Look, t: f32) -> Look {
        let mix = |a: f32, b: f32| a + (b - a) * t;
        let colour = |a: [f32; 3], b: [f32; 3]| [mix(a[0], b[0]), mix(a[1], b[1]), mix(a[2], b[2])];
        Look {
            half: mix(self.half, to.half),
            dot: mix(self.dot, to.dot),
            pause: mix(self.pause, to.pause),
            check: mix(self.check, to.check),
            alpha: mix(self.alpha, to.alpha),
            frame: colour(self.frame, to.frame),
            centre: colour(self.centre, to.centre),
        }
    }
}

fn segment(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let t = (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / (dx * dx + dy * dy).max(1e-6)).clamp(0.0, 1.0);
    ((p.0 - a.0 - dx * t).powi(2) + (p.1 - a.1 - dy * t).powi(2)).sqrt()
}

/// Colour and coverage of one point of the icon.
fn sample(look: &Look, x: f32, y: f32) -> Option<[f32; 3]> {
    const ARM: f32 = 3.2;
    const RADIUS: f32 = 1.6;
    const STROKE: f32 = 1.6;
    let h = look.half;
    // All four corners are mirror images of one.
    let p = ((x - 8.0).abs(), (y - 8.0).abs());
    let arc = if p.0 >= h - RADIUS && p.1 >= h - RADIUS {
        (((p.0 - (h - RADIUS)).powi(2) + (p.1 - (h - RADIUS)).powi(2)).sqrt() - RADIUS).abs()
    } else {
        f32::MAX
    };
    let edge = segment(p, (h, h - ARM), (h, h - RADIUS)).min(segment(p, (h - RADIUS, h), (h - ARM, h)));
    if arc.min(edge) <= STROKE / 2.0 {
        return Some(look.frame);
    }
    if look.pause > 0.5 {
        let bar = segment((p.0, y), (1.5, 5.8), (1.5, 10.2));
        return (bar <= 0.8).then_some(look.centre);
    }
    if look.check > 0.5 {
        let tick = segment((x, y), (5.2, 8.3), (7.2, 10.2)).min(segment((x, y), (7.2, 10.2), (10.9, 6.1)));
        return (tick <= 0.85).then_some(look.frame);
    }
    (((x - 8.0).powi(2) + (y - 8.0).powi(2)).sqrt() <= look.dot).then_some(look.centre)
}

fn icon(look: &Look) -> Option<HICON> {
    let size = unsafe { GetSystemMetricsForDpi(SM_CXSMICON, GetDpiForSystem()) }.clamp(16, 64);
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size,
            biHeight: -size,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    unsafe {
        let mut bits = std::ptr::null_mut();
        let colour = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        let pixels = std::slice::from_raw_parts_mut(bits.cast::<u32>(), (size * size) as usize);
        const SS: i32 = 4;
        for py in 0..size {
            for px in 0..size {
                let (mut sum, mut hits) = ([0.0f32; 3], 0.0);
                for sy in 0..SS {
                    for sx in 0..SS {
                        let x = (px as f32 + (sx as f32 + 0.5) / SS as f32) * 16.0 / size as f32;
                        let y = (py as f32 + (sy as f32 + 0.5) / SS as f32) * 16.0 / size as f32;
                        if let Some(c) = sample(look, x, y) {
                            (0..3).for_each(|i| sum[i] += c[i]);
                            hits += 1.0;
                        }
                    }
                }
                let alpha = hits / (SS * SS) as f32 * look.alpha;
                let channel = |i: usize| (sum[i] / f32::max(hits, 1.0)) as u32;
                pixels[(py * size + px) as usize] =
                    ((alpha * 255.0) as u32) << 24 | channel(0) << 16 | channel(1) << 8 | channel(2);
            }
        }
        let mask = CreateBitmap(size, size, 1, 1, None);
        let made = CreateIconIndirect(&ICONINFO { fIcon: true.into(), xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: colour });
        let _ = DeleteObject(mask.into());
        let _ = DeleteObject(colour.into());
        made.ok()
    }
}

struct Tray {
    from: Look,
    to: Look,
    shown: Look,
    frame: u32,
    taskbar_created: u32,
    panel: Option<Child>,
    panel_closed: u64,
    /// The mouse went down while the panel was up, so this click is for closing it.
    closing_click: bool,
}

thread_local!(static TRAY: RefCell<Option<Tray>> = const { RefCell::new(None) });

fn tip() -> &'static str {
    match app().state().mode {
        LOOKING | CLOSER => "Nodoff: camera on",
        FOUND => "Nodoff: there you are",
        NOBODY => "Nodoff: nobody seen",
        WARNING => ["Nodoff: about to sleep", "Nodoff: about to hibernate", "Nodoff: about to lock", "Nodoff: about to turn the screen off"]
            [(app().state().get(ACTION) as usize).min(3)],
        PAUSED if app().state().gaming != 0 => "Nodoff: paused while you play",
        PAUSED if app().state().lid_paused() => "Nodoff: paused, lid closed and no external camera",
        PAUSED => "Nodoff: paused",
        UNAVAILABLE => "Nodoff: camera unavailable",
        _ => "Nodoff: watching",
    }
}

fn notify(window: HWND, message: NOTIFY_ICON_MESSAGE, look: &Look) {
    let mut data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uID: 1,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
        uCallbackMessage: WM_TRAY,
        ..Default::default()
    };
    for (to, from) in data.szTip.iter_mut().zip(tip().encode_utf16()) {
        *to = from;
    }
    let drawn = icon(look);
    data.hIcon = drawn.unwrap_or_default();
    unsafe {
        let _ = Shell_NotifyIconW(message, &data);
        if message == NIM_ADD {
            data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            let _ = Shell_NotifyIconW(NIM_SETVERSION, &data);
        }
        if let Some(icon) = drawn {
            let _ = DestroyIcon(icon);
        }
    }
}

/// Called by the loop, from its own thread.
pub fn announce(window: HWND) {
    unsafe {
        let _ = PostMessageW(Some(window), WM_ANNOUNCE, WPARAM(0), LPARAM(0));
    }
}

/// A Windows notification about the newer release. Clicking it opens the panel.
fn balloon(window: HWND) {
    let version = app().state().update;
    if version == 0 {
        return;
    }
    #[cfg(feature = "harness")]
    fake::signal(&format!("notification {}", offer_text(version, app().state().update_build)));
    let mut data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uID: 1,
        uFlags: NIF_INFO,
        dwInfoFlags: NIIF_INFO,
        ..Default::default()
    };
    let title = format!("Nodoff {} is available", offer_text(version, app().state().update_build));
    for (to, from) in data.szInfoTitle.iter_mut().zip(title.encode_utf16()) {
        *to = from;
    }
    for (to, from) in data.szInfo.iter_mut().zip("Click here to update.".encode_utf16()) {
        *to = from;
    }
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &data);
    }
}

/// Called as the mouse goes down on the icon. That takes the focus away from an open panel,
/// which may be gone already by the time the button comes up.
fn note_press(tray: &mut Tray) {
    tray.closing_click = tray.panel.is_some() || now_ms() - tray.panel_closed < 250;
}

/// Opens the panel, or asks the open one to close.
fn toggle_panel(tray: &mut Tray) {
    let closing = std::mem::take(&mut tray.closing_click);
    if let Some(child) = &mut tray.panel {
        if matches!(child.try_wait(), Ok(None)) {
            unsafe {
                if let Ok(panel) = FindWindowW(PANEL_CLASS, PCWSTR::null()) {
                    let _ = PostMessageW(Some(panel), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
            return;
        }
    }
    if closing {
        tray.panel = None;
        return;
    }
    tray.panel = Command::new(beside_exe("nodoff-panel.exe")).spawn().ok();
    if let Some(child) = &tray.panel {
        unsafe {
            let _ = AllowSetForegroundWindow(child.id());
        }
    }
}

fn menu(window: HWND) {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        if app().state().lid_paused() {
            let _ = AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, w!("Paused: lid closed, no external camera"));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        }
        let state = app().state();
        if state.update != 0 {
            let downloading = state.updating == UPDATE_DOWNLOADING;
            let label = if downloading { "Downloading the update...".into() } else { format!("Update to {}", offer_text(state.update, state.update_build)) };
            let flags = if downloading { MF_STRING | MF_GRAYED } else { MF_STRING };
            let _ = AppendMenuW(menu, flags, CMD_UPDATE, &HSTRING::from(label));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        }
        let _ = AppendMenuW(menu, MF_STRING, CMD_CHECK, w!("Check now"));
        let pause = if app().is_paused() { w!("Resume") } else { w!("Pause for 1 hour") };
        let _ = AppendMenuW(menu, MF_STRING, CMD_PAUSE, pause);
        let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN, w!("Settings"));
        let _ = AppendMenuW(menu, MF_STRING, CMD_TEST, w!("Camera test"));
        let _ = AppendMenuW(menu, MF_STRING, CMD_QUIT, w!("Quit"));
        let mut at = POINT::default();
        let _ = GetCursorPos(&mut at);
        let _ = SetForegroundWindow(window);
        let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, at.x, at.y, None, window, None);
        let _ = DestroyMenu(menu);
        if chosen.0 > 0 {
            app().command(chosen.0 as usize, 0);
        }
    }
}

unsafe extern "system" fn procedure(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match message {
        WM_TRAY => {
            let event = (l.0 & 0xffff) as u32;
            if event == WM_LBUTTONDOWN {
                TRAY.with_borrow_mut(|t| t.as_mut().map(note_press));
            } else if event == NIN_SELECT || event == NIN_SELECT | NINF_KEY {
                TRAY.with_borrow_mut(|t| t.as_mut().map(toggle_panel));
            } else if event == NIN_BALLOONUSERCLICK {
                TRAY.with_borrow_mut(|t| {
                    if let Some(tray) = t {
                        tray.closing_click = false;
                        toggle_panel(tray);
                    }
                });
            } else if event == WM_CONTEXTMENU {
                menu(window);
            }
            LRESULT(0)
        }
        WM_POWERBROADCAST if w.0 == PBT_POWERSETTINGCHANGE as usize => {
            let setting = unsafe { &*(l.0 as *const POWERBROADCAST_SETTING) };
            if setting.PowerSetting == GUID_LIDSWITCH_STATE_CHANGE && setting.DataLength > 0 {
                app().lid(setting.Data[0] == 0);
            } else if setting.PowerSetting == GUID_CONSOLE_DISPLAY_STATE && setting.DataLength > 0 {
                // 0 off, 1 on, 2 dimmed.
                app().screen(setting.Data[0] != 0);
            }
            LRESULT(1)
        }
        WM_DEVICECHANGE if w.0 == DBT_DEVNODES_CHANGED as usize => {
            app().devices_changed();
            LRESULT(1)
        }
        WM_ANNOUNCE => {
            balloon(window);
            LRESULT(0)
        }
        WM_FROM_PANEL => {
            app().command(w.0, l.0 as u32);
            LRESULT(0)
        }
        #[cfg(feature = "harness")]
        fake::WM_FAKE => {
            let on = l.0 != 0;
            match w.0 {
                fake::LID_CLOSED => app().lid(on),
                fake::SCREEN_ON => app().screen(on),
                fake::LOCKED => app().lock(on),
                fake::DEVICES_CHANGED => app().devices_changed(),
                _ => {}
            }
            LRESULT(0)
        }
        WM_WTSSESSION_CHANGE => {
            match w.0 as u32 {
                WTS_SESSION_LOCK => app().lock(true),
                WTS_SESSION_UNLOCK => app().lock(false),
                _ => {}
            }
            LRESULT(0)
        }
        WM_STATE_CHANGED | WM_SETTINGCHANGE => {
            TRAY.with_borrow_mut(|t| {
                if let Some(tray) = t {
                    (tray.from, tray.to, tray.frame) = (tray.shown, Look::now(), 0);
                }
            });
            unsafe { SetTimer(Some(window), ANIMATION, 28, None) };
            LRESULT(0)
        }
        WM_TIMER if w.0 == ANIMATION => {
            TRAY.with_borrow_mut(|t| {
                let Some(tray) = t else { return };
                tray.frame += 1;
                let p = (tray.frame as f32 / FRAMES as f32).min(1.0);
                tray.shown = tray.from.towards(tray.to, p * p * (3.0 - 2.0 * p));
                notify(window, NIM_MODIFY, &tray.shown);
                if tray.frame >= FRAMES {
                    unsafe {
                        let _ = KillTimer(Some(window), ANIMATION);
                    }
                }
            });
            LRESULT(0)
        }
        WM_TIMER if w.0 == HOUSEKEEPING => {
            TRAY.with_borrow_mut(|t| {
                let Some(tray) = t else { return };
                if tray.panel.as_mut().is_some_and(|c| !matches!(c.try_wait(), Ok(None))) {
                    tray.panel = None;
                    tray.panel_closed = now_ms();
                }
            });
            if app().quit.load(SeqCst) {
                unsafe {
                    let _ = DestroyWindow(window);
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            app().quit.store(true, SeqCst);
            TRAY.with_borrow_mut(|t| {
                if let Some(tray) = t {
                    notify(window, NIM_DELETE, &tray.shown);
                }
            });
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        other => {
            let restarted = TRAY.with_borrow(|t| t.as_ref().is_some_and(|t| t.taskbar_created == other));
            if restarted {
                // Explorer restarted and forgot the icon.
                TRAY.with_borrow(|t| t.as_ref().map(|t| notify(window, NIM_ADD, &t.shown)));
            }
            unsafe { DefWindowProcW(window, message, w, l) }
        }
    }
}

/// Creates the icon, calls `ready`, and runs until quit.
pub fn run(ready: impl FnOnce()) {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let Ok(module) = GetModuleHandleW(None) else { return };
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: module.into(),
            lpszClassName: APP_CLASS,
            ..Default::default()
        });
        let Ok(window) = CreateWindowExW(
            WS_EX_TOOLWINDOW, APP_CLASS, w!("Nodoff"), WS_POPUP, 0, 0, 0, 0, None, None, Some(module.into()), None,
        ) else {
            return;
        };
        app().window.store(window.0 as isize, SeqCst);
        let look = Look::now();
        TRAY.set(Some(Tray {
            from: look,
            to: look,
            shown: look,
            frame: FRAMES,
            taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")),
            panel: None,
            panel_closed: 0,
            closing_click: false,
        }));
        notify(window, NIM_ADD, &look);
        SetTimer(Some(window), HOUSEKEEPING, 200, None);
        ready();
        // The test build hears about the lid, the screen and locking from the test instead.
        #[cfg(not(feature = "harness"))]
        {
            let _ = WTSRegisterSessionNotification(window, NOTIFY_FOR_THIS_SESSION);
            // Windows answers straight away with how the lid and screen are, then again on changes.
            let _ = RegisterPowerSettingNotification(HANDLE(window.0), &GUID_CONSOLE_DISPLAY_STATE, DEVICE_NOTIFY_WINDOW_HANDLE);
            let _ = RegisterPowerSettingNotification(HANDLE(window.0), &GUID_LIDSWITCH_STATE_CHANGE, DEVICE_NOTIFY_WINDOW_HANDLE);
        }

        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}
