//! Feeds are signed with minisign (prehashed; legacy signatures refused) by one of two built-in
//! keys: the current one, and an offline spare so a leaked key can be rotated. Each channel has a
//! pair (`GHOST_TV_UPDATE_PUBKEY*` for stable, `GHOST_TV_DEV_PUBKEY*` for dev), and [`Keys`] knows
//! its channel, so neither can sign for the other. A build without them carries placeholders and
//! never updates.
//!
//! The tools list has a pair of its own ([`ToolsKeys`], `GHOST_TV_TOOLS_PUBKEY*`), a separate type
//! so neither set can verify the other's file. Trusted keys are compile-time constants: no file,
//! setting, environment variable or list adds or replaces one in a release build (a debug build
//! may take a test key for a test list, `GHOST_TV_TOOLS_TEST_PUBKEY`).

use std::fmt;

use minisign_verify::{PublicKey, Signature};

use crate::channel::Channel;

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

pub const DEV_PUBKEY_VAR: &str = "GHOST_TV_DEV_PUBKEY";
pub const DEV_PUBKEY_SPARE_VAR: &str = "GHOST_TV_DEV_PUBKEY_SPARE";

/// PLACEHOLDER, NOT A DEV CHANNEL KEY: its secret key was never stored, so nothing verifies.
pub const DEV_PLACEHOLDER: &str = "RWQoDwrO6ccz+PAsbv3lJVLrIdHa5hT2WZ2gg1b7wsv+D83MsMpXkqSD";
/// PLACEHOLDER, NOT A DEV CHANNEL KEY, as [`DEV_PLACEHOLDER`].
pub const DEV_PLACEHOLDER_SPARE: &str = "RWSROYUFbE+e6pfP44/44k10Ab1xrwV1jLFwNZ8xupAxRmdfuGjoQ+Sz";

pub const DEV_CURRENT: &str = match option_env!("GHOST_TV_DEV_PUBKEY") {
    Some(key) if !key.is_empty() => key,
    _ => DEV_PLACEHOLDER,
};

pub const DEV_SPARE: &str = match option_env!("GHOST_TV_DEV_PUBKEY_SPARE") {
    Some(key) if !key.is_empty() => key,
    _ => DEV_PLACEHOLDER_SPARE,
};

pub const DEV_BUILT_IN: bool = matches!(option_env!("GHOST_TV_DEV_PUBKEY"), Some(k) if !k.is_empty())
    && matches!(option_env!("GHOST_TV_DEV_PUBKEY_SPARE"), Some(k) if !k.is_empty());

pub const TOOLS_PUBKEY_VAR: &str = "GHOST_TV_TOOLS_PUBKEY";
pub const TOOLS_PUBKEY_SPARE_VAR: &str = "GHOST_TV_TOOLS_PUBKEY_SPARE";

/// PLACEHOLDER, NOT A TOOLS LIST KEY: its secret key was never stored, so nothing verifies.
pub const TOOLS_PLACEHOLDER: &str = "RWSwexfDBwn62HwafnmpZ1UyqIqTB5/Rml2IZeKhLLmsC5bKBFzRa8n0";
/// PLACEHOLDER, NOT A TOOLS LIST KEY, as [`TOOLS_PLACEHOLDER`].
pub const TOOLS_PLACEHOLDER_SPARE: &str = "RWSqm7n2c5dApraWnJw1pF4oq3IK/SD2JaKJ4FEkadwxJ2R8+pLPaYuC";

pub const TOOLS_CURRENT: &str = match option_env!("GHOST_TV_TOOLS_PUBKEY") {
    Some(key) if !key.is_empty() => key,
    _ => TOOLS_PLACEHOLDER,
};

pub const TOOLS_SPARE: &str = match option_env!("GHOST_TV_TOOLS_PUBKEY_SPARE") {
    Some(key) if !key.is_empty() => key,
    _ => TOOLS_PLACEHOLDER_SPARE,
};

/// Without both, the tools updater stays off.
pub const TOOLS_BUILT_IN: bool = matches!(option_env!("GHOST_TV_TOOLS_PUBKEY"), Some(k) if !k.is_empty())
    && matches!(option_env!("GHOST_TV_TOOLS_PUBKEY_SPARE"), Some(k) if !k.is_empty());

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

/// A current key and its spare.
#[derive(Clone)]
struct KeySet {
    keys: Vec<(KeyRole, PublicKey)>,
}

impl fmt::Debug for KeySet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KeySet").field("count", &self.keys.len()).finish()
    }
}

fn read_key(role: KeyRole, text: &str) -> Result<PublicKey, KeyError> {
    let text = text.trim();
    // The whole `.pub` file (comment line, then the key), or the key line alone.
    let parsed = if text.contains('\n') { PublicKey::decode(text) } else { PublicKey::from_base64(text) };
    parsed.map_err(|e| KeyError { role, detail: e.to_string() })
}

impl KeySet {
    fn from_text(current: &str, spare: &str) -> Result<Self, KeyError> {
        Ok(Self { keys: vec![(KeyRole::Current, read_key(KeyRole::Current, current)?), (KeyRole::Spare, read_key(KeyRole::Spare, spare)?)] })
    }

    /// Returns the key that signed it.
    fn verify(&self, data: &[u8], minisig: &str) -> Result<KeyRole, SignatureError> {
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

/// One channel's keys. The channel goes with them: what they verify must name it.
#[derive(Clone, Debug)]
pub struct Keys {
    channel: Channel,
    set: KeySet,
}

impl Keys {
    /// With the placeholders every signature is refused.
    pub fn built_in(channel: Channel) -> Result<Self, KeyError> {
        match channel {
            Channel::Stable => Self::from_text(channel, CURRENT, SPARE),
            Channel::Dev => Self::from_text(channel, DEV_CURRENT, DEV_SPARE),
        }
    }

    pub fn from_text(channel: Channel, current: &str, spare: &str) -> Result<Self, KeyError> {
        KeySet::from_text(current, spare).map(|set| Self { channel, set })
    }

    pub fn channel(&self) -> Channel {
        self.channel
    }

    /// Returns the key that signed it.
    pub fn verify(&self, data: &[u8], minisig: &str) -> Result<KeyRole, SignatureError> {
        self.set.verify(data, minisig)
    }
}

/// The tools list's keys, a type apart from [`Keys`], so code that checks the list can't be handed
/// a feed's keys, nor the other way round.
#[derive(Clone, Debug)]
pub struct ToolsKeys(KeySet);

impl ToolsKeys {
    /// With the placeholders every signature is refused.
    pub fn built_in() -> Result<Self, KeyError> {
        Self::from_text(TOOLS_CURRENT, TOOLS_SPARE)
    }

    pub fn from_text(current: &str, spare: &str) -> Result<Self, KeyError> {
        KeySet::from_text(current, spare).map(Self)
    }

    pub fn verify(&self, data: &[u8], minisig: &str) -> Result<KeyRole, SignatureError> {
        self.0.verify(data, minisig)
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
        let keys = Keys::from_text(Channel::Stable, &current.public, &spare.public).unwrap();
        assert_eq!(keys.verify(FEED, &sign(&current, FEED)), Ok(KeyRole::Current));
        assert_eq!(keys.verify(FEED, &sign(&spare, FEED)), Ok(KeyRole::Spare), "a release signed with the spare after a rotation");
    }

    #[test]
    fn a_changed_feed_or_another_key_is_refused() {
        let (current, spare, stranger) = (pair(), pair(), pair());
        let keys = Keys::from_text(Channel::Stable, &current.public, &spare.public).unwrap();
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
        let keys = Keys::from_text(Channel::Stable, &file, &p.public).unwrap();
        assert_eq!(keys.verify(FEED, &sign(&p, FEED)), Ok(KeyRole::Current));
        let err = Keys::from_text(Channel::Stable, &p.public, "RWQnope").unwrap_err();
        assert_eq!(err.role, KeyRole::Spare);
        assert!(err.to_string().contains("spare update key"), "{err}");
    }

    #[test]
    fn placeholders_parse_and_verify_nothing() {
        let p = pair();
        let keys = Keys::from_text(Channel::Stable, PLACEHOLDER, PLACEHOLDER_SPARE).unwrap();
        assert_eq!(keys.verify(FEED, &sign(&p, FEED)), Err(SignatureError::UnknownKey));
        let dev = Keys::from_text(Channel::Dev, DEV_PLACEHOLDER, DEV_PLACEHOLDER_SPARE).unwrap();
        assert_eq!(dev.verify(FEED, &sign(&p, FEED)), Err(SignatureError::UnknownKey));
        // Placeholders in CI, the release keys in the workflows that publish.
        for channel in [Channel::Stable, Channel::Dev] {
            assert_eq!(Keys::built_in(channel).unwrap().channel(), channel);
        }
        assert_eq!(BUILT_IN, CURRENT != PLACEHOLDER && SPARE != PLACEHOLDER_SPARE);
        assert_eq!(DEV_BUILT_IN, DEV_CURRENT != DEV_PLACEHOLDER && DEV_SPARE != DEV_PLACEHOLDER_SPARE);
        let tools = ToolsKeys::from_text(TOOLS_PLACEHOLDER, TOOLS_PLACEHOLDER_SPARE).unwrap();
        assert_eq!(tools.verify(FEED, &sign(&p, FEED)), Err(SignatureError::UnknownKey));
        ToolsKeys::built_in().unwrap();
        assert_eq!(TOOLS_BUILT_IN, TOOLS_CURRENT != TOOLS_PLACEHOLDER && TOOLS_SPARE != TOOLS_PLACEHOLDER_SPARE);
        let all = [PLACEHOLDER, PLACEHOLDER_SPARE, DEV_PLACEHOLDER, DEV_PLACEHOLDER_SPARE, TOOLS_PLACEHOLDER, TOOLS_PLACEHOLDER_SPARE];
        assert!(all.iter().enumerate().all(|(i, a)| all.iter().skip(i + 1).all(|b| a != b)), "six different keys");
    }

    #[test]
    fn each_file_verifies_only_with_its_own_keys() {
        let pairs = [(pair(), pair()), (pair(), pair()), (pair(), pair())];
        let [(stable, stable_spare), (dev, dev_spare), (tools, tools_spare)] = &pairs;
        let stable_keys = Keys::from_text(Channel::Stable, &stable.public, &stable_spare.public).unwrap();
        let dev_keys = Keys::from_text(Channel::Dev, &dev.public, &dev_spare.public).unwrap();
        let tools_keys = ToolsKeys::from_text(&tools.public, &tools_spare.public).unwrap();
        let signers = [[stable, stable_spare], [dev, dev_spare], [tools, tools_spare]];
        for (own, signed_by) in signers.iter().enumerate() {
            for p in signed_by {
                let signature = sign(p, FEED);
                let verified = [stable_keys.verify(FEED, &signature), dev_keys.verify(FEED, &signature), tools_keys.verify(FEED, &signature)];
                for (set, result) in verified.into_iter().enumerate() {
                    if set == own {
                        assert!(result.is_ok(), "set {set} refused its own key: {result:?}");
                    } else {
                        assert_eq!(result, Err(SignatureError::UnknownKey), "set {set} took set {own}'s key");
                    }
                }
            }
        }
    }
}
