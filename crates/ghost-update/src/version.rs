//! Release versions. Updates only go forward, by semver precedence (build metadata ignored).

use std::cmp::Ordering;
use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version(semver::Version);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VersionError {
    pub text: String,
    pub reason: String,
}

impl fmt::Display for VersionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "\"{}\" isn't a version like 0.1.0 ({})", self.text, self.reason)
    }
}

impl std::error::Error for VersionError {}

impl Version {
    pub fn parse(text: &str) -> Result<Self, VersionError> {
        let trimmed = text.trim();
        let bare = trimmed.strip_prefix('v').unwrap_or(trimmed);
        semver::Version::parse(bare).map(Self).map_err(|e| VersionError { text: text.to_owned(), reason: e.to_string() })
    }

    pub fn precedence(&self, other: &Self) -> Ordering {
        self.0.cmp_precedence(&other.0)
    }

    pub fn newer_than(&self, other: &Self) -> bool {
        self.precedence(other) == Ordering::Greater
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn v(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    #[test]
    fn parses_with_or_without_a_v() {
        assert_eq!(v("v0.1.0"), v("0.1.0"));
        assert_eq!(v(" 1.2.3 ").to_string(), "1.2.3");
        assert!(Version::parse("1.2").is_err());
        assert!(Version::parse("").is_err());
        assert!(Version::parse("latest").unwrap_err().to_string().contains("isn't a version"));
    }

    #[test]
    fn only_later_versions_are_newer() {
        assert!(v("0.1.1").newer_than(&v("0.1.0")));
        assert!(v("0.2.0").newer_than(&v("0.1.9")));
        assert!(v("1.0.0").newer_than(&v("1.0.0-rc.1")), "a release is newer than its pre-release");
        assert!(!v("0.1.0").newer_than(&v("0.1.0")), "the same version isn't an update");
        assert!(!v("0.1.0").newer_than(&v("0.1.1")), "never a downgrade");
        assert!(!v("0.1.0+build.2").newer_than(&v("0.1.0+build.1")), "build metadata doesn't count");
    }

    fn version() -> impl Strategy<Value = (u64, u64, u64)> {
        (0u64..1000, 0u64..1000, 0u64..1000)
    }

    proptest! {
        #[test]
        fn round_trips((major, minor, patch) in version(), prefixed in any::<bool>()) {
            let text = format!("{}{major}.{minor}.{patch}", if prefixed { "v" } else { "" });
            let parsed = Version::parse(&text).unwrap();
            prop_assert_eq!(parsed.to_string(), format!("{major}.{minor}.{patch}"));
        }

        /// A strict order: never both ways, never for equal versions.
        #[test]
        fn newer_is_strict(a in version(), b in version()) {
            let (va, vb) = (v(&format!("{}.{}.{}", a.0, a.1, a.2)), v(&format!("{}.{}.{}", b.0, b.1, b.2)));
            prop_assert_eq!(va.newer_than(&vb), a > b);
            prop_assert!(!(va.newer_than(&vb) && vb.newer_than(&va)));
        }

        #[test]
        fn garbage_is_refused(text in "[a-z ./-]{0,12}") {
            prop_assert!(Version::parse(&text).is_err());
        }
    }
}
