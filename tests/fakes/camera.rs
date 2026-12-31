// Copyright (C) 2026 Dan1el0sky
// SPDX-License-Identifier: GPL-3.0-only
// The test build swaps the calls to Windows for fakes, which leaves their imports unused.
#![cfg_attr(feature = "harness", allow(unused_imports, dead_code))]

//! The end-to-end tests' stand-in for nodoff-camera.exe. No camera is opened: who is "in front of
//! it" comes from `person=` in the test's world file, read while watching, so the fake person can
//! walk in or away halfway through. It answers with the real helper's lines and exit codes.
//!
//! Copied to an installer's name, it is also the fake installer the updater runs.

#[allow(dead_code)]
#[path = "../../src/shared.rs"]
mod shared;

use std::process::exit;
use std::thread::sleep;
use std::time::{Duration, Instant};

use shared::fake;

const FACE: i32 = 10;
const NOBODY: i32 = 11;
const DARK: i32 = 12;
const FAILED: i32 = 2;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let name = std::env::current_exe().unwrap_or_default();
    let name = name.file_name().unwrap_or_default().to_string_lossy().into_owned();
    if name.starts_with("Nodoff-") {
        return fake::signal(&format!("installer ran {name} {}", args.join(" ")));
    }
    fake::signal(&format!("camera {}", args.join(" ")));
    let external = fake::yes("external_camera");
    if args.iter().any(|a| a == "--probe") {
        exit(if external { FACE } else { NOBODY });
    }
    if args.iter().any(|a| a == "--list") {
        println!("CAM\tir\tFake infrared camera");
        println!("CAM\twebcam\tFake webcam");
        exit(0);
    }
    let watch = Duration::from_millis(args.first().and_then(|a| a.parse().ok()).unwrap_or(1500));
    println!("USING {}", if external { "outside" } else { "inside" });
    let started = Instant::now();
    let mut told = String::new();
    loop {
        let person = fake::get("person").unwrap_or_else(|| "nobody".into());
        let code = match person.as_str() {
            "face" => Some(FACE),
            "error" => Some(FAILED),
            "crash" => Some(101),
            "hang" => loop {
                sleep(Duration::from_secs(1));
            },
            _ => None,
        };
        // Too far off, or only half in view: seen, but not counted.
        if matches!(person.as_str(), "far" | "partial") && told != person {
            println!("SAW {person}");
            told = person.clone();
        }
        let code = code.or_else(|| (started.elapsed() >= watch).then_some(if person == "dark" { DARK } else { NOBODY }));
        if let Some(code) = code {
            println!("fake person={person}");
            exit(code);
        }
        sleep(Duration::from_millis(30));
    }
}
