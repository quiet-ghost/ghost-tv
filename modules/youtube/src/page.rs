//! YouTube's browse pages, and the feed on screen as the module's views read it.

use crate::protocol::{ChannelSort, ChannelTab, Playlist, Section, Sorting};
use media_core::{Paging, Video};

/// A YouTube page of videos (the app's back stack holds them among Twitch's).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Page {
    Section(Section),
    Search(String),
    /// One tab of a channel; the page's header comes separately (`YouTube::channel`).
    Channel { channel_id: String, tab: ChannelTab, sort: ChannelSort },
    Playlist { playlist_id: String, title: String },
}

impl Page {
    pub fn title(&self) -> String {
        match self {
            Page::Section(Section::Home) => "Home".into(),
            Page::Section(Section::Subscriptions) => "Subscriptions".into(),
            Page::Section(Section::Shorts) => "Shorts".into(),
            Page::Section(Section::History) => "History".into(),
            Page::Section(Section::WatchLater) => "Watch later".into(),
            Page::Section(Section::Liked) => "Liked videos".into(),
            Page::Search(q) => format!("Results for \u{201c}{q}\u{201d}"),
            Page::Channel { tab, .. } => tab.label().into(),
            Page::Playlist { title, .. } => title.clone(),
        }
    }

    /// Pages of Shorts, shown as vertical cards: the Shorts section and a channel's Shorts tab.
    pub fn is_shorts(&self) -> bool {
        matches!(self, Page::Section(Section::Shorts) | Page::Channel { tab: ChannelTab::Shorts, .. })
    }

    /// A channel's first page: its uploads, newest first.
    pub fn channel(channel_id: &str) -> Page {
        Page::Channel { channel_id: channel_id.to_owned(), tab: ChannelTab::Videos, sort: ChannelSort::Newest }
    }
}

/// The YouTube feed on screen, borrowed from the app (which holds every service's one feed).
#[derive(Clone, Copy)]
pub struct FeedView<'a> {
    pub page: &'a Page,
    pub videos: &'a [Video],
    /// A channel's Playlists tab lists playlists instead of videos.
    pub playlists: &'a [Playlist],
    /// The orders YouTube offers for this feed (a channel's uploads), when it offers any.
    pub sorting: Option<&'a Sorting>,
    pub paging: &'a Paging,
}

impl FeedView<'_> {
    pub fn is_empty(&self) -> bool {
        self.videos.is_empty() && self.playlists.is_empty()
    }

    pub fn has_more(&self) -> bool {
        self.paging.has_more()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shorts_pages_and_titles() {
        assert!(Page::Section(Section::Shorts).is_shorts());
        assert!(Page::Channel { channel_id: "UC".into(), tab: ChannelTab::Shorts, sort: ChannelSort::Newest }.is_shorts());
        assert!(!Page::channel("UC").is_shorts());
        assert_eq!(Page::Search("lofi".into()).title(), "Results for \u{201c}lofi\u{201d}");
        assert_eq!(Page::Section(Section::WatchLater).title(), "Watch later");
    }
}
