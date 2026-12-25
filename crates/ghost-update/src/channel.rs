//! Which releases a build follows, and where they're published. Its version alone decides:
//! `0.0.0-dev-…` is the dev channel (a numbered build per merge), anything else stable. No setting
//! or variable switches it, so a build can't be talked into the other channel's updates.

use std::time::Duration;

use crate::keys;
use crate::version::Version;

/// How a dev build's version starts.
pub(crate) const DEV_PREFIX: &str = "0.0.0-dev-";

const STABLE_FEED: &str = "https://github.com/quiet-ghost/ghost-tv/releases/latest/download/stable.json";
/// A file on its own branch: it moves only once the release it names is complete.
const DEV_POINTER: &str = "https://raw.githubusercontent.com/quiet-ghost/ghost-tv/dev-channel/latest";
const DEV_RELEASES: &str = "https://github.com/quiet-ghost/ghost-tv/releases/download/";

/// Merges come in all day, and whoever runs a dev build wants the last one.
const DEV_INTERVAL: Duration = Duration::from_secs(30 * 60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel {
    Stable,
    Dev,
}

/// The channel of the workspace's version.
pub const THIS_BUILD: Channel = Channel::of_build(env!("CARGO_PKG_VERSION"));

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// One signed feed at a fixed address.
    Feed(String),
    /// `pointer` names the newest build's number N; its feed is `<releases>dev-N/dev.json`, so
    /// `releases` ends with "/".
    Pointer { pointer: String, releases: String },
}

impl Channel {
    pub const fn of_build(version: &str) -> Self {
        // Byte by byte: `str::starts_with` isn't `const`.
        let (version, prefix) = (version.as_bytes(), DEV_PREFIX.as_bytes());
        if version.len() < prefix.len() {
            return Channel::Stable;
        }
        let mut i = 0;
        while i < prefix.len() {
            if version[i] != prefix[i] {
                return Channel::Stable;
            }
            i += 1;
        }
        Channel::Dev
    }

    /// The signed feed's `channel`.
    pub const fn name(self) -> &'static str {
        match self {
            Channel::Stable => "stable",
            Channel::Dev => "dev",
        }
    }

    /// Where to get a build by hand.
    pub const fn releases_url(self) -> &'static str {
        match self {
            // Keeps working when the repository is re-created public: same owner and name.
            Channel::Stable => "https://github.com/quiet-ghost/ghost-tv/releases/latest",
            // Not "latest", which is the newest stable release.
            Channel::Dev => "https://github.com/quiet-ghost/ghost-tv/releases",
        }
    }

    /// Between timed checks.
    pub const fn interval(self) -> Duration {
        match self {
            Channel::Stable => crate::service::INTERVAL,
            Channel::Dev => DEV_INTERVAL,
        }
    }

    /// Both of this channel's public keys are compiled in.
    pub const fn keys_built_in(self) -> bool {
        match self {
            Channel::Stable => keys::BUILT_IN,
            Channel::Dev => keys::DEV_BUILT_IN,
        }
    }

    /// The published addresses.
    pub fn source(self) -> Source {
        match self {
            Channel::Stable => Source::Feed(STABLE_FEED.to_owned()),
            Channel::Dev => Source::Pointer { pointer: DEV_POINTER.to_owned(), releases: DEV_RELEASES.to_owned() },
        }
    }

    /// A debug build's test server: stable takes the feed's address, dev a base folder laid out as
    /// published (`latest`, `dev-N/dev.json`).
    pub fn test_source(self, address: &str) -> Source {
        match self {
            Channel::Stable => Source::Feed(address.to_owned()),
            Channel::Dev => {
                let base = address.trim_end_matches('/');
                Source::Pointer { pointer: format!("{base}/latest"), releases: format!("{base}/") }
            }
        }
    }

    /// Whether this channel's feed may name `version`. A test build is never published.
    pub fn offers(self, version: &Version) -> bool {
        match self {
            Channel::Stable => version.channel() == Channel::Stable,
            Channel::Dev => version.channel() == Channel::Dev && !version.is_test(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    #[test]
    fn the_version_alone_decides() {
        for dev in ["0.0.0-dev-1", "0.0.0-dev-34", "0.0.0-dev-35-test"] {
            assert_eq!(Channel::of_build(dev), Channel::Dev, "{dev}");
        }
        for stable in ["0.0.0", "0.0.1", "0.1.0", "1.0.0-dev-1", "0.0.0-dev", "0.0.0-dev.1", "0.0.0-devel", ""] {
            assert_eq!(Channel::of_build(stable), Channel::Stable, "{stable}");
        }
        assert_eq!(THIS_BUILD, Version::parse(env!("CARGO_PKG_VERSION")).unwrap().channel());
    }

    #[test]
    fn each_channel_offers_only_its_own_kind() {
        assert!(Channel::Stable.offers(&v("0.1.0")) && Channel::Stable.offers(&v("0.0.1-rc.1")));
        assert!(!Channel::Stable.offers(&v("0.0.0-dev-40")) && !Channel::Stable.offers(&v("0.0.0-dev-40-test")));
        assert!(Channel::Dev.offers(&v("0.0.0-dev-40")));
        assert!(!Channel::Dev.offers(&v("0.1.0")) && !Channel::Dev.offers(&v("0.0.0-dev-40-test")));
    }

    #[test]
    fn the_published_addresses() {
        assert_eq!(Channel::Stable.source(), Source::Feed("https://github.com/quiet-ghost/ghost-tv/releases/latest/download/stable.json".into()));
        assert_eq!(
            Channel::Dev.source(),
            Source::Pointer {
                pointer: "https://raw.githubusercontent.com/quiet-ghost/ghost-tv/dev-channel/latest".into(),
                releases: "https://github.com/quiet-ghost/ghost-tv/releases/download/".into(),
            }
        );
        assert_eq!(Channel::Stable.test_source("http://127.0.0.1:1/stable.json"), Source::Feed("http://127.0.0.1:1/stable.json".into()));
        let dev = Source::Pointer { pointer: "http://127.0.0.1:1/feed/latest".into(), releases: "http://127.0.0.1:1/feed/".into() };
        assert_eq!(Channel::Dev.test_source("http://127.0.0.1:1/feed"), dev);
        assert_eq!(Channel::Dev.test_source("http://127.0.0.1:1/feed/"), dev);
        assert_eq!((Channel::Stable.name(), Channel::Dev.name()), ("stable", "dev"));
        assert_eq!((Channel::Stable.interval().as_secs(), Channel::Dev.interval().as_secs()), (6 * 3600, 30 * 60));
        assert_eq!((Channel::Stable.keys_built_in(), Channel::Dev.keys_built_in()), (keys::BUILT_IN, keys::DEV_BUILT_IN));
    }
}
