// Copyright (C) 2026 Dan1el0sky
// SPDX-License-Identifier: GPL-3.0-only

//! The displays, and what the island does on each.

use windows::core::BOOL;
use windows::Win32::Devices::Display::{
    DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QueryDisplayConfig, DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
    DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL,
    DISPLAYCONFIG_OUTPUT_TECHNOLOGY_LVDS, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_UDI_EMBEDDED, DISPLAYCONFIG_PATH_INFO,
    DISPLAYCONFIG_SOURCE_DEVICE_NAME, QDC_ONLY_ACTIVE_PATHS,
};
use windows::Win32::Foundation::{ERROR_SUCCESS, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};

#[derive(Clone, Copy)]
pub struct Screen {
    /// The whole display, in screen pixels.
    pub area: RECT,
    pub dpi: f32,
    /// The one Windows calls the main display.
    pub main: bool,
    /// The laptop's own panel.
    pub built_in: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Role {
    /// The island as usual.
    Full,
    /// A smaller message: the camera is on another screen, so look there.
    Elsewhere,
    Nothing,
}

/// With the camera in the laptop, the island belongs on the laptop's screen and the others point
/// there. A plug-in camera, or no laptop screen in use, leaves it on the main display alone.
pub fn roles(screens: &[Screen], plugged_in: bool) -> Vec<Role> {
    let laptop = !plugged_in && screens.iter().any(|s| s.built_in);
    screens
        .iter()
        .map(|s| match laptop {
            true if s.built_in => Role::Full,
            true => Role::Elsewhere,
            false if s.main => Role::Full,
            false => Role::Nothing,
        })
        .collect()
}

/// The fake PC's displays: `screens=left,flags;left,flags`, each 1920 by 1080, with `m` for the
/// main one and `l` for the laptop's own. They are placed far off any real screen.
#[cfg(feature = "harness")]
pub fn screens() -> Vec<Screen> {
    let text = crate::shared::fake::get("screens").unwrap_or_else(|| "20000,ml".into());
    text.split(';')
        .filter_map(|one| {
            let (left, flags) = one.split_once(',')?;
            let left: i32 = left.parse().ok()?;
            let area = RECT { left, top: 0, right: left + 1920, bottom: 1080 };
            Some(Screen { area, dpi: 1.0, main: flags.contains('m'), built_in: flags.contains('l') })
        })
        .collect()
}

#[cfg(not(feature = "harness"))]
pub fn screens() -> Vec<Screen> {
    unsafe extern "system" fn each(monitor: HMONITOR, _: HDC, _: *mut RECT, list: LPARAM) -> BOOL {
        unsafe {
            (*(list.0 as *mut Vec<HMONITOR>)).push(monitor);
        }
        true.into()
    }
    let mut monitors: Vec<HMONITOR> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(each), LPARAM(&mut monitors as *mut _ as isize));
    }
    let built_in = built_in_names();
    monitors
        .into_iter()
        .filter_map(|monitor| unsafe {
            let mut info = MONITORINFOEXW::default();
            info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
            if !GetMonitorInfoW(monitor, (&mut info as *mut MONITORINFOEXW).cast::<MONITORINFO>()).as_bool() {
                return None;
            }
            let (mut x, mut y) = (96u32, 96u32);
            let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y);
            Some(Screen {
                area: info.monitorInfo.rcMonitor,
                dpi: x as f32 / 96.0,
                main: info.monitorInfo.dwFlags & 1 != 0,
                built_in: built_in.contains(&info.szDevice),
            })
        })
        .collect()
}

/// The names Windows draws to (`\\.\DISPLAY1`) that end up on a built-in panel.
#[cfg(not(feature = "harness"))]
fn built_in_names() -> Vec<[u16; 32]> {
    let mut names = Vec::new();
    unsafe {
        let (mut paths, mut modes) = (0u32, 0u32);
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut paths, &mut modes) != ERROR_SUCCESS {
            return names;
        }
        let mut path = vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize];
        let mut mode = vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize];
        if QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut paths, path.as_mut_ptr(), &mut modes, mode.as_mut_ptr(), None) != ERROR_SUCCESS {
            return names;
        }
        for path in path.iter().take(paths as usize) {
            let wired_in = [
                DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL,
                DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED,
                DISPLAYCONFIG_OUTPUT_TECHNOLOGY_UDI_EMBEDDED,
                DISPLAYCONFIG_OUTPUT_TECHNOLOGY_LVDS,
            ];
            if !wired_in.contains(&path.targetInfo.outputTechnology) {
                continue;
            }
            let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
            source.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
            source.header.size = size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32;
            source.header.adapterId = path.sourceInfo.adapterId;
            source.header.id = path.sourceInfo.id;
            if DisplayConfigGetDeviceInfo((&mut source as *mut DISPLAYCONFIG_SOURCE_DEVICE_NAME).cast()) == 0 {
                names.push(source.viewGdiDeviceName);
            }
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::Role::*;
    use super::*;

    fn screen(main: bool, built_in: bool) -> Screen {
        Screen { area: RECT::default(), dpi: 1.0, main, built_in }
    }

    #[test]
    fn a_built_in_camera_puts_the_island_on_the_laptop() {
        let screens = [screen(false, true), screen(true, false), screen(false, false)];
        assert_eq!(roles(&screens, false), [Full, Elsewhere, Elsewhere]);
    }

    #[test]
    fn a_plug_in_camera_keeps_it_on_the_main_screen() {
        let screens = [screen(false, true), screen(true, false)];
        assert_eq!(roles(&screens, true), [Nothing, Full]);
    }

    #[test]
    fn without_a_laptop_screen_it_stays_on_the_main_one() {
        assert_eq!(roles(&[screen(true, false), screen(false, false)], false), [Full, Nothing]);
        assert_eq!(roles(&[screen(true, true)], false), [Full]);
        assert_eq!(roles(&[screen(true, true)], true), [Full]);
    }
}
