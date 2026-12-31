// Copyright (C) 2026 Dan1el0sky
// SPDX-License-Identifier: GPL-3.0-only

//! Development only: draws the panel and the warning at chosen moments of a made-up session
//! and writes the pixels to files, so the motion can be checked without a screen.

use std::io::Write;

use crate::canvas::{Canvas, DARK, LIGHT};
use crate::panel::{Panel, ALL, HEIGHT, MARGIN, WIDTH};
use crate::shared::*;
use std::sync::Arc;

use crate::cameras::Frame;
use crate::island::{self, Island};
use crate::settings::Settings;
use crate::setup::Setup;
use crate::window::Scene;

const DT: f32 = 1.0 / 120.0;

fn state(mode: u32, camera: bool, since: f32, lasts: f32) -> State {
    let since = (since * 1000.0) as u64 + 100_000;
    State { mode, camera: camera.into(), since, until: since + (lasts * 1000.0) as u64, settings: DEFAULTS, autostart: 1, screen_kept_on: 0, hint: 0, on_battery: 0, gaming: 0, camera_at: 0, update: 0, update_build: 0, updating: 0, check: 0, asked: 0, why: 0, checked_at: 0 }
}

pub fn run(folder: &str) -> windows::core::Result<()> {
    let script = [
        (0.0, state(WATCHING, false, -3.0, 30.0)),
        (1.0, state(LOOKING, true, 1.0, 0.0)),
        (3.0, state(FOUND, false, 3.0, 0.0)),
        (4.5, state(NOBODY, false, 4.5, 0.0)),
        (5.5, state(WARNING, false, 5.5, 10.0)),
        (11.0, state(WARNING, true, 5.5, 10.0)),
        (12.5, state(PAUSED, false, 12.5, 3600.0)),
    ];
    let shots: [f32; 14] = [0.02, 0.1, 0.7, 1.12, 1.5, 2.0, 2.35, 3.25, 3.6, 5.0, 5.62, 7.0, 11.6, 13.4];
    let scale = 1.5;
    let write = |name: String, canvas: &Canvas| {
        let path = format!("{folder}/{name}_{}x{}.bgra", canvas.width, canvas.height);
        std::fs::File::create(path).and_then(|mut f| f.write_all(canvas.pixels())).expect("write preview");
    };

    for (theme, palette, light) in [("dark", &DARK, false), ("light", &LIGHT, true)] {
        let mut panel = Panel::new();
        let mut canvas = Canvas::new(((WIDTH + 2.0 * MARGIN) * scale) as i32, ((HEIGHT + 2.0 * MARGIN) * scale) as i32)?;
        let mut time = 0.0f32;
        let mut cost = std::collections::BTreeMap::<u8, (u32, f64)>::new();
        for (n, &shot) in shots.iter().enumerate() {
            while time < shot {
                let current = script.iter().rev().find(|s| s.0 <= time).unwrap().1;
                panel.advance(DT, current, (time * 1000.0) as u64 + 100_000, false);
                if time > 2.3 && time < 2.4 {
                    panel.hover(Some((310.0, 122.0)));
                }
                time += DT;
                let parts = panel.changed();
                if parts != 0 {
                    let started = std::time::Instant::now();
                    let (k, x, y) = panel.transform(scale);
                    canvas.begin(k, x, y, parts & ALL != 0);
                    panel.draw(&mut canvas, palette, light, parts);
                    canvas.end();
                    let entry = cost.entry(parts).or_default();
                    entry.0 += 1;
                    entry.1 += started.elapsed().as_secs_f64() * 1000.0;
                }
            }
            write(format!("panel-{theme}-{n:02}"), &canvas);
            if light && n >= 2 {
                break;
            }
        }
        let report: String = cost.iter().map(|(parts, (n, ms))| format!("parts {parts}: {n} frames, {:.2} ms each\n", ms / f64::from(*n))).collect();
        let _ = std::fs::write(format!("{folder}/cost-{theme}.txt"), report);
    }

    {
        let mut panel = Panel::new();
        let mut canvas = Canvas::new(((WIDTH + 2.0 * MARGIN) * scale) as i32, ((HEIGHT + 2.0 * MARGIN) * scale) as i32)?;
        let calm = state(WATCHING, false, 0.0, 30.0);
        let run = |panel: &mut Panel, frames: u32| (0..frames).for_each(|_| panel.advance(DT, calm, 100_000, false));
        run(&mut panel, 120);
        // The "forward" arrow on "If you walk away".
        panel.press(310.0, 224.0);
        panel.release(310.0, 224.0);
        for (n, frames) in [10u32, 50].into_iter().enumerate() {
            run(&mut panel, frames);
            let (k, x, y) = panel.transform(scale);
            canvas.begin(k, x, y, true);
            panel.draw(&mut canvas, &DARK, false, ALL);
            canvas.end();
            write(format!("change-{n:02}"), &canvas);
        }
    }

    for (name, action) in [("battery-screenoff", ACTION_SCREEN_OFF), ("battery-hibernate", ACTION_HIBERNATE)] {
        let mut current = State { on_battery: 1, ..state(WATCHING, false, 0.0, 300.0) };
        (current.settings[BATTERY], current.settings[BATTERY_EVERY], current.settings[BATTERY_ACTION]) = (1, 300, action);
        let mut panel = Panel::new();
        let mut canvas = Canvas::new(((WIDTH + 2.0 * MARGIN) * scale) as i32, ((HEIGHT + 2.0 * MARGIN) * scale) as i32)?;
        (0..240).for_each(|_| panel.advance(DT, current, 100_000, false));
        let (k, x, y) = panel.transform(scale);
        canvas.begin(k, x, y, true);
        panel.draw(&mut canvas, &DARK, false, ALL);
        canvas.end();
        write(name.into(), &canvas);
    }

    // The settings and setup windows, each settled, on made-up cameras and a drawn stand-in picture.
    let cameras = vec![
        Pick { infrared: true, name: "Built-in IR camera".into() },
        Pick { infrared: false, name: "Built-in webcam".into() },
    ];
    let mut scenes: Vec<(String, Box<dyn Scene>)> = vec![("settings-general".into(), Box::new(Settings::with(cameras.clone())))];
    for (tab, name) in [(1, "popup"), (2, "battery"), (3, "more")] {
        let mut settings = Settings::with(cameras.clone());
        settings.show_tab(tab);
        scenes.push((format!("settings-{name}"), Box::new(settings)));
    }
    for step in 0..4 {
        let mut scene = Setup::with(cameras.clone(), Some(Arc::new(stand_in())));
        scene.go_to(step);
        scenes.push((format!("setup-{step}"), Box::new(scene)));
    }
    for (name, mut scene) in scenes {
        let (width, height) = scene.size();
        let mut canvas = Canvas::new((width * scale) as i32, (height * scale) as i32)?;
        let current = state(WATCHING, false, 0.0, 30.0);
        // Drawn once first, so that the controls have their springs before these are stepped.
        for (frames, theme, palette) in [(1, None, &DARK), (240, Some(""), &DARK), (1, Some("-light"), &LIGHT)] {
            for _ in 0..frames {
                scene.advance(DT, current, 100_000);
                scene.step();
                scene.step();
            }
            canvas.begin(scale, 0.0, 0.0, true);
            canvas.fill(0.0, 0.0, width, height, 16.0, palette.panel);
            scene.draw(&mut canvas, palette);
            canvas.end();
            if let Some(theme) = theme {
                write(format!("{name}{theme}"), &canvas);
            }
        }
    }

    let script = [
        (0.0, State { asked: 1, ..state(LOOKING, true, 0.0, 0.0) }),
        (1.5, state(WARNING, true, 1.5, 10.0)),
        (4.0, State { hint: HINT_CLOSER, ..state(WARNING, true, 1.5, 10.0) }),
        (6.0, State { hint: HINT_MOVE_IN, ..state(WARNING, true, 1.5, 10.0) }),
        (8.5, state(FOUND, false, 8.5, 0.0)),
        (10.0, state(WATCHING, false, 10.0, 0.0)),
    ];
    let mut island = Island::new();
    let mut canvas = Canvas::new((island::WIDTH * scale) as i32, (island::HEIGHT * scale) as i32)?;
    let mut time = 0.0f32;
    for (n, shot) in [1.0, 1.75, 3.0, 5.0, 7.0, 9.4].into_iter().enumerate() {
        while time < shot {
            let current = script.iter().rev().find(|s| s.0 <= time).unwrap().1;
            island.advance(DT, current, (time * 1000.0) as u64 + 100_000);
            time += DT;
        }
        canvas.begin(scale, 0.0, 0.0, true);
        island.draw(&mut canvas);
        canvas.end();
        write(format!("island-{n:02}"), &canvas);
    }
    // Larger, for the two pictures in the README.
    let mut panel = Panel::new();
    let mut canvas = Canvas::new(((WIDTH + 2.0 * MARGIN) * 2.6) as i32, ((HEIGHT + 2.0 * MARGIN) * 2.6) as i32)?;
    (0..240).for_each(|_| panel.advance(DT, state(WATCHING, false, 0.0, 30.0), 100_000, false));
    let (k, x, y) = panel.transform(2.6);
    canvas.begin(k, x, y, true);
    panel.draw(&mut canvas, &DARK, false, ALL);
    canvas.end();
    write("docs-panel".into(), &canvas);

    let mut island = Island::new();
    let mut canvas = Canvas::new((island::WIDTH * 3.2) as i32, (island::HEIGHT * 3.2) as i32)?;
    for i in 0..180 {
        island.advance(DT, state(WARNING, false, 0.0, 10.0), 100_000 + i * 8);
    }
    canvas.begin(3.2, 0.0, 0.0, true);
    island.draw(&mut canvas);
    canvas.end();
    write("docs-warning".into(), &canvas);
    Ok(())
}

/// A grey backdrop with a plain head and shoulders: not from any camera.
fn stand_in() -> Frame {
    let (width, height) = (320usize, 180usize);
    let pixels = (0..width * height)
        .map(|i| {
            let (x, y) = ((i % width) as f32, (i / width) as f32);
            let head = ((x - 160.0) / 34.0).powi(2) + ((y - 82.0) / 44.0).powi(2) <= 1.0;
            let body = ((x - 160.0) / 92.0).powi(2) + ((y - 196.0) / 66.0).powi(2) <= 1.0;
            let grey: u32 = if head { 150 } else if body { 110 } else { 46 + (y / 8.0) as u32 };
            grey * 0x0001_0101
        })
        .collect();
    Frame { width, height, pixels, face: Some([128.0, 44.0, 64.0, 78.0]), kind: 1, dark: false, at: std::time::Instant::now() }
}
