// Copyright (C) 2026 Dan1el0sky
// SPDX-License-Identifier: GPL-3.0-only

//! How this PC sleeps. Turning the screen off only leads to sleep on Modern Standby machines;
//! older laptops and desktops have to be asked for it.
#![allow(dead_code)]

use crate::shared::{ACTION_HIBERNATE, ACTION_LOCK, ACTION_SCREEN_OFF, ACTION_SLEEP};
use windows::core::w;
use windows::Win32::Foundation::{CloseHandle, HANDLE, LUID};
use windows::Win32::Security::{
    AdjustTokenPrivileges, LookupPrivilegeValueW, LUID_AND_ATTRIBUTES, SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES,
    TOKEN_PRIVILEGES,
};
use windows::Win32::System::Power::{
    GetPwrCapabilities, SetSuspendState, SetThreadExecutionState, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SYSTEM_POWER_CAPABILITIES,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Sleep {
    /// Modern Standby, or no sleep state at all.
    ScreenOff,
    /// The classic sleep states, S1 to S3.
    Suspend,
}

/// What the PC says about itself: Modern Standby, classic sleep, hibernation. None if it will
/// not say.
#[cfg(not(feature = "harness"))]
fn capabilities() -> Option<(bool, bool, bool)> {
    let mut can = SYSTEM_POWER_CAPABILITIES::default();
    if !unsafe { GetPwrCapabilities(&mut can) } {
        return None;
    }
    Some((can.AoAc, can.SystemS1 || can.SystemS2 || can.SystemS3, can.SystemS4 && can.HiberFilePresent))
}

/// The fake PC: `sleep=classic`, `modern` or `none`, and `hibernate=1`.
#[cfg(feature = "harness")]
fn capabilities() -> Option<(bool, bool, bool)> {
    use crate::shared::fake;
    let sleep = fake::get("sleep").unwrap_or_else(|| "classic".into());
    Some((sleep == "modern", sleep == "classic", fake::yes("hibernate")))
}

pub fn kind() -> Sleep {
    capabilities().map_or(Sleep::ScreenOff, |(modern, classic, _)| choose(modern, classic))
}

/// The ACTION_ values this PC can do, in the order they are offered.
pub fn actions() -> Vec<u32> {
    let (modern, classic, hibernate) = capabilities().unwrap_or((true, false, false));
    offer(modern, classic, hibernate)
}

fn offer(modern_standby: bool, classic_sleep: bool, hibernate: bool) -> Vec<u32> {
    let mut actions = Vec::new();
    if modern_standby || classic_sleep {
        actions.push(ACTION_SLEEP);
    }
    if hibernate {
        actions.push(ACTION_HIBERNATE);
    }
    actions.push(ACTION_LOCK);
    // On Modern Standby turning the screen off is how it sleeps, so it is not a choice of its own.
    if !modern_standby {
        actions.push(ACTION_SCREEN_OFF);
    }
    actions
}

fn choose(modern_standby: bool, classic_sleep: bool) -> Sleep {
    if !modern_standby && classic_sleep {
        Sleep::Suspend
    } else {
        Sleep::ScreenOff
    }
}

/// Starts Windows' own screen-off and sleep countdowns again, as a key press would. Nothing stays
/// requested afterwards, so it cannot outlive Nodoff or pass for a video keeping the screen on.
pub fn stay_awake() {
    #[cfg(feature = "harness")]
    return crate::shared::fake::signal("stay-awake");
    #[cfg(not(feature = "harness"))]
    unsafe {
        SetThreadExecutionState(ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED);
    }
}

/// Sleeps or hibernates, leaving wake timers working. False if Windows said no.
pub fn suspend(hibernate: bool) -> bool {
    #[cfg(feature = "harness")]
    {
        use crate::shared::fake;
        fake::signal(if hibernate { "hibernate" } else { "suspend" });
        return !fake::yes("refuses_to_sleep");
    }
    #[cfg(not(feature = "harness"))]
    allow_shutdown();
    #[cfg(not(feature = "harness"))]
    unsafe { SetSuspendState(hibernate, false, false) }
}

/// Suspending needs a privilege that every user has but that starts switched off.
fn allow_shutdown() {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES, &mut token).is_err() {
            return;
        }
        let mut id = LUID::default();
        if LookupPrivilegeValueW(None, w!("SeShutdownPrivilege"), &mut id).is_ok() {
            let privileges = TOKEN_PRIVILEGES {
                PrivilegeCount: 1,
                Privileges: [LUID_AND_ATTRIBUTES { Luid: id, Attributes: SE_PRIVILEGE_ENABLED }],
            };
            let _ = AdjustTokenPrivileges(token, false, Some(&privileges), 0, None, None);
        }
        let _ = CloseHandle(token);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_pcs_with_classic_sleep_and_no_modern_standby_are_asked_to_suspend() {
        assert_eq!(choose(false, true), Sleep::Suspend);
        assert_eq!(choose(true, false), Sleep::ScreenOff);
        assert_eq!(choose(true, true), Sleep::ScreenOff);
        assert_eq!(choose(false, false), Sleep::ScreenOff);
    }

    #[test]
    fn only_actions_the_pc_can_do_are_offered() {
        assert_eq!(offer(true, false, true), [ACTION_SLEEP, ACTION_HIBERNATE, ACTION_LOCK]);
        assert_eq!(offer(false, true, false), [ACTION_SLEEP, ACTION_LOCK, ACTION_SCREEN_OFF]);
        assert_eq!(offer(false, false, false), [ACTION_LOCK, ACTION_SCREEN_OFF]);
    }
}
