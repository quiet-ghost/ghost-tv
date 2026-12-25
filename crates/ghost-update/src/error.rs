//! Messages complete "Couldn't update: …"; the app adds that the running version still works.

use std::fmt;
use std::path::PathBuf;

use crate::channel::THIS_BUILD;
use crate::feed::FeedError;
use crate::keys::{KeyError, SignatureError};
use crate::tools::pointer::PointerError;
use crate::version::Version;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fetch {
    /// The dev channel's.
    Pointer,
    Feed,
    Signature,
    Download,
    ToolsPointer,
    ToolsList,
    ToolsListSignature,
    /// A yt-dlp or Streamlink download.
    Tool,
}

impl Fetch {
    fn what(self) -> &'static str {
        match self {
            Fetch::Pointer => "the dev channel's pointer",
            Fetch::Feed => "the update feed",
            Fetch::Signature => "the update feed's signature",
            Fetch::Download => "the update",
            Fetch::ToolsPointer => "the tools list pointer",
            Fetch::ToolsList => "the tools list",
            Fetch::ToolsListSignature => "the tools list's signature",
            Fetch::Tool => "the download",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateError {
    Network { fetch: Fetch, detail: String },
    Status { fetch: Fetch, status: u16 },
    TooLarge { fetch: Fetch, limit: u64 },
    InsecureUrl { url: String },
    Feed(FeedError),
    /// The dev channel's pointer isn't a build number.
    Pointer(PointerError),
    /// The feed the pointer leads to is another build's: an old one put up again, or a broken
    /// publish.
    Mismatch { pointed: u64, signed: Version },
    /// The downloaded AppImage doesn't start here, or isn't the version (`appimage::answers`).
    NotStarting { detail: String },
    /// The downloaded AppImage couldn't be tried: no answer in time, or the system couldn't run it
    /// just then. Says nothing about the build.
    NoAnswer { detail: String },
    Signature(SignatureError),
    Keys(KeyError),
    Size { expected: u64, actual: u64 },
    Hash,
    Archive { detail: String },
    Io { action: &'static str, path: PathBuf, detail: String },
    NothingToInstall,
    /// Windows: the folder has no `.ghost-tv-install`.
    NotInstalled { folder: PathBuf },
    /// Windows: top-level entries the install's marker doesn't list.
    Foreign { folder: PathBuf, names: Vec<String> },
    /// Bytes, on the volume of `folder`.
    Space { folder: PathBuf, needed: u64, available: u64 },
    /// Windows: a file in the install stayed in use through every try.
    Busy { folder: PathBuf, detail: String },
    /// A folder that can't be listed, or one that isn't ghost-tv's to remove: the whole sentence.
    Listing(String),
}

impl UpdateError {
    pub fn io(action: &'static str, path: impl Into<PathBuf>, error: &std::io::Error) -> Self {
        UpdateError::Io { action, path: path.into(), detail: error.to_string() }
    }
}

impl fmt::Display for UpdateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UpdateError::Network { fetch, detail } => write!(f, "{} couldn't be downloaded ({detail})", fetch.what()),
            UpdateError::Status { fetch, status } => write!(f, "{} couldn't be downloaded (HTTP {status})", fetch.what()),
            UpdateError::TooLarge { fetch, limit } => write!(f, "{} is larger than expected (over {limit} bytes)", fetch.what()),
            UpdateError::InsecureUrl { url } => write!(f, "{url} isn't an HTTPS address, so ghost-tv won't download from it"),
            UpdateError::Feed(e) => write!(f, "the update feed isn't valid ({e})"),
            UpdateError::Pointer(e) => write!(f, "the dev channel's pointer isn't a build number ({e})"),
            UpdateError::Mismatch { pointed, signed } => {
                write!(f, "the dev channel points at dev-{pointed}, but the signed feed there is for {}, so it was ignored", signed.short())
            }
            UpdateError::NotStarting { detail } => write!(f, "the new version didn't start here ({detail}), so it wasn't installed"),
            UpdateError::NoAnswer { detail } => write!(f, "the new version couldn't be tried ({detail}), so it wasn't installed; the next check tries again"),
            UpdateError::Signature(e) => write!(f, "{e}"),
            UpdateError::Keys(e) => write!(f, "{e}"),
            UpdateError::Size { expected, actual } => {
                write!(f, "the download is {actual} bytes, but the signed feed says {expected}, so it was discarded")
            }
            UpdateError::Hash => write!(f, "the download's SHA-256 doesn't match the signed feed, so it was discarded"),
            UpdateError::Archive { detail } => write!(f, "the update archive can't be unpacked ({detail})"),
            UpdateError::Io { action, path, detail } => write!(f, "couldn't {action} {} ({detail})", path.display()),
            UpdateError::NothingToInstall => write!(f, "there is no update to install"),
            UpdateError::NotInstalled { folder } => write!(
                f,
                "{} wasn't installed by ghost-tv's setup (it has no {}), so it can't update itself; install the new version with the setup from {}",
                folder.display(),
                crate::install_mark::MARKER,
                THIS_BUILD.releases_url()
            ),
            UpdateError::Foreign { folder, names } => write!(
                f,
                "{} holds files ghost-tv didn't install ({}), and an update replaces the whole folder; move them out, or install the new version with the setup from {}",
                folder.display(),
                crate::install_mark::some_of(names),
                THIS_BUILD.releases_url()
            ),
            UpdateError::Space { folder, needed, available } => write!(
                f,
                "there isn't enough free space on the drive of {}: the update needs {} MB and {} MB are free; free some space, and the next check tries again",
                folder.display(),
                needed.div_ceil(1 << 20),
                available / (1 << 20)
            ),
            UpdateError::Busy { folder, detail } => write!(
                f,
                "a file in {} stayed in use ({detail}): another program, an antivirus scan or a window opened from the folder holds it. Nothing was changed; the next check offers the update again",
                folder.display()
            ),
            UpdateError::Listing(detail) => f.write_str(detail),
        }
    }
}

impl std::error::Error for UpdateError {}

impl From<FeedError> for UpdateError {
    fn from(e: FeedError) -> Self {
        UpdateError::Feed(e)
    }
}

impl From<SignatureError> for UpdateError {
    fn from(e: SignatureError) -> Self {
        UpdateError::Signature(e)
    }
}

impl From<KeyError> for UpdateError {
    fn from(e: KeyError) -> Self {
        UpdateError::Keys(e)
    }
}
