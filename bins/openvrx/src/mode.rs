//! Which part of OpenVRX is to run.

/// The word for the runtime.
pub const DAEMON: &str = "daemon";
/// The word for the dashboard.
pub const DASHBOARD: &str = "dashboard";

/// A part of OpenVRX.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub enum Mode {
    App,
    Daemon,
    Dashboard,
    Ctl,
    Setup,
    /// Changes that need administrator rights (openvrx-compat).
    Compat,
}

/// The part that a program with this file name runs: `openvrx-0.1.2-setup.exe`
/// is the installer, whatever a browser appends to the name.
pub fn of_program<'a>(name: &str, arguments: &'a [String]) -> (Mode, &'a [String]) {
    let said = of(arguments);
    match said.0 {
        // Without a word for another part, every argument is the installer's.
        Mode::App if name.to_ascii_lowercase().contains("setup") => (Mode::Setup, arguments),
        _ => said,
    }
}

/// The part, and the arguments that are for it.
pub fn of(arguments: &[String]) -> (Mode, &[String]) {
    let Some(first) = arguments.first() else { return (Mode::App, arguments) };
    match first.to_ascii_lowercase().as_str() {
        DAEMON => (Mode::Daemon, &arguments[1..]),
        DASHBOARD => (Mode::Dashboard, &arguments[1..]),
        "ctl" => (Mode::Ctl, &arguments[1..]),
        "setup" => (Mode::Setup, &arguments[1..]),
        "compat" => (Mode::Compat, &arguments[1..]),
        // Installers are called like this.
        "/s" | "--silent" | "/uninstall" | "--uninstall" => (Mode::Setup, arguments),
        _ => (Mode::App, arguments),
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
impl Mode {
    /// Whether it writes to the terminal it was started from.
    pub fn talks(self, arguments: &[String]) -> bool {
        match self {
            Mode::Ctl => true,
            Mode::App => arguments.iter().any(|a| matches!(a.as_str(), "--help" | "-h" | "--version" | "-V")),
            // When somebody types it, its log is of interest.
            Mode::Daemon => true,
            Mode::Dashboard | Mode::Setup | Mode::Compat => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(line: &str) -> (Mode, Vec<String>) {
        let arguments: Vec<String> = line.split_whitespace().map(String::from).collect();
        let (mode, rest) = of(&arguments);
        (mode, rest.to_vec())
    }

    #[test]
    fn a_file_called_setup_is_the_installer() {
        let of_program = |name: &str, line: &str| {
            let arguments: Vec<String> = line.split_whitespace().map(String::from).collect();
            let (mode, rest) = super::of_program(name, &arguments);
            (mode, rest.to_vec())
        };
        assert_eq!(of_program("openvrx-0.1.2-setup", ""), (Mode::Setup, vec![]));
        assert_eq!(of_program("OpenVRX-Setup (1)", "/S --desktop"), (Mode::Setup, vec!["/S".into(), "--desktop".into()]));
        assert_eq!(of_program("openvrx-0.1.2-setup", "--desktop /S"), (Mode::Setup, vec!["--desktop".into(), "/S".into()]));
        assert_eq!(of_program("openvrx-0.1.2-setup", "setup /S"), (Mode::Setup, vec!["/S".into()]));
        assert_eq!(of_program("openvrx-0.1.2-setup", "ctl status"), (Mode::Ctl, vec!["status".into()]));
        assert_eq!(of_program("openvrx", ""), (Mode::App, vec![]));
        assert_eq!(of_program("openvrx", "--background"), (Mode::App, vec!["--background".into()]));
    }

    #[test]
    fn the_first_argument_decides() {
        assert_eq!(mode(""), (Mode::App, vec![]));
        assert_eq!(mode("--background"), (Mode::App, vec!["--background".into()]));
        assert_eq!(mode("daemon --simulate index"), (Mode::Daemon, vec!["--simulate".into(), "index".into()]));
        assert_eq!(mode("dashboard"), (Mode::Dashboard, vec![]));
        assert_eq!(mode("CTL status"), (Mode::Ctl, vec!["status".into()]));
        assert_eq!(mode("setup"), (Mode::Setup, vec![]));
        assert_eq!(mode("compat openxr-default on"), (Mode::Compat, vec!["openxr-default".into(), "on".into()]));
        assert_eq!(mode("/uninstall /S"), (Mode::Setup, vec!["/uninstall".into(), "/S".into()]));
    }
}
