//! When the tools list is checked: a while after launch, then once a day; after a failure sooner,
//! backing off from 15 minutes, never later than the daily check.

use std::time::Duration;

pub const FIRST_CHECK: Duration = Duration::from_secs(20);
pub const INTERVAL: Duration = Duration::from_secs(24 * 3600);
pub const RETRY: Duration = Duration::from_secs(15 * 60);

/// The wait before the next check, after `failures` failed checks in a row (0: the last worked).
pub fn next_check(failures: u32, interval: Duration, retry: Duration) -> Duration {
    if failures == 0 {
        return interval;
    }
    let factor = 1u32.checked_shl(failures.saturating_sub(1).min(16)).unwrap_or(u32::MAX);
    retry.saturating_mul(factor).min(interval)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daily_and_backing_off_after_failures() {
        let next = |n| next_check(n, INTERVAL, RETRY).as_secs() / 60;
        assert_eq!(next(0), 24 * 60);
        assert_eq!([next(1), next(2), next(3), next(4), next(5), next(6)], [15, 30, 60, 120, 240, 480]);
        assert_eq!(next(7), 960);
        assert_eq!(next(8), 24 * 60, "never later than the daily check");
        assert_eq!(next(u32::MAX), 24 * 60);
    }
}