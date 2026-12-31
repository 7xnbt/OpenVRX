//! macOS writes a report of every crash by itself: they are in the program
//! Console, under "Crash Reports", and in `~/Library/Logs/DiagnosticReports`.

/// Nothing to ask for.
pub fn stay() {
    tracing::debug!("macOS writes the report of a crash itself");
}
