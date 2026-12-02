//! The Windows backend: a stopgap until the port. Windows has no SIGTERM, so
//! `terminate` kills the child outright, and a child that ends with its parent needs a Job Object.

use std::io;
use std::process::{Child, Command};

/// Kills `child` (`TerminateProcess`, what [`Child::kill`] does) and says so: it can't clean up
/// first, as it could on SIGTERM. The port replaces this with a clean stop.
pub fn terminate(child: &mut Child) -> io::Result<()> {
    eprintln!(
        "ghost-sys: no clean stop on Windows yet; killing process {} instead",
        child.id()
    );
    child.kill()
}

/// Nothing yet: a Job Object will end the child with this process.
pub fn end_with_parent(_command: &mut Command) {}
