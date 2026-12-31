// Copyright (C) 2026 Dan1el0sky
// SPDX-License-Identifier: GPL-3.0-only

//! The controls of the settings and setup windows: drawn each frame, hit-tested against what was
//! last drawn, with the same springs and rolling words as the panel.

use std::collections::HashMap;

use windows::Win32::UI::Input::KeyboardAndMouse::{VIRTUAL_KEY, VK_DOWN, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SPACE, VK_TAB, VK_UP};

use crate::canvas::{Canvas, Font, Palette, Seg};
use crate::motion::{Spring, Swap};

struct Feel {
    hover: Spring,
    press: Spring,
}

/// A place the keyboard can be, in the order Tab goes through them.
struct Stop {
    id: u32,
    rect: [f32; 4],
    /// A value between two buttons, which Left and Right change.
    stepper: bool,
    /// What a screen reader is told.
    label: String,
}

#[derive(Default)]
pub struct Ui {
    stops: Vec<Stop>,
    /// The stop the keyboard is on. None until it is used, and after a click.
    focus: Option<u32>,
    /// What the screen reader was last told.
    told: String,
    feel: HashMap<u32, Feel>,
    areas: Vec<(u32, [f32; 4])>,
    /// Where the mouse wheel changes a value, with the id of its left button.
    wheels: Vec<(u32, [f32; 4])>,
    values: HashMap<u32, Swap>,
    knobs: HashMap<u32, Spring>,
    hovered: Option<u32>,
    pressed: Option<u32>,
}

fn inside(x: f32, y: f32, [left, top, width, height]: [f32; 4]) -> bool {
    x >= left && x < left + width && y >= top && y < top + height
}

impl Ui {
    /// Forgets where the controls were: call before drawing.
    pub fn begin(&mut self) {
        self.stops.clear();
        self.areas.clear();
        self.wheels.clear();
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

    fn at(&self, x: f32, y: f32) -> Option<u32> {
        self.areas.iter().find(|(_, rect)| inside(x, y, *rect)).map(|a| a.0)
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

    /// Lets the keyboard reach something drawn with `area`.
    pub fn stop(&mut self, id: u32, rect: [f32; 4], label: String) {
        self.stops.push(Stop { id, rect, stepper: false, label });
    }

    /// A key pressed: moves the keyboard's place, or returns the control it asks for.
    pub fn key(&mut self, key: u16, shift: bool) -> Option<u32> {
        let at = self.stops.iter().position(|s| Some(s.id) == self.focus);
        let count = self.stops.len();
        let way = match VIRTUAL_KEY(key) {
            VK_TAB if shift => -1,
            VK_TAB | VK_DOWN => 1,
            VK_UP => -1,
            side @ (VK_LEFT | VK_RIGHT) => match at.map(|i| &self.stops[i]) {
                Some(stop) if stop.stepper => return Some(stop.id + u32::from(side == VK_RIGHT)),
                _ if side == VK_RIGHT => 1,
                _ => -1,
            },
            VK_RETURN | VK_SPACE => {
                let id = at.filter(|&i| !self.stops[i].stepper).map(|i| self.stops[i].id)?;
                self.bounce(id);
                return Some(id);
            }
            _ => return None,
        };
        if count > 0 {
            let next = match at {
                Some(at) => (at as i32 + way).rem_euclid(count as i32) as usize,
                None if way > 0 => 0,
                None => count - 1,
            };
            self.focus = Some(self.stops[next].id);
        }
        None
    }

    pub fn focused(&self) -> bool {
        self.stops.iter().any(|s| Some(s.id) == self.focus)
    }

    /// The outline round the keyboard's place: drawn after everything else.
    pub fn ring(&self, c: &mut Canvas, p: &Palette) {
        if let Some(stop) = self.stops.iter().find(|s| Some(s.id) == self.focus) {
            let [x, y, w, h] = stop.rect;
            c.outline(x - 1.0, y - 1.0, w + 2.0, h + 2.0, 8.0, 2.0, p.text);
        }
    }

    /// What a screen reader should be told: the control the keyboard is on, when that or its value
    /// changes.
    pub fn news(&mut self) -> Option<String> {
        let now = self.stops.iter().find(|s| Some(s.id) == self.focus).map_or("", |s| &s.label);
        if now == self.told {
            return None;
        }
        self.told = now.to_string();
        (!self.told.is_empty()).then(|| self.told.clone())
    }

    /// True if the mouse went down on a control; otherwise the window may be dragged.
    pub fn press(&mut self, x: f32, y: f32) -> bool {
        self.focus = None;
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
        }
        self.bounce(pressed);
        (self.at(x, y) == Some(pressed)).then_some(pressed)
    }

    /// A click too quick to be seen, or one made without the mouse, still gets its little bounce.
    pub fn bounce(&mut self, id: u32) {
        if let Some(feel) = self.feel.get_mut(&id) {
            if feel.press.v > 0.97 {
                feel.press.u -= 1.5;
            }
        }
    }

    /// Which button one notch of the wheel amounts to: up is more.
    pub fn wheel(&mut self, x: f32, y: f32, up: bool) -> Option<u32> {
        let (id, _) = self.wheels.iter().find(|(_, rect)| inside(x, y, *rect))?;
        Some(id + u32::from(up))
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
        self.stop(id, [x - 14.0, y - 14.0, 28.0, 28.0], "Close, button".into());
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
        self.stop(id, [x, y, w, h], format!("{label}, button"));
        c.zoom(size, x + w / 2.0, y + h / 2.0);
        c.fill(x, y, w, h, h / 2.0, p.text.mix(p.sub, hover * 0.6));
        let left = x + (w - c.measure(label, Font::SmallBold)) / 2.0;
        c.text(label, Font::SmallBold, left, y + h / 2.0, p.panel);
        c.zoom(1.0, 0.0, 0.0);
    }

    /// An ordinary button: always filled, a shade stronger under the mouse.
    pub fn button(&mut self, c: &mut Canvas, p: &Palette, id: u32, [x, y, w, h]: [f32; 4], label: &str) {
        let (hover, size) = self.area(id, [x, y, w, h]);
        self.stop(id, [x, y, w, h], format!("{label}, button"));
        // A wide button moves much further at its ends for the same shrinking, so it shrinks less.
        let size = if w > 200.0 { 1.0 - (1.0 - size) * 0.3 } else { size };
        c.zoom(size, x + w / 2.0, y + h / 2.0);
        c.fill(x, y, w, h, 8.0, p.raise.mix(p.mute, hover * 0.2));
        if p.contrast {
            c.outline(x, y, w, h, 8.0, 1.0, p.text);
        }
        let left = x + (w - c.measure(label, Font::Body)) / 2.0;
        c.text(label, Font::Body, left, y + h / 2.0, p.text);
        c.zoom(1.0, 0.0, 0.0);
    }

    /// A button that only shows itself under the mouse.
    pub fn quiet(&mut self, c: &mut Canvas, p: &Palette, id: u32, [x, y, w, h]: [f32; 4], label: &str) {
        let (hover, size) = self.area(id, [x, y, w, h]);
        self.stop(id, [x, y, w, h], format!("{label}, button"));
        c.zoom(size, x + w / 2.0, y + h / 2.0);
        c.fill(x, y, w, h, 8.0, p.raise.alpha(hover));
        let left = x + (w - c.measure(label, Font::Body)) / 2.0;
        c.text(label, Font::Body, left, y + h / 2.0, p.sub.mix(p.text, hover));
        c.zoom(1.0, 0.0, 0.0);
    }

    /// A value between two buttons, centred between `from` and `to`: − and + for a number, arrows
    /// for a word. The left button is `id`, the right one `id + 1`, and one with nowhere to go
    /// fades. The wheel over the value does the same. A dead one shows its value alone.
    pub fn stepper(&mut self, c: &mut Canvas, p: &Palette, step: Stepper) {
        let Stepper { id, name, value, from, to, middle, ends, number, live } = step;
        if live {
            let rect = [from, middle - 16.0, to - from, 32.0];
            self.stops.push(Stop { id, rect, stepper: true, label: format!("{name}, {value}") });
            self.wheels.push((id, [from, middle - 18.0, to - from, 36.0]));
            for (offset, x, way, end) in [(0, from + 14.0, -1.0f32, ends.0), (1, to - 14.0, 1.0, ends.1)] {
                let (hover, size) = self.area(id + offset, [x - 14.0, middle - 14.0, 28.0, 28.0]);
                c.zoom(size, x, middle);
                c.fill(x - 14.0, middle - 14.0, 28.0, 28.0, 14.0, p.line.alpha(hover));
                let color = p.mute.mix(p.text, hover).alpha(if end { 0.35 } else { 1.0 });
                step_mark(c, x, middle, way, number, color);
                c.zoom(1.0, 0.0, 0.0);
            }
        }
        let shown = fit(c, value, to - from - 60.0);
        let swap = self.values.entry(id).or_insert_with(|| Swap::new(Font::Body));
        swap.set(&shown);
        let left = (from + to) / 2.0 - c.measure(swap.current(), Font::Body) / 2.0;
        swap.draw(c, left, middle, p.text);
    }

    /// A label with an on/off switch at the far end, whose knob stretches while it travels. The
    /// whole row is the control.
    pub fn toggle(&mut self, c: &mut Canvas, p: &Palette, id: u32, [left, top, width, height]: [f32; 4], label: &str, on: bool) {
        let (hover, size) = self.area(id, [left, top, width, height]);
        self.stop(id, [left, top + 2.0, width, height - 4.0], format!("{label}, switch, {}", if on { "on" } else { "off" }));
        c.fill(left, top + 2.0, width, height - 4.0, 8.0, p.raise.alpha(0.65 * hover));
        let middle = top + height / 2.0;
        c.text(label, Font::Body, left + 8.0, middle, p.sub);
        let x = left + width - 48.0;
        let target = if on { 1.0 } else { 0.0 };
        let knob = self.knobs.entry(id).or_insert_with(|| Spring::new(target, 420.0, 30.0));
        knob.t = target;
        let (k, stretch) = (knob.v, (knob.u.abs() * 0.9).min(7.0));
        c.zoom(size, x + 20.0, middle);
        c.fill(x, middle - 11.0, 40.0, 22.0, 11.0, p.raise.mix(p.text, k));
        c.outline(x + 0.5, middle - 10.5, 39.0, 21.0, 10.5, 1.0, p.line.alpha(1.0 - k));
        let knob_left = x + 4.0 + k.clamp(-0.04, 1.04) * (18.0 - stretch);
        c.fill(knob_left, middle - 7.0, 14.0 + stretch, 14.0, 7.0, p.mute.mix(p.panel, k));
        c.zoom(1.0, 0.0, 0.0);
    }
}

pub struct Stepper<'a> {
    pub id: u32,
    /// What the value is of, for a screen reader.
    pub name: &'a str,
    pub value: &'a str,
    pub from: f32,
    pub to: f32,
    pub middle: f32,
    /// Whether it is at the first or the last choice.
    pub ends: (bool, bool),
    pub number: bool,
    pub live: bool,
}

/// What a stepper's button shows: − or + for a number, an arrow for a word.
pub fn step_mark(c: &mut Canvas, x: f32, y: f32, way: f32, number: bool, color: crate::canvas::Rgba) {
    if number {
        c.stroke(&[Seg::Move(x - 3.5, y), Seg::Line(x + 3.5, y)], 1.5, color);
        if way > 0.0 {
            c.stroke(&[Seg::Move(x, y - 3.5), Seg::Line(x, y + 3.5)], 1.5, color);
        }
    } else {
        c.stroke(&[Seg::Move(x - 1.75 * way, y - 3.5), Seg::Line(x + 1.75 * way, y), Seg::Line(x - 1.75 * way, y + 3.5)], 1.5, color);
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
