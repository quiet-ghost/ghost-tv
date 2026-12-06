//! ghost-tv's Windows install, per user and without an administrator: what the setup
//! (`ghost-tv-setup.exe`) writes, what its uninstaller removes, and how the release packs them.
//!
//! ```text
//! %LOCALAPPDATA%\Programs\ghost-tv\            the install folder; an update swaps it whole
//!   ghost-tv.exe, ghost-tv-uninstall.exe, ...   [`layout`]
//! %LOCALAPPDATA%\Programs\.ghost-tv.*          the updater's and the setup's working folders beside it
//! Start menu\Programs\ghost-tv.lnk
//! HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\dev.quietghost.ghost_tv
//! ```
//!
//! The app's own data (`%APPDATA%\ghost-tv`, `%LOCALAPPDATA%\ghost-tv`, its Credential Manager
//! entries) is elsewhere and stays unless the uninstall is asked to remove it.
//!
//! The setup is this crate's `ghost-tv-setup` with the update zip appended ([`payload`]): the
//! setup unpacks the same archive the updater downloads, beside the install, and swaps it in with
//! the updater's code ([`place`]). The uninstaller is the same program without a payload.
//!
//! The registry, shortcut and process code is adapted from opencode-rune's `crates/win-install`
//! (MIT, see `LICENSE.opencode-rune`).

// Allowlisted in scripts/unsafe-allowlist.txt: only `win` calls Win32, each block says why it holds.
#![allow(unsafe_code)]

pub mod archive;
pub mod cli;
pub mod layout;
pub mod paths;
pub mod payload;
pub mod place;
pub mod product;
pub mod question;
pub mod remove;
#[cfg(windows)]
pub mod win;
