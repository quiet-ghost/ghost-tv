//! What a read-back frame looks like at a glance, for checks that a clip really plays.

/// Glances [`crate::Stats`] keeps between two [`crate::Player::take_stats`]: an embedder that never takes them
/// doesn't hold a glance for every frame of a session.
pub const GLANCES_KEPT: usize = 1024;

/// A frame read back, at a glance: a few samples, enough to tell a picture from black and one
/// picture from the next.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glance {
    /// The brightest channel of the sampled pixels.
    pub brightest: u8,
    /// A hash of the samples.
    pub digest: u64,
}

impl Glance {
    /// Nothing brighter than a few code values above black.
    pub fn black(&self) -> bool {
        self.brightest <= 8
    }

    /// For headless checks of a clip that moves every frame: the frames read back show a picture,
    /// the frames after the first picture aren't all black, and at least half of them differ
    /// from the frame before (a few repeat, as when mpv redraws). Returns how many differ; an
    /// error says which part failed.
    pub fn check_moving(glances: &[Glance]) -> Result<usize, String> {
        let Some(first) = glances.iter().position(|g| !g.black()) else {
            return Err(format!("all {} frames read back were black", glances.len()));
        };
        let after = &glances[first + 1..];
        if after.is_empty() {
            return Err(format!("only the last of {} frames read back showed a picture", glances.len()));
        }
        if after.iter().all(Glance::black) {
            return Err(format!("the {} frames read back after the first picture were all black", after.len()));
        }
        let changed = glances[first..].windows(2).filter(|w| w[0].digest != w[1].digest).count();
        if changed * 2 < after.len() {
            return Err(format!("only {changed} of the {} frames read back after the first picture differed from the frame before", after.len()));
        }
        Ok(changed)
    }
}
