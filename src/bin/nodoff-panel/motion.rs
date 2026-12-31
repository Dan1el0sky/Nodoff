// Copyright (C) 2026 Dan1el0sky
// SPDX-License-Identifier: GPL-3.0-only

//! The movement: springs, text that swaps, digits that roll, and the viewfinder.

use crate::canvas::{Canvas, Font, Palette, Rgba, Seg};
use crate::shared::*;

/// Springs are stepped in slices this long, so they behave the same at any frame rate.
pub const STEP: f32 = 1.0 / 240.0;

#[derive(Clone, Copy)]
pub struct Spring {
    pub v: f32,
    pub t: f32,
    pub u: f32,
    k: f32,
    c: f32,
}

impl Spring {
    pub fn new(v: f32, k: f32, c: f32) -> Spring {
        Spring { v, t: v, u: 0.0, k, c }
    }
    pub fn tune(&mut self, k: f32, c: f32) {
        (self.k, self.c) = (k, c);
    }
    pub fn snap(&mut self, v: f32) {
        (self.v, self.t, self.u) = (v, v, 0.0);
    }
    pub fn settled(&self) -> bool {
        (self.t - self.v).abs() < 0.004 && self.u.abs() < 0.05
    }
    pub fn step(&mut self) {
        self.u += (self.k * (self.t - self.v) - self.c * self.u) * STEP;
        self.v += self.u * STEP;
    }
}

pub fn lerp(a: f32, b: f32, p: f32) -> f32 {
    a + (b - a) * p
}

fn unit(v: f32) -> f32 {
    v.clamp(0.0, 1.0)
}

/// Back and forth, coming to rest gently at each end.
/// Returns the position 0..1, the speed (0 at the ends, 1 midway) and whether it is heading to 1.
pub fn sweep(age: f32) -> (f32, f32, bool) {
    let u = (age / 1.35).rem_euclid(2.0);
    let forward = u < 1.0;
    let p = if forward { u } else { 2.0 - u };
    // Halfway between a sine and a steeper ease: soft ends without a rushed middle.
    let sine = 0.5 - 0.5 * (p * std::f32::consts::PI).cos();
    let steep = p * p * p * (p * (p * 6.0 - 15.0) + 10.0);
    let speed = 16.0 * p * p * (1.0 - p) * (1.0 - p);
    let at = (sine + steep) / 2.0;
    (at, speed, forward)
}

/// Text that changes: the new one rises in while the old one leaves upward.
pub struct Swap {
    parts: Vec<(String, Spring, f32, Option<Spring>)>,
    font: Font,
}

impl Swap {
    pub fn new(font: Font) -> Swap {
        Swap { parts: Vec::new(), font }
    }
    pub fn current(&self) -> &str {
        self.parts.last().map_or("", |p| &p.0)
    }
    pub fn set(&mut self, text: &str) {
        if self.current() == text && !self.parts.is_empty() {
            return;
        }
        let first = self.parts.is_empty();
        for part in &mut self.parts {
            part.3.get_or_insert_with(|| {
                let mut out = Spring::new(0.0, 1200.0, 69.0);
                out.t = 1.0;
                out
            });
        }
        let mut rise = Spring::new(if first { 1.0 } else { 0.0 }, 320.0, 30.0);
        // The new text follows close behind: long enough not to sit on the old one, too short for a
        // blank to show between them.
        let delay = if first { 0.0 } else { 0.04 };
        if first {
            rise.t = 1.0;
        }
        self.parts.push((text.to_string(), rise, delay, None));
    }
    pub fn step(&mut self) {
        for (_, rise, delay, out) in &mut self.parts {
            *delay -= STEP;
            if *delay <= 0.0 {
                rise.t = 1.0;
            }
            rise.step();
            if let Some(out) = out {
                out.step();
            }
        }
        self.parts.retain(|p| p.3.is_none_or(|out| out.v <= 0.98));
    }
    pub fn moving(&self) -> bool {
        self.parts.len() > 1 || self.parts.iter().any(|p| p.1.t != 1.0 || !p.1.settled())
    }
    pub fn draw(&self, c: &mut Canvas, x: f32, middle: f32, color: Rgba) {
        let fade = c.fade;
        for (text, rise, _, out) in &self.parts {
            let gone = out.map_or(0.0, |o| unit(o.v));
            c.fade = fade * unit(rise.v) * (1.0 - gone);
            if c.fade > 0.01 {
                c.text(text, self.font, x, middle + (1.0 - rise.v) * 9.0 - gone * 9.0, color);
            }
        }
        c.fade = fade;
    }
}

struct Roll {
    now: char,
    was: char,
    spring: Option<Spring>,
    delay: f32,
}

/// Numbers: only the digits that change roll, right to left.
pub struct Odo {
    text: String,
    cells: Vec<Roll>,
    dir: f32,
    shown: Spring,
    font: Font,
}

impl Odo {
    pub fn new(font: Font) -> Odo {
        Odo { text: String::new(), cells: Vec::new(), dir: 1.0, shown: Spring::new(1.0, 2000.0, 90.0), font }
    }
    pub fn text(&self) -> &str {
        &self.text
    }
    /// An empty text fades the number out; `dir` is which way the digits roll.
    pub fn set(&mut self, text: &str, dir: f32) {
        self.shown.t = if text.is_empty() { 0.0 } else { 1.0 };
        if text.is_empty() {
            // Gone at once: the words before it are changing, and it would be left floating.
            self.shown.snap(0.0);
        }
        if text.is_empty() || text == self.text {
            return;
        }
        let old: Vec<char> = self.text.chars().collect();
        let new: Vec<char> = text.chars().collect();
        let was = |i: usize| (i + old.len()).checked_sub(new.len()).and_then(|j| old.get(j).copied()).unwrap_or(' ');
        let mut order = 0;
        let mut cells: Vec<Roll> = (0..new.len())
            .rev()
            .map(|i| {
                let was = if old.is_empty() { new[i] } else { was(i) };
                let changes = was != new[i];
                let roll = Roll { now: new[i], was, spring: changes.then(|| Spring::new(0.0, 460.0, 34.0)), delay: order as f32 * 0.035 };
                order += u32::from(changes);
                roll
            })
            .collect();
        cells.reverse();
        self.cells = cells;
        self.dir = dir;
        self.text = text.to_string();
    }
    pub fn step(&mut self) {
        self.shown.step();
        for cell in &mut self.cells {
            cell.delay -= STEP;
            if let Some(spring) = &mut cell.spring {
                if cell.delay <= 0.0 {
                    spring.t = 1.0;
                }
                spring.step();
                if spring.t == 1.0 && spring.settled() {
                    cell.spring = None;
                }
            }
        }
        if !self.cells.is_empty() && self.cells.iter().all(|c| c.spring.is_none()) {
            self.cells.clear();
        }
    }
    pub fn moving(&self) -> bool {
        !self.cells.is_empty() || !self.shown.settled()
    }
    pub fn draw(&self, c: &mut Canvas, x: f32, middle: f32, color: Rgba) {
        let fade = c.fade;
        c.fade = fade * unit(self.shown.v);
        if c.fade > 0.01 {
            if self.cells.is_empty() {
                c.text(&self.text, self.font, x, middle, color);
            } else {
                let mut at = x;
                let outer = c.fade;
                for cell in &self.cells {
                    let width = c.measure(&cell.now.to_string(), self.font);
                    let p = cell.spring.map_or(1.0, |s| s.v);
                    c.clip(at - 1.0, middle - 10.0, width + 2.0, 20.0);
                    c.fade = outer * unit(p);
                    c.text(&cell.now.to_string(), self.font, at, middle + self.dir * (1.0 - p) * 20.0, color);
                    if cell.spring.is_some() {
                        c.fade = outer * unit(1.0 - p);
                        c.text(&cell.was.to_string(), self.font, at, middle - self.dir * p * 20.0, color);
                    }
                    c.unclip();
                    at += width;
                }
            }
        }
        c.fade = fade;
    }
}

/// The viewfinder: four corners around a dot that shows what the app is doing.
pub struct Finder {
    half: Spring,
    arm: Spring,
    dr: Spring,
    lamp: Spring,
    warm: Spring,
    dim: Spring,
    pause: Spring,
    check: Spring,
    fx: Spring,
    /// The light that runs round the corners while the camera scans during the warning.
    chase: Spring,
    ring: Spring,
    pub punch: Spring,
    camera_age: f32,
    camera: bool,
    remaining: f32,
    count: u32,
}

impl Finder {
    pub fn new() -> Finder {
        Finder {
            half: Spring::new(6.0, 320.0, 21.0),
            arm: Spring::new(3.1, 320.0, 26.0),
            dr: Spring::new(1.8, 380.0, 21.0),
            lamp: Spring::new(0.0, 220.0, 30.0),
            warm: Spring::new(0.0, 220.0, 30.0),
            dim: Spring::new(1.0, 200.0, 28.0),
            pause: Spring::new(0.0, 240.0, 23.0),
            check: Spring::new(0.0, 200.0, 26.0),
            fx: Spring::new(0.0, 120.0, 22.0),
            chase: Spring::new(0.0, 120.0, 22.0),
            ring: Spring::new(0.0, 200.0, 26.0),
            punch: Spring::new(0.0, 520.0, 19.0),
            camera_age: 0.0,
            camera: false,
            remaining: 0.0,
            count: 0,
        }
    }

    pub fn lamp(&self) -> f32 {
        unit(self.lamp.v)
    }
    pub fn warm(&self) -> f32 {
        unit(self.warm.v)
    }
    /// How far the pause bars have folded, 0 to 1.
    pub fn paused(&self) -> f32 {
        unit(self.pause.v)
    }
    /// Seconds since the camera came on.
    pub fn camera_age(&self) -> f32 {
        self.camera_age
    }

    pub fn think(&mut self, state: &State, now: u64) {
        let camera = state.camera != 0;
        if camera && !self.camera {
            self.camera_age = 0.0;
        }
        self.camera = camera;
        let (mut half, mut dr) = (6.0, 1.8);
        match state.mode {
            FOUND => (half, dr) = (4.3, 0.0),
            NOBODY => (half, dr) = (6.9, 0.9),
            WARNING => (half, dr) = (7.3, 0.0),
            PAUSED => half = 6.6,
            _ => {}
        }
        if camera && state.mode != WARNING {
            (half, dr) = (6.2, 0.9);
        }
        let on = |b: bool| if b { 1.0 } else { 0.0 };
        self.half.t = half;
        self.dr.t = dr;
        self.arm.t = if state.mode == FOUND { 2.6 } else { 3.1 };
        self.lamp.t = on(camera);
        self.warm.t = on(state.mode == WARNING);
        self.ring.t = on(state.mode == WARNING);
        self.pause.t = on(state.mode == PAUSED);
        self.check.t = on(state.mode == FOUND);
        self.dim.t = match state.mode {
            PAUSED => 0.5,
            NOBODY | UNAVAILABLE => 0.6,
            _ => 1.0,
        };
        // A sweeping line would cross the countdown ring, so the warning lights the corners instead.
        self.fx.t = on(camera && state.mode != WARNING);
        self.chase.t = on(camera && state.mode == WARNING);
        if state.mode == WARNING {
            let left = state.until.saturating_sub(now) as f32;
            self.remaining = unit(left / state.until.saturating_sub(state.since).max(1) as f32);
            self.count = (left / 1000.0).ceil().max(1.0) as u32;
        }
    }

    pub fn step(&mut self) {
        self.camera_age += STEP;
        for s in [
            &mut self.half, &mut self.arm, &mut self.dr, &mut self.lamp, &mut self.warm, &mut self.dim,
            &mut self.pause, &mut self.check, &mut self.fx, &mut self.chase, &mut self.ring, &mut self.punch,
        ] {
            s.step();
        }
    }

    pub fn moving(&self) -> bool {
        self.camera
            || self.ring.v > 0.01
            || [self.half, self.arm, self.dr, self.lamp, self.warm, self.dim, self.pause, self.check, self.fx, self.chase, self.ring, self.punch]
                .iter()
                .any(|s| !s.settled())
    }

    /// Without animation: jump straight to where everything is heading.
    pub fn finish(&mut self) {
        for s in [
            &mut self.half, &mut self.arm, &mut self.dr, &mut self.lamp, &mut self.warm, &mut self.dim,
            &mut self.pause, &mut self.check, &mut self.fx, &mut self.chase, &mut self.ring,
        ] {
            s.snap(s.t);
        }
        self.punch.snap(0.0);
        self.camera_age = 0.675;
    }

    /// Draws into a square of side `size` whose top left is (x, y).
    pub fn draw(&self, c: &mut Canvas, p: &Palette, x: f32, y: f32, size: f32) {
        // The design lives in a 16 unit square.
        let k = size / 16.0;
        let (cx, cy) = (x + 8.0 * k, y + 8.0 * k);
        let (lamp, warm, ring) = (unit(self.lamp.v), unit(self.warm.v), unit(self.ring.v));
        // The beam gives way to the countdown ring and to the tick.
        let fx = unit(self.fx.v) * (1.0 - ring) * (1.0 - unit(self.check.v));
        let pause = self.pause.v.clamp(0.0, 1.08);
        let chase = unit(self.chase.v);
        let dim = self.dim.v;
        let h = (self.half.v + self.punch.v) * k;
        let tint = p.text.mix(p.amber, warm);
        let (at, speed, down) = sweep(self.camera_age);
        let beam = cy + (-4.4 + 8.8 * at) * k;

        if fx > 0.01 {
            let tail = 3.4 * speed * k;
            let from = if down { beam - tail } else { beam + tail };
            c.glow(cx - 4.8 * k, 9.6 * k, from, beam, p.lamp.alpha(0.45 * fx));
            c.stroke(&[Seg::Move(cx - 4.8 * k, beam), Seg::Line(cx + 4.8 * k, beam)], 0.45 * k, p.lamp.alpha(fx));
        }

        let (arm, r) = (self.arm.v * k, 1.6 * k);
        for n in 0..4 {
            let sx = if n == 0 || n == 3 { -1.0 } else { 1.0 };
            let sy = if n < 2 { -1.0 } else { 1.0 };
            let (px, py) = (cx + sx * h, cy + sy * h);
            // The beam lights up the corners as it passes them.
            let near = unit(1.0 - (beam - (cy + sy * h)).abs() / (5.0 * k));
            let glow = lerp(1.0, 0.35 + 0.65 * near, fx);
            // How close the running light is to this corner; the corners are numbered clockwise.
            let lap = (self.camera_age * 1.1 - n as f32 * 0.25).rem_euclid(1.0);
            let close = unit(1.0 - lap.min(1.0 - lap) * 3.2);
            let spot = close * close * (3.0 - 2.0 * close);
            c.stroke(
                &[
                    Seg::Move(px, py - sy * arm),
                    Seg::Line(px, py - sy * r),
                    Seg::Quad(px, py, px - sx * r, py),
                    Seg::Line(px - sx * arm, py),
                ],
                0.8 * k,
                tint.mix(p.lamp, chase * spot).alpha(dim * glow * lerp(1.0, 0.65 + 0.35 * spot, chase)),
            );
        }

        // The dot, which splits into two bars when paused.
        let dr = self.dr.v.max(0.0);
        if dr >= 0.05 || pause >= 0.05 {
            let w = lerp(2.0 * dr, 1.3, pause) * k;
            let tall = lerp(2.0 * dr, 5.0, pause) * k;
            let round = lerp(dr, 0.65, unit(pause)).max(0.0) * k;
            let fill = tint.mix(p.lamp, lamp).alpha(dim);
            for side in [-1.0, 1.0] {
                let mx = cx + side * pause * 1.45 * k;
                c.fill(mx - w / 2.0, cy - tall / 2.0, w, tall, round.min(w / 2.0), fill);
                if pause < 0.01 {
                    break;
                }
            }
        }

        // A tick that draws itself when a face is found.
        let drawn = 9.0 * unit(self.check.v);
        if drawn > 0.3 {
            let pt = |ux: f32, uy: f32| (x + ux * k, y + uy * k);
            let (a, b, d) = (pt(5.2, 8.3), pt(7.2, 10.2), pt(10.9, 6.1));
            let first = unit(drawn / 2.76);
            let second = unit((drawn - 2.76) / 5.52);
            let mut path = vec![Seg::Move(a.0, a.1), Seg::Line(lerp(a.0, b.0, first), lerp(a.1, b.1, first))];
            if second > 0.0 {
                path.push(Seg::Line(lerp(b.0, d.0, second), lerp(b.1, d.1, second)));
            }
            c.stroke(&path, k, p.text);
        }

        // The warning countdown.
        if ring > 0.01 {
            let radius = 4.4 * lerp(0.6, 1.0, ring) * k;
            c.circle(cx, cy, radius, 0.5 * k, p.line.alpha(ring));
            let turn = self.remaining.min(0.999) * std::f32::consts::TAU;
            if turn > 0.02 {
                let end = (cx + radius * turn.sin(), cy - radius * turn.cos());
                c.stroke(
                    &[Seg::Move(cx, cy - radius), Seg::Arc(radius, end.0, end.1, true, turn > std::f32::consts::PI)],
                    0.6 * k,
                    p.amber.mix(p.lamp, unit(1.0 - (self.remaining * 10.0 - 3.0))).alpha(ring),
                );
            }
            let number = self.count.to_string();
            let fade = c.fade;
            c.fade = fade * ring;
            let w = c.measure(&number, Font::Count);
            c.text(&number, Font::Count, cx - w / 2.0, cy, p.text);
            c.fade = fade;
        }
    }
}
