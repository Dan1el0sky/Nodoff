// Copyright (C) 2026 Dan1el0sky
// SPDX-License-Identifier: GPL-3.0-only

//! The island at the top of the screen, under the camera. It melts out of the screen border:
//! small while the camera looks and when it finds you, grown into the warning when nobody is there.

use crate::canvas::{Canvas, Font, Palette, Rgba, Seg, DARK};
use crate::motion::{lerp, Finder, Odo, Spring, Swap, STEP};
use crate::panel::remaining;
use crate::shared::*;

/// The window: wide and tall enough for the warning and its overshoot.
pub const WIDTH: f32 = 480.0;
pub const HEIGHT: f32 = 130.0;
const CX: f32 = WIDTH / 2.0;

const SMALL: (f32, f32) = (236.0, 54.0);
const BIG: (f32, f32) = (384.0, 88.0);

/// Black like the screen border it pours out of, in either theme.
const INK: Palette = Palette {
    panel: Rgba(0.0, 0.0, 0.0, 1.0),
    line: Rgba(1.0, 1.0, 1.0, 0.14),
    text: Rgba(1.0, 1.0, 1.0, 1.0),
    ..DARK
};

fn unit(v: f32) -> f32 {
    v.clamp(0.0, 1.0)
}

/// The outline: round as a bead while narrow, with sides that pinch into a neck as it stretches,
/// and a belly that lags behind.
fn melt(w: f32, h: f32, belly: f32, pinch: f32) -> Vec<Seg> {
    let (l, r) = (CX - w / 2.0, CX + w / 2.0);
    let round = 30f32.min(h * 0.48).min(w / 2.0).max(0.0);
    let s = 26f32.min(h * 0.55).min(w * 0.45).max(0.0);
    let end = h - round;
    // Each side is shoulder, waist and wall in one stroke. The neck is only as deep as the drop is long.
    let m = (end * 0.45).max(0.0);
    let p = pinch.max(-(end - m) * 0.18).min((end - m) * 0.3);
    let (a, b) = (m + (end - m) * 0.55, end - (end - m) * 0.35);
    // The bottom stays level at both corners, so there is never a kink.
    let (from, to) = (r - round, l + round);
    let k = (from - to) * 0.3;
    let low = h + belly * unit((from - to - 60.0) / 200.0);
    let t = -2.0;
    vec![
        Seg::Move(l - s, t),
        Seg::Line(r + s, t),
        Seg::Cubic(r + s * 0.2, t, r - p, m * 0.3, r - p, m),
        Seg::Cubic(r - p, a, r, b, r, end),
        Seg::Cubic(r, h - round * 0.45, r - round * 0.45, h, r - round, h),
        Seg::Cubic(from - k, h, CX + k, low, CX, low),
        Seg::Cubic(CX - k, low, to + k, h, to, h),
        Seg::Cubic(l + round * 0.45, h, l, h - round * 0.45, l, end),
        Seg::Cubic(l, b, l + p, a, l + p, m),
        Seg::Cubic(l + p, m * 0.3, l - s * 0.2, t, l - s, t),
    ]
}

pub struct Island {
    height: Spring,
    width: Spring,
    /// 0 is the small shape, 1 the warning; the content moves between the two places.
    big: Spring,
    /// Viewfinder, title, second line, the hint and countdown line.
    parts: [Spring; 4],
    pub dim: Spring,
    finder: Finder,
    /// On a screen the camera is not on: it only says where to look.
    pub elsewhere: bool,
    /// Kept out of ordinary checks, popup and dimming both: it joins for the warning only.
    pub warning_only: bool,
    title: Swap,
    num: Odo,
    state: State,
    /// Seconds since it was last asked for, and since it was last dismissed.
    since_open: f32,
    since_close: f32,
    wanted: bool,
    left: f32,
    acc: f32,
    /// Animation time since the start.
    age: f32,
    born: std::time::Instant,
}

impl Island {
    pub fn new() -> Island {
        Island {
            height: Spring::new(0.0, 190.0, 17.0),
            width: Spring::new(56.0, 140.0, 18.0),
            big: Spring::new(0.0, 190.0, 22.0),
            parts: [Spring::new(0.0, 330.0, 22.0); 4],
            dim: Spring::new(0.0, 6.0, 5.0),
            finder: Finder::new(),
            elsewhere: false,
            warning_only: false,
            title: Swap::new(Font::Title),
            num: Odo::new(Font::Small),
            state: State::default(),
            since_open: 0.0,
            since_close: 0.0,
            wanted: false,
            left: 0.0,
            acc: 0.0,
            age: 0.0,
            born: std::time::Instant::now(),
        }
    }

    /// What the popup says, while it is meant to be up.
    #[cfg(feature = "harness")]
    pub fn showing(&self) -> Option<&str> {
        self.wanted.then(|| self.title.current())
    }

    pub fn dismiss(&mut self) {
        self.wanted = false;
        self.dim.t = 0.0;
        self.dim.tune(90.0, 19.0);
    }

    pub fn done(&self) -> bool {
        !self.wanted && self.height.v < 1.0 && self.dim.v < 0.01 && (self.since_close > 0.4 || self.age > 0.5)
    }

    pub fn advance(&mut self, dt: f32, state: State, now: u64) {
        self.state = state;
        let warning = state.mode == WARNING;
        let title = match state.mode {
            LOOKING | CLOSER => Some("Looking for you"),
            FOUND => Some("There you are"),
            NOBODY if state.hint == HINT_NONE => Some("Nobody seen"),
            UNAVAILABLE => Some("Camera unavailable"),
            NOBODY | WARNING => Some(match state.hint {
                HINT_CLOSER => "Come closer",
                HINT_MOVE_IN => "Move into view",
                _ => "Still nobody",
            }),
            _ => None,
        };
        let title = match state.mode {
            LOOKING | CLOSER | NOBODY | WARNING if self.elsewhere => Some("Look at the laptop"),
            _ => title,
        };
        // Whatever happens, it never stays up for long.
        match title.filter(|_| self.born.elapsed().as_secs() < 60) {
            Some(title) => {
                // With the popup kept for warnings, a check can still dim the screen.
                let joins = !self.warning_only;
                let popup = warning || (joins && state.show_checks());
                if popup && !self.wanted && self.height.v > 20.0 {
                    self.since_open = 1.0;
                }
                self.wanted = popup;
                self.title.set(title);
                self.finder.think(&state, now);
                if warning {
                    let left = remaining(&state, now);
                    let second = left.div_ceil(1000).max(1);
                    self.num.set(&format!("{second} s"), -1.0);
                    self.left = unit(left as f32 / state.until.saturating_sub(state.since).max(1) as f32);
                }
                let dim = state.dim();
                let target = match (warning, dim) {
                    (true, 1..) => 0.45,
                    (false, 2..) if joins && state.mode != UNAVAILABLE => 0.3,
                    _ => 0.0,
                };
                if target > self.dim.v {
                    // Slowly down, so it is noticed without startling.
                    self.dim.tune(if warning { 6.0 } else { 40.0 }, if warning { 5.0 } else { 13.0 });
                } else {
                    self.dim.tune(90.0, 19.0);
                }
                self.dim.t = target;
            }
            None => self.dismiss(),
        }

        self.acc += dt;
        while self.acc >= STEP {
            self.acc -= STEP;
            self.step(warning);
        }
    }

    fn step(&mut self, warning: bool) {
        self.age += STEP;
        let (target_w, target_h) = if warning { BIG } else { SMALL };
        if self.wanted {
            self.since_close = 0.0;
            self.since_open += STEP;
            self.height.tune(190.0, 17.0);
            self.width.tune(140.0, 18.0);
            self.height.t = target_h;
            // A bead first, then it spreads; the content follows piece by piece.
            self.width.t = if self.since_open > 0.14 { target_w } else { 56.0 };
            self.big.t = if warning { 1.0 } else { 0.0 };
            for (i, part) in self.parts.iter_mut().enumerate() {
                part.tune(if i == 0 { 330.0 } else { 300.0 }, if i == 0 { 22.0 } else { 28.0 });
                part.t = if self.since_open > 0.28 + i as f32 * 0.055 { 1.0 } else { 0.0 };
            }
        } else {
            self.since_open = 0.0;
            self.since_close += STEP;
            // Content first, then it gathers into a drop, then it is drawn back up.
            for part in &mut self.parts {
                part.tune(900.0, 60.0);
                part.t = 0.0;
            }
            if self.since_close > 0.04 {
                self.width.tune(520.0, 42.0);
                self.width.t = 56.0;
            }
            if self.since_close > 0.09 {
                self.height.tune(560.0, 43.0);
                self.height.t = 0.0;
            }
        }
        for s in [&mut self.height, &mut self.width, &mut self.big, &mut self.dim] {
            s.step();
        }
        self.parts.iter_mut().for_each(Spring::step);
        self.finder.step();
        self.title.step();
        self.num.step();
    }

    /// Whether the next frame would differ from the last one.
    pub fn changed(&self) -> bool {
        [self.height, self.width, self.big].iter().chain(&self.parts).any(|s| !s.settled())
            || (self.wanted && (self.finder.moving() || self.title.moving() || self.num.moving()))
            // The countdown line creeps along while the warning is up.
            || (self.wanted && self.state.mode == WARNING)
    }

    /// Without animation: jump straight to where everything is heading.
    pub fn finish(&mut self) {
        self.finder.finish();
    }

    pub fn draw(&self, c: &mut Canvas) {
        let h = self.height.v.max(0.0);
        let w = self.width.v.max(40.0);
        if h <= 0.6 {
            return;
        }
        // Spreading sideways flattens it a little, as a liquid would.
        let flat = h - (self.width.u * 0.008).clamp(-4.0, 7.0) * unit(h / 88.0);
        let narrow = 1.0 - unit((w - 70.0) / 170.0);
        let belly = (self.height.u * 0.035).clamp(-9.0, 15.0);
        let pinch = (self.height.u * 0.05).clamp(-5.0, 12.0) * narrow;
        c.solid(&melt(w, flat, belly, pinch), INK.panel);

        let room = unit((flat - 30.0) / 18.0) * unit((w - 150.0) / 60.0);
        if room <= 0.01 {
            return;
        }
        let b = unit(self.big.v);
        let mid = flat / 2.0;
        let [finder, title, second, rest] = self.parts.map(|s| (s.v, unit(s.v)));

        c.fade = room * finder.1;
        let size = lerp(30.0, 52.0, b) * (0.55 + 0.45 * finder.0);
        let centre = lerp(CX - 81.0, CX - 150.0, b);
        self.finder.draw(c, &INK, centre - size / 2.0, mid - 3.0 * b - size / 2.0, size);

        c.fade = room * title.1;
        let x = lerp(CX - 54.0, CX - 108.0, b);
        self.title.draw(c, x, mid - 10.0 * b - (1.0 - title.0) * 9.0, INK.text);

        if self.state.mode == WARNING && b > 0.01 {
            let y = mid + 12.0;
            let grown = unit(b * 2.0 - 1.0);
            c.fade = room * second.1 * grown;
            let dy = (1.0 - second.0) * -9.0;
            let counting = action_words(self.state.get(ACTION)).0;
            c.text(counting, Font::Small, x, y + dy, INK.sub);
            let after = x + c.measure(counting, Font::Small) + 4.0;
            self.num.draw(c, after, y + dy, INK.sub);

            c.fade = room * rest.1 * grown;
            let hint = "Press a key to stay";
            let width = c.measure(hint, Font::Small);
            c.text(hint, Font::Small, CX + 164.0 - width, y + (1.0 - rest.0) * -9.0, INK.sub);
            // What is left of the countdown, draining toward the camera.
            let span = (w / 2.0 - 34.0).max(0.0) * self.left;
            if span > 0.5 {
                let color = INK.amber.mix(INK.lamp, unit(1.0 - (self.left * 10.0 - 3.0)));
                c.stroke(&[Seg::Move(CX - span, flat - 9.0), Seg::Line(CX + span, flat - 9.0)], 2.0, color.alpha(0.85));
            }
        }
        c.fade = 1.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kept_out_of_checks_it_still_joins_the_warning() {
        let mut settings = DEFAULTS;
        settings[DIM] = 2;
        let at = |mode| State { mode, settings, until: 10_000, ..State::default() };
        let mut island = Island::new();
        island.warning_only = true;
        for (mode, wanted, dim) in [(LOOKING, false, 0.0), (WARNING, true, 0.45), (FOUND, false, 0.0)] {
            island.advance(0.01, at(mode), 0);
            assert_eq!((island.wanted, island.dim.t), (wanted, dim), "mode {mode}");
        }
        island.warning_only = false;
        island.advance(0.01, at(LOOKING), 0);
        assert_eq!((island.wanted, island.dim.t), (true, 0.3));
    }
}
