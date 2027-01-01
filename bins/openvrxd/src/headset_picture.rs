//! `openvrx headset-picture`: shows a test picture on a headset's display for
//! some seconds, and writes a report about it, for whoever has a headset that
//! nobody has tried on Linux yet.
//!
//! It goes through the same code as the runtime, without drivers and programs.

use std::io::Write;
use std::sync::{Arc, Mutex, PoisonError};

use openvrx_compositor::renderer::trial::{show, surroundings, Place, Trial};

use crate::instance::OnlyRuntime;
use crate::{EXIT_ALREADY_RUNNING, EXIT_FAILED, EXIT_USAGE};

const REPORT: &str = "openvrx-headset-picture.txt";

const HELP: &str = "\
Shows a test picture on the headset's display for ten seconds, and writes a
report about it. Close SteamVR and OpenVRX first.

Each eye should see a grid with a row of red, green, blue and white; the left
eye one white square above it, the right eye two; and a white bar that moves
without jumps.

--list             only say what is connected
--connector DP-1   the headset at this connector, if there are several
--window           in a window on the desktop instead
--monitor DP-1     on this monitor of the desktop instead, covering it
--size 2160x1200   the panel's size, if not that of its first mode
--hz 90            the refresh rate to look for
--seconds 10       how long
--software         draw with the processor
--report <file>    where the report goes (openvrx-headset-picture.txt)

The report has no serial numbers and no names of users in it.";

struct Options {
    trial: Trial,
    list: bool,
    report: String,
}

/// Read the command line.  `None` asks for help.
fn options(arguments: &[String]) -> Result<Option<Options>, String> {
    let trial = Trial { place: Place::Headset(None), size: None, hz: 90.0, seconds: 10.0, software: false };
    let mut options = Options { trial, list: false, report: REPORT.into() };
    let mut arguments = arguments.iter();
    while let Some(name) = arguments.next() {
        let mut value = || arguments.next().cloned().ok_or(format!("{name} needs a value"));
        let number = |text: String| {
            let number = text.parse::<f32>().ok().filter(|n| n.is_finite() && *n > 0.0);
            number.ok_or(format!("{text} is no number"))
        };
        match name.as_str() {
            "--help" | "-h" => return Ok(None),
            "--list" => options.list = true,
            "--connector" => options.trial.place = Place::Headset(Some(value()?)),
            "--window" => options.trial.place = Place::Window,
            "--monitor" => options.trial.place = Place::Monitor(value()?),
            "--size" => {
                let text = value()?;
                let size = text.split_once('x').and_then(|(w, h)| Some([w.parse().ok()?, h.parse().ok()?]));
                options.trial.size = Some(size.ok_or(format!("{text} is no size such as 2160x1200"))?);
            }
            "--hz" => options.trial.hz = number(value()?)?,
            "--seconds" => options.trial.seconds = number(value()?)?,
            "--software" => options.trial.software = true,
            "--report" => options.report = value()?,
            other => return Err(format!("{other} isn't known; --help lists what is")),
        }
    }
    Ok(Some(options))
}

/// Everything that was said, for the report.
#[derive(Clone, Default)]
struct Said(Arc<Mutex<Vec<u8>>>);

impl Said {
    /// Say something in the terminal, too.
    fn line(&self, line: &str) {
        println!("{line}");
        // It is memory, which takes everything.
        let _ = writeln!(self.clone(), "{line}");
    }

    fn text(&self) -> Vec<u8> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

impl Write for Said {
    fn write(&mut self, text: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).extend_from_slice(text);
        Ok(text.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Run the command.  Returns the exit code.
pub fn main(arguments: &[String]) -> i32 {
    let options = match options(arguments) {
        Ok(Some(options)) => options,
        Ok(None) => {
            println!("{HELP}");
            return 0;
        }
        Err(problem) => {
            eprintln!("{problem}");
            return EXIT_USAGE;
        }
    };
    // A runtime would have the headset's display, and must not start meanwhile.
    let _only = match (!options.list).then(claim).transpose() {
        Ok(claim) => claim,
        Err(problem) => {
            eprintln!("Close OpenVRX first: {problem}.");
            return EXIT_ALREADY_RUNNING;
        }
    };
    let said = Said::default();
    // What the compositor logs goes to the report only.
    let log = said.clone();
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::new("warn,openvrx_compositor=debug,openvrx_vulkan=debug"))
        .with_ansi(false)
        .with_target(false)
        .with_writer(move || log.clone())
        .init();
    surroundings().iter().for_each(|line| said.line(line));
    let result = if options.list { Ok(()) } else { show(&options.trial, &mut |line| said.line(&line)) };
    said.line(match &result {
        Ok(()) if options.list => "Nothing was shown.",
        Ok(()) => "The test picture was shown to the end. Was it steady, in the right colours, and right for each eye?",
        Err(_) => "The test picture wasn't shown to the end:",
    });
    if let Err(problem) = &result {
        said.line(problem);
    }
    if let Err(error) = std::fs::write(&options.report, said.text()) {
        eprintln!("The report can't be written to {}: {error}", options.report);
        return EXIT_FAILED;
    }
    println!("The report is in {}", options.report);
    if result.is_ok() { 0 } else { EXIT_FAILED }
}

fn claim() -> Result<OnlyRuntime, String> {
    let threads = tokio::runtime::Builder::new_current_thread().enable_all().build();
    let threads = threads.map_err(|error| format!("cannot start threads: {error}"))?;
    threads.block_on(OnlyRuntime::claim())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(line: &str) -> Result<Option<Options>, String> {
        options(&line.split_whitespace().map(str::to_owned).collect::<Vec<_>>())
    }

    #[test]
    fn the_command_line_is_read() {
        let usual = read("").unwrap().unwrap();
        assert!(!usual.list && usual.report == REPORT && usual.trial.place == Place::Headset(None));
        let all = read("--connector DP-2 --size 2160x1200 --hz 89.5 --seconds 3 --software --report x.txt").unwrap().unwrap();
        let trial = Trial { place: Place::Headset(Some("DP-2".into())), size: Some([2160, 1200]), hz: 89.5, seconds: 3.0, software: true };
        assert_eq!((all.trial, all.report.as_str()), (trial, "x.txt"));
        assert!(read("--window").unwrap().unwrap().trial.place == Place::Window);
        assert!(read("--list --help").unwrap().is_none());
    }

    #[test]
    fn mistakes_are_named() {
        for (line, word) in [("--size big", "big"), ("--hz -1", "-1"), ("--connector", "--connector"), ("--frobnicate", "--frobnicate")] {
            assert!(read(line).err().is_some_and(|problem| problem.contains(word)), "{line}");
        }
    }

    /// Whoever only reads the help has to find every option in it.
    #[test]
    fn the_help_names_the_report() {
        assert!(HELP.contains(REPORT) && HELP.contains("--monitor"));
    }
}
