//! Where a paged list (a feed, a channel's uploads, a listing) stands.

/// Paging, as one explicit state. Requests in flight carry their id, so replies for a page the
/// person already left are ignored.
#[derive(Clone, Debug, PartialEq)]
pub enum Paging {
    /// First page requested.
    Loading { request: u64 },
    /// `cursor` asks for more; `None` means the feed has ended.
    Ready { cursor: Option<String> },
    LoadingMore { request: u64, cursor: String },
    /// The first page failed: nothing to show but the message.
    Failed(String),
    /// A later page failed; the loaded videos stay and `cursor` retries.
    MoreFailed { cursor: String, message: String },
}

impl Paging {
    /// More can come: a cursor to ask with, a page in flight, or one to retry.
    pub fn has_more(&self) -> bool {
        matches!(self, Paging::Ready { cursor: Some(_) } | Paging::LoadingMore { .. } | Paging::MoreFailed { .. })
    }
}
