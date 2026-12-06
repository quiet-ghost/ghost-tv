//! `ghost-tv-setup.exe`: installs ghost-tv for the signed-in Windows user, with no administrator,
//! where the updater expects it; and, as `ghost-tv-uninstall.exe` in the install folder or with
//! `--uninstall`, removes it. Which it does is decided by its file name and
//! that flag only: a setup whose payload is damaged refuses to run (`cli::mode`).
//!
//! ```text
//! ghost-tv-setup.exe [--silent | /S] [--launch] [--dir <install folder>] [--log <file>]
//! ghost-tv-uninstall.exe [--silent | /S] [--remove-data] [--dir <install folder>] [--log <file>]
//! ghost-tv-setup.exe --uninstall [...]   (the default install, or --dir)
//! ```
//!
//! Exit codes ([`Exit`]): 0 done, 1 failed with the install as it was, 2 bad arguments, 3 ghost-tv
//! is running, 4 the setup file is damaged, 5 cancelled, 6 uninstalled with files left behind,
//! 7 failed and the install may be incomplete (run the setup again), 8 a silent run found files in
//! the install folder that aren't ghost-tv's and changed nothing.
#![cfg_attr(windows, windows_subsystem = "windows")]
// Allowlisted crate (scripts/unsafe-allowlist.txt); the Win32 calls are in the library's `win`.
#![allow(unsafe_code)]

#[cfg(windows)]
mod run;

/// What a run ended with, as its exit code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
enum Exit {
    Done = 0,
    Failed = 1,
    Usage = 2,
    Running = 3,
    Damaged = 4,
    Cancelled = 5,
    Partial = 6,
    Broken = 7,
    Foreign = 8,
}

fn main() {
    #[cfg(windows)]
    std::process::exit(run::main() as i32);
    #[cfg(not(windows))]
    {
        eprintln!("ghost-tv-setup installs ghost-tv on Windows; on Linux, use the AppImage.");
        std::process::exit(Exit::Usage as i32);
    }
}
