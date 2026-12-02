//! Channels' avatars: the profile image URLs Helix's `/users` gives, asked for in batches of
//! `USERS_PER_CALL` logins and kept for the session. Pure bookkeeping; `Twitch` sends the calls.

use twitch_core::helix::{CallError, USERS_PER_CALL, User};
use std::collections::HashMap;

/// Channels kept; past this the answered ones are forgotten (and asked again when shown).
const CAP: usize = 2_000;

#[derive(Clone, Debug, PartialEq)]
enum Avatar {
    /// To ask for once the account can.
    Wanted,
    /// In the call with this request id.
    Asked(u64),
    Found(String),
    /// Twitch has no image for it, or couldn't say: the initial stands in.
    Missing,
}

#[derive(Default)]
pub struct Avatars {
    known: HashMap<String, Avatar>,
}

impl Avatars {
    /// Asks for `login`'s avatar, unless it's known or on its way.
    pub fn want(&mut self, login: &str) {
        if !twitch_core::valid_login(login) {
            return;
        }
        let login = login.to_ascii_lowercase();
        if self.known.contains_key(&login) {
            return;
        }
        if self.known.len() >= CAP {
            self.known.retain(|_, a| matches!(a, Avatar::Wanted | Avatar::Asked(_)));
        }
        self.known.insert(login, Avatar::Wanted);
    }

    /// A listing carried `login`'s profile image (search results, a channel page): kept without a
    /// `/users` call. An empty URL leaves the initial.
    pub fn found(&mut self, login: &str, url: &str) {
        if !twitch_core::valid_login(login) {
            return;
        }
        let login = login.to_ascii_lowercase();
        if matches!(self.known.get(&login), Some(Avatar::Found(_) | Avatar::Asked(_))) {
            return;
        }
        if self.known.len() >= CAP {
            self.known.retain(|_, a| matches!(a, Avatar::Wanted | Avatar::Asked(_)));
        }
        self.known.insert(login, if url.is_empty() { Avatar::Missing } else { Avatar::Found(url.to_owned()) });
    }

    /// The channel's profile image URL (Twitch's 300×300), once Helix gave one.
    pub fn url(&self, login: &str) -> Option<&str> {
        match self.known.get(&login.to_ascii_lowercase()) {
            Some(Avatar::Found(url)) => Some(url),
            _ => None,
        }
    }

    /// The wanted logins, in batches of at most `USERS_PER_CALL`, in a stable order.
    pub fn due(&self) -> Vec<Vec<String>> {
        let mut wanted: Vec<String> = self.known.iter().filter(|(_, a)| **a == Avatar::Wanted).map(|(l, _)| l.clone()).collect();
        wanted.sort_unstable();
        wanted.chunks(USERS_PER_CALL).map(<[String]>::to_vec).collect()
    }

    /// `logins` went out in request `id`.
    pub fn asked(&mut self, id: u64, logins: &[String]) {
        for login in logins {
            self.known.insert(login.clone(), Avatar::Asked(id));
        }
    }

    pub fn awaits(&self, id: u64) -> bool {
        self.known.values().any(|a| *a == Avatar::Asked(id))
    }

    /// Request `id`'s answer. An expired token puts its logins back to ask again after the
    /// refresh; any other failure leaves them to the initial.
    pub fn answer(&mut self, id: u64, outcome: Result<Vec<User>, CallError>) {
        let (mut found, retry) = match outcome {
            Ok(users) => (
                users
                    .into_iter()
                    .filter(|u| !u.profile_image_url.is_empty())
                    .map(|u| (u.login.to_ascii_lowercase(), u.profile_image_url))
                    .collect::<HashMap<_, _>>(),
                false,
            ),
            Err(e) => (HashMap::new(), e == CallError::Unauthorized),
        };
        for (login, avatar) in &mut self.known {
            if *avatar == Avatar::Asked(id) {
                *avatar = match found.remove(login) {
                    Some(url) => Avatar::Found(url),
                    None if retry => Avatar::Wanted,
                    None => Avatar::Missing,
                };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(login: &str, url: &str) -> User {
        User { login: login.into(), profile_image_url: url.into(), ..User::default() }
    }

    fn settled(a: &Avatars, login: &str) -> bool {
        matches!(a.known.get(login), Some(Avatar::Found(_) | Avatar::Missing))
    }

    #[test]
    fn wanted_logins_go_out_in_batches_of_a_hundred_once_each() {
        let mut a = Avatars::default();
        for i in 0..250 {
            a.want(&format!("channel_{i:03}"));
        }
        a.want("Channel_000");
        a.want("not a login");
        let due = a.due();
        assert_eq!(due.iter().map(Vec::len).collect::<Vec<_>>(), [100, 100, 50]);
        assert_eq!(due[0][0], "channel_000");
        for (i, batch) in due.iter().enumerate() {
            a.asked(i as u64, batch);
        }
        assert!(a.due().is_empty(), "asked logins aren't asked again");
        a.want("channel_001");
        assert!(a.due().is_empty(), "nor wanted again while asked");
        assert!(a.awaits(2) && !a.awaits(3));
    }

    #[test]
    fn answers_fill_urls_and_failures_fall_back_or_retry() {
        let mut a = Avatars::default();
        for l in ["xqc", "ahmpy", "gone"] {
            a.want(l);
        }
        let batch = a.due().remove(0);
        a.asked(7, &batch);
        assert!(!settled(&a, "xqc"));
        a.answer(7, Ok(vec![user("xQc", "https://static-cdn.jtvnw.net/x-profile_image-300x300.png"), user("ahmpy", "")]));
        assert_eq!(a.url("XQC"), Some("https://static-cdn.jtvnw.net/x-profile_image-300x300.png"));
        assert_eq!(a.url("ahmpy"), None);
        assert!(settled(&a, "ahmpy") && settled(&a, "gone"), "no image, or not listed: the initial");
        assert!(!a.awaits(7));

        a.want("later");
        let batch = a.due().remove(0);
        a.asked(8, &batch);
        a.answer(8, Err(CallError::Unauthorized));
        assert_eq!(a.due(), [vec!["later".to_owned()]], "an expired token asks again after the refresh");
        a.asked(9, &["later".to_owned()]);
        a.answer(9, Err(CallError::Unavailable("down".into())));
        assert!(settled(&a, "later") && a.due().is_empty(), "other failures don't retry in a loop");
    }

    #[test]
    fn the_cache_forgets_answered_channels_past_its_cap() {
        let mut a = Avatars::default();
        a.want("pending");
        a.asked(1, &["pending".to_owned()]);
        for i in 0..CAP {
            a.known.insert(format!("c{i}"), Avatar::Missing);
        }
        a.want("newcomer");
        assert_eq!(a.known.len(), 2, "answered entries dropped");
        assert!(a.awaits(1), "calls in flight stay");
        assert_eq!(a.due(), [vec!["newcomer".to_owned()]]);
    }
}
