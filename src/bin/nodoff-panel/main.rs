// Copyright (C) 2026 Dan1el0sky
// SPDX-License-Identifier: GPL-3.0-only
// The test build swaps the calls to Windows for fakes, which leaves their imports unused.
#![cfg_attr(feature = "harness", allow(unused_imports, dead_code))]

//! Nodoff's windows. Started when needed and gone afterwards, so nothing here
//! costs any memory while the app is just watching.
//!
//! nodoff-panel             the panel above the tray
//! nodoff-panel --island    the island under the camera: checks and the warning
//! nodoff-panel --settings  the window behind the panel's gear
//! nodoff-panel --setup     the first-run setup
#![windows_subsystem = "windows"]

mod cameras;
mod canvas;
mod island;
mod motion;
mod panel;
#[path = "../../power.rs"]
mod power;
#[cfg(feature = "preview")]
mod preview;
mod screens;
mod settings;
mod setup;
mod sound;
mod speak;
#[path = "../../shared.rs"]
mod shared;
mod ui;
mod window;

use std::cell::RefCell;
use std::time::Instant;

use canvas::{palette, Canvas};
use panel::{Panel, ALL, HEIGHT, MARGIN, WIDTH};
use shared::*;
use island::Island;
use screens::{roles, screens, Role, Screen};
use windows::core::{w, Result, BOOL, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::{GetStockObject, ScreenToClient, BLACK_BRUSH, HBRUSH, GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_SHIFT};
use windows::Win32::UI::WindowsAndMessaging::*;

const WM_MOUSELEAVE: u32 = 0x02A3;

enum Event {
    Move(i32, i32),
    Leave,
    Down(i32, i32),
    Up(i32, i32),
    /// A notch of the mouse wheel over this point of the window; true is up.
    Wheel(i32, i32, bool),
    /// A key, and whether Shift was held.
    Key(u16, bool),
    /// Windows moved the window to a screen with another scale, and suggests putting it here.
    Dpi(f32, i32, i32),
    Close,
}

thread_local!(static EVENTS: RefCell<Vec<Event>> = const { RefCell::new(Vec::new()) });

fn key(w: WPARAM) -> Event {
    let shift = unsafe { GetKeyState(i32::from(VK_SHIFT.0)) } < 0;
    Event::Key(w.0 as u16, shift)
}

/// The wheel is reported in screen pixels; the windows think in their own.
fn wheel(window: HWND, w: WPARAM, x: i32, y: i32) -> Event {
    let mut at = POINT { x, y };
    unsafe {
        let _ = ScreenToClient(window, &mut at);
    }
    Event::Wheel(at.x, at.y, (w.0 >> 16) as i16 > 0)
}

fn push(event: Event) {
    EVENTS.with_borrow_mut(|e| e.push(event));
}

unsafe extern "system" fn procedure(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let (x, y) = ((l.0 & 0xffff) as i16 as i32, (l.0 >> 16 & 0xffff) as i16 as i32);
    match message {
        WM_MOUSEMOVE => {
            let mut track = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: window, dwHoverTime: 0 };
            unsafe {
                let _ = TrackMouseEvent(&mut track);
            }
            push(Event::Move(x, y));
        }
        WM_MOUSELEAVE => push(Event::Leave),
        WM_LBUTTONDOWN => {
            unsafe { SetCapture(window) };
            push(Event::Down(x, y));
        }
        WM_LBUTTONUP => {
            unsafe {
                let _ = ReleaseCapture();
            }
            push(Event::Up(x, y));
        }
        WM_MOUSEWHEEL => push(wheel(window, w, x, y)),
        WM_ACTIVATE if w.0 & 0xffff == WA_INACTIVE as usize => push(Event::Close),
        // Esc too: the panel may only have to take the pauses back.
        WM_KEYDOWN => push(key(w)),
        WM_CLOSE => push(Event::Close),
        _ => return unsafe { DefWindowProcW(window, message, w, l) },
    }
    LRESULT(0)
}

/// Whether Windows is set to show animations.
fn animations() -> bool {
    let mut on = BOOL(1);
    unsafe {
        let _ = SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some((&mut on as *mut BOOL).cast()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
    }
    on.as_bool()
}

/// The island on one screen.
struct Notch {
    window: HWND,
    canvas: Canvas,
    island: Island,
    origin: POINT,
    dpi: f32,
    role: Role,
    shown: bool,
}

impl Notch {
    fn new(screen: Screen, role: Role) -> Result<Notch> {
        let window = create_window(WS_EX_NOACTIVATE | WS_EX_TRANSPARENT)?;
        let across = (screen.area.right - screen.area.left) as f32;
        let dpi = (screen.dpi * text_scale()).min(across / island::WIDTH);
        let x = (screen.area.left + screen.area.right) / 2 - (island::WIDTH * dpi / 2.0) as i32;
        let canvas = Canvas::new((island::WIDTH * dpi).ceil() as i32, (island::HEIGHT * dpi).ceil() as i32)?;
        Ok(Notch { window, canvas, island: Island::new(), origin: POINT { x, y: screen.area.top }, dpi, role, shown: false })
    }
}

enum View {
    Panel(Box<Panel>),
    /// The displays, the island on each, and one more that is never drawn: it times the dimming
    /// of the screens the popup is not on.
    Islands(Vec<Screen>, Vec<Option<Notch>>, Box<Island>),
}

fn create_window(extra: WINDOW_EX_STYLE) -> Result<HWND> {
    unsafe {
        let module = GetModuleHandleW(None)?;
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: module.into(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: PANEL_CLASS,
            ..Default::default()
        });
        // The warning gets its own title so the tray icon never mistakes it for the panel.
        let style = WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | extra;
        CreateWindowExW(style, PANEL_CLASS, w!("Nodoff"), WS_POPUP, 0, 0, 0, 0, None, None, Some(module.into()), None)
    }
}

/// A black sheet over a whole screen that clicks pass through, for dimming. Costs no bitmap.
fn create_dim(screen: RECT) -> Result<HWND> {
    unsafe {
        let module = GetModuleHandleW(None)?;
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(dim_procedure),
            hInstance: module.into(),
            hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
            lpszClassName: DIM_CLASS,
            ..Default::default()
        });
        let style = WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT;
        // One row short of the screen, so Windows does not treat it as a full screen program.
        let window = CreateWindowExW(style, DIM_CLASS, w!(""), WS_POPUP, screen.left, screen.top, screen.right - screen.left, screen.bottom - screen.top - 1, None, None, Some(module.into()), None)?;
        SetLayeredWindowAttributes(window, COLORREF(0), 0, LWA_ALPHA)?;
        Ok(window)
    }
}

unsafe extern "system" fn dim_procedure(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(window, message, w, l) }
}

/// The work area and scale of the monitor at a point.
fn monitor(at: POINT, fallback: windows::Win32::Graphics::Gdi::MONITOR_FROM_FLAGS) -> (RECT, f32) {
    unsafe {
        let monitor = MonitorFromPoint(at, fallback);
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(monitor, &mut info);
        let (mut x, mut y) = (96u32, 96u32);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y);
        (info.rcWork, x as f32 / 96.0)
    }
}

/// Asks the tray program for something.
pub fn send(command: usize, value: u32) {
    unsafe {
        if let Ok(app) = FindWindowW(APP_CLASS, PCWSTR::null()) {
            let _ = PostMessageW(Some(app), WM_FROM_PANEL, WPARAM(command), LPARAM(value as isize));
        }
    }
}

/// Starts one of Nodoff's other programs, letting it take the foreground.
pub fn open_beside(program: &str, arguments: &[&str]) {
    let mut path = std::env::current_exe().unwrap_or_default();
    path.set_file_name(program);
    if let Ok(child) = std::process::Command::new(path).args(arguments).spawn() {
        unsafe {
            let _ = AllowSetForegroundWindow(child.id());
        }
    }
}

pub fn open_settings() {
    open_beside("nodoff-panel.exe", &["--settings"]);
}

fn run(island: bool) -> Result<()> {
    let shared = Shared::open();
    let Some(shared) = shared else { return Ok(()) };
    let light = light_theme(w!("SystemUsesLightTheme"));
    let palette = &palette(light);
    let moving = animations();

    let mut dims = Vec::new();
    // The panel's window, picture, place and scale; each island brings its own.
    let mut panel_window = None;
    let mut view = if island {
        let screens = screens();
        if screens.is_empty() {
            return Ok(());
        }
        if shared.read().dim() > 0 {
            // Every display gets a sheet. They are made first, so the islands sit above them.
            dims = screens.iter().map(|s| create_dim(s.area).ok()).collect();
        }
        let notches = screens.iter().map(|_| None).collect();
        View::Islands(screens, notches, Box::new(Island::new()))
    } else {
        let window = create_window(WINDOW_EX_STYLE(0))?;
        let mut cursor = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut cursor);
        }
        let (work, dpi) = monitor(cursor, MONITOR_DEFAULTTONEAREST);
        // Smaller, rather than off the top, on a short screen.
        let dpi = (dpi * text_scale()).min((work.bottom - work.top) as f32 / (HEIGHT + 24.0));
        let origin = POINT {
            x: work.right - ((WIDTH + MARGIN + 12.0) * dpi) as i32,
            y: work.bottom - ((HEIGHT + MARGIN + 12.0) * dpi) as i32,
        };
        let canvas = Canvas::new(((WIDTH + 2.0 * MARGIN) * dpi).ceil() as i32, ((HEIGHT + 2.0 * MARGIN) * dpi).ceil() as i32)?;
        panel_window = Some((window, canvas, origin, dpi));
        View::Panel(Box::new(Panel::new()))
    };

    // Panel pixels, from window pixels.
    let panel_dpi = panel_window.as_ref().map_or(1.0, |p| p.3);
    let local = |x: i32, y: i32| (x as f32 / panel_dpi - MARGIN, y as f32 / panel_dpi - MARGIN);
    let mut shown = false;
    // The warning that has had its chime, by when it began, and whether it has been read out.
    let mut chimed = 0;
    let mut read_out = false;
    #[cfg(feature = "harness")]
    let mut reported = String::new();
    let mut last = Instant::now();
    let mut message = MSG::default();
    let mut tick = 0u32;
    loop {
        unsafe {
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        let elapsed = last.elapsed().as_secs_f32().min(0.05);
        last = Instant::now();
        // Without animations, run far enough ahead that everything has arrived.
        let dt = if moving { elapsed } else { 2.0 };
        let now = now_ms();
        let state = shared.read();

        // Gone with the program it belongs to.
        tick = tick.wrapping_add(1);
        let app = unsafe { FindWindowW(APP_CLASS, PCWSTR::null()) };

        let events = EVENTS.with_borrow_mut(std::mem::take);
        let (frame, done) = match &mut view {
            View::Panel(panel) => {
                let Some((window, canvas, origin, dpi)) = &mut panel_window else { return Ok(()) };
                for event in events {
                    match event {
                        Event::Move(x, y) => panel.hover(Some(local(x, y))),
                        Event::Leave => panel.hover(None),
                        Event::Down(x, y) => {
                            let (x, y) = local(x, y);
                            panel.press(x, y);
                        }
                        Event::Up(x, y) => {
                            let (x, y) = local(x, y);
                            if let (Some((command, value)), Ok(app)) = (panel.release(x, y), &app) {
                                unsafe {
                                    let _ = PostMessageW(Some(*app), WM_FROM_PANEL, WPARAM(command), LPARAM(value as isize));
                                }
                            }
                        }
                        Event::Wheel(x, y, up) => {
                            let (x, y) = local(x, y);
                            if let (Some((command, value)), Ok(app)) = (panel.wheel(x, y, up), &app) {
                                unsafe {
                                    let _ = PostMessageW(Some(*app), WM_FROM_PANEL, WPARAM(command), LPARAM(value as isize));
                                }
                            }
                        }
                        Event::Key(key, shift) => {
                            if let (Some((command, value)), Ok(app)) = (panel.key(key, shift), &app) {
                                unsafe {
                                    let _ = PostMessageW(Some(*app), WM_FROM_PANEL, WPARAM(command), LPARAM(value as isize));
                                }
                            }
                        }
                        // It closes as soon as it loses the focus, so it never changes screen.
                        Event::Dpi(..) => {}
                        Event::Close => panel.close(),
                    }
                }
                if app.is_err() {
                    panel.close();
                }
                panel.advance(dt, state, now, idle_ms() < 3000);
                if !moving {
                    panel.finder.finish();
                }
                let parts = if shown { panel.changed() } else { ALL };
                let frame = parts != 0;
                if frame {
                    let (scale, x, y) = panel.transform(*dpi);
                    canvas.begin(scale, x, y, parts & ALL != 0);
                    panel.draw(canvas, palette, light, parts);
                    canvas.end();
                    canvas.present(*window, Some(*origin), panel.alpha());
                }
                if let Some(text) = panel.news() {
                    speak::say(*window, &text);
                }
                (frame, panel.done())
            }
            View::Islands(screens, notches, others) => {
                // Without the tray program the last state it wrote is stale, so show nothing.
                let current = if app.is_err() { State { mode: WATCHING, ..state } } else { state };
                // A chime when five seconds are left, once for each warning, where that is wanted.
                let left = panel::remaining(&current, now);
                let second = left.div_ceil(1000);
                if current.mode == WARNING && current.get(SOUND) != 0 && (1..=5000).contains(&left) && current.since != chimed {
                    chimed = current.since;
                    sound::chime();
                }
                // Which camera looks can change while this is up, and the screens follow it.
                let wanted = roles(screens, current.camera_at == CAMERA_PLUGGED_IN);
                let warning_only = current.get(OTHERS) == 0;
                others.warning_only = warning_only;
                others.advance(dt, current, now);
                let (mut frame, mut done, mut any) = (!others.dim.settled(), others.done(), false);
                // How dark each display is to be: its own island's say on the one with the popup.
                let mut dim = vec![others.dim.v; screens.len()];
                for (i, ((screen, slot), role)) in screens.iter().zip(notches.iter_mut()).zip(wanted).enumerate() {
                    // A screen kept out of checks gets its island only when the warning comes.
                    let waits = warning_only && role != Role::Full && current.mode != WARNING;
                    if slot.is_none() && role != Role::Nothing && !waits {
                        *slot = Some(Notch::new(*screen, role)?);
                    }
                    let Some(notch) = slot else { continue };
                    let moved = std::mem::replace(&mut notch.role, role) != role;
                    notch.island.elsewhere = role == Role::Elsewhere;
                    notch.island.warning_only = warning_only && role != Role::Full;
                    notch.island.advance(dt, current, now);
                    if !moving {
                        notch.island.finish();
                    }
                    if role == Role::Full {
                        // Never below the shared one, so a screen that takes over the popup does not flash.
                        dim[i] = notch.island.dim.v.max(others.dim.v);
                    }
                    let draw = !notch.shown || moved || notch.island.changed() || !notch.island.dim.settled();
                    if draw {
                        notch.canvas.begin(notch.dpi, 0.0, 0.0, true);
                        notch.island.draw(&mut notch.canvas);
                        notch.canvas.end();
                        notch.canvas.present(notch.window, Some(notch.origin), if role == Role::Nothing { 0.0 } else { 1.0 });
                    }
                    frame |= draw;
                    done &= notch.island.done();
                    any = true;
                }
                if current.mode != WARNING {
                    read_out = false;
                } else if let (false, Some(notch)) = (read_out, notches.iter().flatten().next()) {
                    speak::say(notch.window, &island::warning_words(current.get(ACTION), second));
                    read_out = true;
                }
                #[cfg(feature = "harness")]
                report(screens, notches, &dim, &mut reported);
                for (sheet, dim) in dims.iter().zip(dim) {
                    let Some(sheet) = *sheet else { continue };
                    let alpha = (dim.clamp(0.0, 1.0) * 255.0) as u8;
                    unsafe {
                        let _ = SetLayeredWindowAttributes(sheet, COLORREF(0), alpha, LWA_ALPHA);
                    }
                }
                (frame, any && done)
            }
        };

        unsafe {
            if !shown {
                for &sheet in dims.iter().flatten() {
                    let _ = ShowWindow(sheet, SW_SHOWNOACTIVATE);
                }
                if let Some((window, ..)) = &panel_window {
                    let _ = ShowWindow(*window, SW_SHOW);
                    let _ = SetForegroundWindow(*window);
                }
                shown = true;
            }
            if let View::Islands(_, notches, _) = &mut view {
                for notch in notches.iter_mut().flatten().filter(|n| !n.shown) {
                    let _ = ShowWindow(notch.window, SW_SHOWNOACTIVATE);
                    notch.shown = true;
                }
            }
        }
        if done {
            return Ok(());
        }
        unsafe {
            if frame {
                next_frame(last);
            } else {
                MsgWaitForMultipleObjectsEx(None, 40, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            }
        }
    }
}

/// Tells the test what each display is showing, whenever that changes.
#[cfg(feature = "harness")]
fn report(screens: &[Screen], notches: &[Option<Notch>], dim: &[f32], last: &mut String) {
    let text: String = screens
        .iter()
        .zip(notches)
        .zip(dim)
        .map(|((screen, notch), dim)| {
            let shows = notch.as_ref().filter(|n| n.role != Role::Nothing).and_then(|n| n.island.showing());
            // Only where the dimming is heading is steady enough to report.
            let target = notch.as_ref().filter(|n| n.role == Role::Full).map_or(0.0, |n| n.island.dim.t);
            let _ = (dim, screen.area);
            format!("{} popup={} target={target:.2}\n", screen.area.left, shows.unwrap_or("-"))
        })
        .collect();
    if text != *last {
        let _ = std::fs::write(data_dir().join("screens.txt"), &text);
        *last = text;
    }
}

/// Waits for the screen's next refresh, or the one after on a fast screen: much past 70 frames a
/// second the extra ones cost power and add little the eye can use.
pub fn next_frame(started: Instant) {
    unsafe {
        let _ = DwmFlush();
        if started.elapsed().as_millis() < 11 {
            let _ = DwmFlush();
        }
    }
}

fn main() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    #[cfg(feature = "preview")]
    if let Some(folder) = std::env::args().skip_while(|a| a != "--preview").nth(1) {
        if let Err(error) = preview::run(&folder) {
            eprintln!("{}", error.message());
        }
        return;
    }
    let has = |flag: &str| std::env::args().any(|a| a == flag);
    let _ = if has("--settings") {
        window::run(&mut settings::Settings::new(), SETTINGS_CLASS, w!("Nodoff settings"))
    } else if has("--setup") {
        // Looked for first: a second window must not start the camera.
        if unsafe { FindWindowW(SETUP_CLASS, PCWSTR::null()) }.is_ok() {
            Ok(())
        } else {
            window::run(&mut setup::Setup::new(), SETUP_CLASS, w!("Set up Nodoff"))
        }
    } else {
        run(has("--island"))
    };
}
