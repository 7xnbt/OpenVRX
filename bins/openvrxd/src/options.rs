//! The runtime's command line.  Everything that isn't needed before the
//! settings are read is in the settings.

use std::path::PathBuf;

use openvrx_config::RuntimeConfig;
use openvrx_core::logging;
use openvrx_sim::HardwareProfile;

/// What the command line asks for.
#[derive(Debug, Clone)]
pub struct Options {
    /// The settings file.
    pub config_path: PathBuf,
    /// Imitate this product instead of using real hardware.
    pub simulation: Option<HardwareProfile>,
    /// Draw nothing.
    pub no_compositor: bool,
    /// Say what would be started, and end.
    pub dry_run: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self { config_path: RuntimeConfig::default_path(), simulation: None, no_compositor: false, dry_run: false }
    }
}

/// How to go on after reading the command line.
#[derive(Debug, Clone)]
pub enum CommandLine {
    /// Run the runtime.  The second part names arguments that mean nothing.
    Run(Options, Vec<String>),
    /// Print this and end.
    Print(String),
    /// Print this error and end.
    Refuse(String),
}

fn profiles() -> String {
    HardwareProfile::ALL.map(|p| p.key()).join(", ")
}

/// Read the command line.
pub fn parse(arguments: &[String]) -> CommandLine {
    let mut options = Options::default();
    let mut unknown = Vec::new();
    let mut arguments = arguments.iter();
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--config" => match arguments.next() {
                Some(path) => options.config_path = PathBuf::from(path),
                None => return CommandLine::Refuse("--config needs the path of a settings file".into()),
            },
            // The second name is from a time when simulation was the default.
            "--simulate" | "--sim-profile" => match arguments.next().map(String::as_str).map(HardwareProfile::from_key) {
                Some(Some(profile)) => options.simulation = Some(profile),
                _ => return CommandLine::Refuse(format!("{argument} needs one of: {}", profiles())),
            },
            "--no-simulator" => options.simulation = None,
            "--no-compositor" => options.no_compositor = true,
            "--dry-run" => options.dry_run = true,
            "--version" | "-V" => return CommandLine::Print(format!("OpenVRX runtime {}", logging::build_id())),
            "--help" | "-h" => return CommandLine::Print(help(&options)),
            other => unknown.push(other.to_owned()),
        }
    }
    CommandLine::Run(options, unknown)
}

fn help(options: &Options) -> String {
    format!(
        "The OpenVRX runtime: runs the headset, its controllers and VR applications\n\
         with the hardware that is plugged in.\n\n\
         --config <path>       settings file (default: {})\n\
         --no-compositor       draw nothing, to look for the cause of a problem\n\
         --dry-run             say what would be started, and end\n\
         --version             print the version\n\n\
         For tests and development only:\n\
         --simulate <product>  made-up hardware instead of real: {}\n\n\
         Log: {}",
        options.config_path.display(),
        profiles(),
        logging::daemon_log_path().display()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(line: &str) -> CommandLine {
        parse(&line.split_whitespace().map(str::to_owned).collect::<Vec<_>>())
    }

    #[test]
    fn real_hardware_unless_told_otherwise() {
        assert!(matches!(read(""), CommandLine::Run(o, _) if o.simulation.is_none()));
        assert!(matches!(read("--simulate vive"), CommandLine::Run(o, _) if o.simulation == Some(HardwareProfile::Vive)));
        // What older versions of the desktop app say.
        assert!(matches!(read("--sim-profile index"), CommandLine::Run(o, _) if o.simulation == Some(HardwareProfile::Index)));
        assert!(matches!(read("--no-simulator"), CommandLine::Run(o, _) if o.simulation.is_none()));
    }

    #[test]
    fn mistakes_are_pointed_out() {
        assert!(matches!(read("--simulate teapot"), CommandLine::Refuse(m) if m.contains("vive")));
        assert!(matches!(read("--simulate"), CommandLine::Refuse(_)));
        assert!(matches!(read("--config"), CommandLine::Refuse(_)));
        assert!(matches!(read("--dry-run --frobnicate"), CommandLine::Run(o, unknown) if o.dry_run && unknown == ["--frobnicate"]));
    }

    #[test]
    fn the_settings_file_is_in_the_runtimes_folder() {
        let path = Options::default().config_path;
        assert!(path.ends_with("openvrx.toml") && path.starts_with(logging::runtime_dir()), "{path:?}");
    }
}
