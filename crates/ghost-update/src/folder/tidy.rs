//! What an earlier update left beside the install, and what of it may go: a pure plan over what's
//! there, so every rule is tested on any system. Only ghost-tv's working names are touched, never a
//! link, and never a folder of a version without ghost-tv's marker in it.

/// An entry beside the install folder, or in its `.updates` folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub dir: bool,
    /// A symbolic link or another reparse point (a junction).
    pub link: bool,
    /// A version's folder holds ghost-tv's marker; a helper's folder holds only ghost-tv's exe and
    /// its runtime.
    pub ours: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Remove {
    /// With everything in it.
    Folder(String),
    /// An applier's folder: its exe first, and nothing more if the exe can't go (it still runs).
    Helper(String),
    /// Only if it's empty.
    Empty(String),
    File(String),
}

/// What runs when the plan is made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    /// A start with no update in flight: a staged update or a download is an earlier run's.
    Start,
    /// A new version confirmed its start: this run may already be downloading the next one, and the
    /// last update's log has served.
    Confirmed,
}

/// The removals beside the install folder named `folder`; `running` says whether a pid runs.
pub fn beside(folder: &str, entries: &[Entry], when: When, running: impl Fn(u32) -> bool) -> Vec<Remove> {
    let prefix = format!(".{folder}.");
    let mut out = Vec::new();
    // A trial marker or a note a process that has ended left mid-write.
    for e in entries.iter().filter(|e| !e.dir && !e.link) {
        let Some(what) = e.name.strip_prefix(&prefix) else { continue };
        let ended = super::BESIDE_TMP.iter().filter_map(|record| super::temp_pid(what, record)).any(|p| !running(p));
        if ended && when == When::Start {
            out.push(Remove::File(e.name.clone()));
        }
    }
    for e in entries.iter().filter(|e| e.dir && !e.link) {
        let Some(what) = e.name.strip_prefix(&prefix) else { continue };
        let ended = |kind: &str| what.strip_prefix(kind).and_then(pid).is_some_and(|p| !running(p));
        if what == super::BESIDE[0] {
            if when == When::Start && e.ours {
                out.push(Remove::Folder(e.name.clone()));
            }
        } else if ended("old-") || ended("failed-") {
            if e.ours {
                out.push(Remove::Folder(e.name.clone()));
            }
        } else if ended("probe-") {
            out.push(Remove::Empty(e.name.clone()));
        }
    }
    out
}

/// The removals in the `.updates` folder: helpers whose app has exited (removed exe first, so a
/// helper still running keeps its folder), downloads and the staged update's record once nothing
/// is staged, and the log once a new version has confirmed. The folder itself goes when that
/// empties it.
pub fn updates(entries: &[Entry], staged: bool, when: When, running: impl Fn(u32) -> bool) -> Vec<Remove> {
    let mut out = Vec::new();
    for e in entries.iter().filter(|e| !e.link) {
        let name = e.name.as_str();
        let remove = if e.dir {
            name.strip_prefix(super::HELPER_DIR).and_then(pid).is_some_and(|p| !running(p)) && e.ours
        } else {
            match name {
                super::MANIFEST => when == When::Start || !staged,
                _ if when == When::Start && super::temp_pid(name, super::MANIFEST).is_some_and(|p| !running(p)) => true,
                super::LOG => when == When::Confirmed,
                _ => when == When::Start && name.starts_with("ghost-tv-") && name.ends_with(".zip"),
            }
        };
        if remove {
            out.push(if e.dir { Remove::Helper(e.name.clone()) } else { Remove::File(e.name.clone()) });
        }
    }
    out
}

fn pid(text: &str) -> Option<u32> {
    (!text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())).then(|| text.parse().ok()).flatten().filter(|p| *p != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str, ours: bool) -> Entry {
        Entry { name: name.into(), dir: true, link: false, ours }
    }

    fn file(name: &str) -> Entry {
        Entry { name: name.into(), dir: false, link: false, ours: false }
    }

    const RUNNING: u32 = 7;

    #[test]
    fn only_ended_marked_working_folders_go() {
        let entries = [
            dir(".ghost-tv.staged", true),
            dir(".ghost-tv.old-12", true),
            dir(".ghost-tv.old-7", true),
            dir(".ghost-tv.failed-13", true),
            dir(".ghost-tv.old-14", false),
            Entry { link: true, ..dir(".ghost-tv.old-15", true) },
            dir(".ghost-tv.probe-16", false),
            dir(".ghost-tv.old-backup", true),
            dir(".ghost-tv.old-0", true),
            dir(".Media.old-17", true),
            dir("ghost-tv", true),
            file(".ghost-tv.old-18"),
            file(".ghost-tv.update.json.40.tmp"),
            file(".ghost-tv.update-note.json.41.tmp"),
            file(".ghost-tv.update.json.7.tmp"),
            file(".ghost-tv.update.json.tmp"),
            file(".ghost-tv.update.json"),
        ];
        let plan = beside("ghost-tv", &entries, When::Start, |p| p == RUNNING);
        assert_eq!(
            plan,
            [
                Remove::File(".ghost-tv.update.json.40.tmp".into()),
                Remove::File(".ghost-tv.update-note.json.41.tmp".into()),
                Remove::Folder(".ghost-tv.staged".into()),
                Remove::Folder(".ghost-tv.old-12".into()),
                Remove::Folder(".ghost-tv.failed-13".into()),
                Remove::Empty(".ghost-tv.probe-16".into()),
            ],
            "a running helper's, an unmarked one, a link, a user's look-alike, another folder's and the install stay"
        );
        let confirmed = beside("ghost-tv", &entries, When::Confirmed, |p| p == RUNNING);
        assert!(!confirmed.contains(&Remove::Folder(".ghost-tv.staged".into())), "the next update may be staging");
        let unmarked_staged = beside("ghost-tv", &[dir(".ghost-tv.staged", false)], When::Start, |_| false);
        assert!(unmarked_staged.is_empty(), "a staged folder without the marker isn't ours to delete");
    }

    #[test]
    fn the_updates_folder_keeps_what_is_in_use() {
        let entries = [
            dir("helper-12", true),
            dir("helper-7", true),
            dir("helper-13", false),
            file("staged.json"),
            file("staged.json.50.tmp"),
            file("staged.json.7.tmp"),
            file("apply.log"),
            file("ghost-tv-0.2.0.zip"),
            file("notes.txt"),
        ];
        let start = updates(&entries, false, When::Start, |p| p == RUNNING);
        assert_eq!(start, [Remove::Helper("helper-12".into()), Remove::File("staged.json".into()), Remove::File("staged.json.50.tmp".into()), Remove::File("ghost-tv-0.2.0.zip".into())]);
        let confirmed = updates(&entries, true, When::Confirmed, |p| p == RUNNING);
        assert_eq!(confirmed, [Remove::Helper("helper-12".into()), Remove::File("apply.log".into())], "a staged update's record and download stay");
        let confirmed_nothing_staged = updates(&entries, false, When::Confirmed, |_| false);
        assert!(confirmed_nothing_staged.contains(&Remove::File("staged.json".into())));
        assert!(confirmed_nothing_staged.contains(&Remove::Helper("helper-7".into())));
    }
}
