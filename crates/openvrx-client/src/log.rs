//! The log a program's copy of the library writes.
//!
//! Every program gets a file of its own in `logs/apps`, so that "game X
//! doesn't start" can be looked into without a debugger.  Nothing is written
//! to the program's own output.

use std::path::PathBuf;
use std::sync::{Mutex, Once};

use crate::identity::AppIdentity;

/// Largest log kept; a longer one starts over.
const MAX_BYTES: u64 = 2 * 1024 * 1024;

/// Where the log of the program goes.
pub fn path(identity: &AppIdentity) -> PathBuf {
    let name: String = identity
        .name
        .chars()
        .map(|c| if c.is_alphanumeric() || matches!(c, '-' | '_' | ' ' | '.') { c } else { '_' })
        .take(80)
        .collect();
    openvrx_core::logging::log_dir().join("apps").join(format!("{name}.log"))
}

/// Start logging, once per process.  Without a place to write to there is
/// simply no log.
pub fn init(identity: &AppIdentity) {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let path = path(identity);
        let Some(folder) = path.parent() else { return };
        if std::fs::create_dir_all(folder).is_err() {
            return;
        }
        let full = std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX_BYTES);
        let file = std::fs::OpenOptions::new().create(true).append(!full).write(true).truncate(full).open(&path);
        let Ok(file) = file else { return };
        let filter = std::env::var("OPENVRX_APP_LOG").unwrap_or_else(|_| "info".into());
        let subscriber = tracing_subscriber::fmt()
            .with_env_filter(tracing_subscriber::EnvFilter::new(filter))
            .with_ansi(false)
            .with_target(true)
            .with_writer(Mutex::new(file))
            .finish();
        // Fails when the program is one of ours and logs already.
        if tracing::subscriber::set_global_default(subscriber).is_ok() {
            tracing::info!(
                program = %identity.executable.display(),
                key = %identity.app_key,
                pid = std::process::id(),
                build = %openvrx_core::logging::build_id(),
                "the program uses OpenVRX"
            );
        }
    });
}
