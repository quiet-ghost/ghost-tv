//! The shared player (docs/architecture-plan.md §4): libmpv's [`Playback`] engine, the
//! [`Source`]s that open a video or stream for it (yt-dlp's URLs, Streamlink's pipe), and the
//! session around them: what's playing ([`NowPlaying`]), where it shows ([`Dock`]), how it
//! starts ([`Start`]), and a live stream's clock ([`LiveClock`]).
//!
//! No platform calls of its own: mpv-surface hands a relay's pipe to mpv (`Player::load_pipe`),
//! so nothing here needs `unsafe`.

#![forbid(unsafe_code)]

mod engine;
mod live;
mod session;
mod source;
mod stream;

pub use engine::{Playback, mpv_options};
pub use live::{Dvr, LIVE_SLACK, LiveClock};
pub use media_core::Quality;
pub use mpv_surface::{Moment, Native, Phase, Refusal, Unusable};
pub use session::{Advanced, Controls, Dock, NowPlaying, PlayerView, Start, Tick, buffered_bar, look_again};
pub use source::{Opened, Pipe, PlayError, Source};
pub use stream::Stream;
