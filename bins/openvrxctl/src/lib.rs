//! OpenVRX from the command line, for scripts and for PCs without a desktop.
//!
//! `openvrx.exe ctl` is the same as `openvrxctl.exe`.

mod art;
mod runtime;

/// A command: its name, its arguments and what it does.
type Command = (&'static str, &'static str, &'static str);

const COMMANDS: &[Command] = &[
    ("status", "", "state of the runtime, uptime and number of devices"),
    ("info", "", "providers, drivers, clients, files, and anything that is wrong"),
    ("devices", "", "every device with its state"),
    ("identify", "<id>", "make a device vibrate, to see which one it is"),
    ("turn-off", "<id>", "ask the driver of a controller or tracker to turn it off"),
    ("try-driver", "<name>", "start a driver again that was left out because its last starts went wrong"),
    ("hardware", "", "VR hardware plugged into the PC"),
    ("picture", "", "where the picture goes, and how long frames take"),
    ("sessions", "", "programs that are running in VR"),
    ("quit", "<session>", "ask one of them to quit"),
    ("apps", "", "VR applications on this PC"),
    ("launch", "<key>", "start one of them"),
    ("dashboard", "open|close", "open or close the dashboard in the headset"),
    ("config", "[set <file>]", "print the settings, or check a file and use it"),
    ("room", "[set <file>]", "print the room setup, or check a file and use it"),
    ("recenter", "", "make the headset's position the seated origin"),
    ("rescan", "", "look for new devices"),
    ("console", "<command>", "run one of the runtime's own commands (`console help`)"),
    ("bench", "", "run the tracking benchmarks"),
    ("report", "", "write a report for support"),
    ("stop", "", "end the runtime"),
    ("assets", "[--load] [--pack <file>] [--model <name>]", "icons and models of real devices that OpenVRX finds"),
    ("pack", "[info] [file]", "put them into one file, or say what is in one"),
];

/// Run a command.  Returns the process's exit code.
pub fn main(arguments: &[String]) -> i32 {
    let (command, arguments) = match arguments.split_first() {
        Some((command, arguments)) => (command.as_str(), arguments),
        None => ("status", arguments),
    };
    let result = match command {
        "help" | "--help" | "-h" => {
            println!("{}", help());
            Ok(())
        }
        "--version" | "-V" => {
            println!("OpenVRX {}", openvrx_core::logging::build_id());
            Ok(())
        }
        "assets" => art::assets(arguments),
        "pack" => art::pack(arguments),
        known if COMMANDS.iter().any(|(name, ..)| *name == known) => runtime::run(known, arguments),
        other => Err(format!("there is no command {other}; `help` lists them")),
    };
    match result {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("openvrxctl: {error}");
            1
        }
    }
}

fn help() -> String {
    let mut text = String::from("OpenVRX from the command line\n\n");
    for (name, arguments, what) in COMMANDS {
        let usage = format!("{name} {arguments}");
        text.push_str(&format!("  {usage:<34} {what}\n"));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(line: &str) -> i32 {
        main(&line.split_whitespace().map(str::to_owned).collect::<Vec<_>>())
    }

    #[test]
    fn the_help_lists_every_command_once() {
        let help = help();
        for (name, ..) in COMMANDS {
            assert_eq!(help.matches(&format!("\n  {name} ")).count(), 1, "{name}");
        }
        assert_eq!(run("help"), 0);
    }

    #[test]
    fn mistakes_have_an_exit_code() {
        assert_eq!(run("frobnicate"), 1);
        assert_eq!(run("pack info there/is/no.ovxpack"), 1);
    }
}
