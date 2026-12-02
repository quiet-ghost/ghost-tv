//! A marker beside the install carries an update across the restart: `applied`, then `started`
//! at the new version's first start, deleted once that start is confirmed. A start that finds
//! `started` means the last one never got that far, so the previous version goes back.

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
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Note {
    RolledBack { bad: String },
    ApplyFailed { version: String, message: String },
}

impl Note {
    pub(crate) fn into_start(self) -> Start {
        let parse = |v: &str| Version::parse(v).ok();
        match self {
            Note::RolledBack { bad } => parse(&bad).map_or(Start::Normal, |bad| Start::RolledBack { bad }),
            Note::ApplyFailed { version, message } => parse(&version).map_or(Start::Normal, |version| Start::ApplyFailed { version, message }),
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
        Stage::Started => Verdict::Failed { bad: to, back_to: from },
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

/// Atomic: written aside, then renamed over.
pub fn write<T: Serialize>(path: &Path, value: &T) -> Result<(), UpdateError> {
    let bytes = serde_json::to_vec_pretty(value).map_err(|e| UpdateError::Io { action: "encode", path: path.to_owned(), detail: e.to_string() })?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, bytes).map_err(|e| UpdateError::io("write", &tmp, &e))?;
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
    }
}
