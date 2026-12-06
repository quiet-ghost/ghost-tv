//! Keeps yt-dlp and Streamlink current between app releases. CI checks each upstream release
//! (signatures, digests, a smoke test) and publishes each `tools.json` in a release of its own,
//! `tools-<sequence>`, signed with the tools list's own key, then moves a small unsigned pointer
//! ([`POINTER_URL`]) to that sequence. The app reads the pointer, fetches that list, verifies it
//! with [`ToolsKeys`] (never the update feed's keys) and requires its sequence to be the
//! pointer's; a pointer below the sequence already taken is nothing new, and a list older than it
//! is refused. It downloads each newer tool over HTTPS from its fixed prefix
//! ([`list::allowed_prefix`]), checks its size and SHA-256, unpacks it defensively, runs
//! `--version`, and only then points the tool at it. `ghost_sys::tools` picks the version when a
//! play starts, so a play never switches mid-way. Format and policy: docs/releasing.md, "The tools
//! list".

/// The app's repository, where the lists, their signatures and our Streamlink repacks are.
macro_rules! repository {
    () => {
        "quiet-ghost/ghost-tv"
    };
}

pub mod folder;
pub mod list;
pub mod plan;
pub mod pointer;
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
pub use pointer::PointerError;

pub const REPOSITORY: &str = repository!();
/// Release downloads of [`REPOSITORY`]: a list is `tools-<sequence>/tools.json` under it, and
/// a repack `tools-<sequence>/<file>` (the release of the list that first named it).
pub const RELEASES: &str = concat!("https://github.com/", repository!(), "/releases/download/");
/// The current list's sequence, as decimal text: a branch holding one file, which the tools
/// workflow moves after publishing. Not signed: it can only name a sequence, and only a signed
/// list of exactly that sequence, newer than the last one taken, is used.
pub const POINTER_URL: &str = concat!("https://raw.githubusercontent.com/", repository!(), "/tools-list/latest");
/// A list's release tag is this and its sequence.
pub const TAG_PREFIX: &str = "tools-";
/// Debug builds only: where a test list is served (loopback allowed), `<base>/latest` and
/// `<base>/tools-<sequence>/tools.json` ([`Source::test`]). It also turns the tools updater on and
/// keeps its tools in `tools-test` (`ghost_sys::tools::managed_root`).
pub const LIST_OVERRIDE_VAR: &str = ghost_sys::tools::TEST_LIST_VAR;
/// Debug builds only, with [`LIST_OVERRIDE_VAR`]: the public key the test list is signed with. A
/// run-time variable, unlike the build-time `GHOST_TV_TOOLS_PUBKEY`, which release builds bake in.
pub const TEST_PUBKEY_VAR: &str = "GHOST_TV_TOOLS_TEST_PUBKEY";

/// Where the pointer and the lists are read from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub pointer: String,
    /// Followed by `tools-<sequence>/tools.json`.
    releases: String,
}

impl Source {
    /// The published lists: [`POINTER_URL`] and [`RELEASES`].
    pub fn published() -> Self {
        Self { pointer: POINTER_URL.to_owned(), releases: RELEASES.to_owned() }
    }

    /// A debug build's test lists, laid out as published: `<base>/latest` and
    /// `<base>/tools-<sequence>/tools.json`.
    pub fn test(base: &str) -> Self {
        let base = base.trim().trim_end_matches('/');
        Self { pointer: format!("{base}/latest"), releases: format!("{base}/") }
    }

    pub fn list_url(&self, sequence: u64) -> String {
        format!("{}{TAG_PREFIX}{sequence}/tools.json", self.releases)
    }
}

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
    Pointer(PointerError),
    /// A signed list older than one already taken: an old list played back.
    Replayed { got: u64, seen: u64 },
    /// The list in the release the pointer names carries another sequence.
    Mismatch { pointer: u64, list: u64 },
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
            ToolsError::Pointer(e) => write!(f, "the tools list pointer isn't a sequence number ({e})"),
            ToolsError::Replayed { got, seen } => write!(f, "the tools list is older than one already used (sequence {got}, after {seen}), so it was ignored"),
            ToolsError::Mismatch { pointer, list } => write!(f, "the tools list in release {TAG_PREFIX}{pointer} says it is sequence {list}, so it was ignored"),
            ToolsError::Busy => write!(f, "another ghost-tv is updating them"),
            ToolsError::Folder(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ToolsError {}

impl ToolsError {
    /// Not there yet rather than wrong: the pointer, or the list it names, isn't served yet (a new
    /// list is still reaching GitHub's caches, or none is published). Retried soon; the first in
    /// a row isn't shown as an error.
    pub fn not_yet(&self) -> bool {
        matches!(self, ToolsError::Fetch(UpdateError::Status { fetch: Fetch::ToolsPointer | Fetch::ToolsList | Fetch::ToolsListSignature, status: 404 }))
    }
}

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

/// What one run remembers between checks: the list verified last, applied again while the pointer
/// still names it (so a failed download is retried without fetching the list again), and the
/// archives that failed in a way that would repeat ([`repeats`]), so a broken list entry costs one
/// download, not one per check. Those are forgotten when the list's sequence changes: a new list
/// gets a new try. Anything else (the network, a server error, the disk) is retried on the next
/// check, which the worker's backoff spaces out.
#[derive(Debug, Default)]
pub struct Attempts {
    sequence: Option<u64>,
    failed: Vec<((Tool, String, String), ToolError)>,
    list: Option<List>,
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

/// Whether `error` would happen again with the same archive: its bytes are wrong (hash, size past
/// the signed one, an archive the unpacker refuses) or its program doesn't start.
pub fn repeats(error: &ToolError) -> bool {
    matches!(error, ToolError::SelfCheck(_) | ToolError::Update(UpdateError::Hash | UpdateError::TooLarge { .. } | UpdateError::Archive { .. }))
}

/// Reads the pointer. A newer sequence than the last one taken fetches that sequence's list,
/// verifies it and requires it to carry that sequence; the same one, or a lower one (a stale cache,
/// or the branch moved back: nothing to act on), re-applies the list verified earlier this run
/// (fetched again after a restart only when the pointer names the one taken). Then [`apply`]s it.
#[allow(clippy::too_many_arguments)]
pub fn check(
    client: &Client,
    keys: &ToolsKeys,
    source: &Source,
    transport: Transport,
    folder: &ToolsFolder,
    cx: &Context,
    attempts: &mut Attempts,
    progress: &mut dyn FnMut(Tool, u64, u64),
) -> Result<Vec<Outcome>, ToolsError> {
    let body = client.fetch_small(&source.pointer, Fetch::ToolsPointer, pointer::MAX_BYTES).map_err(ToolsError::Fetch)?;
    let sequence = pointer::parse(&body).map_err(ToolsError::Pointer)?;
    let seen = folder.sequence();
    if sequence < seen {
        eprintln!("ghost-tv: the tools list pointer names sequence {sequence}, older than {seen} already taken here (a stale cache, or it moved back); nothing new.");
        return match attempts.list.take().filter(|l| l.sequence == seen) {
            Some(list) => apply_kept(client, folder, list, cx, attempts, progress),
            None => Ok(Vec::new()),
        };
    }
    let list = match attempts.list.take().filter(|l| l.sequence == sequence && sequence == seen) {
        Some(list) => list,
        None => {
            let signed = client.fetch_signed(&source.list_url(sequence), Fetch::ToolsList, Fetch::ToolsListSignature).map_err(ToolsError::Fetch)?;
            keys.verify(&signed.feed, &signed.signature).map_err(ToolsError::Signature)?;
            let list = list::parse(&signed.feed, transport).map_err(ToolsError::List)?;
            if list.sequence != sequence {
                return Err(ToolsError::Mismatch { pointer: sequence, list: list.sequence });
            }
            list
        }
    };
    apply_kept(client, folder, list, cx, attempts, progress)
}

/// [`apply`]s a verified list over HTTPS downloads and keeps it for the next check.
fn apply_kept(client: &Client, folder: &ToolsFolder, list: List, cx: &Context, attempts: &mut Attempts, progress: &mut dyn FnMut(Tool, u64, u64)) -> Result<Vec<Outcome>, ToolsError> {
    let mut fetch = |tool: Tool, artifact: &Artifact, dest: &Path| {
        let target = Target { url: artifact.url.clone(), size: artifact.size, sha256: artifact.sha256.clone(), rollout_percent: 100, required: false };
        client.download_as(Fetch::Tool, &target, dest, &mut |done, total| progress(tool, done, total))
    };
    let outcomes = apply(folder, &list, cx, attempts, &mut fetch);
    if outcomes.is_ok() {
        attempts.list = Some(list);
    }
    outcomes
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
                            if let Err(e) = &result
                                && repeats(e)
                            {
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