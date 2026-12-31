// Copyright (C) 2026 Dan1el0sky
// SPDX-License-Identifier: GPL-3.0-only

//! The cameras, as the camera helper sees them: their names, and a live picture from one of them.
//! Frames live only in memory and are never written anywhere.

use std::io::{BufRead, BufReader};
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::shared::*;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn helper() -> Command {
    let mut path = std::env::current_exe().unwrap_or_default();
    path.set_file_name("nodoff-camera.exe");
    let mut command = Command::new(path);
    command.creation_flags(CREATE_NO_WINDOW).stdout(Stdio::piped());
    command
}

/// Asks for the list of cameras without opening any; it arrives on the channel.
pub fn list() -> Receiver<Vec<Pick>> {
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let output = helper().arg("--list").output();
        let text = output.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        let cameras = text
            .lines()
            .filter_map(|line| line.strip_prefix("CAM\t")?.split_once('\t'))
            .map(|(kind, name)| Pick { infrared: kind == "ir", name: name.to_string() })
            .collect();
        let _ = send.send(cameras);
    });
    receive
}

#[derive(Clone)]
pub struct Frame {
    pub width: usize,
    pub height: usize,
    /// Mirrored, so it moves the way a mirror does.
    pub pixels: Vec<u32>,
    /// x, y, width, height in these pixels.
    pub face: Option<[f32; 4]>,
    /// 1 counts, 2 is too far away, 0 is not enough in the picture.
    pub kind: u32,
    /// A webcam picture too dark or covered to judge.
    pub dark: bool,
    pub at: Instant,
}

#[derive(Default)]
struct Shared {
    frame: Mutex<Option<Arc<Frame>>>,
    child: Mutex<Option<Child>>,
    stop: AtomicBool,
    failed: AtomicBool,
}

/// A live picture. Dropping it releases the camera.
pub struct Feed(Arc<Shared>);

impl Feed {
    pub fn start(pick: Option<&Pick>) -> Feed {
        let shared = Arc::new(Shared::default());
        let arguments = camera_args(pick);
        let theirs = shared.clone();
        std::thread::spawn(move || watch(&theirs, &arguments));
        Feed(shared)
    }

    pub fn frame(&self) -> Option<Arc<Frame>> {
        self.0.frame.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// The last run could not read the camera.
    pub fn failed(&self) -> bool {
        self.0.failed.load(SeqCst)
    }
}

impl Drop for Feed {
    fn drop(&mut self) {
        self.0.stop.store(true, SeqCst);
        if let Some(child) = self.0.child.lock().unwrap_or_else(|p| p.into_inner()).as_mut() {
            let _ = child.kill();
        }
    }
}

/// Runs the helper again and again, taking in its frames.
fn watch(shared: &Shared, arguments: &[String]) {
    while !shared.stop.load(SeqCst) {
        let spawned = helper()
            .args(["600000", "100", &smallest_face().to_string(), &DETAIL_NEEDED.to_string(), "--show"])
            .args(arguments)
            .spawn();
        let Ok(mut child) = spawned else {
            shared.failed.store(true, SeqCst);
            return;
        };
        let Some(stdout) = child.stdout.take() else { return };
        {
            let mut holder = shared.child.lock().unwrap_or_else(|p| p.into_inner());
            // Dropped while this one was starting: it must not be left holding the camera.
            if shared.stop.load(SeqCst) {
                let _ = child.kill();
            }
            *holder = Some(child);
        }
        read_frames(shared, BufReader::new(stdout));
        let child = shared.child.lock().unwrap_or_else(|p| p.into_inner()).take();
        let code = child.and_then(|mut c| c.wait().ok()).and_then(|s| s.code());
        let read = matches!(code, Some(10..=12));
        shared.failed.store(!read, SeqCst);
        if !read && !shared.stop.load(SeqCst) {
            std::thread::sleep(Duration::from_secs(2));
        }
    }
}

fn read_frames(shared: &Shared, mut reader: impl BufRead) {
    let mut line = String::new();
    while reader.read_line(&mut line).is_ok_and(|n| n > 0) {
        let numbers: Vec<usize> = line.split_whitespace().skip(1).filter_map(|v| v.parse().ok()).collect();
        if let (true, &[width, height, x, y, w, h, _, kind, dark, _]) = (line.starts_with("IMG "), numbers.as_slice()) {
            let mut gray = vec![0u8; width * height];
            if reader.read_exact(&mut gray).is_err() {
                return;
            }
            let pixels = gray.chunks(width.max(1)).flat_map(|row| row.iter().rev().map(|&g| u32::from(g) * 0x0001_0101)).collect();
            let face = (w > 0).then(|| [width.saturating_sub(x + w) as f32, y as f32, w as f32, h as f32]);
            let frame = Frame { width, height, pixels, face, kind: kind as u32, dark: dark != 0, at: Instant::now() };
            *shared.frame.lock().unwrap_or_else(|p| p.into_inner()) = Some(Arc::new(frame));
            shared.failed.store(false, SeqCst);
        }
        line.clear();
    }
}
