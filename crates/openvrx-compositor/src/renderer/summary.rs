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
//! when it came back from that.  A driver that takes pictures only until some
//! time before a refresh either waits for one, and comes back a little after it
//! each time, or comes back at once, and then the earliest of those times is its
//! deadline.  A call that is only slow now and then ends anywhere.
//!
//! And it says why the program had no new frame for a refresh.  Many that were
//! finished just after they would have been picked up need another plan for when
//! the program draws.  Many that weren't begun in time do not: the program was
//! busy with something else.

use openvrx_ipc::status::RefreshTiming;

use super::output::Feedback;
use super::sessions::{Doing, Without};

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
    /// Until it handed the picture over: this decides when it starts.
    handed: Vec<f32>,
    pose_age: Vec<f32>,
    /// The program's frames that the graphics card needed longer than a refresh
    /// for.
    long_frames: u32,
    /// Refreshes without a new frame of the program, by the reason, and how long
    /// after the pick-up such frames were finished.
    on_card: u32,
    drawing: u32,
    not_begun: u32,
    no_ticket: u32,
    overdue: Vec<f32>,
    /// From the ticket until a frame was begun, and until it was finished; what
    /// was last planned for that, and frames drawn for a later refresh than the
    /// next one.
    to_begin: Vec<f32>,
    to_finish: Vec<f32>,
    needs_ns: Option<u64>,
    ahead: u32,
    lead: Vec<f32>,
    way: Vec<f32>,
    /// The longest call that gave the display's driver a picture.
    call_ns: u64,
    /// How long before a refresh the driver is taken to want a picture.
    closes_ns: u64,
    /// Pictures that were late, refreshes from each to the next, and those that
    /// the driver was given only after their refresh.  Of the others, how long
    /// before it that was, how long after it the call returned, and when the
    /// driver had said after that which refresh was the last.
    late: u32,
    apart: Vec<f32>,
    unready: u32,
    late_given: Vec<f32>,
    late_returned: Vec<f32>,
    late_counted: Vec<f32>,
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
    /// The compositor needed so long until it handed it over, from when it wanted
    /// to start.  `None` if there was none.
    pub handed_ns: Option<u64>,
}

impl Summary {
    /// Take note of a refresh at which a program's picture was shown, or no
    /// program's, and of how that program did.  Returns the line when it is due.
    pub fn add(&mut self, timing: &RefreshTiming, start: &Start, doing: Option<&Doing>) -> Option<String> {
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
            self.handed.extend(start.handed_ns.map(milliseconds));
            self.pose_age.push(timing.pose_age_ms);
            if timing.fresh {
                self.fresh += 1;
                self.app_cpu.push(timing.app_cpu_ms);
                self.app_gpu.push(timing.app_gpu_ms);
                self.long_frames += u32::from(timing.app_gpu_ms > milliseconds(start.refresh_ns));
            } else {
                // A program that has ended or lost its device gets no tickets, and
                // nobody looks for a reason any more.
                match doing.and_then(|doing| doing.without).unwrap_or(Without::NoTicket) {
                    Without::OnCard => self.on_card += 1,
                    Without::Drawing => self.drawing += 1,
                    Without::NotBegun => self.not_begun += 1,
                    Without::NoTicket => self.no_ticket += 1,
                }
            }
            if let Some(doing) = doing {
                self.finished(doing);
                self.needs_ns = doing.needs_ns;
                if timing.fresh {
                    self.to_begin.extend(doing.took.to_begin_ns.map(milliseconds));
                    self.to_finish.extend(doing.took.to_finish_ns.map(milliseconds));
                    self.ahead += u32::from(doing.ahead > 1);
                }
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

    /// Take note of a frame that was missing and is finished now.  Refreshes that
    /// the compositor left out have no more than that to say.
    pub fn finished(&mut self, doing: &Doing) {
        self.overdue.extend(doing.overdue_ns.map(milliseconds));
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
            self.late_counted.push(given.counted_ns as f32 / 1e6);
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
        let one = |ns: Option<u64>| ns.map_or_else(|| "-".to_owned(), |ns| format!("{:.1}", milliseconds(ns)));
        let call = one(Some(self.call_ns).filter(|ns| *ns != 0));
        let (unready, without) = (self.unready, self.on_card + self.drawing + self.not_begun + self.no_ticket);
        format!(
            "the last {seconds:.0} s: {:.1} new frames a second of {:.1} refreshes, {} of them showed the compositor's last picture again, \
             {} pictures were shown at another refresh than the one they were drawn for, {} were begun more than a refresh ahead; \
             milliseconds as middle/95 %/most: program {} (processor) {} (graphics card), compositor {}, until it handed the picture over {}, head pose to light {}, \
             pictures begun before their refresh {}, their way to the display {}, longest call of its driver {call}, which is taken to want them {:.1} before; \
             {} pictures were late, as least/middle/most {} refreshes apart; {unready} weren't ready for the driver in time, the others it was given {} ms before their refresh, came back {}, and its count of refreshes was read {}; \
             {} of the program's frames took the graphics card longer than a refresh; \
             {without} refreshes had no new frame of the program: {} on the graphics card, {} being drawn, {} not begun in time, {} without a ticket; \
             those frames were finished {} ms after they would have been picked up (least/middle/most); \
             milliseconds from the ticket until a frame was begun {}, until it was finished {}, planned with {}; {} drawn for the next refresh, {} for a later one",
            self.fresh as f32 / seconds,
            self.refreshes as f32 / seconds,
            self.missed,
            self.mistimed,
            self.early,
            spread(&mut self.app_cpu),
            spread(&mut self.app_gpu),
            spread(&mut self.compositor),
            spread(&mut self.handed),
            spread(&mut self.pose_age),
            spread(&mut self.lead),
            spread(&mut self.way),
            milliseconds(self.closes_ns),
            self.late,
            around(&mut self.apart, 0),
            around(&mut self.late_given, 1),
            sides(&mut self.late_returned),
            sides(&mut self.late_counted),
            self.long_frames,
            self.on_card,
            self.drawing,
            self.not_begun,
            self.no_ticket,
            around(&mut self.overdue, 1),
            spread(&mut self.to_begin),
            spread(&mut self.to_finish),
            one(self.needs_ns),
            self.fresh - self.ahead,
            self.ahead,
        )
    }
}

fn milliseconds(ns: u64) -> f32 {
    ns as f32 / 1e6
}

/// The least, middle and most of times seen from a refresh, less than 0 before
/// it, in words: `1.4 ms before/1.2 ms before/0.1 ms after it`.
fn sides(times: &mut [f32]) -> String {
    times.sort_by(f32::total_cmp);
    let (Some(first), Some(last)) = (times.first(), times.last()) else { return "-".to_owned() };
    let side = |time: f32| format!("{:.1} ms {}", time.abs(), if time < 0.0 { "before" } else { "after" });
    // The place of the middle as for the other spreads.
    let middle = times[((times.len() - 1) as f32 * 0.5).round() as usize];
    format!("{}/{}/{} it", side(*first), side(middle), side(*last))
}

#[cfg(test)]
mod tests {
    use super::super::sessions::Took;
    use super::*;
    use crate::timing::Given;

    fn refresh(at_ms: f64, session: u32, fresh: bool) -> RefreshTiming {
        RefreshTiming { at_ms, session, fresh, missed: 0, app_gpu_ms: 5.0, pose_age_ms: 20.0, ..Default::default() }
    }

    fn begun(early: bool) -> Start {
        Start { lead_ns: 4_000_000, refresh_ns: 11_111_111, early, closes_ns: 1_600_000, handed_ns: Some(900_000) }
    }

    #[test]
    fn a_line_comes_every_half_minute_while_a_program_is_shown() {
        let mut summary = Summary::default();
        let mut lines = Vec::new();
        for number in 0..=2700 {
            // 90 refreshes a second; every third without a new frame.
            let at = f64::from(number) * 1000.0 / 90.0;
            lines.extend(summary.add(&refresh(at, 1, number % 3 != 0), &begun(number % 9 == 0), None));
        }
        assert_eq!(lines.len(), 1);
        let mut summary = Summary::default();
        // Every picture is seen twice.
        let twice = |number: u32| RefreshTiming { missed: 1, mistimed: number % 2, ..refresh(f64::from(number) * 2000.0 / 90.0, 1, true) };
        lines.extend((0..=1350).filter_map(|number| summary.add(&twice(number), &begun(true), None)));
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
            lines.extend(summary.add(&timing, &begun(false), None));
            // One in a hundred is late although the driver had it before, some of
            // them in a call that waited and most in one that didn't.
            let late = number % 100 == 99;
            let returned_ns = if number % 1000 == 99 { 100_000 } else { -1_400_000 };
            let feedback = Feedback {
                way_ns: Some(if late { 3_000_000 } else { 500_000 }),
                call_ns: Some(if late { 1_700_000 } else { 60_000 }),
                late,
                late_given: late.then_some(Given { begun_ns: -1_600_000, returned_ns, counted_ns: returned_ns + 30_000 }),
                ..Feedback::default()
            };
            summary.heard(&feedback, u64::from(number));
        }
        assert_eq!(lines.len(), 2);
        for (line, long) in lines.iter().zip([1, 0]) {
            assert!(line.contains(", pictures begun before their refresh 4.0/4.0/4.0, their way to the display 0.5/0.5/3.0, longest call of its driver 1.7, which is taken to want them 1.6 before; "), "{line}");
            assert!(line.contains(" 27 pictures were late, as least/middle/most 100/100/100 refreshes apart; 0 weren't ready for the driver in time, the others it was given 1.6/1.6/1.6 ms before their refresh, came back 1.4 ms before/1.4 ms before/0.1 ms after it, and its count of refreshes was read 1.4 ms before/1.4 ms before/0.1 ms after it; "), "{line}");
            assert!(line.contains(&format!("; {long} of the program's frames took the graphics card longer than a refresh; ")), "{line}");
        }
        // A display that says nothing.
        let mut summary = Summary::default();
        let line = (0..=2700).find_map(|number| summary.add(&refresh(f64::from(number) * 1000.0 / 90.0, 1, true), &begun(false), None)).expect("a line");
        assert!(line.contains("their way to the display -, longest call of its driver -, which is taken to want them 1.6 before; 0 pictures were late, as least/middle/most - refreshes apart; 0 weren't ready for the driver in time, the others it was given - ms before their refresh, came back -, and its count of refreshes was read -; "), "{line}");
    }

    #[test]
    fn the_line_says_why_refreshes_had_no_new_frame_of_the_program() {
        let mut summary = Summary::default();
        let mut lines = Vec::new();
        for number in 0..=5400u32 {
            let without = match number {
                100..110 => Some(Without::OnCard),
                200..220 => Some(Without::Drawing),
                300..338 => Some(Without::NotBegun),
                400..404 => Some(Without::NoTicket),
                _ => None,
            };
            let doing = Doing {
                session: 1,
                fresh: without.is_none(),
                without,
                overdue_ns: (100..103).contains(&number).then(|| u64::from(number - 99) * 1_000_000),
                took: Took { to_begin_ns: Some(300_000), to_finish_ns: Some(6_000_000), ..Took::default() },
                needs_ns: Some(9_700_000),
                ahead: if number % 100 == 50 { 2 } else { 1 },
            };
            if number == 500 {
                // The program's session was lost.  A refresh the compositor left
                // out isn't the program's fault, but what was finished counts.
                lines.extend(summary.add(&refresh(500.0 * 1000.0 / 90.0, 1, false), &begun(false), None));
                summary.finished(&Doing { overdue_ns: Some(14_000_000), ..doing });
                continue;
            }
            lines.extend(summary.add(&refresh(f64::from(number) * 1000.0 / 90.0, 1, doing.fresh), &begun(false), Some(&doing)));
        }
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains(", compositor 0.0/0.0/0.0, until it handed the picture over 0.9/0.9/0.9, head pose"), "{}", lines[0]);
        assert!(
            lines[0].ends_with(
                "; 73 refreshes had no new frame of the program: 10 on the graphics card, 20 being drawn, 38 not begun in time, 5 without a ticket; \
                 those frames were finished 1.0/3.0/14.0 ms after they would have been picked up (least/middle/most); \
                 milliseconds from the ticket until a frame was begun 0.3/0.3/0.3, until it was finished 6.0/6.0/6.0, planned with 9.7; \
                 2601 drawn for the next refresh, 27 for a later one"
            ),
            "{}",
            lines[0]
        );
        assert!(
            lines[1].contains(
                "; 0 refreshes had no new frame of the program: 0 on the graphics card, 0 being drawn, 0 not begun in time, 0 without a ticket; \
                 those frames were finished - ms after"
            ),
            "{}",
            lines[1]
        );
    }

    #[test]
    fn nothing_is_written_while_no_program_is_shown() {
        let mut summary = Summary::default();
        assert!((0..=4000).all(|number| summary.add(&refresh(f64::from(number) * 10.0, 0, false), &begun(false), None).is_none()));
    }
}
