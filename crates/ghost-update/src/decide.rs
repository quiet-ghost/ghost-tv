//! Whether to update, and how. Off by default: notify, and the Update button does the rest. On:
//! fetch in the background. A version that was rolled back is offered, never fetched by itself.
//!
//! Adapted from opencode-rune's `features/updater` (MIT, see `LICENSE.opencode-rune`).

use crate::feed::{Feed, Target};
use crate::version::Version;

/// Fixed per install, so raising a rollout only adds installs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bucket(u8);

impl Bucket {
    pub fn new(n: u8) -> Option<Self> {
        (n < 100).then_some(Self(n))
    }

    /// 0 if randomness fails: that install just gets rollouts early.
    pub fn random() -> Self {
        use ring::rand::SecureRandom as _;
        let mut bytes = [0u8; 2];
        let n = ring::rand::SystemRandom::new().fill(&mut bytes).map_or(0, |()| u16::from_le_bytes(bytes) % 100);
        Self(u8::try_from(n).unwrap_or(0))
    }

    pub fn get(self) -> u8 {
        self.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    pub version: Version,
    pub target: Target,
    pub notes_url: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    UpToDate,
    Deferred { version: Version },
    NoBuild { version: Version },
    Update(Offer),
}

pub fn decide(feed: &Feed, running: &Version, target: &str, bucket: Bucket) -> Decision {
    if !feed.version.newer_than(running) {
        return Decision::UpToDate;
    }
    let version = feed.version.clone();
    let Some(t) = feed.targets.get(target) else {
        return Decision::NoBuild { version };
    };
    if !t.required && bucket.0 >= t.rollout_percent {
        return Decision::Deferred { version };
    }
    Decision::Update(Offer { version, target: t.clone(), notes_url: feed.notes_url.clone() })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    InPlace,
    Link,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Policy {
    /// Timed checks only; a check the person asks for runs either way.
    pub check: bool,
    pub auto: bool,
}

impl Default for Policy {
    fn default() -> Self {
        Self { check: true, auto: false }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Next {
    Nothing,
    Notify(Offer),
    Fetch(Offer),
    Link(Offer),
}

/// `refused`: a version that was rolled back, so never fetched by itself.
pub fn next(decision: &Decision, policy: Policy, method: Method, refused: Option<&Version>) -> Next {
    let Decision::Update(offer) = decision else {
        return Next::Nothing;
    };
    let offer = offer.clone();
    match method {
        Method::Link => Next::Link(offer),
        Method::InPlace if policy.auto && refused != Some(&offer.version) => Next::Fetch(offer),
        Method::InPlace => Next::Notify(offer),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::channel::Channel;
    use crate::feed::{Transport, parse};
    use proptest::prelude::*;

    const TARGET: &str = "linux-x86_64";

    fn feed(version: &str, rollout: u8, required: bool) -> Feed {
        parse(&serde_json::to_vec(&crate::feed::tests::json(version, rollout, required)).unwrap(), Transport::HttpsOnly, Channel::Stable).unwrap()
    }

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    fn bucket(n: u8) -> Bucket {
        Bucket::new(n).unwrap()
    }

    #[test]
    fn versions_only_go_forward() {
        assert_eq!(decide(&feed("0.1.0", 100, false), &v("0.1.0"), TARGET, bucket(0)), Decision::UpToDate);
        assert_eq!(decide(&feed("0.0.9", 100, true), &v("0.1.0"), TARGET, bucket(0)), Decision::UpToDate, "never a downgrade, required or not");
        assert!(matches!(decide(&feed("0.1.1", 100, false), &v("0.1.0"), TARGET, bucket(99)), Decision::Update(o) if o.version == v("0.1.1")));
    }

    #[test]
    fn a_platform_without_a_build_is_not_offered_one() {
        assert_eq!(decide(&feed("0.2.0", 100, false), &v("0.1.0"), "windows-x86_64", bucket(0)), Decision::NoBuild { version: v("0.2.0") });
    }

    #[test]
    fn rollout_reaches_its_share_and_required_reaches_all() {
        let f = feed("0.2.0", 30, false);
        assert!(matches!(decide(&f, &v("0.1.0"), TARGET, bucket(29)), Decision::Update(_)));
        assert_eq!(decide(&f, &v("0.1.0"), TARGET, bucket(30)), Decision::Deferred { version: v("0.2.0") });
        assert_eq!(decide(&feed("0.2.0", 0, false), &v("0.1.0"), TARGET, bucket(0)), Decision::Deferred { version: v("0.2.0") }, "0% reaches nobody");
        assert!(matches!(decide(&feed("0.2.0", 0, true), &v("0.1.0"), TARGET, bucket(99)), Decision::Update(_)), "required reaches everyone");
    }

    proptest! {
        /// Over every bucket, a rollout of p% reaches exactly p of the 100.
        #[test]
        fn rollout_share_is_exact(p in 0u8..=100) {
            let f = feed("0.2.0", p, false);
            let reached = (0..100).filter(|b| matches!(decide(&f, &v("0.1.0"), TARGET, bucket(*b)), Decision::Update(_))).count();
            prop_assert_eq!(reached, usize::from(p));
        }

        #[test]
        fn buckets_stay_under_100(n in any::<u8>()) {
            prop_assert_eq!(Bucket::new(n).is_some(), n < 100);
        }
    }

    #[test]
    fn random_buckets_are_in_range() {
        for _ in 0..200 {
            assert!(Bucket::random().get() < 100);
        }
    }

    fn update() -> Decision {
        decide(&feed("0.2.0", 100, false), &v("0.1.0"), TARGET, bucket(0))
    }

    #[test]
    fn off_only_notifies_and_on_fetches_in_the_background() {
        let off = Policy { check: true, auto: false };
        let on = Policy { check: true, auto: true };
        assert!(matches!(next(&update(), off, Method::InPlace, None), Next::Notify(_)), "off by default: notify only");
        assert!(matches!(next(&update(), on, Method::InPlace, None), Next::Fetch(_)), "on: download and apply in the background");
        assert!(matches!(next(&update(), on, Method::Link, None), Next::Link(_)), "can't replace itself: the download page");
        assert!(matches!(next(&update(), off, Method::Link, None), Next::Link(_)));
        assert_eq!(next(&Decision::UpToDate, on, Method::InPlace, None), Next::Nothing);
        assert_eq!(next(&Decision::Deferred { version: v("0.2.0") }, on, Method::InPlace, None), Next::Nothing);
        assert!(Policy::default().check && !Policy::default().auto, "checks on, automatic updates off");
    }

    #[test]
    fn a_rolled_back_version_is_offered_not_fetched() {
        let on = Policy { check: true, auto: true };
        assert!(matches!(next(&update(), on, Method::InPlace, Some(&v("0.2.0"))), Next::Notify(_)));
        assert!(matches!(next(&update(), on, Method::InPlace, Some(&v("0.1.5"))), Next::Fetch(_)), "only that version");
    }
}
