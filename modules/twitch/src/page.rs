//! Twitch's browse pages, and the feed on screen as the module's views read it.

use crate::state::Listing;
use media_core::{Paging, Video};

/// A Twitch page (the app's back stack holds them among YouTube's).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Page {
    /// The live channels the signed-in account follows.
    Following,
    /// Twitch's top categories.
    Browse,
    /// One category's live streams, in `language` (an ISO 639-1 code) or all.
    Category { id: String, name: String, language: Option<String> },
    /// The top live streams across Twitch, in `language` or all.
    Streams { language: Option<String> },
    /// Every channel the account follows, live or offline.
    Channels,
    /// Channels and categories matching the query.
    Search(String),
    /// A channel's page.
    Channel { login: String },
}

impl Page {
    /// The same page with another language: moving between them replaces the page instead of
    /// adding a step to Back.
    pub fn same_page(&self, other: &Page) -> bool {
        match (self, other) {
            (Page::Category { id: a, .. }, Page::Category { id: b, .. }) => a == b,
            (Page::Streams { .. }, Page::Streams { .. }) => true,
            _ => false,
        }
    }

    /// The language filter of a page that has one: `Some(None)` for all languages.
    pub fn language(&self) -> Option<Option<&str>> {
        match self {
            Page::Category { language, .. } | Page::Streams { language } => Some(language.as_deref()),
            _ => None,
        }
    }

    /// This page in `language` (pages without the filter come back unchanged).
    pub fn in_language(&self, language: Option<String>) -> Page {
        match self {
            Page::Category { id, name, .. } => Page::Category { id: id.clone(), name: name.clone(), language },
            Page::Streams { .. } => Page::Streams { language },
            other => other.clone(),
        }
    }

    pub fn title(&self) -> String {
        match self {
            Page::Following => "Following · live now".into(),
            Page::Browse => "Browse".into(),
            Page::Category { name, .. } => name.clone(),
            Page::Streams { .. } => "Live streams".into(),
            Page::Channels => "Channels you follow".into(),
            Page::Search(q) => format!("Results for “{q}” on Twitch"),
            Page::Channel { login } => login.clone(),
        }
    }
}

/// The Twitch feed on screen, borrowed from the app (which holds every service's one feed).
#[derive(Clone, Copy)]
pub struct FeedView<'a> {
    pub page: &'a Page,
    /// Live streams, as cards.
    pub videos: &'a [Video],
    /// What the page lists besides streams: categories, channels, a channel's profile.
    pub listing: &'a Listing,
    pub paging: &'a Paging,
}

impl FeedView<'_> {
    pub fn is_empty(&self) -> bool {
        self.videos.is_empty() && self.listing.is_empty()
    }

    pub fn has_more(&self) -> bool {
        self.paging.has_more()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages_are_the_same_page_and_only_streams_and_categories_have_them() {
        let en = Page::Streams { language: Some("en".into()) };
        assert!(en.same_page(&Page::Streams { language: None }));
        assert_eq!(en.in_language(None), Page::Streams { language: None });
        let cat = |id: &str| Page::Category { id: id.into(), name: String::new(), language: None };
        assert!(cat("1").same_page(&cat("1")) && !cat("1").same_page(&cat("2")));
        assert_eq!(Page::Browse.language(), None, "Browse has no filter");
        assert_eq!(Page::Browse.in_language(Some("de".into())), Page::Browse);
        assert_eq!(Page::Search("q".into()).title(), "Results for “q” on Twitch");
    }
}
