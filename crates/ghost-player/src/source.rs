//! Where a video or stream comes from: something that opens a card's item at a height for mpv.

use crate::Stream;
use media_core::Video;

/// The read end of a relay's pipe, owned (closed on drop unless handed to mpv).
#[cfg(unix)]
pub type Pipe = std::os::fd::OwnedFd;
/// The read end of a relay's pipe, owned (mpv reads it as a handle on Windows).
#[cfg(windows)]
pub type Pipe = std::os::windows::io::OwnedHandle;

/// Opens what a card plays, for the player. YouTube's yt-dlp resolver hands back URLs; Twitch's
/// Streamlink relays the stream into a pipe it keeps filling (`Relay`: the running relay, which
/// lives as long as the pipe is read).
pub trait Source {
    /// What keeps a relayed pipe filled (`std::convert::Infallible` for sources that only give URLs).
    type Relay;

    /// Opens `item` at the best height under `cap` (`None`: the best there is), now: without
    /// blocking on the network (a source that resolves in the background says [`PlayError::Pending`]).
    fn open(&self, item: &Video, cap: Option<u32>) -> Result<Opened<Self::Relay>, PlayError>;
}

/// What a [`Source`] opened.
pub enum Opened<R> {
    /// URLs for mpv to fetch (from [`Stream::ready_at`]).
    Url(Stream),
    /// The read end of a pipe the relay fills (Streamlink writes into it).
    Pipe(Pipe, R),
}

/// Why a [`Source`] couldn't open an item now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlayError {
    /// Still being worked out in the background: ask again when the window wakes.
    Pending,
    /// It can't play; the message says why and what to do, for the watch page.
    Failed(String),
}
