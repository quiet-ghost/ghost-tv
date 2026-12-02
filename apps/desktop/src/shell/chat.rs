//! Twitch chat with no chat module to take it (`media_core::OpenChat`'s fallback): Chatterino when
//! it's installed, else the channel's popout chat in the browser (docs/architecture-plan.md §7,
//! owner decision 20). The native chat module takes the intent first once it exists.

use crate::app::App;
use std::path::PathBuf;
use std::process::{Command, Stdio};

/// Chatterino, when it's on the PATH.
pub fn chatterino() -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|d| d.join("chatterino")).find(|p| p.is_file())
}

/// Opens `login`'s chat: in Chatterino, else Twitch's popout chat in the browser. A Chatterino
/// that won't start says so in a toast.
pub fn open(s: &mut App, login: &str) {
    let Some(exe) = chatterino() else {
        ghost_module_twitch::open_url(&popout(login));
        return;
    };
    let started = Command::new(exe)
        .args(["-c", login])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        // Reap it on a thread: a second launch hands the channel to the running Chatterino and
        // exits at once, and an unreaped child stays a zombie.
        .map(|mut child| drop(std::thread::spawn(move || child.wait())));
    if let Err(e) = started {
        s.show_toast(format!("Couldn't open Chatterino ({e})."));
    }
}

/// Twitch's popout chat for `login`.
pub fn popout(login: &str) -> String {
    format!("https://www.twitch.tv/popout/{login}/chat?popout=")
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_popout_is_twitchs_chat_for_the_channel() {
        assert_eq!(super::popout("hutchmf"), "https://www.twitch.tv/popout/hutchmf/chat?popout=");
    }
}
