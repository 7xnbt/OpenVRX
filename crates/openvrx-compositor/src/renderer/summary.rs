//! A line in the log every half minute while a program's pictures are shown:
//! how many frames it made, how many refreshes the compositor had no new
//! picture for or one that was meant for another refresh, and how long the
//! program, the compositor and the head pose took.  It says where time goes
//! when somebody finds that a game stutters, without anybody having to watch a
//! graph.
//!
//! It also says what makes pictures late: how early they are begun, how long
//! they take to the display, whether they are late in a regular rhythm, whether
//! the display's driver was given them before their refresh all the same, and
//! when it came back from that.  If it takes pictures only until some time
//! before a refresh, it waits for one, and comes back a little after it each
//! time; a call that is only slow now and then ends anywhere.

use openvrx_ipc::status::RefreshTiming;

use super::output::Feedback;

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
    /// The program's frames that the graphics card needed longer than a refresh
    /// for.
    long_frames: u32,
    lead: Vec<f32>,
    way: Vec<f32>,
    /// The longest call that gave the display's driver a picture.
    call_ns: u64,
    /// How long before a refresh the driver is taken to want a picture.
    closes_ns: u64,
    /// Pictures that were late, refreshes from each to the next, and those that
    /// the driver was given only after their refresh.  Of the others, how long
    /// before it that was, and how long after it the call returned.
    late: u32,
    apart: Vec<f32>,
    unready: u32,
    late_given: Vec<f32>,
    late_returned: Vec<f32>,
    /// The refresh of the last late one, also from before the last line.
    last_late: Option<u64>,
    /// A program's picture was shown the last time.
    shown: bool,
}

/// How a picture was begun.
#[derive(Debug, Clone, Copy, Default)]
pub struct Start {
    /// So long before its refresh.
    pub lead_ns: u64,
    /// Time between two refreshes.
    pub refresh_ns: u64,
    /// Pictures are begun more than one refresh ahead.
    pub early: bool,
    /// The display's driver is taken to want them so long before.
    pub closes_ns: u64,
}

impl Summary {
    /// Take note of a refresh at which a program's picture was shown, or no
    /// program's.  Returns the line when it is due.
    pub fn add(&mut self, timing: &RefreshTiming, start: &Start) -> Option<String> {
        let since = *self.since_ms.get_or_insert(timing.at_ms);
        self.shown = timing.session != 0;
        if self.shown {
            // Those without a new picture have no entry of their own.
            self.refreshes += 1 + timing.missed;
            self.missed += timing.missed;
            self.mistimed += timing.mistimed;
            self.early += u32::from(start.early);
            self.closes_ns = start.closes_ns;
            self.lead.push(milliseconds(start.lead_ns));
            self.compositor.push(timing.compositor_cpu_ms);
            self.pose_age.push(timing.pose_age_ms);
            if timing.fresh {
                self.fresh += 1;
                self.app_cpu.push(timing.app_cpu_ms);
                self.app_gpu.push(timing.app_gpu_ms);
                self.long_frames += u32::from(timing.app_gpu_ms > milliseconds(start.refresh_ns));
            }
        }
        if timing.at_ms - since < EVERY_MS {
            return None;
        }
        let seconds = ((timing.at_ms - since) / 1000.0) as f32;
        let line = (self.refreshes > 0).then(|| self.line(seconds));
        *self = Self { since_ms: Some(timing.at_ms), last_late: self.last_late, shown: self.shown, ..Self::default() };
        line
    }

    /// Take note of what the display said around the refresh number `index`.
    /// While no program's picture is shown, nobody wants to know.
    pub fn heard(&mut self, feedback: &Feedback, index: u64) {
        if !self.shown {
            self.last_late = None;
            return;
        }
        self.way.extend(feedback.way_ns.map(milliseconds));
        self.call_ns = self.call_ns.max(feedback.call_ns.unwrap_or(0));
        if feedback.late_given.is_some_and(|given| given.begun_ns >= 0) {
            self.unready += 1;
        } else if let Some(given) = feedback.late_given {
            self.late_given.push(given.begun_ns as f32 / -1e6);
            self.late_returned.push(given.returned_ns as f32 / 1e6);
        }
        if feedback.late {
            self.late += 1;
            self.apart.extend(self.last_late.replace(index).map(|last| index.saturating_sub(last) as f32));
        }
    }

    fn line(&mut self, seconds: f32) -> String {
        let places = |values: &mut Vec<f32>, shares: [f32; 3], digits: usize| {
            if values.is_empty() {
                return "-".to_owned();
            }
            values.sort_by(f32::total_cmp);
            let [a, b, c] = shares.map(|share| values[((values.len() - 1) as f32 * share).round() as usize]);
            format!("{a:.digits$}/{b:.digits$}/{c:.digits$}")
        };
        let spread = |values: &mut Vec<f32>| places(values, [0.5, 0.95, 1.0], 1);
        let around = |values: &mut Vec<f32>, digits| places(values, [0.0, 0.5, 1.0], digits);
        let call = if self.call_ns == 0 { "-".to_owned() } else { format!("{:.1}", milliseconds(self.call_ns)) };
        format!(
            "the last {seconds:.0} s: {:.1} new frames a second of {:.1} refreshes, {} of them showed the compositor's last picture again, \
             {} pictures were shown at another refresh than the one they were drawn for, {} were begun more than a refresh ahead; \
             milliseconds as middle/95 %/most: program {} (processor) {} (graphics card), compositor {}, head pose to light {}, \
             pictures begun before their refresh {}, their way to the display {}, longest call of its driver {call}, which is taken to want them {:.1} before; \
             {} pictures were late, as least/middle/most {} refreshes apart; {} weren't ready for the driver in time, the others it was given {} ms before their refresh and came back {} ms after it; \
             {} of the program's frames took the graphics card longer than a refresh",
            self.fresh as f32 / seconds,
            self.refreshes as f32 / seconds,
            self.missed,
            self.mistimed,
            self.early,
            spread(&mut self.app_cpu),
            spread(&mut self.app_gpu),
            spread(&mut self.compositor),
            spread(&mut self.pose_age),
            spread(&mut self.lead),
            spread(&mut self.way),
            milliseconds(self.closes_ns),
            self.late,
            around(&mut self.apart, 0),
            self.unready,
            around(&mut self.late_given, 1),
            around(&mut self.late_returned, 1),
            self.long_frames,
        )
    }
}

fn milliseconds(ns: u64) -> f32 {
    ns as f32 / 1e6
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timing::Given;

    fn refresh(at_ms: f64, session: u32, fresh: bool) -> RefreshTiming {
        RefreshTiming { at_ms, session, fresh, missed: 0, app_gpu_ms: 5.0, pose_age_ms: 20.0, ..Default::default() }
    }

    fn begun(early: bool) -> Start {
        Start { lead_ns: 4_000_000, refresh_ns: 11_111_111, early, closes_ns: 1_600_000 }
    }

    #[test]
    fn a_line_comes_every_half_minute_while_a_program_is_shown() {
        let mut summary = Summary::default();
        let mut lines = Vec::new();
        for number in 0..=2700 {
            // 90 refreshes a second; every third without a new frame.
            let at = f64::from(number) * 1000.0 / 90.0;
            lines.extend(summary.add(&refresh(at, 1, number % 3 != 0), &begun(number % 9 == 0)));
        }
        assert_eq!(lines.len(), 1);
        let mut summary = Summary::default();
        // Every picture is seen twice.
        let twice = |number: u32| RefreshTiming { missed: 1, mistimed: number % 2, ..refresh(f64::from(number) * 2000.0 / 90.0, 1, true) };
        lines.extend((0..=1350).filter_map(|number| summary.add(&twice(number), &begun(true))));
        assert!(lines[1].contains(" 45.0 new frames a second of 90.1 refreshes, 1351 of them showed"), "{}", lines[1]);
        assert!(lines[1].contains(" 675 pictures were shown at another refresh than the one they were drawn for,"), "{}", lines[1]);
        assert!(lines[0].starts_with("the last 30 s: 60.0 new frames a second of 90.0 refreshes, 0 of them showed the compositor's last picture again"), "{}", lines[0]);
        assert!(lines[0].contains(" 0 pictures were shown at another refresh than the one they were drawn for, 301 were begun more than a refresh ahead"), "{}", lines[0]);
        assert!(lines[0].contains("program 0.0/0.0/0.0 (processor) 5.0/5.0/5.0 (graphics card)"), "{}", lines[0]);
    }

    #[test]
    fn the_line_says_what_late_pictures_have_in_common() {
        let mut summary = Summary::default();
        let mut lines = Vec::new();
        for number in 0..=5400u32 {
            let mut timing = refresh(f64::from(number) * 1000.0 / 90.0, 1, true);
            timing.app_gpu_ms = if number == 77 { 20.0 } else { 1.0 };
            lines.extend(summary.add(&timing, &begun(false)));
            // One in a hundred is late although the driver had it before.
            let late = number % 100 == 99;
            let feedback = Feedback {
                way_ns: Some(if late { 3_000_000 } else { 500_000 }),
                call_ns: Some(if late { 1_700_000 } else { 60_000 }),
                late,
                late_given: late.then_some(Given { begun_ns: -1_600_000, returned_ns: 100_000 }),
                ..Feedback::default()
            };
            summary.heard(&feedback, u64::from(number));
        }
        assert_eq!(lines.len(), 2);
        for (line, long) in lines.iter().zip([1, 0]) {
            assert!(line.contains(", pictures begun before their refresh 4.0/4.0/4.0, their way to the display 0.5/0.5/3.0, longest call of its driver 1.7, which is taken to want them 1.6 before; "), "{line}");
            assert!(line.contains(" 27 pictures were late, as least/middle/most 100/100/100 refreshes apart; 0 weren't ready for the driver in time, the others it was given 1.6/1.6/1.6 ms before their refresh and came back 0.1/0.1/0.1 ms after it; "), "{line}");
            assert!(line.ends_with(&format!(" {long} of the program's frames took the graphics card longer than a refresh")), "{line}");
        }
        // A display that says nothing.
        let mut summary = Summary::default();
        let line = (0..=2700).find_map(|number| summary.add(&refresh(f64::from(number) * 1000.0 / 90.0, 1, true), &begun(false))).expect("a line");
        assert!(line.contains("their way to the display -, longest call of its driver -, which is taken to want them 1.6 before; 0 pictures were late, as least/middle/most - refreshes apart; 0 weren't ready for the driver in time, the others it was given - ms before their refresh and came back - ms after it; "), "{line}");
    }

    #[test]
    fn nothing_is_written_while_no_program_is_shown() {
        let mut summary = Summary::default();
        assert!((0..=4000).all(|number| summary.add(&refresh(f64::from(number) * 10.0, 0, false), &begun(false)).is_none()));
    }
}
