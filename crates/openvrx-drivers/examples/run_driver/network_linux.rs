//! Keeping a driver off the network, which isn't done on Linux yet: there no
//! firewall asks the user about it, so tests don't need it.

/// It can't be had.
pub fn refuse() -> Result<(), String> {
    Err("--no-network isn't available on Linux yet; `unshare --net --map-root-user` before the command does the same".into())
}
