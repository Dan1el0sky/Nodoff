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
const AFTER_START_MS: u64 = 120_000;
/// A helper still going after this long is given up on.
const TOO_LONG_MS: u64 = 600_000;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn today() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

pub struct Updates {
    helper: Option<(Child, bool)>,
    since: u64,
    born: u64,
    /// When GitHub was last asked, in seconds since 1970.
    asked: u64,
    /// The newer release, or 0.
    pub version: u32,
    /// The one already announced, so that each is announced once.
    told: u32,
    /// The installer was started: it should end this program before long.
    handed_over: u64,
}

/// What a look at the updates found worth doing.
#[derive(PartialEq, Debug)]
pub enum News {
    None,
    /// A release not announced before.
    Found(u32),
    Failed,
}

impl Updates {
    pub fn load() -> Updates {
        let text = std::fs::read_to_string(data_dir().join("update.txt")).unwrap_or_default();
        let mut numbers = text.split_whitespace().map(|n| n.parse::<u64>().unwrap_or(0));
        let asked = numbers.next().unwrap_or(0);
        let version = numbers.next().unwrap_or(0) as u32;
        let told = numbers.next().unwrap_or(0) as u32;
        // After updating, what was newer is what is running.
        let version = if version > version_number(VERSION).unwrap_or(0) { version } else { 0 };
        Updates { helper: None, since: 0, born: now_ms(), asked, version, told, handed_over: 0 }
    }

    fn save(&self) {
        let _ = std::fs::write(data_dir().join("update.txt"), format!("{} {} {}\n", self.asked, self.version, self.told));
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
        self.start(true)
    }

    /// Moves things along without ever waiting. A check is only begun when `may_ask`.
    pub fn tick(&mut self, may_ask: bool) -> News {
        let now = now_ms();
        if self.handed_over != 0 && now - self.handed_over > TOO_LONG_MS / 3 {
            // Still here: the installer did not get as far as quitting Nodoff.
            self.handed_over = 0;
            return News::Failed;
        }
        let Some((child, install)) = &mut self.helper else {
            if may_ask && now - self.born >= AFTER_START_MS && today().abs_diff(self.asked) >= DAY {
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
                return if install { News::Failed } else { News::None };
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
            return News::None;
        }
        self.asked = today();
        self.version = version_number(said.trim()).unwrap_or(0);
        let news = if self.version != 0 && self.version != self.told { News::Found(self.version) } else { News::None };
        self.told = self.version;
        self.save();
        news
    }
}
