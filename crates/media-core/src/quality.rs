//! The highest video height to play.

use serde::{Deserialize, Serialize};

/// The highest video height to play. `Auto` follows the player's size on screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Quality {
    #[default]
    Auto,
    P2160,
    P1440,
    P1080,
    P720,
    P480,
    P360,
}

/// Standard heights, highest first.
const HEIGHTS: [u32; 8] = [2160, 1440, 1080, 720, 480, 360, 240, 144];
/// Auto stops here: 1440p60 kept starting and seeking quickly on the connections tested, where 4K
/// stalled. Choose 2160p by hand for it.
const AUTO_MAX: u32 = 1440;

impl Quality {
    pub const ALL: [Quality; 7] =
        [Quality::Auto, Quality::P2160, Quality::P1440, Quality::P1080, Quality::P720, Quality::P480, Quality::P360];

    pub fn height(self) -> Option<u32> {
        match self {
            Quality::Auto => None,
            Quality::P2160 => Some(2160),
            Quality::P1440 => Some(1440),
            Quality::P1080 => Some(1080),
            Quality::P720 => Some(720),
            Quality::P480 => Some(480),
            Quality::P360 => Some(360),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Quality::Auto => "Auto",
            Quality::P2160 => "2160p (4K)",
            Quality::P1440 => "1440p",
            Quality::P1080 => "1080p",
            Quality::P720 => "720p",
            Quality::P480 => "480p",
            Quality::P360 => "360p",
        }
    }

    /// The height cap to pick formats with, given the player's height in device pixels. Auto takes
    /// the smallest standard height that fills the player, up to `AUTO_MAX`.
    pub fn cap(self, player_px: Option<u32>) -> u32 {
        match self.height() {
            Some(h) => h,
            None => {
                let fill = player_px.unwrap_or(AUTO_MAX);
                HEIGHTS.iter().rev().copied().find(|h| *h >= fill).unwrap_or(HEIGHTS[0]).min(AUTO_MAX)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_fills_the_player_up_to_1440p() {
        assert_eq!(Quality::Auto.cap(Some(700)), 720);
        assert_eq!(Quality::Auto.cap(Some(1152)), 1440);
        assert_eq!(Quality::Auto.cap(Some(2160)), 1440, "4K only when chosen");
        assert_eq!(Quality::Auto.cap(None), 1440);
        assert_eq!(Quality::P2160.cap(Some(300)), 2160);
    }
}
