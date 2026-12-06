//! Keeps yt-dlp and Streamlink current between app releases. CI checks each upstream release
//! (signatures, digests, a smoke test) and publishes `tools.json`, signed with the tools list's
//! own key; the app verifies it with [`ToolsKeys`] (never the update feed's keys), refuses a list
//! older than one it already took, downloads each newer tool over HTTPS from its fixed prefix
//! ([`list::allowed_prefix`]), checks its size and SHA-256, unpacks it defensively, runs
//! `--version`, and only then points the tool at it. `ghost_sys::tools` picks the version when a
//! play starts, so a play never switches mid-way. Format and policy: docs/releasing.md, "The tools
//! list".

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
use crate::keys::{KeyError, SignatureError, ToolsKeys};

pub use folder::ToolsFolder;
pub use list::{Artifact, Entry, List, ListError};
pub use plan::Plan;

macro_rules! tools_release {
    () => {
        "https://github.com/quiet-ghost/ghost-tv/releases/download/tools/"
    };
}

/// A fixed prerelease on the app's repository that the tools workflow updates, so the address
/// never changes (and `releases/latest`, the app feed's, never points at it). The list and the
/// archives we repack live there.
pub const TOOLS_RELEASE: &str = tools_release!();
pub const LIST_URL: &str = concat!(tools_release!(), "tools.json");
/// Debug builds only: a test list (loopback allowed), which also turns the tools updater on and
/// keeps its tools in `tools-test` (`ghost_sys::tools::managed_root`).
pub const LIST_OVERRIDE_VAR: &str = ghost_sys::tools::TEST_LIST_VAR;
/// Debug builds only, with [`LIST_OVERRIDE_VAR`]: the public key the test list is signed with. A
/// run-time variable, unlike the build-time `GHOST_TV_TOOLS_PUBKEY`, which release builds bake in.
pub const TEST_PUBKEY_VAR: &str = "GHOST_TV_TOOLS_TEST_PUBKEY";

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
            ToolError::InUse => write!(f, "an incomplete copy of it from an earlier try is held by a running ghost-tv; it's replaced once every ghost-tv has been closed"),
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
    /// A version's program is in place and passed its check (so plays can use it at once).
    pub passed: &'a dyn Fn(&Path),
}

impl Context<'_> {
    /// This process's platform, the shipped versions found on disk, the real start-up check
    /// (tried twice), and this process's check results.
    pub fn live(target: &str) -> Context<'_> {
        Context { target, shipped: &Tool::shipped_version, check: &managed::self_check_twice, passed: &managed::passed }
    }
}

/// Downloads that failed in this run, so a broken list entry costs one download, not one per
/// check. Forgotten when the list's sequence changes: a new list gets a new try.
#[derive(Debug, Default)]
pub struct Attempts {
    sequence: Option<u64>,
    failed: Vec<((Tool, String, String), ToolError)>,
}

impl Attempts {
    fn for_list(&mut self, sequence: u64) {
        if self.sequence != Some(sequence) {
            self.sequence = Some(sequence);
            self.failed.clear();
        }
    }

    fn failed(&self, key: &(Tool, String, String)) -> Option<&ToolError> {
        self.failed.iter().find(|(k, _)| k == key).map(|(_, e)| e)
    }
}

/// Fetches and verifies the list, then [`apply`]s it.
#[allow(clippy::too_many_arguments)]
pub fn check(
    client: &Client,
    keys: &ToolsKeys,
    url: &str,
    transport: Transport,
    folder: &ToolsFolder,
    cx: &Context,
    attempts: &mut Attempts,
    progress: &mut dyn FnMut(Tool, u64, u64),
) -> Result<Vec<Outcome>, ToolsError> {
    let signed = client.fetch_signed(url, Fetch::ToolsList, Fetch::ToolsListSignature).map_err(ToolsError::Fetch)?;
    keys.verify(&signed.feed, &signed.signature).map_err(ToolsError::Signature)?;
    let list = list::parse(&signed.feed, transport).map_err(ToolsError::List)?;
    let mut fetch = |tool: Tool, artifact: &Artifact, dest: &Path| {
        let target = Target { url: artifact.url.clone(), size: artifact.size, sha256: artifact.sha256.clone(), rollout_percent: 100, required: false };
        client.download_as(Fetch::Tool, &target, dest, &mut |done, total| progress(tool, done, total))
    };
    apply(folder, &list, cx, attempts, &mut fetch)
}

/// Brings each tool in a verified list to the version it names, as [`plan::plan`] allows.
pub fn apply(folder: &ToolsFolder, list: &List, cx: &Context, attempts: &mut Attempts, fetch: &mut dyn FnMut(Tool, &Artifact, &Path) -> Result<(), UpdateError>) -> Result<Vec<Outcome>, ToolsError> {
    let lock = folder.lock().map_err(ToolsError::Folder)?.ok_or(ToolsError::Busy)?;
    let seen = folder.sequence();
    if list.sequence < seen {
        return Err(ToolsError::Replayed { got: list.sequence, seen });
    }
    attempts.for_list(list.sequence);
    folder.clear_tmp(&lock);
    let mut outcomes = Vec::new();
    for entry in &list.tools {
        let tool = entry.tool;
        let pointer = folder.pointer(tool);
        let shipped = (cx.shipped)(tool);
        let in_use = || Ok(Change::Nothing { in_use: managed::in_use(folder.root(), tool, shipped.as_ref()) });
        let result = match entry.targets.get(cx.target) {
            None => in_use(),
            Some(artifact) => {
                let failed = managed::has_failed(folder.root(), tool, &entry.version, &artifact.sha256);
                match plan::plan(&entry.version, &artifact.sha256, entry.rollback, shipped.as_ref(), &pointer, failed) {
                    Plan::Keep => in_use(),
                    Plan::UseShipped => folder.set_pointer(&lock, tool, &managed::Pointer::default()).map(|()| Change::Shipped).map_err(|e| (entry.version.clone(), e.into())),
                    Plan::Install { version, pinned } => {
                        let key = (tool, version.as_str().to_owned(), artifact.sha256.clone());
                        if let Some(error) = attempts.failed(&key) {
                            Err((version, error.clone()))
                        } else {
                            let mut fetch_one = |a: &Artifact, dest: &Path| fetch(tool, a, dest);
                            let wanted = folder::Wanted { tool, version: &version, artifact, sequence: list.sequence };
                            let installed = folder.install(&lock, &wanted, &mut fetch_one, cx.check);
                            if let Err(ToolError::SelfCheck(_)) = &installed
                                && let Err(e) = managed::add_failed(folder.root(), tool, &version, &artifact.sha256)
                            {
                                eprintln!("ghost-tv: couldn't note that {} {version} failed ({e}).", tool.name());
                            }
                            let result = installed
                                .and_then(|installed| {
                                    folder.set_pointer(&lock, tool, &plan::moved_to(&pointer, &installed.slot, pinned)).map_err(ToolError::from)?;
                                    if installed.checked {
                                        (cx.passed)(&installed.exe);
                                    }
                                    Ok(())
                                })
                                .map(|()| if pinned { Change::RolledBack { version: version.clone() } } else { Change::Updated { version: version.clone() } });
                            if let Err(e) = &result {
                                attempts.failed.push((key, e.clone()));
                            }
                            result.map_err(|e| (version, e))
                        }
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