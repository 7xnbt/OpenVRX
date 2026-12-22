//! Values that change evenly over time.

/// A value on its way from one to another.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ramp<const N: usize> {
    from: [f32; N],
    to: [f32; N],
    start_ns: u64,
    takes_ns: u64,
}

impl<const N: usize> Ramp<N> {
    /// A value that doesn't change.
    pub const fn still(value: [f32; N]) -> Self {
        Self { from: value, to: value, start_ns: 0, takes_ns: 0 }
    }

    /// The value at a time.
    pub fn at(&self, now_ns: u64) -> [f32; N] {
        let passed = now_ns.saturating_sub(self.start_ns);
        if passed >= self.takes_ns {
            return self.to;
        }
        let part = (passed as f64 / self.takes_ns as f64) as f32;
        std::array::from_fn(|i| self.from[i] + (self.to[i] - self.from[i]) * part)
    }

    /// Turn into another value within `seconds`, from where it is now.
    pub fn turn(&mut self, to: [f32; N], seconds: f32, now_ns: u64) {
        let seconds = if seconds.is_finite() { seconds.clamp(0.0, 3600.0) } else { 0.0 };
        *self = Self { from: self.at(now_ns), to, start_ns: now_ns, takes_ns: (f64::from(seconds) * 1e9) as u64 };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: u64 = 1_000_000_000;

    #[test]
    fn it_changes_evenly_and_stops_at_its_end() {
        let mut ramp = Ramp::still([0.0, 1.0]);
        assert_eq!(ramp.at(5), [0.0, 1.0]);
        ramp.turn([1.0, 0.0], 2.0, 10 * SECOND);
        assert_eq!(ramp.at(9 * SECOND), [0.0, 1.0]);
        assert_eq!(ramp.at(10 * SECOND + SECOND / 2), [0.25, 0.75]);
        assert_eq!(ramp.at(11 * SECOND), [0.5, 0.5]);
        assert_eq!(ramp.at(30 * SECOND), [1.0, 0.0]);
    }

    #[test]
    fn a_new_goal_starts_from_where_it_is() {
        let mut ramp = Ramp::still([0.0]);
        ramp.turn([1.0], 1.0, 0);
        ramp.turn([0.0], 1.0, SECOND / 2);
        assert_eq!(ramp.at(SECOND), [0.25]);
        ramp.turn([0.8], 0.0, SECOND);
        assert_eq!(ramp.at(SECOND), [0.8]);
        ramp.turn([0.1], f32::NAN, SECOND);
        assert_eq!(ramp.at(SECOND), [0.1]);
    }
}
