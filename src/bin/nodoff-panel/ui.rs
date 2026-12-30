// Copyright (C) 2026 Dan1el0sky
// SPDX-License-Identifier: GPL-3.0-only

//! The controls of the settings and setup windows: drawn each frame, hit-tested against what was
//! last drawn, with the same springs and rolling words as the panel.

use std::collections::HashMap;

use crate::canvas::{Canvas, Font, Palette, Seg};
use crate::motion::{Spring, Swap};

struct Feel {
    hover: Spring,
    press: Spring,
}

#[derive(Default)]
pub struct Ui {
    feel: HashMap<u32, Feel>,
    areas: Vec<(u32, [f32; 4])>,
    values: HashMap<u32, Swap>,
    knobs: HashMap<u32, Spring>,
    hovered: Option<u32>,
    pressed: Option<u32>,
}

impl Ui {
    /// Forgets where the controls were: call before drawing.
    pub fn begin(&mut self) {
        self.areas.clear();
    }

    /// Makes a rectangle clickable and returns how hovered (0 to 1) and how big (1 at rest) it is.
    pub fn area(&mut self, id: u32, rect: [f32; 4]) -> (f32, f32) {
        self.areas.push((id, rect));
        let feel = self.feel.entry(id).or_insert_with(|| Feel {
            hover: Spring::new(0.0, 600.0, 46.0),
            press: Spring::new(1.0, 700.0, 30.0),
        });
        (feel.hover.v.clamp(0.0, 1.0), feel.press.v)
    }

    /// Makes controls already drawn unclickable.
    pub fn forget(&mut self, ids: std::ops::Range<u32>) {
        self.areas.retain(|a| !ids.contains(&a.0));
    }

    fn at(&self, x: f32, y: f32) -> Option<u32> {
        self.areas.iter().find(|(_, [bx, by, w, h])| x >= *bx && x < bx + w && y >= *by && y < by + h).map(|a| a.0)
    }

    pub fn hover(&mut self, at: Option<(f32, f32)>) {
        let over = at.and_then(|(x, y)| self.at(x, y));
        if over != self.hovered {
            if let Some(feel) = self.hovered.and_then(|id| self.feel.get_mut(&id)) {
                (feel.hover.t, feel.press.t) = (0.0, 1.0);
            }
            if let Some(feel) = over.and_then(|id| self.feel.get_mut(&id)) {
                feel.hover.t = 1.0;
            }
            self.hovered = over;
        }
    }

    /// True if the mouse went down on a control; otherwise the window may be dragged.
    pub fn press(&mut self, x: f32, y: f32) -> bool {
        self.pressed = self.at(x, y);
        if let Some(feel) = self.pressed.and_then(|id| self.feel.get_mut(&id)) {
            feel.press.t = 0.93;
        }
        self.pressed.is_some()
    }

    /// The control that was clicked, if the button came up where it went down.
    pub fn release(&mut self, x: f32, y: f32) -> Option<u32> {
        let pressed = self.pressed.take()?;
        if let Some(feel) = self.feel.get_mut(&pressed) {
            feel.press.t = 1.0;
            // A click too quick to be seen still gets its little bounce.
            if feel.press.v > 0.97 {
                feel.press.u -= 1.5;
            }
        }
        (self.at(x, y) == Some(pressed)).then_some(pressed)
    }

    pub fn step(&mut self) {
        for feel in self.feel.values_mut() {
            feel.hover.step();
            feel.press.step();
        }
        self.values.values_mut().for_each(Swap::step);
        self.knobs.values_mut().for_each(Spring::step);
    }

    pub fn moving(&self) -> bool {
        self.feel.values().any(|f| !f.hover.settled() || !f.press.settled())
            || self.values.values().any(Swap::moving)
            || self.knobs.values().any(|k| !k.settled())
    }

    /// A round button with a cross.
    pub fn close(&mut self, c: &mut Canvas, p: &Palette, id: u32, x: f32, y: f32) {
        let (hover, size) = self.area(id, [x - 14.0, y - 14.0, 28.0, 28.0]);
        c.zoom(size, x, y);
        c.fill(x - 14.0, y - 14.0, 28.0, 28.0, 14.0, p.raise.alpha(hover));
        let color = p.mute.mix(p.text, hover);
        c.stroke(&[Seg::Move(x - 4.0, y - 4.0), Seg::Line(x + 4.0, y + 4.0)], 1.5, color);
        c.stroke(&[Seg::Move(x + 4.0, y - 4.0), Seg::Line(x - 4.0, y + 4.0)], 1.5, color);
        c.zoom(1.0, 0.0, 0.0);
    }

    /// The main button of a screen: filled with the text colour.
    pub fn primary(&mut self, c: &mut Canvas, p: &Palette, id: u32, [x, y, w, h]: [f32; 4], label: &str) {
        let (hover, size) = self.area(id, [x, y, w, h]);
        c.zoom(size, x + w / 2.0, y + h / 2.0);
        c.fill(x, y, w, h, h / 2.0, p.text.mix(p.sub, hover * 0.6));
        let left = x + (w - c.measure(label, Font::SmallBold)) / 2.0;
        c.text(label, Font::SmallBold, left, y + h / 2.0, p.panel);
        c.zoom(1.0, 0.0, 0.0);
    }

    /// An ordinary button: always filled, a shade stronger under the mouse.
    pub fn button(&mut self, c: &mut Canvas, p: &Palette, id: u32, [x, y, w, h]: [f32; 4], label: &str) {
        let (hover, size) = self.area(id, [x, y, w, h]);
        c.zoom(size, x + w / 2.0, y + h / 2.0);
        c.fill(x, y, w, h, 8.0, p.raise.mix(p.mute, hover * 0.2));
        let left = x + (w - c.measure(label, Font::Body)) / 2.0;
        c.text(label, Font::Body, left, y + h / 2.0, p.text);
        c.zoom(1.0, 0.0, 0.0);
    }

    /// A button that only shows itself under the mouse.
    pub fn quiet(&mut self, c: &mut Canvas, p: &Palette, id: u32, [x, y, w, h]: [f32; 4], label: &str) {
        let (hover, size) = self.area(id, [x, y, w, h]);
        c.zoom(size, x + w / 2.0, y + h / 2.0);
        c.fill(x, y, w, h, 8.0, p.raise.alpha(hover));
        let left = x + (w - c.measure(label, Font::Body)) / 2.0;
        c.text(label, Font::Body, left, y + h / 2.0, p.sub.mix(p.text, hover));
        c.zoom(1.0, 0.0, 0.0);
    }

    /// A value between two arrows, centred between `from` and `to`. The left arrow is `id`, the
    /// right one `id + 1`. An arrow with nowhere to go fades.
    #[allow(clippy::too_many_arguments)]
    pub fn arrows(&mut self, c: &mut Canvas, p: &Palette, id: u32, value: &str, from: f32, to: f32, middle: f32, ends: (bool, bool)) {
        for (offset, x, way, end) in [(0, from + 14.0, -1.0f32, ends.0), (1, to - 14.0, 1.0, ends.1)] {
            let (hover, size) = self.area(id + offset, [x - 14.0, middle - 14.0, 28.0, 28.0]);
            c.zoom(size, x, middle);
            c.fill(x - 14.0, middle - 14.0, 28.0, 28.0, 14.0, p.line.alpha(hover));
            let color = p.mute.mix(p.text, hover).alpha(if end { 0.35 } else { 1.0 });
            let chevron = [Seg::Move(x - 1.75 * way, middle - 3.5), Seg::Line(x + 1.75 * way, middle), Seg::Line(x - 1.75 * way, middle + 3.5)];
            c.stroke(&chevron, 1.5, color);
            c.zoom(1.0, 0.0, 0.0);
        }
        let shown = fit(c, value, to - from - 60.0);
        let swap = self.values.entry(id).or_insert_with(|| Swap::new(Font::Body));
        swap.set(&shown);
        let left = (from + to) / 2.0 - c.measure(swap.current(), Font::Body) / 2.0;
        swap.draw(c, left, middle, p.text);
    }

    /// An on/off switch, 40 by 22, whose knob stretches while it travels.
    pub fn toggle(&mut self, c: &mut Canvas, p: &Palette, id: u32, x: f32, middle: f32, on: bool) {
        let (_, size) = self.area(id, [x - 4.0, middle - 15.0, 48.0, 30.0]);
        let target = if on { 1.0 } else { 0.0 };
        let knob = self.knobs.entry(id).or_insert_with(|| Spring::new(target, 420.0, 30.0));
        knob.t = target;
        let (k, stretch) = (knob.v, (knob.u.abs() * 0.9).min(7.0));
        c.zoom(size, x + 20.0, middle);
        c.fill(x, middle - 11.0, 40.0, 22.0, 11.0, p.raise.mix(p.text, k));
        let left = x + 4.0 + k.clamp(-0.04, 1.04) * (18.0 - stretch);
        c.fill(left, middle - 7.0, 14.0 + stretch, 14.0, 7.0, p.mute.mix(p.panel, k));
        c.zoom(1.0, 0.0, 0.0);
    }
}

/// `text`, cut short with an ellipsis if it is wider than `width`.
pub fn fit(c: &Canvas, text: &str, width: f32) -> String {
    if c.measure(text, Font::Body) <= width {
        return text.to_string();
    }
    let mut cut: String = text.to_string();
    while cut.pop().is_some() && c.measure(&format!("{}…", cut.trim_end()), Font::Body) > width {}
    format!("{}…", cut.trim_end())
}
