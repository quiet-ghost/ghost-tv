//! One scrolling list of videos and where its paging stands.

use ghost_module_youtube::protocol::{Playlist, Sorting};
use ghost_module_twitch::{Batch, Listing, Page as TwitchPage};
use ghost_module_youtube::{FeedView, Page};
use media_core::{Paging, Video};

/// A browsable page of videos, on either service.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    /// A YouTube page (the YouTube module's).
    YouTube(Page),
    /// A Twitch page (the Twitch module's).
    Twitch(TwitchPage),
}

impl Source {
    /// The mode whose pages these are.
    pub fn mode(&self) -> crate::platform::Mode {
        match self {
            Source::YouTube(_) => crate::platform::Mode::YouTube,
            Source::Twitch(_) => crate::platform::Mode::Twitch,
        }
    }

    /// The same page with another filter (a channel's tab, a language): moving between them
    /// replaces the page instead of adding a step to Back.
    pub fn same_page(&self, other: &Source) -> bool {
        match (self, other) {
            (Source::YouTube(Page::Channel { channel_id: a, .. }), Source::YouTube(Page::Channel { channel_id: b, .. })) => a == b,
            (Source::Twitch(a), Source::Twitch(b)) => a.same_page(b),
            _ => false,
        }
    }

    pub fn title(&self) -> String {
        match self {
            Source::YouTube(page) => page.title(),
            Source::Twitch(page) => page.title(),
        }
    }

    /// The YouTube page, if it's one.
    pub fn youtube(&self) -> Option<&Page> {
        match self {
            Source::YouTube(page) => Some(page),
            Source::Twitch(_) => None,
        }
    }

    /// The Twitch page, if it's one.
    pub fn twitch(&self) -> Option<&TwitchPage> {
        match self {
            Source::Twitch(page) => Some(page),
            Source::YouTube(_) => None,
        }
    }
}

pub struct Feed {
    pub source: Source,
    pub videos: Vec<Video>,
    /// A channel's Playlists tab lists playlists instead of videos.
    pub playlists: Vec<Playlist>,
    /// The orders YouTube offers for this feed (a channel's uploads), when it offers any.
    pub sorting: Option<Sorting>,
    /// What a Twitch page lists besides streams: categories, channels, a channel's profile.
    pub twitch: Listing,
    pub paging: Paging,
}

impl Feed {
    pub fn new(source: Source, request: u64) -> Self {
        Self { source, videos: Vec::new(), playlists: Vec::new(), sorting: None, twitch: Default::default(), paging: Paging::Loading { request } }
    }

    pub fn awaits(&self, id: u64) -> bool {
        matches!(self.paging, Paging::Loading { request } | Paging::LoadingMore { request, .. } if request == id)
    }

    /// A page arrived for this feed's request.
    pub fn receive(&mut self, videos: Vec<Video>, cursor: Option<String>) {
        if matches!(self.paging, Paging::Loading { .. }) {
            self.videos.clear();
        }
        // Feeds repeat videos across pages (recommendations, live re-listings); show each once.
        for v in videos {
            if !self.videos.iter().any(|e| e.video_id == v.video_id) {
                self.videos.push(v);
            }
        }
        self.paging = Paging::Ready { cursor };
    }

    /// A page of playlists arrived (a channel's Playlists tab).
    pub fn receive_playlists(&mut self, playlists: Vec<Playlist>, cursor: Option<String>) {
        if matches!(self.paging, Paging::Loading { .. }) {
            self.playlists.clear();
        }
        for p in playlists {
            if !self.playlists.iter().any(|e| e.playlist_id == p.playlist_id) {
                self.playlists.push(p);
            }
        }
        self.paging = Paging::Ready { cursor };
    }

    /// A page of a Twitch listing arrived: each stream, category and channel once.
    pub fn receive_twitch(&mut self, page: Batch) {
        if matches!(self.paging, Paging::Loading { .. }) {
            self.twitch = Default::default();
        }
        let Batch { videos, categories, channels, profile, cursor } = page;
        for c in categories {
            if !self.twitch.categories.iter().any(|e| e.id == c.id) {
                self.twitch.categories.push(c);
            }
        }
        for c in channels {
            if !self.twitch.channels.iter().any(|e| e.id == c.id) {
                self.twitch.channels.push(c);
            }
        }
        if profile.is_some() {
            self.twitch.profile = profile;
        }
        self.receive(videos, cursor);
    }

    pub fn fail(&mut self, message: String) {
        self.paging = match std::mem::replace(&mut self.paging, Paging::Failed(String::new())) {
            Paging::LoadingMore { cursor, .. } => Paging::MoreFailed { cursor, message },
            _ => Paging::Failed(message),
        };
    }

    /// The cursor to ask for next, if the feed has more and nothing is in flight.
    pub fn next_cursor(&self) -> Option<&str> {
        match &self.paging {
            Paging::Ready { cursor: Some(c) } | Paging::MoreFailed { cursor: c, .. } => Some(c),
            _ => None,
        }
    }

    pub fn loading_more(&mut self, request: u64) {
        if let Some(cursor) = self.next_cursor().map(str::to_owned) {
            self.paging = Paging::LoadingMore { request, cursor };
        }
    }

    /// This feed as the YouTube module's views read it, when it's a YouTube page.
    pub fn youtube(&self) -> Option<FeedView<'_>> {
        let page = self.source.youtube()?;
        Some(FeedView { page, videos: &self.videos, playlists: &self.playlists, sorting: self.sorting.as_ref(), paging: &self.paging })
    }

    /// This feed as the Twitch module's views read it, when it's a Twitch page.
    pub fn twitch_view(&self) -> Option<ghost_module_twitch::FeedView<'_>> {
        let page = self.source.twitch()?;
        Some(ghost_module_twitch::FeedView { page, videos: &self.videos, listing: &self.twitch, paging: &self.paging })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ghost_module_youtube::protocol::Section;

    fn video(id: &str) -> Video {
        Video {
            video_id: id.into(),
            title: id.into(),
            author: String::new(),
            duration: String::new(),
            thumbnail_url: None,
            metadata: String::new(),
            channel_id: None,
            channel_avatar: None,
            platform: Default::default(),
        }
    }

    #[test]
    fn pages_append_without_duplicates_until_the_cursor_runs_out() {
        let mut f = Feed::new(Source::YouTube(Page::Section(Section::Home)), 1);
        assert!(f.awaits(1));
        f.receive(vec![video("a"), video("b")], Some("1.1".into()));
        assert_eq!(f.next_cursor(), Some("1.1"));
        f.loading_more(2);
        assert!(f.awaits(2) && !f.awaits(1));
        assert_eq!(f.next_cursor(), None, "nothing asked twice while a page is in flight");
        f.receive(vec![video("b"), video("c")], None);
        assert_eq!(f.videos.iter().map(|v| v.video_id.as_str()).collect::<Vec<_>>(), ["a", "b", "c"]);
        assert!(!f.paging.has_more());
    }

    #[test]
    fn a_failed_later_page_keeps_the_videos_and_retries_the_same_cursor() {
        let mut f = Feed::new(Source::YouTube(Page::Search("x".into())), 1);
        f.receive(vec![video("a")], Some("1.1".into()));
        f.loading_more(2);
        f.fail("offline".into());
        assert_eq!(f.videos.len(), 1);
        assert_eq!(f.paging, Paging::MoreFailed { cursor: "1.1".into(), message: "offline".into() });
        assert_eq!(f.next_cursor(), Some("1.1"));
    }

    #[test]
    fn twitch_listings_page_once_each_and_languages_are_the_same_page() {
        use ghost_module_twitch::helix::{Category, ChannelEntry};
        use ghost_module_twitch::{Batch, helix};
        let mut f = Feed::new(Source::Twitch(ghost_module_twitch::Page::Browse), 1);
        let cat = |id: &str| Category { id: id.into(), ..Category::default() };
        f.receive_twitch(Batch { categories: vec![cat("a"), cat("b")], cursor: Some("c1".into()), ..Batch::default() });
        f.loading_more(2);
        f.receive_twitch(Batch { categories: vec![cat("b"), cat("c")], cursor: None, ..Batch::default() });
        assert_eq!(f.twitch.categories.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["a", "b", "c"]);
        assert!(!f.paging.has_more() && f.twitch_view().is_some_and(|v| !v.is_empty()));
        let chan = |id: &str| ChannelEntry { id: id.into(), login: id.into(), name: id.into(), live: None, avatar: None };
        let mut f = Feed::new(Source::Twitch(ghost_module_twitch::Page::Channels), 1);
        f.receive_twitch(Batch { channels: vec![chan("x")], cursor: Some("n".into()), ..Batch::default() });
        assert_eq!(f.next_cursor(), Some("n"));
        let profile = helix::ChannelProfile {
            user: helix::User::default(),
            followers: None,
            live: None,
            title: String::new(),
            game_id: String::new(),
            game: String::new(),
            following: helix::Relation::Unknown,
            subscription: helix::Relation::Unknown,
        };
        let mut f = Feed::new(Source::Twitch(ghost_module_twitch::Page::Channel { login: "x".into() }), 1);
        f.receive_twitch(Batch { profile: Some(Box::new(profile)), ..Batch::default() });
        assert!(f.twitch_view().is_some_and(|v| !v.is_empty()), "an offline channel's page has its profile");

        // A page's languages are the same page (`TwitchPage::same_page`; its filters are the module's).
        let en = Source::Twitch(ghost_module_twitch::Page::Streams { language: Some("en".into()) });
        assert!(en.same_page(&Source::Twitch(ghost_module_twitch::Page::Streams { language: None })));
        let cat = |id: &str, language: Option<&str>| Source::Twitch(ghost_module_twitch::Page::Category { id: id.into(), name: String::new(), language: language.map(str::to_owned) });
        assert!(cat("1", None).same_page(&cat("1", Some("de"))) && !cat("1", None).same_page(&cat("2", None)));
        assert_eq!(Source::Twitch(ghost_module_twitch::Page::Search("q".into())).mode(), crate::platform::Mode::Twitch);
    }

    #[test]
    fn a_failed_first_page_shows_only_the_message() {
        let mut f = Feed::new(Source::YouTube(Page::Section(Section::Home)), 1);
        f.fail("signed out".into());
        assert_eq!(f.paging, Paging::Failed("signed out".into()));
        assert!(!f.paging.has_more());
    }
}
