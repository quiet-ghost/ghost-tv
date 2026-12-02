//! The widgets YouTube and Twitch pages share (docs/architecture-plan.md §4): the card grid
//! ([`grid`]: columns, rows keyed by place, the paging row, skeletons), the video [`card`] and
//! round channel [`avatar`]s. They draw what they're given and call their owner's handlers
//! ([`card::Cards`], [`grid::More`]); no service's state is read here.

#![forbid(unsafe_code)]

pub mod avatar;
pub mod card;
pub mod grid;
