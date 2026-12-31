// Copyright (C) 2026 Dan1el0sky
// SPDX-License-Identifier: GPL-3.0-only

//! When to look for a newer release, and what was found. The looking itself is done by
//! nodoff-update.exe.

use std::io::Read;
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::shared::*;

const HOUR: u64 = 3600;
const DAY: u64 = 24 * HOUR;
/// Signing in is busy enough; the first look waits.
#[cfg_attr(feature = "harness", allow(dead_code))]
const AFTER_START_MS: u64 = 120_000;
/// A helper still going after this long is given up on.
const TOO_LONG_MS: u64 = 600_000;
/// How long the button keeps its answer.
const ANSWER_MS: u64 = 30_000;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn today() -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    // The test moves the clock on rather than waiting a day.
    #[cfg(feature = "harness")]
    let now = now + fake::number("clock_ahead");
    now
}

/// How long after starting the first look comes.
fn after_start_ms() -> u64 {
    #[cfg(feature = "harness")]
    return fake::number("update_after_ms");
    #[cfg(not(feature = "harness"))]
    AFTER_START_MS
}

pub struct Updates {
    helper: Option<(Child, bool)>,
    since: u64,
    born: u64,
    /// When GitHub was last asked, in seconds since 1970.
    asked: u64,
    /// When GitHub last answered, in seconds since 1970, or 0.
    pub checked: u64,
    /// The check under way was asked for with the button.
    by_hand: bool,
    /// When the button was given its answer, or 0.
    answered: u64,
    /// The button has been used, so what it finds is offered even with the daily check off.
    pub offer_anyway: bool,
    /// The newer release, or 0.
    pub version: u32,
    /// Its build number if it is a development build, or 0.
    pub build: u32,
    /// The one already announced, so that each is announced once.
    told: (u32, u32),
    /// The installer was started: it should end this program before long.
    handed_over: u64,
}

/// What a look at the updates found worth doing.
#[derive(PartialEq, Debug)]
pub enum News {
    None,
    /// A release or development build not announced before.
    Found(u32, u32),
    Failed,
    /// What the button is to show: a CHECK_ value.
    Button(u32),
}

impl Updates {
    pub fn load() -> Updates {
        let text = std::fs::read_to_string(data_dir().join("update.txt")).unwrap_or_default();
        let mut numbers = text.split_whitespace().map(|n| n.parse::<u64>().unwrap_or(0));
        let asked = numbers.next().unwrap_or(0);
        let version = numbers.next().unwrap_or(0) as u32;
        let told = numbers.next().unwrap_or(0) as u32;
        // Older versions saved only answered checks, so there the first number says the same.
        let checked = numbers.next().unwrap_or(asked);
        let build = numbers.next().unwrap_or(0) as u32;
        let told = (told, numbers.next().unwrap_or(0) as u32);
        // After updating, what was newer is what is running.
        let running = version_number(VERSION).unwrap_or(0);
        let (version, build) = if is_newer(version, build, running, dev_build().map(|d| d.1)) { (version, build) } else { (0, 0) };
        let (by_hand, answered, offer_anyway) = (false, 0, false);
        Updates { helper: None, since: 0, born: now_ms(), asked, checked, by_hand, answered, offer_anyway, version, build, told, handed_over: 0 }
    }

    fn save(&self) {
        let text = format!("{} {} {} {} {} {}\n", self.asked, self.version, self.told.0, self.checked, self.build, self.told.1);
        let _ = std::fs::write(data_dir().join("update.txt"), text);
    }

    fn start(&mut self, install: bool) -> bool {
        let child = Command::new(crate::beside_exe("nodoff-update.exe"))
            .arg(if install { "--install" } else { "--check" })
            .stdout(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
        self.since = now_ms();
        self.helper = child.ok().map(|c| (c, install));
        self.helper.is_some()
    }

    /// The person said yes.
    pub fn install(&mut self) -> bool {
        match &mut self.helper {
            Some((_, true)) => return true,
            // A check is under way; it takes seconds, so it gives way.
            Some((child, false)) => {
                let _ = child.kill();
            }
            None => {}
        }
        self.handed_over = 0;
        (self.by_hand, self.answered) = (false, 0);
        self.start(true)
    }

    /// The button was pressed. Gives back what it is to show now.
    pub fn check_now(&mut self) -> u32 {
        match self.helper {
            // Already installing: there is nothing to ask.
            Some((_, true)) => return CHECK_NONE,
            // A check is under way: its answer will do.
            Some((_, false)) => {}
            None => {
                if !self.start(false) {
                    self.answered = now_ms();
                    return CHECK_FAILED;
                }
            }
        }
        (self.by_hand, self.answered, self.offer_anyway) = (true, 0, true);
        CHECK_RUNNING
    }

    /// Moves things along without ever waiting. A check is only begun when `may_ask`.
    pub fn tick(&mut self, may_ask: bool) -> News {
        let now = now_ms();
        if self.handed_over != 0 && now - self.handed_over > TOO_LONG_MS / 3 {
            // Still here: the installer did not get as far as quitting Nodoff.
            self.handed_over = 0;
            return News::Failed;
        }
        if self.answered != 0 && now - self.answered > ANSWER_MS {
            self.answered = 0;
            return News::Button(CHECK_NONE);
        }
        let Some((child, install)) = &mut self.helper else {
            if may_ask && now - self.born >= after_start_ms() && today().abs_diff(self.asked) >= DAY {
                self.start(false);
            }
            return News::None;
        };
        let install = *install;
        let status = match child.try_wait() {
            Ok(Some(status)) => status,
            Ok(None) if now - self.since < TOO_LONG_MS => return News::None,
            _ => {
                let _ = child.kill();
                self.helper = None;
                return if install { News::Failed } else { self.unanswered(now) };
            }
        };
        let mut said = String::new();
        if let Some(mut out) = child.stdout.take() {
            // Not after an install: the installer it started may hold the pipe open.
            if !install {
                let _ = out.read_to_string(&mut said);
            }
        }
        self.helper = None;
        if install {
            if status.success() {
                self.handed_over = now;
                return News::None;
            }
            return News::Failed;
        }
        if !status.success() {
            // Offline, most likely: again in an hour.
            self.asked = today().saturating_sub(DAY - HOUR);
            return self.unanswered(now);
        }
        (self.asked, self.checked) = (today(), today());
        let mut words = said.split_whitespace();
        self.version = words.next().and_then(version_number).unwrap_or(0);
        self.build = words.next().and_then(|w| w.parse().ok()).unwrap_or(0);
        let found = (self.version, self.build);
        let news = if std::mem::take(&mut self.by_hand) {
            // The window showing the button says it, so no notification as well.
            self.answered = now;
            News::Button(if self.version == 0 { CHECK_CURRENT } else { CHECK_NONE })
        } else if self.version != 0 && found != self.told {
            News::Found(self.version, self.build)
        } else {
            News::None
        };
        self.told = found;
        self.save();
        news
    }

    /// A check that came to nothing. Only someone who asked for it hears of it.
    fn unanswered(&mut self, now: u64) -> News {
        if !std::mem::take(&mut self.by_hand) {
            return News::None;
        }
        self.answered = now;
        News::Button(CHECK_FAILED)
    }
}
