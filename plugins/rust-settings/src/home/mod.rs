//! rust-settings: the home grid of pages, the page icons (little cubes that break and glue back) and the animations.
//! Values move towards their targets once per painted frame; `paint` asks for the next one while something still moves.

mod cube;
mod render;

pub(super) use cube::clear_cache;
pub(super) use render::{fill_rounded_on, icon, icon_on, shatter, veil, with_canvas};

use super::*;
use std::{collections::HashMap, time::Instant};

const BREAK: f32 = 0.65; // seconds the cube of a tile takes to break apart as its page opens
const GLUE: f32 = 0.55; // and to come together again on the way back
const STAGGER: f32 = 0.035;

#[derive(Default)]
pub(super) struct Fx {
    frame: Option<Instant>,
    /// When the view on screen appeared (None until its first paint, so a slow start does not eat the animation).
    shown: Option<Instant>,
    /// The page whose cube is breaking (true: it opens) or being glued back (false: home again).
    morph: Option<(Instant, usize, bool)>,
    morph_start: bool,
    tiles: Vec<f32>,    // hover / focus, 0..1 (grown dynamically to match the number of pages)
    press: f32,         // the tile under a held button
    pub pressed: Option<usize>,
    row: (Option<usize>, f32),
    back: f32,
    pub back_hover: bool,
    switches: HashMap<usize, f32>,
    scroll: f32,
    jump: bool, // the next frame shows the scroll position at once, see `jump`
    wheel: f32, // the part of a wheel step smaller than a pixel
    moving: bool,
    dt: f32,
    still: bool, // Windows' "animation effects" are off
}

thread_local! { pub(super) static FX: RefCell<Fx> = RefCell::new(Fx::default()) }

pub(super) fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

/// Overshoots a little before settling.
pub(super) fn ease_back(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0) - 1.0;
    1.0 + 2.2 * t * t * t + 1.2 * t * t
}

/// `v` closer to `target`, by the same amount per second at any frame rate; snaps when close.
pub(super) fn approach(v: f32, target: f32, dt: f32, speed: f32) -> f32 {
    let step = (target - v) * (1.0 - (-speed * dt).exp());
    let n = v + step;
    // At large scroll offsets a subpixel step can round back to v and keep the timer running.
    if (target - n).abs() < 0.004 || (step != 0.0 && n == v) { target } else { n }
}

impl Fx {
    pub(super) fn begin(&mut self, refresh_hz: u32) {
        let now = Instant::now();
        self.dt = frame::step_dt(self.frame.map(|f| (now - f).as_secs_f32()), refresh_hz);
        self.frame = Some(now);
        self.moving = false;
        self.still = !winrust_common::motion::enabled();
        self.shown.get_or_insert(now);
        if std::mem::take(&mut self.morph_start) {
            if let Some(m) = self.morph.as_mut() {
                m.0 = now;
            }
        }
    }
    pub(super) fn idle(&mut self) {
        self.frame = None;
    }
    pub(super) fn moving(&self) -> bool {
        self.moving
    }
    fn step(&mut self, v: f32, target: f32, speed: f32) -> f32 {
        let n = if self.still { target } else { approach(v, target, self.dt, speed) };
        self.moving |= n != target;
        n
    }
    /// A new view appears; with `morph` the cube of a tile breaks apart or comes together.
    pub(super) fn enter(&mut self, morph: Option<(usize, bool)>) {
        self.shown = None;
        self.morph = morph.map(|(i, opening)| (Instant::now(), i, opening));
        self.morph_start = true;
        self.row = (None, 0.0);
        self.switches.clear();
        (self.scroll, self.back_hover, self.pressed) = (0.0, false, None);
    }
    /// How far the `k`-th thing of the view has come in, 0..1 (linear).
    pub(super) fn appear(&mut self, k: usize, length: f32) -> f32 {
        if self.still {
            return 1.0;
        }
        let delay = if self.morph.is_some_and(|m| m.2) { BREAK * 0.35 } else { 0.0 } + STAGGER * k.min(12) as f32;
        let t = self.shown.map_or(0.0, |s| (s.elapsed().as_secs_f32() - delay) / length);
        self.moving |= t < 1.0;
        t.clamp(0.0, 1.0)
    }
    pub(super) fn tile(&mut self, i: usize, over: bool) -> (f32, f32) {
        if self.tiles.len() <= i {
            self.tiles.resize(i + 1, 0.0);
        }
        self.tiles[i] = self.step(self.tiles[i], over as u8 as f32, 16.0);
        let held = self.pressed == Some(i);
        if held {
            self.press = self.step(self.press, 1.0, 30.0);
        }
        (self.tiles[i], if held { self.press } else { 0.0 })
    }
    pub(super) fn release(&mut self) {
        (self.pressed, self.press) = (None, 0.0);
    }
    pub(super) fn row_hover(&mut self, i: Option<usize>) -> f32 {
        if self.row.0 != i {
            self.row = (i, 0.0);
        }
        self.row.1 = self.step(self.row.1, i.is_some() as u8 as f32, 18.0);
        self.row.1
    }
    pub(super) fn back(&mut self) -> f32 {
        self.back = self.step(self.back, self.back_hover as u8 as f32, 16.0);
        self.back
    }
    /// Where the knob of the switch in row `i` is, 0 (off) .. 1 (on).
    pub(super) fn knob(&mut self, i: usize, on: bool) -> f32 {
        let target = on as u8 as f32;
        let v = *self.switches.get(&i).unwrap_or(&target);
        let v = self.step(v, target, 18.0);
        self.switches.insert(i, v);
        v
    }
    pub(super) fn scroll(&mut self, target: i32) -> i32 {
        if std::mem::take(&mut self.jump) {
            self.scroll = target as f32;
        }
        self.scroll = self.step(self.scroll, target as f32, 14.0);
        self.scroll.round() as i32
    }
    /// The rows follow a dragged scrollbar thumb at once instead of gliding after it.
    pub(super) fn jump(&mut self) {
        self.jump = true;
    }
    /// How far (logical px) a wheel step of `delta` scrolls; touchpads send many tiny ones, so fractions add up.
    pub(super) fn wheel(&mut self, delta: i16) -> i32 {
        self.wheel -= delta as f32 * 100.0 / 120.0;
        let by = self.wheel.trunc();
        self.wheel -= by;
        by as i32
    }
    /// Nothing but the scroll position can be changing on the page: it has finished coming in.
    pub(super) fn settled(&self) -> bool {
        self.morph.is_none() && self.shown.is_some_and(|s| s.elapsed().as_secs_f32() > 1.4)
    }
    /// The running break or glue: (page, 0..1, opening).
    pub(super) fn morph(&mut self) -> Option<(usize, f32, bool)> {
        let (t0, page, opening) = self.morph?;
        let t = if self.still { 1.0 } else if self.morph_start { 0.0 } else { t0.elapsed().as_secs_f32() / if opening { BREAK } else { GLUE } };
        if t >= 1.0 {
            self.morph = None;
            return None;
        }
        self.moving = true;
        Some((page, t, opening))
    }
}

/// How far the pieces are apart (0 whole .. 1 gone) at time `t` of the break: a crack first, then they fly.
pub(super) fn burst(t: f32) -> f32 {
    if t < 0.22 { 0.05 * t / 0.22 } else { 0.05 + 0.95 * ease_out((t - 0.22) / 0.78) }
}

/// The tiles of the home grid (device px, not scrolled): four, three or two in a line.
pub(super) fn tiles(n: usize, cw: i32, dpi: i32) -> Vec<RECT> {
    let p = |v: i32| v * dpi / 96;
    let cols = columns(cw, dpi) as i32;
    let w = ((cw - p(48)) / cols).min(p(232));
    let left = (cw - w * cols) / 2;
    (0..n as i32)
        .map(|i| {
            let (x, y) = (left + (i % cols) * w, p(98) + (i / cols) * p(136));
            RECT { left: x + p(7), top: y + p(7), right: x + w - p(7), bottom: y + p(129) }
        })
        .collect()
}

pub(super) fn columns(cw: i32, dpi: i32) -> usize {
    let w = cw * 96 / dpi.max(1);
    if w >= 800 { 4 } else if w >= 560 { 3 } else { 2 }
}

/// The most the home grid can be scrolled (logical px).
pub(super) fn home_max_scroll(n: usize, cw: i32, ch: i32, dpi: i32) -> i32 {
    let end = tiles(n, cw, dpi).last().map_or(0, |r| r.bottom * 96 / dpi.max(1));
    (end + 24 - ch * 96 / dpi.max(1)).max(0)
}

pub(super) fn tile_at(n: usize, cw: i32, dpi: i32, scroll: i32, x: i32, y: i32) -> Option<usize> {
    let y = y + scroll * dpi / 96;
    tiles(n, cw, dpi).iter().position(|r| x >= r.left && x < r.right && y >= r.top && y < r.bottom)
}

/// The back button of a page (device px).
pub(super) fn back_rect(cw: i32, dpi: i32) -> RECT {
    let p = |v: i32| v * dpi / 96;
    let l = col(cw, dpi).0;
    RECT { left: l, top: p(24), right: l + p(40), bottom: p(64) }
}


#[cfg(test)]
mod tests {
    use super::*;
    use super::cube::{cube_cache_px, press_bucket};

    #[test]
    fn first_frame_after_a_pause_uses_one_nominal_step() {
        let last = Instant::now() - std::time::Duration::from_millis(150);
        let mut fx = Fx { frame: Some(last), ..Fx::default() };
        fx.begin(60);
        assert_eq!(fx.dt, 1.0 / 60.0);
    }

    #[test]
    fn idle_forgets_the_last_frame_even_between_close_paints() {
        let mut fx = Fx::default();
        fx.begin(60);
        fx.idle();
        assert!(fx.frame.is_none());
        fx.begin(144);
        assert_eq!(fx.dt, 1.0 / 144.0);
    }

    #[test]
    fn painting_never_waits_for_the_compositor() {
        assert!(!include_str!("../draw/paint.rs").contains("DwmFlush"));
        assert!(!include_str!("../draw/mod.rs").contains("DwmFlush"));
    }

    #[test]
    fn home_tiles_are_hit_where_they_are_drawn() {
        for (cw, dpi, cols) in [(940, 96, 4), (700, 96, 3), (1410, 144, 4), (400, 96, 2)] {
            let t = tiles(11, cw, dpi);
            assert_eq!(columns(cw, dpi), cols);
            for (i, r) in t.iter().enumerate() {
                assert!(r.left >= 0 && r.right <= cw);
                assert_eq!(tile_at(11, cw, dpi, 0, (r.left + r.right) / 2, (r.top + r.bottom) / 2), Some(i));
                assert!(t[i + 1..].iter().all(|o| o.left >= r.right || o.top >= r.bottom || o.right <= r.left));
            }
        }
        assert_eq!(home_max_scroll(11, 940, 620, 96), 0);
        assert!(home_max_scroll(11, 400, 620, 96) > 0);
    }

    #[test]
    fn fx_tile_handles_more_than_eleven_pages_without_panicking() {
        let mut fx = Fx::default();
        fx.still = true;
        assert_eq!(fx.tile(11, true), (1.0, 0.0));
        assert_eq!(fx.tile(15, false), (0.0, 0.0));
        assert_eq!(fx.tiles.len(), 16);
    }

    #[test]
    fn values_reach_their_target() {
        let mut v = 0.0;
        for _ in 0..200 {
            v = approach(v, 1.0, 0.008, 16.0);
        }
        assert_eq!(v, 1.0);
        assert!(burst(0.0) == 0.0 && (burst(1.0) - 1.0).abs() < 1e-6 && burst(0.2) < 0.06);
        assert!(ease_out(0.0) == 0.0 && ease_out(2.0) == 1.0 && (ease_back(1.0) - 1.0).abs() < 1e-6 && ease_back(0.0).abs() < 1e-6);
    }

    #[test]
    fn cube_cache_quantizers_stay_in_range() {
        assert_eq!(cube_cache_px(38.0), 64);
        assert_eq!(cube_cache_px(64.0), 64);
        assert_eq!(cube_cache_px(80.0), 128);
        assert_eq!(cube_cache_px(140.0), 256);
        assert_eq!(press_bucket(-0.5), 0);
        assert_eq!(press_bucket(0.0), 0);
        assert_eq!(press_bucket(0.5), 4);
        assert_eq!(press_bucket(2.0), 8);
    }

    #[test]
    fn a_long_scroll_stops_requesting_frames() {
        let mut fx = Fx { dt: 0.016, ..Fx::default() };
        for _ in 0..200 {
            fx.moving = false;
            fx.scroll(80_000);
            if !fx.moving() {
                break;
            }
        }
        assert_eq!(fx.scroll, 80_000.0);
        assert!(!fx.moving());
    }

    #[test]
    fn the_wheel_glides_and_a_dragged_thumb_jumps() {
        let mut fx = Fx { dt: 0.008, ..Fx::default() };
        let first = fx.scroll(500);
        assert!(first > 0 && first < 500 && fx.moving());
        fx.moving = false;
        fx.jump();
        assert_eq!(fx.scroll(80_000), 80_000);
        assert!(!fx.moving());
        let next = fx.scroll(0); // the jump was for one frame: the next change glides again
        assert!(next > 0 && next < 80_000);
    }
}
