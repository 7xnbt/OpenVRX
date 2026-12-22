//! Motion: easing, tweens and the global "reduce motion" switch.
//!
//! Every animation in the UI goes through these helpers so that turning on
//! reduced motion makes transitions instant and stops ambient animation.

use std::sync::atomic::{AtomicBool, Ordering};

use egui::{Context, Id};

pub use crate::logo::easing;

static REDUCE_MOTION: AtomicBool = AtomicBool::new(false);

/// Quick feedback (hover, press).
pub const FAST: f32 = 0.12;
/// Standard transitions (toggles, selection).
pub const NORMAL: f32 = 0.2;
/// Larger movements (page changes, panels).
pub const SLOW: f32 = 0.34;

/// Turn reduced motion on or off.
pub fn set_reduce_motion(on: bool) {
    REDUCE_MOTION.store(on, Ordering::Relaxed);
}

/// Whether reduced motion is on.
pub fn reduce_motion() -> bool {
    REDUCE_MOTION.load(Ordering::Relaxed)
}

/// `duration`, or zero when reduced motion is on.
pub fn secs(duration: f32) -> f32 {
    if reduce_motion() {
        0.0
    } else {
        duration
    }
}

/// Eased `0..1` animation of a boolean.
pub fn bool(ctx: &Context, id: Id, on: bool, duration: f32) -> f32 {
    ctx.animate_bool_with_time_and_easing(id, on, secs(duration), easing::out_cubic)
}

#[derive(Clone, Copy)]
struct Tween {
    from: f32,
    to: f32,
    start: f64,
    duration: f32,
    ease: fn(f32) -> f32,
}

impl Tween {
    fn progress(&self, now: f64) -> f32 {
        if self.duration <= 0.0 {
            1.0
        } else {
            (((now - self.start) as f32) / self.duration).clamp(0.0, 1.0)
        }
    }

    fn eval(&self, now: f64) -> f32 {
        self.from + (self.to - self.from) * (self.ease)(self.progress(now))
    }
}

/// Eased animation of a value towards `target`; retargeting mid-flight
/// continues smoothly from the current value.
pub fn value(ctx: &Context, id: Id, target: f32, duration: f32, ease: fn(f32) -> f32) -> f32 {
    let now = ctx.input(|i| i.time);
    let duration = secs(duration);
    let tween = ctx.data_mut(|d| {
        let t = d.get_temp_mut_or_insert_with(id, || Tween { from: target, to: target, start: now, duration, ease });
        if (t.to - target).abs() > f32::EPSILON {
            let current = t.eval(now);
            *t = Tween { from: current, to: target, start: now, duration, ease };
        }
        *t
    });
    if tween.progress(now) < 1.0 {
        ctx.request_repaint();
    }
    tween.eval(now)
}

/// Seconds since the UI started, for ambient (looping) animations.
pub fn time(ctx: &Context) -> f32 {
    ctx.input(|i| i.time) as f32
}

/// A `0..1..0` wave with the given period (frozen at 0 with reduced motion).
pub fn wave(ctx: &Context, period: f32) -> f32 {
    if reduce_motion() {
        return 0.0;
    }
    let phase = (time(ctx) / period).fract();
    easing::in_out_sine(if phase < 0.5 { phase * 2.0 } else { 2.0 - phase * 2.0 })
}
