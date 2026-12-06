//! What a signed list's entry does to one tool, as pure logic over what is installed.
//!
//! Versions only go forward: a list's version is taken only when it is newer than both the
//! version in use and the shipped one. A list entry marked `rollback` is the exception: it moves
//! the tool to exactly that version (the shipped one if they match), even an older one, and pins
//! it there until a later list moves it on. A version whose archive failed its start-up check
//! here isn't taken again while that failure lasts; a rollback to one goes to the shipped copy,
//! never staying on the version it rolls back from.

use ghost_sys::managed::{Pointer, ToolVersion};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Plan {
    Keep,
    /// Download it if needed, then point at it.
    Install { version: ToolVersion, pinned: bool },
    /// Point at nothing: the shipped copy runs.
    UseShipped,
}

/// `pointer.current` must be a version that is installed and verified (clear it otherwise).
/// `failed`: this version, from the list's archive, failed its start-up check here.
pub fn plan(version: &ToolVersion, rollback: bool, shipped: Option<&ToolVersion>, pointer: &Pointer, failed: bool) -> Plan {
    let current = pointer.current.as_ref();
    if rollback {
        if failed || shipped == Some(version) {
            return if *pointer == Pointer::default() { Plan::Keep } else { Plan::UseShipped };
        }
        if current == Some(version) && pointer.pinned {
            return Plan::Keep;
        }
        return Plan::Install { version: version.clone(), pinned: true };
    }
    if failed {
        return Plan::Keep;
    }
    if shipped.is_some_and(|s| version <= s) {
        // A rollback pin ends once the list is back at or below the shipped version.
        return if pointer.pinned { Plan::UseShipped } else { Plan::Keep };
    }
    match current {
        Some(c) if c == version && !pointer.pinned => Plan::Keep,
        Some(c) if version < c && !pointer.pinned => Plan::Keep,
        _ => Plan::Install { version: version.clone(), pinned: false },
    }
}

/// The pointer once `version` is in place: the version before it stays as the fallback, except
/// after a rollback, whose fallback is the shipped copy (not the version rolled back from).
pub fn moved_to(pointer: &Pointer, version: &ToolVersion, pinned: bool) -> Pointer {
    let previous = if pinned { None } else { pointer.current.clone().filter(|c| c != version).or_else(|| pointer.previous.clone().filter(|p| p != version)) };
    Pointer { current: Some(version.clone()), previous, pinned }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> ToolVersion {
        ToolVersion::parse(s).unwrap()
    }

    fn at(current: Option<&str>, pinned: bool) -> Pointer {
        Pointer { current: current.map(v), previous: None, pinned }
    }

    fn install(s: &str, pinned: bool) -> Plan {
        Plan::Install { version: v(s), pinned }
    }

    #[test]
    fn only_forward_without_a_rollback() {
        let shipped = v("2026.11.23");
        let s = Some(&shipped);
        assert_eq!(plan(&v("2026.12.01"), false, s, &at(None, false), false), install("2026.12.01", false), "newer than shipped");
        assert_eq!(plan(&v("2026.11.23"), false, s, &at(None, false), false), Plan::Keep, "the shipped version itself");
        assert_eq!(plan(&v("2026.11.01"), false, s, &at(None, false), false), Plan::Keep, "older than shipped");
        assert_eq!(plan(&v("2026.12.01"), false, s, &at(Some("2026.12.01"), false), false), Plan::Keep, "already in use");
        assert_eq!(plan(&v("2026.12.05"), false, s, &at(Some("2026.12.01"), false), false), install("2026.12.05", false));
        assert_eq!(plan(&v("2026.12.01"), false, s, &at(Some("2026.12.05"), false), false), Plan::Keep, "no downgrade");
        assert_eq!(plan(&v("2026.12.05"), false, None, &at(None, false), false), install("2026.12.05", false), "no shipped copy known");
        assert_eq!(plan(&v("2026.12.05"), false, s, &at(None, false), true), Plan::Keep, "failed here before");
    }

    #[test]
    fn a_rollback_moves_back_and_pins_until_a_later_list_moves_on() {
        let shipped = v("2026.11.23");
        let s = Some(&shipped);
        let bad = at(Some("2026.12.05"), false);
        assert_eq!(plan(&v("2026.12.01"), true, s, &bad, false), install("2026.12.01", true), "back to a good managed version");
        assert_eq!(plan(&v("2026.11.23"), true, s, &bad, false), Plan::UseShipped, "back to the shipped one");
        assert_eq!(plan(&v("2026.11.01"), true, s, &bad, false), install("2026.11.01", true), "even below the shipped one");
        assert_eq!(plan(&v("2026.12.01"), true, s, &at(Some("2026.12.01"), true), false), Plan::Keep, "already there");
        assert_eq!(plan(&v("2026.11.23"), true, s, &Pointer::default(), false), Plan::Keep, "already on the shipped one");
        // The pin lasts while the list repeats it, and ends with the next ordinary list.
        let pinned = at(Some("2026.11.01"), true);
        assert_eq!(plan(&v("2026.11.01"), true, s, &pinned, false), Plan::Keep);
        assert_eq!(plan(&v("2026.12.09"), false, s, &pinned, false), install("2026.12.09", false));
        assert_eq!(plan(&v("2026.11.23"), false, s, &pinned, false), Plan::UseShipped, "back at the shipped version");
        assert_eq!(plan(&v("2026.12.01"), false, s, &at(Some("2026.12.01"), true), false), install("2026.12.01", false), "unpinned in place");
    }

    #[test]
    fn the_fallback_is_the_version_before() {
        let p = Pointer { current: Some(v("2")), previous: Some(v("1")), pinned: false };
        assert_eq!(moved_to(&p, &v("3"), false), Pointer { current: Some(v("3")), previous: Some(v("2")), pinned: false });
        assert_eq!(moved_to(&p, &v("2"), false), Pointer { current: Some(v("2")), previous: Some(v("1")), pinned: false }, "unchanged");
        assert_eq!(moved_to(&p, &v("1"), true), Pointer { current: Some(v("1")), previous: None, pinned: true }, "a rollback falls back to the shipped copy");
    }

    #[test]
    fn a_rollback_to_a_failed_version_goes_to_the_shipped_copy() {
        let shipped = v("2026.11.23");
        let s = Some(&shipped);
        let bad = at(Some("2026.12.05"), false);
        assert_eq!(plan(&v("2026.12.01"), true, s, &bad, true), Plan::UseShipped, "never stays on the bad version");
        assert_eq!(plan(&v("2026.12.01"), true, s, &Pointer::default(), true), Plan::Keep, "already on the shipped copy");
        assert_eq!(plan(&v("2026.12.01"), true, None, &bad, true), Plan::UseShipped, "no shipped version known: still off the bad one");
    }
}
