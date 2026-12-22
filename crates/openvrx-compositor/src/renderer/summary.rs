//! A line in the log every half minute while a program's pictures are shown:
//! how many frames it made, how many refreshes the compositor missed, and how
//! long the program, the compositor and the head pose took.  It says where
//! time goes when somebody finds that a game stutters, without anybody having
//! to watch a graph.

use openvrx_ipc::status::RefreshTiming;

/// How often a line is written, in milliseconds.
const EVERY_MS: f64 = 30_000.0;

/// What the refreshes since the last line were like.
#[derive(Debug, Default)]
pub struct Summary {
    since_ms: Option<f64>,
    refreshes: u32,
    fresh: u32,
    missed: u32,
    app_cpu: Vec<f32>,
    app_gpu: Vec<f32>,
    compositor: Vec<f32>,
    pose_age: Vec<f32>,
}

impl Summary {
    /// Take note of a refresh at which a program's picture was shown, or no
    /// program's.  Returns the line when it is due.
    pub fn add(&mut self, timing: &RefreshTiming) -> Option<String> {
        let since = *self.since_ms.get_or_insert(timing.at_ms);
        if timing.session != 0 {
            self.refreshes += 1;
            self.missed += timing.missed;
            self.compositor.push(timing.compositor_cpu_ms);
            self.pose_age.push(timing.pose_age_ms);
            if timing.fresh {
                self.fresh += 1;
                self.app_cpu.push(timing.app_cpu_ms);
                self.app_gpu.push(timing.app_gpu_ms);
            }
        }
        if timing.at_ms - since < EVERY_MS {
            return None;
        }
        let seconds = ((timing.at_ms - since) / 1000.0) as f32;
        let line = (self.refreshes > 0).then(|| self.line(seconds));
        *self = Self { since_ms: Some(timing.at_ms), ..Self::default() };
        line
    }

    fn line(&mut self, seconds: f32) -> String {
        let spread = |values: &mut Vec<f32>| {
            if values.is_empty() {
                return "-".to_owned();
            }
            values.sort_by(f32::total_cmp);
            let at = |share: f32| values[((values.len() - 1) as f32 * share).round() as usize];
            format!("{:.1}/{:.1}/{:.1}", at(0.5), at(0.95), values[values.len() - 1])
        };
        format!(
            "the last {seconds:.0} s: {:.1} new frames a second of {:.1} refreshes, {} refreshes missed by the compositor; \
             milliseconds as middle/95 %/most: program {} (processor) {} (graphics card), compositor {}, head pose to light {}",
            self.fresh as f32 / seconds,
            self.refreshes as f32 / seconds,
            self.missed,
            spread(&mut self.app_cpu),
            spread(&mut self.app_gpu),
            spread(&mut self.compositor),
            spread(&mut self.pose_age),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refresh(at_ms: f64, session: u32, fresh: bool) -> RefreshTiming {
        RefreshTiming { at_ms, session, fresh, missed: u32::from(!fresh), app_gpu_ms: 5.0, pose_age_ms: 20.0, ..Default::default() }
    }

    #[test]
    fn a_line_comes_every_half_minute_while_a_program_is_shown() {
        let mut summary = Summary::default();
        let mut lines = Vec::new();
        for number in 0..=2700 {
            // 90 refreshes a second; every third without a new frame.
            let at = f64::from(number) * 1000.0 / 90.0;
            lines.extend(summary.add(&refresh(at, 1, number % 3 != 0)));
        }
        assert_eq!(lines.len(), 1);
        assert!(lines[0].starts_with("the last 30 s: 60.0 new frames a second of 90.0 refreshes, 901 refreshes missed"), "{}", lines[0]);
        assert!(lines[0].contains("program 0.0/0.0/0.0 (processor) 5.0/5.0/5.0 (graphics card)"), "{}", lines[0]);
    }

    #[test]
    fn nothing_is_written_while_no_program_is_shown() {
        let mut summary = Summary::default();
        assert!((0..=4000).all(|number| summary.add(&refresh(f64::from(number) * 10.0, 0, false)).is_none()));
    }
}
