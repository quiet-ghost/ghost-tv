//! Kept between launches: the rollout bucket, the last check, a rolled-back version.

use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::decide::Bucket;
use crate::error::UpdateError;
use crate::version::Version;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Saved {
    pub bucket: Option<u8>,
    /// Seconds since the Unix epoch.
    pub last_check: Option<u64>,
    pub refused: Option<String>,
    /// A version whose start after an update timed out once: a second time refuses it.
    pub slow: Option<String>,
}

impl Saved {
    pub fn last_check(&self) -> Option<SystemTime> {
        self.last_check.map(|s| UNIX_EPOCH + Duration::from_secs(s))
    }

    pub fn refused(&self) -> Option<Version> {
        self.refused.as_deref().and_then(|v| Version::parse(v).ok())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Store {
    path: PathBuf,
}

impl Store {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn load(&self) -> Saved {
        crate::marker::read(&self.path).unwrap_or_default()
    }

    pub fn save(&self, saved: &Saved) -> Result<(), UpdateError> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| UpdateError::io("create", parent, &e))?;
        }
        crate::marker::write(&self.path, saved)
    }

    /// A failed save is logged; the change lasts this run.
    pub fn update(&self, f: impl FnOnce(&mut Saved)) -> Saved {
        let mut saved = self.load();
        f(&mut saved);
        if let Err(e) = self.save(&saved) {
            eprintln!("ghost-tv: couldn't save the updater's state ({e}); it lasts until the app closes.");
        }
        saved
    }

    pub fn bucket(&self) -> Bucket {
        if let Some(b) = self.load().bucket.and_then(Bucket::new) {
            return b;
        }
        let b = Bucket::random();
        self.update(|s| s.bucket = Some(b.get()));
        b
    }
}

pub fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_bucket_and_the_last_check() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().join("state").join("update.json"));
        assert_eq!(store.load(), Saved::default());
        let b = store.bucket();
        assert_eq!(store.bucket(), b, "chosen once");
        store.update(|s| {
            s.last_check = Some(100);
            s.refused = Some("0.2.0".into());
        });
        let saved = store.load();
        assert_eq!((saved.bucket, saved.last_check), (Some(b.get()), Some(100)));
        assert_eq!(saved.refused(), Version::parse("0.2.0").ok());
        assert_eq!(saved.last_check(), Some(UNIX_EPOCH + Duration::from_secs(100)));
    }
}
