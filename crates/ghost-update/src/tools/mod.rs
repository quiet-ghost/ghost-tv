//! Keeps yt-dlp and Streamlink current between app releases. CI checks each upstream release
//! (signatures, digests, a smoke test) and publishes `tools.json`, signed with the same release
//! key as the update feed; the app verifies it with [`crate::Keys`], refuses a list older than
//! one it already took, downloads each newer tool over HTTPS from the hosts in [`list::HOSTS`],
//! checks its size and SHA-256, unpacks it defensively, runs `--version`, and only then points
//! the tool at it. `ghost_sys::tools` picks the version per run, so a play never switches
//! mid-way. Format and policy: docs/releasing.md, "The tools list".

pub mod folder;
pub mod list;
pub mod plan;
pub mod schedule;
pub mod service;
pub mod unpack;

use std::fmt;
use std::path::Path;

use ghost_sys::managed::{self, ToolVersion};
use ghost_sys::tools::Tool;

use crate::error::{Fetch, UpdateError};
use crate::feed::{Target, Transport};
use crate::http::Client;
use crate::keys::{KeyError, Keys, SignatureError};

pub use folder::ToolsFolder;
pub use list::{Artifact, Entry, List, ListError};
pub use plan::Plan;

/// A fixed prerelease on the app's repository that the tools workflow updates in place, so the
/// address never changes (and `releases/latest`, the app feed's, never points at it).
pub const LIST_URL: &str = "https://github.com/quiet-ghost/ghost-tv/releases/download/tools/tools.json";
/// Debug builds only: a test list (loopback allowed), which also turns the tools updater on.
pub const LIST_OVERRIDE_VAR: &str = "GHOST_TV_TOOLS_LIST";
/// Debug builds only, with [`LIST_OVERRIDE_VAR`]: the public key the test list is signed with.
pub const PUBKEY_OVERRIDE_VAR: &str = "GHOST_TV_TOOLS_PUBKEY";

/// The tools the list may update; QuickJS-NG and libmpv change only with app releases.
pub const TOOLS: [Tool; 2] = [Tool::YtDlp, Tool::Streamlink];

/// Why a tool wasn't updated. Completes "Couldn't update yt-dlp to X: …".
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToolError {
    Update(UpdateError),
    SelfCheck(String),
    InUse,
}

impl fmt::Display for ToolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ToolError::Update(e) => write!(f, "{e}"),
            ToolError::SelfCheck(why) => write!(f, "the new version didn't start ({why}), so it wasn't used"),
            ToolError::InUse => write!(f, "an unfinished copy of it is still in use; ghost-tv tries again after a restart"),
        }
    }
}

impl From<UpdateError> for ToolError {
    fn from(e: UpdateError) -> Self {
        ToolError::Update(e)
    }
}

/// Why the list wasn't used. Completes "Couldn't check for yt-dlp and Streamlink updates: …".
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToolsError {
    Fetch(UpdateError),
    Signature(SignatureError),
    Keys(KeyError),
    List(ListError),
    /// A list older than one already taken: an old signed list played back.
    Replayed { got: u64, seen: u64 },
    /// Another ghost-tv is updating the tools; it does the work.
    Busy,
    Folder(UpdateError),
}

impl fmt::Display for ToolsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ToolsError::Fetch(e) => write!(f, "{e}"),
            ToolsError::Signature(SignatureError::Malformed(d)) => write!(f, "the tools list's signature can't be read ({d})"),
            ToolsError::Signature(SignatureError::UnknownKey) => write!(f, "the tools list isn't signed with ghost-tv's release key"),
            ToolsError::Signature(SignatureError::Invalid) => write!(f, "the tools list's signature doesn't match it, so it was ignored"),
            ToolsError::Keys(e) => write!(f, "{e}"),
            ToolsError::List(e) => write!(f, "the tools list isn't valid ({e})"),
            ToolsError::Replayed { got, seen } => write!(f, "the tools list is older than one already used (sequence {got}, after {seen}), so it was ignored"),
            ToolsError::Busy => write!(f, "another ghost-tv is updating them"),
            ToolsError::Folder(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ToolsError {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// Nothing to do; `in_use` is the managed version that runs, if any.
    Nothing { in_use: Option<ToolVersion> },
    Updated { version: ToolVersion },
    RolledBack { version: ToolVersion },
    /// Back to the copy ghost-tv ships.
    Shipped,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub tool: Tool,
    pub result: Result<Change, (ToolVersion, ToolError)>,
}

/// What [`apply`] needs besides the list.
pub struct Context<'a> {
    pub target: &'a str,
    pub shipped: &'a dyn Fn(Tool) -> Option<ToolVersion>,
    pub check: &'a dyn Fn(&Path) -> Result<(), String>,
}

impl Context<'_> {
    /// This process's platform, the shipped versions from the pins, the real start-up check.
    pub fn live(target: &str) -> Context<'_> {
        Context { target, shipped: &managed::bundled, check: &|exe| managed::self_check(exe, managed::SELF_CHECK_TIMEOUT) }
    }
}

/// Fetches and verifies the list, then [`apply`]s it.
pub fn check(client: &Client, keys: &Keys, url: &str, transport: Transport, folder: &ToolsFolder, cx: &Context, progress: &mut dyn FnMut(Tool, u64, u64)) -> Result<Vec<Outcome>, ToolsError> {
    let signed = client.fetch_signed(url, Fetch::ToolsList, Fetch::ToolsListSignature).map_err(ToolsError::Fetch)?;
    keys.verify(&signed.feed, &signed.signature).map_err(ToolsError::Signature)?;
    let list = list::parse(&signed.feed, transport).map_err(ToolsError::List)?;
    let mut fetch = |tool: Tool, artifact: &Artifact, dest: &Path| {
        let target = Target { url: artifact.url.clone(), size: artifact.size, sha256: artifact.sha256.clone(), rollout_percent: 100, required: false };
        client.download_as(Fetch::Tool, &target, dest, &mut |done, total| progress(tool, done, total))
    };
    apply(folder, &list, cx, &mut fetch)
}

/// Brings each tool in a verified list to the version it names, as [`plan::plan`] allows.
pub fn apply(folder: &ToolsFolder, list: &List, cx: &Context, fetch: &mut dyn FnMut(Tool, &Artifact, &Path) -> Result<(), UpdateError>) -> Result<Vec<Outcome>, ToolsError> {
    let lock = folder.lock().map_err(ToolsError::Folder)?.ok_or(ToolsError::Busy)?;
    let seen = folder.sequence();
    if list.sequence < seen {
        return Err(ToolsError::Replayed { got: list.sequence, seen });
    }
    folder.clear_tmp(&lock);
    let mut outcomes = Vec::new();
    for entry in &list.tools {
        let tool = entry.tool;
        let pointer = folder.pointer(tool);
        let in_use = || Ok(Change::Nothing { in_use: pointer.current.clone().filter(|c| pointer.pinned || (cx.shipped)(tool).is_none_or(|s| *c > s)) });
        let result = match entry.targets.get(cx.target) {
            None => in_use(),
            Some(artifact) => {
                let failed = managed::read_failed(folder.root(), tool);
                match plan::plan(&entry.version, entry.rollback, (cx.shipped)(tool).as_ref(), &pointer, &failed) {
                    Plan::Keep => in_use(),
                    Plan::UseShipped => folder.set_pointer(&lock, tool, &managed::Pointer::default()).map(|()| Change::Shipped).map_err(|e| (entry.version.clone(), e.into())),
                    Plan::Install { version, pinned } => {
                        let mut fetch_one = |a: &Artifact, dest: &Path| fetch(tool, a, dest);
                        let wanted = folder::Wanted { tool, version: &version, artifact, sequence: list.sequence };
                        let installed = folder.install(&lock, &wanted, &mut fetch_one, cx.check);
                        if let Err(ToolError::SelfCheck(_)) = &installed
                            && let Err(e) = managed::add_failed(folder.root(), tool, &version)
                        {
                            eprintln!("ghost-tv: couldn't note that {} {version} failed ({e}).", tool.name());
                        }
                        installed
                            .and_then(|()| folder.set_pointer(&lock, tool, &plan::moved_to(&pointer, &version, pinned)).map_err(ToolError::from))
                            .map(|()| if pinned { Change::RolledBack { version: version.clone() } } else { Change::Updated { version: version.clone() } })
                            .map_err(|e| (version, e))
                    }
                }
            }
        };
        folder.clean(&lock, tool);
        outcomes.push(Outcome { tool, result });
    }
    folder.save_sequence(&lock, list.sequence).map_err(ToolsError::Folder)?;
    Ok(outcomes)
}