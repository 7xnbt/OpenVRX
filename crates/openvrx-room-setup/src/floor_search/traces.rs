//! Made-up traces of controllers, as poor tracking would show them.  They
//! are the same every time.

use std::f32::consts::TAU;

use glam::{Quat, Vec3};

/// From the shoulder to the hand, in metres.
const ARM: f32 = 0.5;

/// Numbers that look random.
#[derive(Debug, Clone)]
pub(crate) struct Chance(u64);

impl Chance {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    /// From 0 to 1.
    pub fn part(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1_u64 << 24) as f32
    }

    pub fn between(&mut self, from: f32, to: f32) -> f32 {
        from + (to - from) * self.part()
    }

    /// Scattered around 0 like noise, with a deviation of 1.
    fn noise(&mut self) -> f32 {
        (-2.0 * self.part().max(1e-7).ln()).sqrt() * (TAU * self.part()).cos()
    }

    fn noises(&mut self) -> Vec3 {
        Vec3::new(self.noise(), self.noise(), self.noise())
    }
}

/// What the tracking makes of a place.  Lengths are metres, times seconds.
#[derive(Debug, Clone, Default)]
pub(crate) struct Tracking {
    /// White noise along each axis.
    pub noise: f32,
    /// Slower trembling, over about a fifth of a second.
    pub wobble: f32,
    /// This part of the places is 3 cm off.
    pub outliers: f32,
    /// It is seen for so long between two gaps, which are from..to long.
    pub gaps: Option<(f32, f32, f32)>,
    /// Between these times it drifts down at 3 mm/s.
    pub drift: Option<(f64, f64)>,
    /// Everything is this much higher from this time on.
    pub jump: Option<(f64, f32)>,
    /// White noise of the rotation about each axis, in radians.
    pub turning: f32,
    /// The whole room turns this much about the head, in radians, by and by,
    /// as one does that is lined up with the headset's.
    pub room: f32,
}

/// Where the head is.
const HEAD: Vec3 = Vec3::new(0.0, 1.6, 0.0);

/// One controller, as it is seen.
pub(crate) struct Seen {
    tracking: Tracking,
    chance: Chance,
    wobble: Vec3,
    room: Vec3,
    last: f64,
    /// It is seen, or hidden, until then.
    until: f64,
    hidden: bool,
}

impl Seen {
    pub fn new(tracking: Tracking, seed: u64) -> Self {
        Self { tracking, chance: Chance::new(seed), wobble: Vec3::ZERO, room: Vec3::ZERO, last: 0.0, until: 0.0, hidden: true }
    }

    /// Where it seems to be, if it is seen.
    pub fn at(&mut self, (place, turn): (Vec3, Quat), now: f64) -> Option<(Vec3, Quat)> {
        let Tracking { noise, wobble, outliers, gaps, drift, jump, turning, room } = self.tracking.clone();
        let passed = (now - self.last) as f32;
        self.last = now;
        let mut next = |last: Vec3, size: f32, lasts: f32| {
            let keeps = (-passed / lasts).exp();
            last * keeps + self.chance.noises() * size * (1.0 - keeps * keeps).sqrt()
        };
        (self.wobble, self.room) = (next(self.wobble, wobble, 0.2), next(self.room, room, 1.0));
        if let Some((seen, from, to)) = gaps.filter(|_| now >= self.until) {
            self.hidden = !self.hidden;
            let lasts = if self.hidden { self.chance.between(from, to) } else { seen * self.chance.between(0.5, 1.5) };
            self.until = now + f64::from(lasts);
        }
        let about = Quat::from_scaled_axis(self.room);
        let mut seems = HEAD + about * (place - HEAD) + self.wobble + self.chance.noises() * noise;
        if self.chance.part() < outliers {
            seems += self.chance.noises().normalize_or_zero() * 0.03;
        }
        seems.y -= drift.map_or(0.0, |(from, to)| (now.clamp(from, to) - from) as f32 * 0.003);
        seems.y += jump.filter(|(at, _)| now >= *at).map_or(0.0, |(_, by)| by);
        let turn = Quat::from_scaled_axis(self.chance.noises() * turning) * about * turn;
        (gaps.is_none() || !self.hidden).then_some((seems, turn))
    }

    /// How much too high it seems to be from `now` on.
    pub fn off(&self, now: f64) -> f32 {
        let drift = self.tracking.drift.map_or(0.0, |(from, to)| (now.clamp(from, to) - from) as f32 * 0.003);
        self.tracking.jump.filter(|(at, _)| now >= *at).map_or(0.0, |(_, by)| by) - drift
    }
}

/// A hand that holds something as still as it can: it sways slowly, and
/// trembles eight times a second.  As an arm is about half a metre long, a
/// centimetre of it is a little more than a degree.
pub(crate) struct Hand {
    /// Strength, speed and phase of each part, for each axis.
    sway: [[(f32, f32, f32); 3]; 3],
}

impl Hand {
    /// `across` is from one end of the swaying to the other, in metres.
    pub fn new(across: f32, seed: u64) -> Self {
        let mut chance = Chance::new(seed ^ 0xA5A5);
        let mut part = |strength: f32, from: f32, to: f32| (across / 2.0 * strength, chance.between(from, to), chance.between(0.0, TAU));
        Self { sway: std::array::from_fn(|_| [part(0.5, 0.1, 0.25), part(0.35, 0.25, 0.6), part(0.15, 0.6, 1.2)]) }
    }

    pub fn at(&self, place: Vec3, now: f64) -> (Vec3, Quat) {
        let now = now as f32;
        let along = |axis: usize| {
            let sway: f32 = self.sway[axis].iter().map(|(strength, speed, phase)| strength * (TAU * speed * now + phase).sin()).sum();
            sway + 0.0005 * (TAU * 8.0 * now + axis as f32).sin()
        };
        let moved = Vec3::new(along(0), along(1), along(2));
        (place + moved, Quat::from_scaled_axis(Vec3::new(moved.z, 0.0, -moved.x) / ARM))
    }
}
