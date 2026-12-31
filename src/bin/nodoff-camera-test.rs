// Copyright (C) 2026 Dan1el0sky
// SPDX-License-Identifier: GPL-3.0-only
// The test build swaps the calls to Windows for fakes, which leaves their imports unused.
#![cfg_attr(feature = "harness", allow(unused_imports, dead_code))]

//! Camera test: what the camera sees, a box round the face, and whether a check would count it.
//! Frames come from nodoff-camera.exe, exactly as in a real check, and live only in memory.
//! Only the box's numbers are written down, in camera-test.log.
#![windows_subsystem = "windows"]

use std::io::{BufRead, BufReader, Read, Write};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicIsize, Ordering::SeqCst};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForMonitor, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::WindowsAndMessaging::*;

#[path = "../shared.rs"]
mod shared;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const PICTURE: (i32, i32) = (640, 360);
const BELOW: i32 = 100;
const WM_DPICHANGED: u32 = 0x02E0;

/// The colours of the other windows, in GDI's blue-green-red order.
struct Colors {
    back: COLORREF,
    text: COLORREF,
    sub: COLORREF,
    mute: COLORREF,
    good: COLORREF,
    amber: COLORREF,
}

const DARK: Colors = Colors {
    back: COLORREF(0x0025_2222),
    text: COLORREF(0x00F4_F3F3),
    sub: COLORREF(0x00BD_B8B8),
    mute: COLORREF(0x009C_9595),
    good: COLORREF(0x006E_CF5C),
    amber: COLORREF(0x004B_B0E8),
};
const LIGHT: Colors = Colors {
    back: COLORREF(0x00FF_FFFF),
    text: COLORREF(0x001B_1919),
    sub: COLORREF(0x0051_4B4B),
    mute: COLORREF(0x0074_6D6D),
    good: COLORREF(0x0041_8B2E),
    amber: COLORREF(0x000A_69A8),
};

fn colors() -> Colors {
    if shared::high_contrast() {
        let system = |index| COLORREF(unsafe { GetSysColor(index) });
        let text = system(COLOR_WINDOWTEXT);
        return Colors { back: system(COLOR_WINDOW), text, sub: text, mute: text, good: text, amber: system(COLOR_HOTLIGHT) };
    }
    if shared::light_theme(w!("AppsUseLightTheme")) {
        LIGHT
    } else {
        DARK
    }
}

struct Frame {
    width: usize,
    height: usize,
    /// Mirrored, so it moves the way a mirror does.
    pixels: Vec<u32>,
    /// x, y, width, height in these pixels.
    face: Option<[usize; 4]>,
    inside: u32,
    /// 1 counts, 2 is too far away, 0 is not enough in the picture.
    kind: usize,
    /// A webcam picture too dark or covered to judge.
    dark: bool,
    infrared: bool,
    at: Instant,
}

struct View {
    frame: Option<Frame>,
    trouble: String,
}

static VIEW: Mutex<View> = Mutex::new(View { frame: None, trouble: String::new() });
static HELPER: Mutex<Option<Child>> = Mutex::new(None);
static WINDOW: AtomicIsize = AtomicIsize::new(0);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

fn beside_exe(name: &str) -> PathBuf {
    let mut path = std::env::current_exe().unwrap_or_default();
    path.set_file_name(name);
    path
}

fn redraw() {
    let window = HWND(WINDOW.load(SeqCst) as *mut _);
    unsafe {
        let _ = InvalidateRect(Some(window), None, false);
    }
}

fn minimised() -> bool {
    unsafe { IsIconic(HWND(WINDOW.load(SeqCst) as *mut _)) }.as_bool()
}

/// Ending the helper releases the camera at once. Its owner collects it.
fn stop_helper() {
    if let Some(child) = lock(&HELPER).as_mut() {
        let _ = child.kill();
    }
}

/// Runs the camera helper again and again, taking in its frames.
fn watch() {
    let mut log = std::fs::File::create(shared::data_dir().join("camera-test.log")).ok();
    let mut logged = Instant::now();
    loop {
        // Nothing to look at: the camera stays off until the window is back.
        if minimised() {
            std::thread::sleep(Duration::from_millis(300));
            continue;
        }
        let spawned = Command::new(beside_exe("nodoff-camera.exe"))
            .args(["600000", "100", &shared::smallest_face().to_string(), &shared::DETAIL_NEEDED.to_string(), "--show"])
            .args(shared::camera_args(shared::camera_pick().as_ref()))
            .stdout(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
        let Ok(mut child) = spawned else {
            lock(&VIEW).trouble = "Cannot start nodoff-camera.exe".into();
            redraw();
            return;
        };
        let Some(stdout) = child.stdout.take() else { return };
        *lock(&HELPER) = Some(child);
        // Minimised while it was starting.
        if minimised() {
            stop_helper();
        }
        let mut reader = BufReader::new(stdout);
        let mut said = String::new();
        let mut line = String::new();
        while reader.read_line(&mut line).is_ok_and(|n| n > 0) {
            let numbers: Vec<usize> = line.split_whitespace().skip(1).filter_map(|v| v.parse().ok()).collect();
            if let (true, &[width, height, x, y, w, h, inside, kind, dark, infrared]) = (line.starts_with("IMG "), numbers.as_slice()) {
                let mut gray = vec![0u8; width * height];
                if reader.read_exact(&mut gray).is_err() {
                    break;
                }
                let pixels = gray.chunks(width.max(1)).flat_map(|row| row.iter().rev().map(|&g| u32::from(g) * 0x0001_0101)).collect();
                let face = (w > 0).then(|| [width.saturating_sub(x + w), y, w, h]);
                if logged.elapsed() > Duration::from_secs(1) {
                    logged = Instant::now();
                    if let Some(log) = &mut log {
                        // Numbers in the camera's own full size picture, as the checks log them.
                        let _ = match w {
                            0 => writeln!(log, "no face"),
                            _ => writeln!(log, "box {}x{} at={},{} inside={inside}% kind={kind}", w * 2, h * 2, x * 2, y * 2),
                        };
                    }
                }
                let mut view = lock(&VIEW);
                view.frame = Some(Frame { width, height, pixels, face, inside: inside as u32, kind, dark: dark != 0, infrared: infrared != 0, at: Instant::now() });
                view.trouble.clear();
                drop(view);
                redraw();
            } else {
                said = line.trim().to_string();
            }
            line.clear();
        }
        let status = lock(&HELPER).take().and_then(|mut child| child.wait().ok());
        if !minimised() && !matches!(status.and_then(|s| s.code()), Some(10..=12)) {
            lock(&VIEW).trouble = format!("The camera could not be read. {said}");
            redraw();
            std::thread::sleep(Duration::from_secs(2));
        }
    }
}

fn main() -> Result<()> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let class = shared::TEST_CLASS;
        // One window is enough.
        if let Ok(open) = FindWindowW(class, None) {
            let _ = SetForegroundWindow(open);
            return Ok(());
        }
        let instance = GetModuleHandleW(None)?.into();
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            // The program's icon, which the build puts in as resource 1.
            hIcon: LoadIconW(Some(instance), PCWSTR(1 as *const u16)).unwrap_or_default(),
            lpszClassName: class,
            ..Default::default()
        });
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
        // In the middle of the screen the mouse is on, like the other windows.
        let mut cursor = POINT::default();
        let _ = GetCursorPos(&mut cursor);
        let monitor = MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(monitor, &mut info);
        let (mut dpi, mut unused) = (96u32, 96u32);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut unused);
        // Larger with Windows' text size, as far as the screen allows.
        let across = (info.rcWork.bottom - info.rcWork.top) as f32 / (PICTURE.1 + BELOW + 60) as f32;
        let scale = (dpi as f32 / 96.0 * shared::text_scale()).min(across);
        let px = |v: i32| (v as f32 * scale) as i32;
        let mut frame = RECT { left: 0, top: 0, right: px(PICTURE.0), bottom: px(PICTURE.1 + BELOW) };
        AdjustWindowRectExForDpi(&mut frame, style, false, WINDOW_EX_STYLE(0), dpi)?;
        let (width, height) = (frame.right - frame.left, frame.bottom - frame.top);
        let work = info.rcWork;
        let (x, y) = ((work.left + work.right - width) / 2, (work.top + work.bottom - height) / 2);
        let window = CreateWindowExW(WINDOW_EX_STYLE(0), class, w!("Nodoff camera test"), style, x.max(work.left), y.max(work.top), width, height, None, None, Some(instance), None)?;
        WINDOW.store(window.0 as isize, SeqCst);
        let dark = i32::from(!shared::light_theme(w!("AppsUseLightTheme")));
        let _ = DwmSetWindowAttribute(window, DWMWA_USE_IMMERSIVE_DARK_MODE, (&dark as *const i32).cast(), 4);
        let _ = ShowWindow(window, SW_SHOW);
        let _ = SetForegroundWindow(window);
        // Notices when frames stop coming.
        SetTimer(Some(window), 1, 500, None);
        std::thread::spawn(watch);

        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    // Lets go of the camera at once.
    if let Some(mut child) = lock(&HELPER).take() {
        let _ = child.kill();
        let _ = child.wait();
    }
    Ok(())
}

unsafe extern "system" fn procedure(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match message {
            WM_TIMER => {
                let _ = InvalidateRect(Some(window), None, false);
                LRESULT(0)
            }
            // wParam 1 is "minimised".
            WM_SIZE if w.0 == 1 => {
                lock(&VIEW).frame = None;
                stop_helper();
                shared::trim_memory();
                LRESULT(0)
            }
            WM_KEYDOWN if w.0 == VK_ESCAPE.0 as usize => {
                let _ = DestroyWindow(window);
                LRESULT(0)
            }
            // Moved to a screen with another scale: take the size Windows suggests.
            WM_DPICHANGED => {
                // SAFETY: with this message Windows passes a rectangle in lparam.
                let to = *(l.0 as *const RECT);
                let _ = SetWindowPos(window, None, to.left, to.top, to.right - to.left, to.bottom - to.top, SWP_NOZORDER | SWP_NOACTIVATE);
                let _ = InvalidateRect(Some(window), None, false);
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                paint(window);
                LRESULT(0)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(window, message, w, l),
        }
    }
}

/// Draws off screen first, so it does not flicker.
unsafe fn paint(window: HWND) {
    unsafe {
        let mut paint = PAINTSTRUCT::default();
        let screen = BeginPaint(window, &mut paint);
        let mut all = RECT::default();
        let _ = GetClientRect(window, &mut all);
        let dc = CreateCompatibleDC(Some(screen));
        let bitmap = CreateCompatibleBitmap(screen, all.right, all.bottom);
        let previous = SelectObject(dc, bitmap.into());
        let back = CreateSolidBrush(colors().back);
        FillRect(dc, &all, back);
        let _ = DeleteObject(back.into());
        SetBkMode(dc, TRANSPARENT);
        draw(dc, all.right as f32 / PICTURE.0 as f32, &lock(&VIEW));
        let _ = BitBlt(screen, 0, 0, all.right, all.bottom, Some(dc), 0, 0, SRCCOPY);
        SelectObject(dc, previous);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(dc);
        let _ = EndPaint(window, &paint);
    }
}

unsafe fn draw(dc: HDC, scale: f32, view: &View) {
    let px = |v: i32| (v as f32 * scale) as i32;
    let fresh = view.frame.as_ref().filter(|f| f.at.elapsed() < Duration::from_secs(2));
    let colors = colors();
    unsafe {
        // Black behind the picture, whatever the theme: it is a viewfinder.
        let picture = RECT { left: 0, top: 0, right: px(PICTURE.0), bottom: px(PICTURE.1) };
        FillRect(dc, &picture, HBRUSH(GetStockObject(BLACK_BRUSH).0));
        if let Some(frame) = &view.frame {
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: frame.width as i32,
                    biHeight: -(frame.height as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            SetStretchBltMode(dc, HALFTONE);
            // Fitted into the picture area without stretching: webcams are not all 16:9.
            let fit = (PICTURE.0 as f32 / frame.width.max(1) as f32).min(PICTURE.1 as f32 / frame.height.max(1) as f32);
            let (width, height) = ((frame.width as f32 * fit) as i32, (frame.height as f32 * fit) as i32);
            let (left, top) = ((PICTURE.0 - width) / 2, (PICTURE.1 - height) / 2);
            StretchDIBits(dc, px(left), px(top), px(width), px(height), 0, 0, frame.width as i32, frame.height as i32, Some(frame.pixels.as_ptr().cast()), &info, DIB_RGB_COLORS, SRCCOPY);
            if let Some([x, y, w, h]) = frame.face {
                let sx = |v: usize| px(left + (v as f32 * fit) as i32);
                let sy = |v: usize| px(top + (v as f32 * fit) as i32);
                let brush = CreateSolidBrush(if frame.kind == 1 { DARK.good } else { DARK.amber });
                for shrink in 0..px(3) {
                    let edge = RECT { left: sx(x) + shrink, top: sy(y) + shrink, right: sx(x + w) - shrink, bottom: sy(y + h) - shrink };
                    FrameRect(dc, &edge, brush);
                }
                let _ = DeleteObject(brush.into());
            }
        }

        // The same words as the setup window.
        let (verdict, color, detail) = match fresh {
            _ if !view.trouble.is_empty() => ("No picture", colors.amber, view.trouble.clone()),
            None => ("Starting the camera", colors.amber, "Allow it if your antivirus asks".into()),
            Some(Frame { face: None, dark: true, .. }) => ("Camera covered, or the room is very dark", colors.amber, "Nodoff stays awake when it cannot see".into()),
            Some(Frame { face: None, .. }) => ("Looking for your face", colors.amber, "No face found".into()),
            Some(f) if f.kind == 2 => ("Come a little closer", colors.amber, "Too far away to count".into()),
            Some(f) if f.kind == 1 => ("Sees you", colors.good, format!("{}% of your face is in view", f.inside)),
            Some(f) => ("Move into view", colors.amber, format!("Only {}% of your face's width is in view, and it takes 50%", f.inside)),
        };
        // A dot in the verdict's colour, as in setup.
        let brush = CreateSolidBrush(color);
        let old = SelectObject(dc, brush.into());
        let pen = SelectObject(dc, GetStockObject(NULL_PEN));
        let _ = Ellipse(dc, px(18), px(PICTURE.1 + 21), px(28), px(PICTURE.1 + 31));
        SelectObject(dc, pen);
        SelectObject(dc, old);
        let _ = DeleteObject(brush.into());
        text(dc, px(36), px(PICTURE.1 + 12), px(22), 600, colors.text, verdict);
        text(dc, px(16), px(PICTURE.1 + 46), px(17), 400, colors.sub, &detail);
        let camera = match &view.frame {
            Some(f) if f.infrared => "Infrared camera. ",
            Some(_) => "Webcam. ",
            None => "",
        };
        let note = format!("{camera}Nodoff will not sleep while this is open. No picture is ever saved.");
        text(dc, px(16), px(PICTURE.1 + 74), px(14), 400, colors.mute, &note);
    }
}

unsafe fn text(dc: HDC, x: i32, y: i32, size: i32, weight: i32, color: COLORREF, line: &str) {
    let wide: Vec<u16> = line.encode_utf16().collect();
    unsafe {
        let font = CreateFontW(-size, 0, 0, 0, weight, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, w!("Segoe UI"));
        let old = SelectObject(dc, font.into());
        SetTextColor(dc, color);
        let _ = TextOutW(dc, x, y, &wide);
        SelectObject(dc, old);
        let _ = DeleteObject(font.into());
    }
}
