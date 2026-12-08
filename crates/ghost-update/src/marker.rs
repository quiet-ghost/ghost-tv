//! A marker beside the install carries an update across the restart: `applied`, then `started`
//! at the new version's first start, deleted once that start is confirmed (10 seconds up, or any
//! quit the app hears, a logoff or shutdown included). A start that finds `started` means the last
//! one ended before its window was up, so the previous version goes back. On Windows the window
//! being up makes it `shown`, and a panic makes it `crashed`: a start that finds `shown` keeps
//! the version (it ran, and nothing says it failed: a kill, a crash outside Rust or a shutdown that
//! outran the quit look the same), and one that finds `crashed` goes back.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::UpdateError;
use crate::version::Version;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Marker {
    pub from: String,
    pub to: String,
    /// The previous version: `<name>.previous` (Linux), `.<name>.old-<pid>` (Windows).
    pub previous: PathBuf,
    pub stage: Stage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Applied,
    Started,
    Shown,
    Crashed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Start {
    Normal,
    /// Confirm once the app is up.
    Trial { from: Version, to: Version },
    /// The app must exit now, starting `relaunch` if set.
    RollingBack { bad: Version, back_to: Version, relaunch: Option<PathBuf> },
    /// Say so once.
    RolledBack { bad: Version },
    /// Say why once; this version still works.
    ApplyFailed { version: Version, message: String },
    /// The new version didn't answer in time after the swap (a scan of its new files can do that),
    /// so this one came back: say so once, and offer it again.
    NoAnswer { version: Version },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Note {
    RolledBack { bad: String },
    ApplyFailed { version: String, message: String },
    NoAnswer { version: String },
}

impl Note {
    pub(crate) fn into_start(self) -> Start {
        let parse = |v: &str| Version::parse(v).ok();
        match self {
            Note::RolledBack { bad } => parse(&bad).map_or(Start::Normal, |bad| Start::RolledBack { bad }),
            Note::ApplyFailed { version, message } => parse(&version).map_or(Start::Normal, |version| Start::ApplyFailed { version, message }),
            Note::NoAnswer { version } => parse(&version).map_or(Start::Normal, |version| Start::NoAnswer { version }),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    None,
    /// Put back by hand, or an older run's: forget it.
    Stale,
    FirstStart { from: Version, to: Version },
    Failed { bad: Version, back_to: Version },
    /// It ran with its window up and ended without a quit or a failure on record: kept.
    Kept { from: Version, to: Version },
}

pub fn verdict(marker: Option<&Marker>, running: &Version) -> Verdict {
    let Some(m) = marker else { return Verdict::None };
    let (Ok(from), Ok(to)) = (Version::parse(&m.from), Version::parse(&m.to)) else {
        return Verdict::Stale;
    };
    if to.precedence(running) != std::cmp::Ordering::Equal {
        return Verdict::Stale;
    }
    match m.stage {
        Stage::Applied => Verdict::FirstStart { from, to },
        Stage::Started | Stage::Crashed => Verdict::Failed { bad: to, back_to: from },
        Stage::Shown => Verdict::Kept { from, to },
    }
}

/// A broken file is removed, so it can't block every start.
pub fn read<T: for<'de> Deserialize<'de>>(path: &Path) -> Option<T> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => {
            eprintln!("ghost-tv: couldn't read {} ({e}); ignoring it.", path.display());
            return None;
        }
    };
    serde_json::from_slice(&bytes).map_or_else(
        |e| {
            eprintln!("ghost-tv: {} isn't valid ({e}); removed it.", path.display());
            std::fs::remove_file(path).ok();
            None
        },
        Some,
    )
}

/// Where a write of `path` goes first: `<name>.<pid>.tmp`, one per process, so two writers (the app,
/// its panic hook, an applier) never rename each other's half-written file.
pub fn temp_name(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(format!(".{}.tmp", std::process::id()));
    path.with_file_name(name)
}

/// Atomic: written aside and flushed to the disk, then renamed over, so a power loss leaves the old
/// file or the new one, never an empty one.
pub fn write<T: Serialize>(path: &Path, value: &T) -> Result<(), UpdateError> {
    let tmp = write_aside(path, value)?;
    rename_over(&tmp, path)
}

/// [`write`], only while `path` exists: a change to a record someone else may be removing (a trial
/// marker being confirmed) never brings it back. `Ok(false)` when it was gone.
pub fn write_if_present<T: Serialize>(path: &Path, value: &T) -> Result<bool, UpdateError> {
    let tmp = write_aside(path, value)?;
    if std::fs::symlink_metadata(path).is_err() {
        std::fs::remove_file(&tmp).ok();
        return Ok(false);
    }
    rename_over(&tmp, path).map(|()| true)
}

fn write_aside<T: Serialize>(path: &Path, value: &T) -> Result<PathBuf, UpdateError> {
    use std::io::Write as _;
    let bytes = serde_json::to_vec_pretty(value).map_err(|e| UpdateError::Io { action: "encode", path: path.to_owned(), detail: e.to_string() })?;
    let tmp = temp_name(path);
    std::fs::File::create(&tmp)
        .and_then(|mut f| f.write_all(&bytes).and_then(|()| f.sync_all()))
        .map_err(|e| {
            std::fs::remove_file(&tmp).ok();
            UpdateError::io("write", &tmp, &e)
        })?;
    Ok(tmp)
}

fn rename_over(tmp: &Path, path: &Path) -> Result<(), UpdateError> {
    let tmp = tmp.to_path_buf();
    std::fs::rename(&tmp, path).map_err(|e| {
        std::fs::remove_file(&tmp).ok();
        UpdateError::io("write", path, &e)
    })
}

pub fn remove(path: &Path) -> Result<(), UpdateError> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(UpdateError::io("remove", path, &e)),
        _ => Ok(()),
    }
}

pub fn take_note(path: &Path) -> Option<Start> {
    let note: Note = read(path)?;
    std::fs::remove_file(path).ok();
    Some(note.into_start())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    fn marker(stage: Stage) -> Marker {
        Marker { from: "0.1.0".into(), to: "0.2.0".into(), previous: PathBuf::from("x.previous"), stage }
    }

    #[test]
    fn verdicts() {
        assert_eq!(verdict(None, &v("0.2.0")), Verdict::None);
        assert_eq!(verdict(Some(&marker(Stage::Applied)), &v("0.2.0")), Verdict::FirstStart { from: v("0.1.0"), to: v("0.2.0") });
        assert_eq!(verdict(Some(&marker(Stage::Started)), &v("0.2.0")), Verdict::Failed { bad: v("0.2.0"), back_to: v("0.1.0") });
        assert_eq!(verdict(Some(&marker(Stage::Started)), &v("0.1.0")), Verdict::Stale, "the old version running: nothing to undo");
        assert_eq!(verdict(Some(&marker(Stage::Crashed)), &v("0.2.0")), Verdict::Failed { bad: v("0.2.0"), back_to: v("0.1.0") }, "it panicked");
        assert_eq!(verdict(Some(&marker(Stage::Shown)), &v("0.2.0")), Verdict::Kept { from: v("0.1.0"), to: v("0.2.0") }, "its window was up");
        let broken = Marker { to: "soon".into(), ..marker(Stage::Applied) };
        assert_eq!(verdict(Some(&broken), &v("0.2.0")), Verdict::Stale);
    }

    #[test]
    fn files_round_trip_and_broken_ones_go() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".x.update.json");
        assert_eq!(read::<Marker>(&path), None);
        write(&path, &marker(Stage::Applied)).unwrap();
        assert_eq!(read::<Marker>(&path), Some(marker(Stage::Applied)));
        std::fs::write(&path, "{").unwrap();
        assert_eq!(read::<Marker>(&path), None);
        assert!(!path.exists(), "a broken marker is removed");
        remove(&path).unwrap();
        let note = dir.path().join("note.json");
        write(&note, &Note::RolledBack { bad: "0.2.0".into() }).unwrap();
        assert_eq!(take_note(&note), Some(Start::RolledBack { bad: v("0.2.0") }));
        assert_eq!(take_note(&note), None, "once");
        write(&note, &Note::NoAnswer { version: "0.2.0".into() }).unwrap();
        assert_eq!(take_note(&note), Some(Start::NoAnswer { version: v("0.2.0") }));
        let gone = dir.path().join("gone.json");
        assert_eq!(write_if_present(&gone, &marker(Stage::Shown)), Ok(false));
        assert!(!gone.exists() && !temp_name(&gone).exists(), "a removed record isn't brought back");
        write(&gone, &marker(Stage::Started)).unwrap();
        assert_eq!(write_if_present(&gone, &marker(Stage::Shown)), Ok(true));
        assert_eq!(read::<Marker>(&gone).map(|m| m.stage), Some(Stage::Shown));
        assert_eq!(temp_name(&gone).file_name().unwrap().to_string_lossy(), format!("gone.json.{}.tmp", std::process::id()));
    }
}
