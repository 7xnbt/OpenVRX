//! A line in the log every half minute while a program's pictures are shown:
//! how many frames it made, how many refreshes the compositor had no new
//! picture for or one that was meant for another refresh, and how long the
//! program, the compositor and the head pose took.  It says where time goes
//! when somebody finds that a game stutters, without anybody having to watch a
//! graph.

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
    mistimed: u32,
    /// Those whose picture was begun more than one refresh ahead.
    early: u32,
    app_cpu: Vec<f32>,
    app_gpu: Vec<f32>,
    compositor: Vec<f32>,
    pose_age: Vec<f32>,
}

impl Summary {
    /// Take note of a refresh at which a program's picture was shown, or no
    /// program's.  `early`: pictures are begun more than one refresh ahead.
    /// Returns the line when it is due.
    pub fn add(&mut self, timing: &RefreshTiming, early: bool) -> Option<String> {
        let since = *self.since_ms.get_or_insert(timing.at_ms);
        if timing.session != 0 {
            // Those without a new picture have no entry of their own.
            self.refreshes += 1 + timing.missed;
            self.missed += timing.missed;
            self.mistimed += timing.mistimed;
            self.early += u32::from(early);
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
            "the last {seconds:.0} s: {:.1} new frames a second of {:.1} refreshes, {} of them showed the compositor's last picture again, \
             {} pictures were shown at another refresh than the one they were drawn for, {} were begun more than a refresh ahead; \
             milliseconds as middle/95 %/most: program {} (processor) {} (graphics card), compositor {}, head pose to light {}",
            self.fresh as f32 / seconds,
            self.refreshes as f32 / seconds,
            self.missed,
            self.mistimed,
            self.early,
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
        RefreshTiming { at_ms, session, fresh, missed: 0, app_gpu_ms: 5.0, pose_age_ms: 20.0, ..Default::default() }
    }

    #[test]
    fn a_line_comes_every_half_minute_while_a_program_is_shown() {
        let mut summary = Summary::default();
        let mut lines = Vec::new();
        for number in 0..=2700 {
            // 90 refreshes a second; every third without a new frame.
            let at = f64::from(number) * 1000.0 / 90.0;
            lines.extend(summary.add(&refresh(at, 1, number % 3 != 0), number % 9 == 0));
        }
        assert_eq!(lines.len(), 1);
        let mut summary = Summary::default();
        // Every picture is seen twice.
        let twice = |number: u32| RefreshTiming { missed: 1, mistimed: number % 2, ..refresh(f64::from(number) * 2000.0 / 90.0, 1, true) };
        lines.extend((0..=1350).filter_map(|number| summary.add(&twice(number), true)));
        assert!(lines[1].contains(" 45.0 new frames a second of 90.1 refreshes, 1351 of them showed"), "{}", lines[1]);
        assert!(lines[1].contains(" 675 pictures were shown at another refresh than the one they were drawn for,"), "{}", lines[1]);
        assert!(lines[0].starts_with("the last 30 s: 60.0 new frames a second of 90.0 refreshes, 0 of them showed the compositor's last picture again"), "{}", lines[0]);
        assert!(lines[0].contains(" 0 pictures were shown at another refresh than the one they were drawn for, 301 were begun more than a refresh ahead"), "{}", lines[0]);
        assert!(lines[0].contains("program 0.0/0.0/0.0 (processor) 5.0/5.0/5.0 (graphics card)"), "{}", lines[0]);
    }

    #[test]
    fn nothing_is_written_while_no_program_is_shown() {
        let mut summary = Summary::default();
        assert!((0..=4000).all(|number| summary.add(&refresh(f64::from(number) * 10.0, 0, false), false).is_none()));
    }
}
