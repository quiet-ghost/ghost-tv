//! Release versions. Updates only go forward. Releases order by semver precedence (build metadata
//! ignored); dev builds (`0.0.0-dev-N`) order by their number, a test build just below its number,
//! and every one of them below every release.

use std::cmp::Ordering;
use std::fmt;

use crate::channel::{Channel, DEV_PREFIX};
use crate::tools::pointer::{self, PointerError};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version(Kind);

/// Dev builds are apart because semver compares "dev-9" and "dev-10" as text.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Kind {
    Dev { number: u64, test: bool },
    Release(semver::Version),
}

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
        let kind = match bare.strip_prefix(DEV_PREFIX) {
            // Never left to semver, which would take any suffix and order it as text.
            Some(rest) => dev_build(rest),
            None => semver::Version::parse(bare).map(Kind::Release).map_err(|e| e.to_string()),
        };
        kind.map(Self).map_err(|reason| VersionError { text: text.to_owned(), reason })
    }

    /// The channel build `number`.
    pub fn dev(number: u64) -> Self {
        Self(Kind::Dev { number, test: false })
    }

    pub fn channel(&self) -> Channel {
        match self.0 {
            Kind::Dev { .. } => Channel::Dev,
            Kind::Release(_) => Channel::Stable,
        }
    }

    pub(crate) fn is_test(&self) -> bool {
        matches!(self.0, Kind::Dev { test: true, .. })
    }

    /// As people say it: `dev-34`, `dev-35-test`, `0.1.0`.
    pub fn short(&self) -> String {
        match &self.0 {
            Kind::Dev { number, test } => format!("dev-{number}{}", if *test { "-test" } else { "" }),
            Kind::Release(v) => v.to_string(),
        }
    }

    pub fn precedence(&self, other: &Self) -> Ordering {
        match (&self.0, &other.0) {
            (Kind::Release(a), Kind::Release(b)) => a.cmp_precedence(b),
            // `b` against `a`: the test build of a number is below the channel's.
            (Kind::Dev { number: a, test: a_test }, Kind::Dev { number: b, test: b_test }) => a.cmp(b).then(b_test.cmp(a_test)),
            (Kind::Dev { .. }, Kind::Release(_)) => Ordering::Less,
            (Kind::Release(_), Kind::Dev { .. }) => Ordering::Greater,
        }
    }

    pub fn newer_than(&self, other: &Self) -> bool {
        self.precedence(other) == Ordering::Greater
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Kind::Dev { .. } => write!(f, "0.0.0-{}", self.short()),
            Kind::Release(v) => v.fmt(f),
        }
    }
}

/// What follows `0.0.0-dev-`: the number, and `-test` on a build that's never published.
fn dev_build(rest: &str) -> Result<Kind, String> {
    const SHAPE: &str = "a dev build is 0.0.0-dev-N or 0.0.0-dev-N-test, with nothing after";
    let (digits, test) = rest.strip_suffix("-test").map_or((rest, false), |digits| (digits, true));
    // The pointer's reader also takes a final newline, which a version hasn't.
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(SHAPE.to_owned());
    }
    let number = pointer::parse(digits.as_bytes()).map_err(|e| match e {
        PointerError::Empty | PointerError::NotDigits => SHAPE.to_owned(),
        PointerError::LeadingZero => "its build number starts with 0".to_owned(),
        PointerError::TooHigh => format!("its build number is too high: {e}"),
    })?;
    Ok(Kind::Dev { number, test })
}

/// Whether `said`, what `--version` printed, starts with the line `ghost-tv <version>` (a channel
/// may follow).
pub(crate) fn answers(said: &str, version: &Version) -> Result<(), String> {
    let line = said.trim().lines().next().unwrap_or_default().trim_end();
    let named = line.strip_prefix("ghost-tv ").and_then(|rest| rest.split_whitespace().next()).and_then(|v| Version::parse(v).ok());
    match named {
        Some(v) if v.precedence(version) == Ordering::Equal => Ok(()),
        _ => Err(format!("--version printed {line:?}, not ghost-tv {version}")),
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

    #[test]
    fn dev_builds_read_as_exactly_one_shape() {
        assert_eq!(v("0.0.0-dev-34"), Version::dev(34));
        assert_eq!(v(" v0.0.0-dev-34\n"), Version::dev(34), "trimmed, with or without a v, as any version");
        assert_eq!((v("0.0.0-dev-35-test").to_string(), v("0.0.0-dev-35-test").short()), ("0.0.0-dev-35-test".into(), "dev-35-test".into()));
        assert_eq!((Version::dev(34).to_string(), Version::dev(34).short(), v("0.1.0").short()), ("0.0.0-dev-34".into(), "dev-34".into(), "0.1.0".into()));
        assert_eq!(v("0.0.0-dev-100000000000"), Version::dev(100_000_000_000), "the pointer's bound");
        assert_eq!((Version::dev(1).channel(), v("0.1.0").channel()), (Channel::Dev, Channel::Stable));
        for (text, reason) in [
            ("0.0.0-dev-", "nothing after"),
            ("0.0.0-dev--test", "nothing after"),
            ("0.0.0-dev-x", "nothing after"),
            ("0.0.0-dev-1.2", "nothing after"),
            ("0.0.0-dev-1+build", "nothing after"),
            ("0.0.0-dev-1-test+build", "nothing after"),
            ("0.0.0-dev-1-rc", "nothing after"),
            ("0.0.0-dev-1-test-test", "nothing after"),
            ("0.0.0-dev-1\n-test", "nothing after"),
            ("0.0.0-dev-1e3", "nothing after"),
            ("0.0.0-dev-0", "starts with 0"),
            ("0.0.0-dev-007", "starts with 0"),
            ("0.0.0-dev-100000000001", "too high"),
            ("0.0.0-dev-99999999999999999999", "too high"),
        ] {
            let error = Version::parse(text).unwrap_err().to_string();
            assert!(error.contains(reason), "{text:?}: {error}");
        }
    }

    #[test]
    fn dev_builds_order_by_number_below_every_release() {
        assert!(v("0.0.0-dev-10").newer_than(&v("0.0.0-dev-9")), "numbers, not text");
        assert!(v("0.0.0-dev-9").newer_than(&v("0.0.0-dev-9-test")));
        assert!(v("0.0.0-dev-9-test").newer_than(&v("0.0.0-dev-8")));
        assert!(!v("0.0.0-dev-9").newer_than(&v("0.0.0-dev-9")));
        for release in ["0.0.0", "0.0.0-alpha", "0.0.1-rc.1", "0.1.0"] {
            assert!(v(release).newer_than(&v("0.0.0-dev-100000000000")), "{release}");
            assert!(!v("0.0.0-dev-100000000000").newer_than(&v(release)), "{release}");
        }
    }

    #[test]
    fn a_version_answer_is_its_first_line() {
        let version = Version::dev(33);
        for said in ["ghost-tv 0.0.0-dev-33\n", "ghost-tv 0.0.0-dev-33 (ci)\r\nmore\n"] {
            assert_eq!(answers(said, &version), Ok(()), "{said:?}");
        }
        for said in ["", "ghost-tv 0.0.0-dev-33-test", "ghost-tv 0.0.0-dev-3", "warning\nghost-tv 0.0.0-dev-33", "0.0.0-dev-33"] {
            assert!(answers(said, &version).is_err(), "{said:?}");
        }
    }

    const MAX_NUMBER: u64 = 100_000_000_000;

    fn number() -> impl Strategy<Value = u64> {
        prop_oneof![1u64..200, 1u64..=MAX_NUMBER]
    }

    fn dev(number: u64, test: bool) -> Version {
        v(&format!("0.0.0-dev-{number}{}", if test { "-test" } else { "" }))
    }

    /// Few enough values that equal pairs come up.
    fn any_version() -> impl Strategy<Value = Version> {
        prop_oneof![
            (1u64..6, any::<bool>()).prop_map(|(n, test)| dev(n, test)),
            (0u64..3, 0u64..3, 0u64..3, prop::option::of("(alpha|rc)\\.[1-3]")).prop_map(|(major, minor, patch, pre)| {
                let pre = pre.map(|p| format!("-{p}")).unwrap_or_default();
                v(&format!("{major}.{minor}.{patch}{pre}"))
            }),
        ]
    }

    proptest! {
        #[test]
        fn dev_order_is_numeric(a in number(), b in number()) {
            prop_assert_eq!(dev(a, false).precedence(&dev(b, false)), a.cmp(&b));
            prop_assert_eq!(dev(a, true).precedence(&dev(b, true)), a.cmp(&b));
        }

        #[test]
        fn a_test_build_sits_between_the_number_before_and_its_own(n in 2u64..=MAX_NUMBER) {
            prop_assert!(dev(n, false).newer_than(&dev(n, true)));
            prop_assert!(dev(n, true).newer_than(&dev(n - 1, false)));
        }

        #[test]
        fn every_release_is_newer_than_every_dev_build(n in number(), test in any::<bool>(), (major, minor, patch) in version()) {
            for release in [format!("{major}.{minor}.{patch}"), format!("{major}.{minor}.{patch}-rc.1"), "0.0.0".to_owned(), "0.0.1-rc.1".to_owned()] {
                prop_assert!(v(&release).newer_than(&dev(n, test)), "{}", release);
                prop_assert!(!dev(n, test).newer_than(&v(&release)), "{}", release);
            }
        }

        #[test]
        fn the_order_is_total_over_both_kinds(a in any_version(), b in any_version(), c in any_version()) {
            prop_assert_eq!(a.precedence(&b), b.precedence(&a).reverse());
            prop_assert_eq!(a.precedence(&b) == Ordering::Equal, a == b);
            prop_assert!(!(a.newer_than(&b) && b.newer_than(&a)));
            if a.precedence(&b) != Ordering::Greater && b.precedence(&c) != Ordering::Greater {
                prop_assert!(a.precedence(&c) != Ordering::Greater, "{} <= {} <= {}", a, b, c);
            }
        }

        #[test]
        fn dev_builds_round_trip(n in number(), test in any::<bool>()) {
            let parsed = dev(n, test);
            prop_assert_eq!(Version::parse(&parsed.to_string()), Ok(parsed.clone()));
            prop_assert_eq!(parsed.to_string(), format!("0.0.0-{}", parsed.short()));
        }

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
