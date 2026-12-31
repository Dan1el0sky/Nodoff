// Copyright (C) 2026 Dan1el0sky
// SPDX-License-Identifier: GPL-3.0-only
// The test build writes down what would be said.
#![cfg_attr(feature = "harness", allow(unused_imports, dead_code, unused_variables))]

//! Tells a screen reader, if one is running, what the drawn windows show: there are no Windows
//! controls in them for it to find by itself.

use windows::core::BSTR;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Accessibility::{
    NotificationKind_Other, NotificationProcessing_ImportantMostRecent, UiaClientsAreListening, UiaHostProviderFromHwnd,
    UiaRaiseNotificationEvent,
};

pub fn say(window: HWND, text: &str) {
    #[cfg(feature = "harness")]
    crate::shared::fake::signal(&format!("say {text}"));
    #[cfg(not(feature = "harness"))]
    unsafe {
        if !UiaClientsAreListening().as_bool() {
            return;
        }
        if let Ok(provider) = UiaHostProviderFromHwnd(window) {
            let (text, what) = (BSTR::from(text), BSTR::from("nodoff"));
            let _ = UiaRaiseNotificationEvent(&provider, NotificationKind_Other, NotificationProcessing_ImportantMostRecent, &text, &what);
        }
    }
}
