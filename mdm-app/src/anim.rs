//! All movement in the window. Things follow their target like a damped
//! spring: a new target in the middle of a movement bends it, without a jump.

use std::hash::Hash;
use std::sync::atomic::{AtomicBool, Ordering};

use eframe::egui::{Context, Id};

/// For large things: sidebar, list, messages. At rest after about 0.3 s.
pub const SOFT: f32 = 20.0;
/// For small things under the pointer: switches, tabs, marks.
pub const QUICK: f32 = 30.0;

static ON: AtomicBool = AtomicBool::new(true);

/// Off when the system asks for less motion; everything is then in place at once.
pub fn set_enabled(on: bool) {
    ON.store(on, Ordering::Relaxed);
}

pub fn enabled() -> bool {
    ON.load(Ordering::Relaxed)
}

#[derive(Clone, Copy)]
struct Spring {
    x: f32,
    v: f32,
    time: f64,
    frame: u64,
}

/// One step of a critically damped spring; exact, so stable for every `dt`.
fn step(x: f32, v: f32, target: f32, speed: f32, dt: f32) -> (f32, f32) {
    let d = x - target;
    let c = (v + speed * d) * dt;
    let e = (-speed * dt).exp();
    (target + (d + c) * e, (v - speed * c) * e)
}

fn follow(ctx: &Context, id: Id, start: f32, target: f32, speed: f32) -> f32 {
    let id = id.with("spring");
    let (time, frame) = (ctx.input(|i| i.time), ctx.cumulative_frame_nr());
    let old = ctx.data(|d| d.get_temp::<Spring>(id));
    let mut s = match old {
        // Not on screen in the last frame: nothing there that could move.
        Some(s) if s.frame + 1 >= frame => s,
        _ => Spring { x: start, v: 0.0, time, frame },
    };
    if !enabled() {
        (s.x, s.v) = (target, 0.0);
    } else if s.x != target {
        // The last frame may be long ago when nothing was going on.
        let dt = if s.v == 0.0 { 1.0 / 60.0 } else { ((time - s.time) as f32).clamp(0.0, 0.05) };
        if s.frame != frame {
            (s.x, s.v) = step(s.x, s.v, target, speed, dt);
        }
        if (s.x - target).abs() < 0.002 && s.v.abs() < 0.05 {
            (s.x, s.v) = (target, 0.0);
        } else {
            ctx.request_repaint();
        }
    }
    (s.time, s.frame) = (time, frame);
    ctx.data_mut(|d| d.insert_temp(id, s));
    s.x
}

/// `target`, reached smoothly. In place at once when it was not on screen before.
pub fn glide(ctx: &Context, id: Id, target: f32, speed: f32) -> f32 {
    follow(ctx, id, target, target, speed)
}

/// 0..=1 for something that is on or off.
pub fn switch(ctx: &Context, id: Id, on: bool) -> f32 {
    glide(ctx, id, f32::from(u8::from(on)), QUICK).clamp(0.0, 1.0)
}

/// 0..=1 for something that comes in the first time it is drawn, and goes
/// when `there` ends.
pub fn presence(ctx: &Context, id: Id, there: bool) -> f32 {
    follow(ctx, id, 0.0, f32::from(u8::from(there)), SOFT).clamp(0.0, 1.0)
}

/// Goes from 0 to 1 again whenever `key` changes; for new content in an old place.
pub fn enter(ctx: &Context, id: Id, key: impl Hash + std::fmt::Debug) -> f32 {
    let key = Id::unique(key);
    let last = ctx.data(|d| d.get_temp::<Id>(id));
    if last != Some(key) {
        let frame = ctx.cumulative_frame_nr().saturating_sub(1);
        ctx.data_mut(|d| {
            d.insert_temp(id, key);
            if last.is_some() {
                d.insert_temp(id.with("spring"), Spring { x: 0.0, v: 0.0, time: 0.0, frame });
            }
        });
    }
    glide(ctx, id, 1.0, SOFT).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_spring_arrives_without_overshoot_at_any_frame_rate() {
        for fps in [20.0, 60.0, 144.0] {
            let (mut x, mut v) = (0.0, 0.0);
            for _ in 0..(fps * 0.5) as usize {
                (x, v) = step(x, v, 1.0, SOFT, 1.0 / fps);
                assert!((0.0..=1.0001).contains(&x), "{fps}: {x}");
            }
            assert!(x > 0.995, "{fps}: {x}");
        }
    }

    #[test]
    fn a_new_target_does_not_jump() {
        let (mut x, mut v) = (0.0, 0.0);
        for _ in 0..6 {
            (x, v) = step(x, v, 1.0, QUICK, 1.0 / 60.0);
        }
        let (back, _) = step(x, v, 0.0, QUICK, 1.0 / 60.0);
        assert!((back - x).abs() < 0.15, "{x} -> {back}");
    }
}
