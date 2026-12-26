//! Following, top streams and live search, read by `twitch_core::helix` and reduced to cards.

use crate::transport::{Request, Transport};
use crate::wire::{Code, Op, Video, clean};
use std::collections::HashSet;
use twitch_core::helix::{self, Answer, Call, CallError, Fetched, Get, LiveStream, Outcome};
use twitch_core::valid_login;

const HELIX: &str = "https://api.twitch.tv/helix";
/// One screen page of the player.
const CARDS: usize = 8;
/// Twitch's channel search includes offline channels, so more are asked for than shown.
const SEARCHED: u32 = 40;
const THUMBNAILS: [&str; 2] = [
    "https://static-cdn.jtvnw.net/previews-ttv/",
    "https://static-cdn.jtvnw.net/jtv_user_pictures/",
];

pub struct Session<'a> {
    pub client_id: &'a str,
    pub token: &'a str,
    pub user_id: &'a str,
}

#[derive(Debug, PartialEq)]
pub enum ListError {
    Unauthorized,
    Failed(Code),
}

fn get(session: &Session, transport: &mut dyn Transport, path: &str, query: Vec<(&'static str, String)>) -> Result<(u16, String), Code> {
    let (status, body) = transport.send(&Request {
        url: format!("{HELIX}/{path}"),
        query,
        form: None,
        authorization: Some(format!("Bearer {}", session.token)),
        client_id: Some(session.client_id.to_owned()),
    })?;
    match status {
        403 | 429 => Err(Code::Blocked),
        300..=399 => Err(Code::Failed),
        500.. => Err(Code::Offline),
        _ => Ok((status, body)),
    }
}

fn failed(error: CallError) -> ListError {
    match error {
        CallError::Unauthorized => ListError::Unauthorized,
        CallError::Refused(_) => ListError::Failed(Code::Failed),
        CallError::Unavailable(_) => ListError::Failed(Code::Invalid),
    }
}

/// A Helix page through the core's reader, keeping the transport's own failure code.
fn page(call: &Call, session: &Session, transport: &mut dyn Transport) -> Result<Answer, ListError> {
    let mut fault = None;
    let outcome: Option<Outcome> = helix::run(call, &mut |request: &Get| -> Fetched {
        get(session, transport, request.path(), request.query()).map_err(|code| {
            fault = Some(code);
            CallError::Unavailable(String::new())
        })
    });
    if let Some(code) = fault {
        return Err(ListError::Failed(code));
    }
    outcome.ok_or(ListError::Failed(Code::Failed))?.map_err(failed)
}

fn followed(session: &Session, transport: &mut dyn Transport) -> Result<Vec<LiveStream>, ListError> {
    let call = Call::Followed {
        access_token: String::new(),
        user_id: session.user_id.to_owned(),
        cursor: None,
    };
    let query = vec![("user_id", session.user_id.to_owned()), ("first", "100".to_owned())];
    let (status, body) = get(session, transport, "streams/followed", query).map_err(ListError::Failed)?;
    match helix::read(&call, status, &body).map_err(failed)? {
        Answer::Streams { streams, .. } => Ok(streams),
        _ => Err(ListError::Failed(Code::Invalid)),
    }
}

fn top(session: &Session, transport: &mut dyn Transport) -> Result<Vec<LiveStream>, ListError> {
    let call = Call::Streams {
        access_token: String::new(),
        game_id: None,
        language: None,
        cursor: None,
    };
    match page(&call, session, transport)? {
        Answer::Streams { streams, .. } => Ok(streams),
        _ => Err(ListError::Failed(Code::Invalid)),
    }
}

/// Channel search has no previews or viewer counts, so the live matches are listed as streams.
fn search(query: &str, session: &Session, transport: &mut dyn Transport) -> Result<Vec<LiveStream>, ListError> {
    let call = Call::Search {
        access_token: String::new(),
        query: query.to_owned(),
        cursor: None,
        channels: SEARCHED,
        categories: 0,
    };
    let Answer::Search { channels, .. } = page(&call, session, transport)? else {
        return Err(ListError::Failed(Code::Invalid));
    };
    let ids: Vec<String> = channels
        .into_iter()
        .filter(|c| c.live.is_some() && !c.id.is_empty() && c.id.bytes().all(|b| b.is_ascii_digit()))
        .map(|c| c.id)
        .take(CARDS)
        .collect();
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let request = Get::Streams {
        game_id: None,
        language: None,
        user_ids: ids.clone(),
        first: 100,
        cursor: None,
    };
    let (status, body) = get(session, transport, request.path(), request.query()).map_err(ListError::Failed)?;
    let mut streams = helix::list::<LiveStream>(status, &body, "live streams").map_err(failed)?.data;
    streams.sort_by_key(|s| ids.iter().position(|id| *id == s.user_id));
    Ok(streams)
}

fn thumbnail(url: String) -> Option<String> {
    let path = THUMBNAILS.iter().find_map(|prefix| url.strip_prefix(prefix))?;
    let plain = path.len() <= 200
        && !path.contains("..")
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'_' | b'-' | b'.'));
    plain.then_some(url)
}

fn cards(streams: Vec<LiveStream>) -> Vec<Video> {
    let mut seen = HashSet::new();
    streams
        .iter()
        .filter_map(|stream| {
            let login = stream.user_login.to_ascii_lowercase();
            if !valid_login(&login) || !seen.insert(login.clone()) {
                return None;
            }
            let card = helix::card(stream, 0);
            Some(Video {
                login,
                title: clean(&card.title, 512),
                author: clean(&card.author, 256),
                metadata: clean(&card.metadata, 300),
                thumbnail: card.thumbnail_url.and_then(thumbnail),
            })
        })
        .take(CARDS)
        .collect()
}

pub fn list(op: Op, query: &str, session: &Session, transport: &mut dyn Transport) -> Result<Vec<Video>, ListError> {
    let streams = match op {
        // Signing in lands on Following.
        Op::Login | Op::Following => followed(session, transport)?,
        Op::Streams => top(session, transport)?,
        Op::Search => search(query, session, transport)?,
        Op::Logout => return Err(ListError::Failed(Code::Invalid)),
    };
    Ok(cards(streams))
}
