//! Intents between modules (the kernel's `Shell::emit`): requests that whoever can take them does.

/// Open the chat of the Twitch channel `login`. The native chat module takes it once it exists
/// (and its experimental flag is on); otherwise the shell's fallback opens Chatterino, or the
/// channel's popout chat in the browser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenChat {
    pub login: String,
}
