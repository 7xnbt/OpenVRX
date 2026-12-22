//! The runtime's text commands.
//!
//! The runtime runs them and the Debug Commands window lists them, so the
//! list lives here, where both can see it.

/// One console command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConsoleCommand {
    /// The word to type.
    pub name: &'static str,
    /// Its arguments, as shown in the help; empty when it takes none.
    pub args: &'static str,
    /// What it does.
    pub help: &'static str,
}

impl ConsoleCommand {
    /// Whether the command does something useful without arguments.
    pub fn runs_bare(&self) -> bool {
        self.args.is_empty() || self.args.starts_with('[')
    }

    /// Whether the command is about `words`, as typed into a search box.
    pub fn matches(&self, words: &str) -> bool {
        let words = words.trim().to_lowercase();
        words.split_whitespace().all(|w| self.name.contains(w) || self.help.to_lowercase().contains(w))
    }
}

const fn command(name: &'static str, args: &'static str, help: &'static str) -> ConsoleCommand {
    ConsoleCommand { name, args, help }
}

/// Every command, in the order the help lists them.
pub const COMMANDS: &[ConsoleCommand] = &[
    command("help", "", "list commands"),
    command("status", "", "runtime state, uptime, devices and loop rate"),
    command("devices", "", "one line per device"),
    command("device", "<id>", "everything known about one device"),
    command("poses", "[id]", "latest pose of every device (or one)"),
    command("providers", "", "device providers and their devices"),
    command("timing", "", "housekeeping loop statistics over the last 5 seconds"),
    command("rescan", "", "ask every provider to look for new hardware"),
    command("activate", "<id> on|off", "make a device available to applications, or hide it"),
    command("recenter", "", "reset the seated position to the headset's current pose"),
    command("room", "", "room setup summary"),
    command("config", "get <key> | set <key> <value> | keys", "read or change configuration values (dotted keys, TOML values)"),
    command("identify", "<id>", "make a device vibrate, to see which one it is"),
    command("turnoff", "<id>", "ask the driver of a controller or tracker to turn it off"),
    command("bench", "", "run the tracking benchmarks"),
    command("report", "", "write a diagnostics report"),
    command("version", "", "build identity"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_single_words_and_unique() {
        for (i, c) in COMMANDS.iter().enumerate() {
            assert!(!c.name.is_empty() && !c.name.contains(' '), "{}", c.name);
            assert!(COMMANDS[i + 1..].iter().all(|o| o.name != c.name), "{} is listed twice", c.name);
        }
    }

    #[test]
    fn search_looks_at_names_and_descriptions() {
        let find = |words: &str| COMMANDS.iter().filter(|c| c.matches(words)).map(|c| c.name).collect::<Vec<_>>();
        assert!(find("rescan").contains(&"rescan"));
        assert!(find("Hardware NEW").contains(&"rescan"));
        assert_eq!(find("").len(), COMMANDS.len());
        assert!(find("no such thing").is_empty());
    }
}
