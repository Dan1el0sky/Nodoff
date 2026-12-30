// Copyright (C) 2026 Dan1el0sky
// SPDX-License-Identifier: GPL-3.0-only

//! Whether a game is in front of the user. Games are often played with a controller, which
//! Windows does not count as input, so the idle clock alone would start checking mid-game.

use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, ERROR_SUCCESS};
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

/// The answer for the program last seen in front, so it is looked up once per switch.
#[derive(Default)]
pub struct Games {
    program: u32,
    known: bool,
}

impl Games {
    pub fn playing(&mut self) -> bool {
        // Exclusive full screen is a game, whatever it is called. Full screen video is not this.
        if matches!(unsafe { SHQueryUserNotificationState() }, Ok(QUNS_RUNNING_D3D_FULL_SCREEN)) {
            return true;
        }
        let mut program = 0;
        unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut program)) };
        if program != self.program {
            self.program = program;
            self.known = path_of(program).is_some_and(|path| in_a_game_folder(&path) || recorded_by_windows(&path));
        }
        self.known
    }
}

fn path_of(program: u32) -> Option<String> {
    let mut path = [0u16; 1024];
    let mut length = path.len() as u32;
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, program).ok()?;
        let asked = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut length);
        let _ = CloseHandle(process);
        asked.ok()?;
    }
    Some(String::from_utf16_lossy(&path[..length as usize]))
}

/// Where the big stores put their games, the stores themselves left out.
fn in_a_game_folder(path: &str) -> bool {
    let path = path.to_lowercase();
    path.contains(r"\steamapps\common\") || path.contains(r"\xboxgames\") || path.contains(r"\epic games\") && !path.contains(r"\epic games\launcher\")
}

/// Windows keeps a list of the programs it has recognised as games, for the Game Bar.
fn recorded_by_windows(path: &str) -> bool {
    let mut key = HKEY::default();
    let list = w!("System\\GameConfigStore\\Children");
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, list, None, KEY_READ, &mut key) } != ERROR_SUCCESS {
        return false;
    }
    let wanted = path.to_lowercase();
    let mut found = false;
    for index in 0.. {
        let mut name = [0u16; 256];
        let mut length = name.len() as u32;
        if unsafe { RegEnumKeyExW(key, index, Some(PWSTR(name.as_mut_ptr())), &mut length, None, None, None, None) } != ERROR_SUCCESS {
            break;
        }
        let mut value = [0u16; 1024];
        let mut size = size_of_val(&value) as u32;
        let read = unsafe {
            RegGetValueW(key, PCWSTR(name.as_ptr()), w!("MatchedExeFullPath"), RRF_RT_REG_SZ, None, Some(value.as_mut_ptr().cast()), Some(&mut size))
        };
        let end = value.iter().position(|&c| c == 0).unwrap_or(0);
        if read == ERROR_SUCCESS && String::from_utf16_lossy(&value[..end]).to_lowercase() == wanted {
            found = true;
            break;
        }
    }
    unsafe {
        let _ = RegCloseKey(key);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_game_folders_from_their_stores() {
        assert!(in_a_game_folder(r"D:\SteamLibrary\steamapps\common\Some Game\game.exe"));
        assert!(in_a_game_folder(r"C:\Program Files\Epic Games\SomeGame\game.exe"));
        assert!(in_a_game_folder(r"C:\XboxGames\Some Game\Content\game.exe"));
        assert!(!in_a_game_folder(r"C:\Program Files (x86)\Epic Games\Launcher\Portal\Binaries\Win64\EpicGamesLauncher.exe"));
        assert!(!in_a_game_folder(r"C:\Program Files (x86)\Steam\steam.exe"));
        assert!(!in_a_game_folder(r"C:\Program Files\Browser\browser.exe"));
    }
}
