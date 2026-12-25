//! What this build says it is: its version, its channels and what changed. All but
//! [`BuildInfo::this`] takes these as values, so tests and scenes can show any kind of build.

use ghost_update::{Channel, Version};

/// The build's `GHOST_TV_CHANNEL` (`dev` for debug builds and `scripts/dev`): it isn't shipped.
/// Not the update channel, which the version alone decides.
pub fn channel() -> Option<&'static str> {
    channel_for(option_env!("GHOST_TV_CHANNEL"), cfg!(debug_assertions))
}

/// A shipped build is a release build without `GHOST_TV_CHANNEL`: it has no channel.
pub const fn channel_for(built: Option<&'static str>, debug_build: bool) -> Option<&'static str> {
    match built {
        Some(c) if !c.is_empty() => Some(c),
        _ if debug_build => Some("dev"),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BuildInfo {
    pub version: &'static str,
    /// As [`channel`].
    pub channel: Option<&'static str>,
    /// Which builds it updates to.
    pub updates: Channel,
    /// One line on what changed (`GHOST_TV_CHANGE` at build time).
    pub change: Option<&'static str>,
}

impl BuildInfo {
    pub fn this() -> Self {
        Self::of(env!("CARGO_PKG_VERSION"), channel(), option_env!("GHOST_TV_CHANGE"))
    }

    pub fn of(version: &'static str, channel: Option<&'static str>, change: Option<&'static str>) -> Self {
        Self { version, channel, updates: Channel::of_build(version), change: change.map(str::trim).filter(|c| !c.is_empty()) }
    }

    /// The version as people say it: `dev-34`, `0.1.0`.
    pub fn short(&self) -> String {
        Version::parse(self.version).map_or_else(|_| self.version.to_owned(), |v| v.short())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_release_build_without_a_channel_is_shipped() {
        assert_eq!(channel_for(None, false), None);
        assert_eq!(channel_for(Some(""), false), None, "blank counts as unset");
        assert_eq!(channel_for(None, true), Some("dev"));
        assert_eq!(channel_for(Some("dry-run"), false), Some("dry-run"));
        assert_eq!(channel_for(Some("dev"), false), Some("dev"), "scripts/dev --release");
    }

    #[test]
    fn the_version_alone_decides_the_update_channel() {
        let of = |version, channel| BuildInfo::of(version, channel, None);
        assert_eq!((of("0.1.0", None).updates, of("0.1.0", None).short()), (Channel::Stable, "0.1.0".into()));
        assert_eq!((of("0.0.0-dev-34", None).updates, of("0.0.0-dev-34", None).short()), (Channel::Dev, "dev-34".into()));
        assert_eq!((of("0.0.0-dev-35-test", None).updates, of("0.0.0-dev-35-test", None).short()), (Channel::Dev, "dev-35-test".into()));
        assert_eq!(of("0.1.0", Some("dev")).updates, Channel::Stable, "a local build's channel isn't the dev update channel");
    }

    #[test]
    fn a_blank_change_is_no_change() {
        let change = |text| BuildInfo::of("0.0.0-dev-34", None, text).change;
        assert_eq!(change(Some(" fix: a thing (#32)\n")), Some("fix: a thing (#32)"));
        assert_eq!(change(Some("  ")), None);
        assert_eq!(change(None), None);
    }
}
