// Copyright (C) 2026 Dan1el0sky
// SPDX-License-Identifier: GPL-3.0-only

//! The host for the settings and setup windows: rounded, draggable, drawn like the panel.

use std::time::Instant;

use windows::core::{Result, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::MONITOR_DEFAULTTONEAREST;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::Sleep;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_ESCAPE, VK_LBUTTON,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::canvas::{palette, Canvas, Palette};
use crate::motion::{Spring, STEP};
use crate::panel::{shadow, MARGIN};
use crate::shared::*;
use crate::{animations, monitor, next_frame, push, speak, Event, EVENTS};

const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_DPICHANGED: u32 = 0x02E0;
/// Dragging anywhere this high up that is not a control moves the window.
const TITLE_BAR: f32 = 70.0;

/// What the next frame needs painting.
pub enum Dirty {
    Nothing,
    /// Only this rectangle, which lies on the plain background: the rest stays as it is.
    Part([f32; 4]),
    All,
}

pub trait Scene {
    fn size(&self) -> (f32, f32);
    fn advance(&mut self, dt: f32, state: State, now: u64);
    /// Moves springs on by one STEP.
    fn step(&mut self);
    fn hover(&mut self, at: Option<(f32, f32)>);
    /// True if a control was pressed.
    fn press(&mut self, x: f32, y: f32) -> bool;
    fn release(&mut self, x: f32, y: f32);
    /// A notch of the mouse wheel; true is up.
    fn wheel(&mut self, _x: f32, _y: f32, _up: bool) {}
    /// A key other than Esc.
    fn key(&mut self, _key: u16, _shift: bool) {}
    /// What a screen reader should be told, if anything has changed for it.
    fn news(&mut self) -> Option<String> {
        None
    }
    /// Windows is set to show no animations: skip any that only decorate.
    fn still(&mut self) {}
    fn close(&mut self);
    fn closing(&self) -> bool;
    /// How much of the next frame would differ from the last one drawn.
    fn dirty(&mut self) -> Dirty;
    fn draw(&mut self, c: &mut Canvas, p: &Palette);
    /// How long it may sleep when nothing is moving, unless a message arrives first.
    fn idle_ms(&self) -> u32 {
        200
    }
    /// The window was minimised: let go of anything that is only there to be seen.
    fn rest(&mut self) {}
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
        WM_MOUSEWHEEL => push(crate::wheel(window, w, x, y)),
        WM_DPICHANGED => {
            // SAFETY: with this message Windows passes a rectangle in lparam.
            let suggested = unsafe { *(l.0 as *const RECT) };
            push(Event::Dpi((w.0 & 0xffff) as f32 / 96.0, suggested.left, suggested.top));
        }
        WM_KEYDOWN if w.0 == VK_ESCAPE.0 as usize => push(Event::Close),
        WM_KEYDOWN => push(crate::key(w)),
        WM_CLOSE => push(Event::Close),
        _ => return unsafe { DefWindowProcW(window, message, w, l) },
    }
    LRESULT(0)
}

fn create(class: PCWSTR, title: PCWSTR) -> Result<HWND> {
    unsafe {
        let module = GetModuleHandleW(None)?;
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: module.into(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            // The program's icon, which the build puts in as resource 1.
            hIcon: LoadIconW(Some(module.into()), PCWSTR(1 as *const u16)).unwrap_or_default(),
            lpszClassName: class,
            ..Default::default()
        });
        CreateWindowExW(WS_EX_LAYERED | WS_EX_APPWINDOW, class, title, WS_POPUP | WS_SYSMENU | WS_MINIMIZEBOX, 0, 0, 0, 0, None, None, Some(module.into()), None)
    }
}

/// Shows the scene in the middle of the screen until it is closed. There is only ever one window
/// of each class.
pub fn run(scene: &mut dyn Scene, class: PCWSTR, title: PCWSTR) -> Result<()> {
    unsafe {
        if let Ok(open) = FindWindowW(class, PCWSTR::null()) {
            let _ = ShowWindow(open, SW_RESTORE);
            let _ = SetForegroundWindow(open);
            return Ok(());
        }
    }
    let Some(shared) = Shared::open() else { return Ok(()) };
    let light = light_theme(windows::core::w!("AppsUseLightTheme"));
    let palette = &palette(light);
    let moving = animations();

    let window = create(class, title)?;
    let mut cursor = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut cursor);
    }
    let (work, mut dpi) = monitor(cursor, MONITOR_DEFAULTTONEAREST);
    let (width, height) = scene.size();
    let (outer_w, outer_h) = (width + 2.0 * MARGIN, height + 2.0 * MARGIN);
    // Smaller, rather than off the edge, on a short screen.
    let fits = |dpi: f32, work: RECT| dpi.min((work.bottom - work.top) as f32 / outer_h).min((work.right - work.left) as f32 / outer_w);
    let larger = text_scale();
    dpi = fits(dpi * larger, work);
    let origin = POINT {
        x: (work.left + work.right - (outer_w * dpi) as i32) / 2,
        y: (work.top + work.bottom - (outer_h * dpi) as i32) / 2,
    };
    let mut canvas = Canvas::new((outer_w * dpi).ceil() as i32, (outer_h * dpi).ceil() as i32)?;
    let local = |dpi: f32, x: i32, y: i32| (x as f32 / dpi - MARGIN, y as f32 / dpi - MARGIN);
    // Where to put it on the next frame, after moving to a screen with another scale.
    let mut place = None;
    if !moving {
        scene.still();
    }

    let mut open = Spring::new(if moving { 0.0 } else { 1.0 }, 420.0, 36.0);
    open.t = 1.0;
    let (mut shown, mut last, mut acc) = (false, Instant::now(), 0.0f32);
    // When something was last drawn, and whether the memory has been handed back since.
    let (mut drawn_at, mut trimmed) = (Instant::now(), false);
    let mut message = MSG::default();
    loop {
        unsafe {
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        for event in EVENTS.with_borrow_mut(std::mem::take) {
            match event {
                Event::Move(x, y) => scene.hover(Some(local(dpi, x, y))),
                Event::Leave => scene.hover(None),
                Event::Down(x, y) => {
                    let (x, y) = local(dpi, x, y);
                    // A quick tap may already be over: moving then would stick the window to the pointer.
                    let held = unsafe { GetKeyState(i32::from(VK_LBUTTON.0)) } < 0;
                    if !scene.press(x, y) && (0.0..TITLE_BAR).contains(&y) && held {
                        unsafe {
                            let _ = ReleaseCapture();
                            SendMessageW(window, WM_NCLBUTTONDOWN, Some(WPARAM(HTCAPTION as usize)), Some(LPARAM(0)));
                        }
                    }
                }
                Event::Up(x, y) => {
                    let (x, y) = local(dpi, x, y);
                    scene.release(x, y);
                }
                Event::Wheel(x, y, up) => {
                    let (x, y) = local(dpi, x, y);
                    scene.wheel(x, y, up);
                }
                Event::Dpi(scale, left, top) => {
                    let (work, _) = monitor(POINT { x: left, y: top }, MONITOR_DEFAULTTONEAREST);
                    dpi = fits(scale * larger, work);
                    canvas = Canvas::new((outer_w * dpi).ceil() as i32, (outer_h * dpi).ceil() as i32)?;
                    place = Some(POINT { x: left, y: top });
                    shown = false;
                }
                Event::Key(key, shift) => scene.key(key, shift),
                Event::Close => scene.close(),
            }
        }
        // Gone with the program it belongs to.
        if unsafe { FindWindowW(APP_CLASS, PCWSTR::null()) }.is_err() {
            scene.close();
        }
        if unsafe { IsIconic(window) }.as_bool() && !scene.closing() {
            scene.rest();
            if !trimmed {
                trim_memory();
                trimmed = true;
            }
            unsafe {
                MsgWaitForMultipleObjectsEx(None, 500, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            }
            continue;
        }
        // Timers go by the real time; the springs by frames, or far ahead where animations are off.
        let elapsed = last.elapsed().as_secs_f32().min(1.0);
        last = Instant::now();
        scene.advance(elapsed, shared.read(), now_ms());
        if scene.closing() {
            open.tune(900.0, 60.0);
            open.t = 0.0;
        }
        let fading = !open.settled();
        acc += if moving { elapsed.min(0.05) } else { 2.0 };
        while acc >= STEP {
            acc -= STEP;
            scene.step();
            open.step();
        }

        let dirty = match scene.dirty() {
            _ if fading || !shown => Dirty::All,
            dirty => dirty,
        };
        if !matches!(dirty, Dirty::Nothing) {
            let k = 0.97 + 0.03 * open.v;
            let x = MARGIN + width * (1.0 - k) / 2.0;
            let y = MARGIN + height * (1.0 - k) / 2.0 + (1.0 - open.v) * 10.0;
            let part = if let Dirty::Part(part) = dirty { Some(part) } else { None };
            canvas.begin(dpi * k, dpi * x, dpi * y, part.is_none());
            match part {
                Some([x, y, w, h]) => {
                    canvas.clip(x, y, w, h);
                    canvas.fill(x, y, w, h, 0.0, palette.panel);
                    scene.draw(&mut canvas, palette);
                    canvas.unclip();
                }
                None => {
                    shadow(&mut canvas, width, height, 16.0, if light { 0.007 } else { 0.028 });
                    canvas.fill(0.0, 0.0, width, height, 16.0, palette.panel);
                    let edge = if palette.contrast { palette.text } else { palette.line };
                    canvas.outline(0.5, 0.5, width - 1.0, height - 1.0, 15.5, 1.0, edge);
                    scene.draw(&mut canvas, palette);
                }
            }
            canvas.end();
            // Placed once; afterwards it stays wherever it has been dragged.
            canvas.present(window, (!shown).then_some(place.unwrap_or(origin)), (open.v * 1.35).clamp(0.0, 1.0));
        }
        if let Some(text) = scene.news() {
            speak::say(window, &text);
        }
        if !shown {
            shown = true;
            unsafe {
                let _ = ShowWindow(window, SW_SHOW);
                // In front, even when the program that started it could not hand over the focus.
                let flags = SWP_NOMOVE | SWP_NOSIZE;
                let _ = SetWindowPos(window, Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
                let _ = SetWindowPos(window, Some(HWND_NOTOPMOST), 0, 0, 0, 0, flags);
                let _ = SetForegroundWindow(window);
            }
        }
        if scene.closing() && open.v < 0.02 {
            return Ok(());
        }
        if !matches!(dirty, Dirty::Nothing) {
            (drawn_at, trimmed) = (Instant::now(), false);
        } else if !trimmed && drawn_at.elapsed().as_secs() >= 2 {
            trim_memory();
            trimmed = true;
        }
        unsafe {
            match dirty {
                // Movement, at up to the screen's rate.
                Dirty::All => next_frame(last),
                // A live picture needs no more than 30 a second, whatever the screen can do.
                Dirty::Part(_) => Sleep(33),
                Dirty::Nothing => {
                    MsgWaitForMultipleObjectsEx(None, scene.idle_ms(), QS_ALLINPUT, MWMO_INPUTAVAILABLE);
                }
            }
        }
    }
}
