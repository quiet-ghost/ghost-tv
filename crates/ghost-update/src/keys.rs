//! Feeds are signed with minisign (prehashed; legacy signatures refused) by one of two built-in
//! keys: the current one, and an offline spare so a leaked key can be rotated. Without
//! `GHOST_TV_UPDATE_PUBKEY*` at build time a build carries placeholders and never updates.

use std::fmt;

use minisign_verify::{PublicKey, Signature};

pub const PUBKEY_VAR: &str = "GHOST_TV_UPDATE_PUBKEY";
pub const PUBKEY_SPARE_VAR: &str = "GHOST_TV_UPDATE_PUBKEY_SPARE";

/// PLACEHOLDER, NOT A RELEASE KEY: its secret key was never stored, so nothing verifies.
pub const PLACEHOLDER: &str = "RWTwIshkJQ0TQTFHoJEi4rZgV+OLPWj632jgYecawfTZ3SXgvoS1/BOw";
/// PLACEHOLDER, NOT A RELEASE KEY, as [`PLACEHOLDER`].
pub const PLACEHOLDER_SPARE: &str = "RWR644rk/BhYCC6xe3k2aReXEsdPhjGcgXQIih+JI7ttxOJFBTZHtUp4";

pub const CURRENT: &str = match option_env!("GHOST_TV_UPDATE_PUBKEY") {
    Some(key) if !key.is_empty() => key,
    _ => PLACEHOLDER,
};

pub const SPARE: &str = match option_env!("GHOST_TV_UPDATE_PUBKEY_SPARE") {
    Some(key) if !key.is_empty() => key,
    _ => PLACEHOLDER_SPARE,
};

pub const BUILT_IN: bool = matches!(option_env!("GHOST_TV_UPDATE_PUBKEY"), Some(k) if !k.is_empty())
    && matches!(option_env!("GHOST_TV_UPDATE_PUBKEY_SPARE"), Some(k) if !k.is_empty());

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyRole {
    Current,
    Spare,
}

/// A bad built-in key: the build is broken, not the feed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyError {
    pub role: KeyRole,
    pub detail: String,
}

impl fmt::Display for KeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let which = match self.role {
            KeyRole::Current => "current",
            KeyRole::Spare => "spare",
        };
        write!(f, "this build's {which} update key isn't a minisign public key ({}); install the next release by hand", self.detail)
    }
}

impl std::error::Error for KeyError {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignatureError {
    Malformed(String),
    UnknownKey,
    /// A known key, but the feed was changed after signing.
    Invalid,
}

impl fmt::Display for SignatureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SignatureError::Malformed(detail) => write!(f, "the update feed's signature can't be read ({detail})"),
            SignatureError::UnknownKey => write!(f, "the update feed isn't signed with ghost-tv's release key"),
            SignatureError::Invalid => write!(f, "the update feed's signature doesn't match it, so it was ignored"),
        }
    }
}

impl std::error::Error for SignatureError {}

#[derive(Clone)]
pub struct Keys {
    keys: Vec<(KeyRole, PublicKey)>,
}

impl fmt::Debug for Keys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Keys").field("count", &self.keys.len()).finish()
    }
}

fn read_key(role: KeyRole, text: &str) -> Result<PublicKey, KeyError> {
    let text = text.trim();
    // The whole `.pub` file (comment line, then the key), or the key line alone.
    let parsed = if text.contains('\n') { PublicKey::decode(text) } else { PublicKey::from_base64(text) };
    parsed.map_err(|e| KeyError { role, detail: e.to_string() })
}

impl Keys {
    /// With the placeholders every signature is refused.
    pub fn built_in() -> Result<Self, KeyError> {
        Self::from_text(CURRENT, SPARE)
    }

    pub fn from_text(current: &str, spare: &str) -> Result<Self, KeyError> {
        Ok(Self { keys: vec![(KeyRole::Current, read_key(KeyRole::Current, current)?), (KeyRole::Spare, read_key(KeyRole::Spare, spare)?)] })
    }

    /// Returns the key that signed it.
    pub fn verify(&self, data: &[u8], minisig: &str) -> Result<KeyRole, SignatureError> {
        let signature = Signature::decode(minisig).map_err(|e| SignatureError::Malformed(e.to_string()))?;
        let mut invalid = false;
        for (role, key) in &self.keys {
            match key.verify(data, &signature, false) {
                Ok(()) => return Ok(*role),
                Err(minisign_verify::Error::UnexpectedKeyId) => {}
                Err(minisign_verify::Error::UnsupportedLegacyMode) => {
                    return Err(SignatureError::Malformed("an unhashed legacy signature; sign with minisign's default".into()));
                }
                Err(_) => invalid = true,
            }
        }
        Err(if invalid { SignatureError::Invalid } else { SignatureError::UnknownKey })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Pair {
        public: String,
        secret: minisign::SecretKey,
        pk: minisign::PublicKey,
    }

    fn pair() -> Pair {
        let kp = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
        Pair { public: kp.pk.to_base64(), secret: kp.sk, pk: kp.pk }
    }

    fn sign(p: &Pair, data: &[u8]) -> String {
        minisign::sign(Some(&p.pk), &p.secret, std::io::Cursor::new(data), Some("file:stable.json"), None).unwrap().into_string()
    }

    const FEED: &[u8] = br#"{"schema":1}"#;

    #[test]
    fn the_current_and_the_spare_key_verify() {
        let (current, spare) = (pair(), pair());
        let keys = Keys::from_text(&current.public, &spare.public).unwrap();
        assert_eq!(keys.verify(FEED, &sign(&current, FEED)), Ok(KeyRole::Current));
        assert_eq!(keys.verify(FEED, &sign(&spare, FEED)), Ok(KeyRole::Spare), "a release signed with the spare after a rotation");
    }

    #[test]
    fn a_changed_feed_or_another_key_is_refused() {
        let (current, spare, stranger) = (pair(), pair(), pair());
        let keys = Keys::from_text(&current.public, &spare.public).unwrap();
        let signature = sign(&current, FEED);
        assert_eq!(keys.verify(br#"{"schema":2}"#, &signature), Err(SignatureError::Invalid), "a changed feed");
        assert_eq!(keys.verify(FEED, &sign(&stranger, FEED)), Err(SignatureError::UnknownKey), "the wrong key");
        assert!(matches!(keys.verify(FEED, "not a signature"), Err(SignatureError::Malformed(_))), "unsigned or garbage");
        assert!(matches!(keys.verify(FEED, ""), Err(SignatureError::Malformed(_))));
    }

    #[test]
    fn keys_read_as_a_line_or_a_pub_file() {
        let p = pair();
        let file = format!("untrusted comment: minisign public key\n{}\n", p.public);
        let keys = Keys::from_text(&file, &p.public).unwrap();
        assert_eq!(keys.verify(FEED, &sign(&p, FEED)), Ok(KeyRole::Current));
        let err = Keys::from_text(&p.public, "RWQnope").unwrap_err();
        assert_eq!(err.role, KeyRole::Spare);
        assert!(err.to_string().contains("spare update key"), "{err}");
    }

    #[test]
    fn placeholders_parse_and_verify_nothing() {
        let keys = Keys::from_text(PLACEHOLDER, PLACEHOLDER_SPARE).unwrap();
        let p = pair();
        assert_eq!(keys.verify(FEED, &sign(&p, FEED)), Err(SignatureError::UnknownKey));
        // Placeholders in CI, the release keys in the release workflow.
        Keys::built_in().unwrap();
        assert_eq!(BUILT_IN, CURRENT != PLACEHOLDER && SPARE != PLACEHOLDER_SPARE);
    }
}
