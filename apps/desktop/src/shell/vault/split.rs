//! One secret as credential-store entries, split into parts when the store's entries are too
//! small for it. Windows Credential Manager keeps at most [`BLOB_LIMIT`] bytes per entry and a
//! YouTube cookie header is often larger; the Secret Service has no such limit, so on Linux every
//! secret stays one entry, as it always was.
//!
//! The layout, for anything else that reads these entries:
//! - A secret that fits is the slot's entry itself (the head), as-is.
//! - A larger one is in parts, `<service>.part-a1` … `<service>.part-aN` (or `-b…`), each at most
//!   [`BLOB_LIMIT`] bytes, and the head is `ghost-tv-split v1 <a|b> <N> <bytes> <sha-256 hex>`,
//!   with `N` at most [`MAX_PARTS`] and `bytes` at most `N` × [`BLOB_LIMIT`].
//! - Any entry starting `ghost-tv-split ` is a head. One with a version this build doesn't know
//!   was saved by a newer ghost-tv: it reads as an error and is left in place.
//!
//! A save writes the half the head doesn't name, then the head. The head is the switch (a store
//! write replaces an entry whole or not at all), so a save that stops part-way leaves the old
//! secret readable and the new parts unreferenced; the digest catches parts that changed under
//! the head (another ghost-tv process saving at the same time).

use rune::credentials::{CredentialError, Credentials};
use sha2::{Digest, Sha256};
use std::fmt;
use zeroize::Zeroizing;

/// Credential Manager's largest entry (`CRED_MAX_CREDENTIAL_BLOB_SIZE`, 5 × 512 bytes).
pub const BLOB_LIMIT: usize = 5 * 512;
/// The most parts a secret may take: 80 KiB at [`BLOB_LIMIT`], above the YouTube worker's 64 KiB
/// cap on a session. Also how far a sign-out looks for parts to delete.
pub const MAX_PARTS: usize = 32;
/// What every head starts with, whatever its version.
const PREFIX: &str = "ghost-tv-split ";
/// The head layout this build writes and reads.
const VERSION: &str = "v1";

/// The credential store, by target (service) name: the seam tests fake.
pub trait Entries {
    fn read(&self, target: &str) -> Result<Option<Vec<u8>>, CredentialError>;
    fn write(&self, target: &str, account: &str, blob: &[u8]) -> Result<(), CredentialError>;
    /// Nothing stored is not an error.
    fn delete(&self, target: &str) -> Result<(), CredentialError>;
}

impl Entries for Credentials {
    fn read(&self, target: &str) -> Result<Option<Vec<u8>>, CredentialError> {
        Credentials::read(self, target).map(|c| c.map(|c| c.secret().to_vec()))
    }

    fn write(&self, target: &str, account: &str, blob: &[u8]) -> Result<(), CredentialError> {
        Credentials::write(self, target, account, blob)
    }

    fn delete(&self, target: &str) -> Result<(), CredentialError> {
        Credentials::delete(self, target)
    }
}

/// Why a secret couldn't be saved, read or removed. Never holds the secret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SplitError {
    Store(CredentialError),
    TooLarge { bytes: usize, max: usize },
    /// The secret starts like a split head, so it couldn't be told apart from one.
    Reserved,
    /// The head lists parts that are missing or don't add up to what it says.
    Damaged(&'static str),
    /// A head in a layout this build doesn't know: saved by a newer ghost-tv, and left as it is.
    Newer,
}

impl From<CredentialError> for SplitError {
    fn from(e: CredentialError) -> Self {
        Self::Store(e)
    }
}

impl fmt::Display for SplitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(e) => write!(f, "{e}"),
            Self::TooLarge { bytes, max } => write!(f, "it is {bytes} bytes, more than the {max} it can keep"),
            Self::Reserved => f.write_str("it starts with ghost-tv's own marker for split entries"),
            Self::Damaged(why) => write!(f, "{why}"),
            Self::Newer => f.write_str("a newer ghost-tv saved it, and it is left as it is; update ghost-tv to use it, or sign in again"),
        }
    }
}

/// How a save or sign-out went once the head was written or deleted: cleanly, or with parts of
/// an earlier save left behind (unreferenced, so never read back; the next save or sign-out
/// deletes them).
#[derive(Debug, PartialEq, Eq)]
#[must_use]
pub enum Outcome {
    Clean,
    Leftovers(CredentialError),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Half {
    A,
    B,
}

impl Half {
    fn other(self) -> Self {
        match self {
            Self::A => Self::B,
            Self::B => Self::A,
        }
    }

    fn letter(self) -> &'static str {
        match self {
            Self::A => "a",
            Self::B => "b",
        }
    }
}

/// The target name of part `index` (from 1).
fn part(service: &str, half: Half, index: usize) -> String {
    format!("{service}.part-{}{index}", half.letter())
}

/// Every name a split save of `service` may write: the head and each half's parts.
#[cfg(all(test, windows))]
pub fn every_name(service: &str) -> Vec<String> {
    let parts = [Half::A, Half::B].into_iter().flat_map(|h| (1..=MAX_PARTS).map(move |i| part(service, h, i)));
    std::iter::once(service.to_owned()).chain(parts).collect()
}

/// A split head: which half holds the parts, how many, and what they add up to.
#[derive(Debug, PartialEq, Eq)]
struct Head {
    half: Half,
    parts: usize,
    bytes: usize,
    digest: String,
}

impl Head {
    fn of(secret: &[u8], half: Half, parts: usize) -> Self {
        Self { half, parts, bytes: secret.len(), digest: digest(secret) }
    }

    fn encode(&self) -> String {
        format!("{PREFIX}{VERSION} {} {} {} {}", self.half.letter(), self.parts, self.bytes, self.digest)
    }

    /// A head of this build's version; [`SplitError::Newer`] for another version.
    fn parse(blob: &[u8]) -> Result<Self, SplitError> {
        const DAMAGED: SplitError = SplitError::Damaged("its list of parts can't be read");
        let rest = std::str::from_utf8(blob).ok().and_then(|s| s.strip_prefix(PREFIX)).ok_or(DAMAGED)?;
        let mut fields = rest.split(' ');
        match fields.next() {
            Some(VERSION) => {}
            Some(v) if v.starts_with('v') && v.len() > 1 && v[1..].bytes().all(|b| b.is_ascii_digit()) => return Err(SplitError::Newer),
            _ => return Err(DAMAGED),
        }
        let half = match fields.next() {
            Some("a") => Half::A,
            Some("b") => Half::B,
            _ => return Err(DAMAGED),
        };
        let parts = fields.next().and_then(|n| n.parse().ok()).filter(|n| (1..=MAX_PARTS).contains(n)).ok_or(DAMAGED)?;
        // Bounded by what the parts can hold, so a damaged head never sizes a huge buffer.
        let bytes = fields.next().and_then(|n| n.parse().ok()).filter(|&n: &usize| n <= parts * BLOB_LIMIT).ok_or(DAMAGED)?;
        let digest = fields.next().filter(|d| d.len() == 64 && d.bytes().all(|b| b.is_ascii_hexdigit())).ok_or(DAMAGED)?.to_owned();
        if fields.next().is_some() {
            return Err(DAMAGED);
        }
        Ok(Self { half, parts, bytes, digest })
    }
}

fn digest(secret: &[u8]) -> String {
    Sha256::digest(secret).iter().map(|b| format!("{b:02x}")).collect()
}

/// Whether an entry is a split head, of any version, well-formed or not.
fn is_head(blob: &[u8]) -> bool {
    blob.starts_with(PREFIX.as_bytes())
}

/// Saves `secret` for `service`, replacing what it held; `limit` is the store's largest entry
/// (`None`: no limit, one entry always). A failed save leaves the old secret readable.
pub fn write(entries: &dyn Entries, service: &str, account: &str, secret: &[u8], limit: Option<usize>) -> Result<Outcome, SplitError> {
    if is_head(secret) {
        return Err(SplitError::Reserved);
    }
    let Some(limit) = limit else {
        entries.write(service, account, secret)?;
        return Ok(Outcome::Clean);
    };
    let old = entries.read(service)?;
    let old_half = old.as_deref().and_then(|h| Head::parse(h).ok()).map(|h| h.half);
    if secret.len() <= limit {
        entries.write(service, account, secret)?;
        // Parts are only ever left by a split save; a head that was one (readable or not) has
        // parts to remove.
        let was_split = old.as_deref().is_some_and(is_head);
        return Ok(if was_split { tidy(entries, service, &[(Half::A, 1), (Half::B, 1)]) } else { Outcome::Clean });
    }
    let chunks: Vec<&[u8]> = secret.chunks(limit).collect();
    if chunks.len() > MAX_PARTS {
        return Err(SplitError::TooLarge { bytes: secret.len(), max: MAX_PARTS * limit });
    }
    let half = old_half.map_or(Half::A, Half::other);
    for (i, chunk) in chunks.iter().enumerate() {
        entries.write(&part(service, half, i + 1), account, chunk)?;
    }
    entries.write(service, account, Head::of(secret, half, chunks.len()).encode().as_bytes())?;
    Ok(tidy(entries, service, &[(half.other(), 1), (half, chunks.len() + 1)]))
}

/// The secret saved for `service`, put back together from its parts if it was split.
pub fn read(entries: &dyn Entries, service: &str) -> Result<Option<Vec<u8>>, SplitError> {
    let Some(head) = entries.read(service)? else { return Ok(None) };
    if !is_head(&head) {
        return Ok(Some(head));
    }
    let head = Head::parse(&head)?;
    let mut secret = Zeroizing::new(Vec::with_capacity(head.bytes));
    for i in 1..=head.parts {
        let chunk = Zeroizing::new(entries.read(&part(service, head.half, i))?.ok_or(SplitError::Damaged("one of its parts is missing"))?);
        secret.extend_from_slice(&chunk);
    }
    if secret.len() != head.bytes || digest(&secret) != head.digest {
        return Err(SplitError::Damaged("its parts don't add up to what was saved"));
    }
    Ok(Some(secret.to_vec()))
}

/// Removes `service`'s secret: the head first, so nothing reads as saved from then on, then (on a
/// store with a `limit`) any parts. An error means the head is still there; parts that couldn't
/// be deleted after it are [`Outcome::Leftovers`].
pub fn delete(entries: &dyn Entries, service: &str, limit: Option<usize>) -> Result<Outcome, SplitError> {
    entries.delete(service)?;
    if limit.is_none() {
        return Ok(Outcome::Clean);
    }
    Ok(tidy(entries, service, &[(Half::A, 1), (Half::B, 1)]))
}

/// Deletes each half's parts from the given index to [`MAX_PARTS`]; keeps going past a failure
/// and reports the first.
fn tidy(entries: &dyn Entries, service: &str, from: &[(Half, usize)]) -> Outcome {
    let mut first = None;
    for &(half, start) in from {
        for i in start..=MAX_PARTS {
            if let Err(e) = entries.delete(&part(service, half, i)) {
                first.get_or_insert(e);
            }
        }
    }
    first.map_or(Outcome::Clean, Outcome::Leftovers)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::collections::BTreeMap;

    const SERVICE: &str = "ghost-tv.test-session";
    const LIMIT: Option<usize> = Some(BLOB_LIMIT);

    /// An in-memory store that counts its reads and writes, and can fail its `n`th write
    /// (counting from 1), every delete, or only the deletes of parts.
    #[derive(Default)]
    pub struct Fake {
        pub map: RefCell<BTreeMap<String, Vec<u8>>>,
        pub reads: Cell<usize>,
        pub writes: Cell<usize>,
        pub fail_write: Cell<Option<usize>>,
        pub fail_delete: Cell<bool>,
        pub fail_part_delete: Cell<bool>,
    }

    impl Entries for Fake {
        fn read(&self, target: &str) -> Result<Option<Vec<u8>>, CredentialError> {
            self.reads.set(self.reads.get() + 1);
            Ok(self.map.borrow().get(target).cloned())
        }

        fn write(&self, target: &str, _: &str, blob: &[u8]) -> Result<(), CredentialError> {
            self.writes.set(self.writes.get() + 1);
            if self.fail_write.get() == Some(self.writes.get()) {
                return Err(CredentialError::Failed("CredWriteW failed (1312)".into()));
            }
            self.map.borrow_mut().insert(target.to_owned(), blob.to_vec());
            Ok(())
        }

        fn delete(&self, target: &str) -> Result<(), CredentialError> {
            if self.fail_delete.get() || (self.fail_part_delete.get() && target.contains(".part-")) {
                return Err(CredentialError::Denied);
            }
            self.map.borrow_mut().remove(target);
            Ok(())
        }
    }

    impl Fake {
        fn targets(&self) -> Vec<String> {
            self.map.borrow().keys().cloned().collect()
        }

        /// Fails the `n`th write from now.
        fn fail_in(&self, n: usize) {
            self.fail_write.set(Some(self.writes.get() + n));
        }
    }

    /// A cookie-header-like secret of `len` bytes, different per `seed`.
    fn secret(len: usize, seed: u8) -> Vec<u8> {
        (0..len).map(|i| b'a' + ((i + usize::from(seed)) % 26) as u8).collect()
    }

    fn save(fake: &Fake, secret: &[u8]) {
        assert_eq!(write(fake, SERVICE, "youtube", secret, LIMIT), Ok(Outcome::Clean));
    }

    #[test]
    fn a_secret_up_to_the_limit_is_one_entry_as_it_is() {
        for len in [0, 1, 300, BLOB_LIMIT - 1, BLOB_LIMIT] {
            let fake = Fake::default();
            let s = secret(len, 1);
            save(&fake, &s);
            assert_eq!(fake.targets(), [SERVICE], "{len} bytes");
            assert_eq!(fake.map.borrow()[SERVICE], s);
            assert_eq!(read(&fake, SERVICE), Ok(Some(s)));
        }
    }

    #[test]
    fn a_larger_secret_is_split_and_reads_back_whole() {
        for (len, parts) in [(BLOB_LIMIT + 1, 2), (2 * BLOB_LIMIT, 2), (6_000, 3), (65_536, 26), (MAX_PARTS * BLOB_LIMIT, MAX_PARTS)] {
            let fake = Fake::default();
            let s = secret(len, 2);
            save(&fake, &s);
            let head = Head::parse(&fake.map.borrow()[SERVICE]).expect("a split head");
            assert_eq!((head.half, head.parts, head.bytes), (Half::A, parts, len));
            assert_eq!(fake.targets().len(), parts + 1, "{len} bytes");
            assert!(fake.map.borrow().values().all(|e| e.len() <= BLOB_LIMIT), "every entry fits");
            assert!(fake.map.borrow()[SERVICE].len() < 120, "the head holds no part of the secret");
            assert_eq!(read(&fake, SERVICE), Ok(Some(s)));
        }
    }

    #[test]
    fn a_secret_past_the_most_parts_is_refused_and_the_old_one_kept() {
        let fake = Fake::default();
        let old = secret(4_000, 3);
        save(&fake, &old);
        let before = fake.targets();
        let too_big = secret(MAX_PARTS * BLOB_LIMIT + 1, 4);
        assert_eq!(
            write(&fake, SERVICE, "youtube", &too_big, LIMIT),
            Err(SplitError::TooLarge { bytes: MAX_PARTS * BLOB_LIMIT + 1, max: MAX_PARTS * BLOB_LIMIT })
        );
        assert_eq!(fake.targets(), before);
        assert_eq!(read(&fake, SERVICE), Ok(Some(old)));
    }

    #[test]
    fn saves_alternate_halves_and_leave_only_the_current_parts() {
        let fake = Fake::default();
        save(&fake, &secret(9_000, 1));
        save(&fake, &secret(6_000, 2));
        let head = Head::parse(&fake.map.borrow()[SERVICE]).expect("a split head");
        assert_eq!((head.half, head.parts), (Half::B, 3));
        assert_eq!(fake.targets(), [SERVICE.to_owned(), part(SERVICE, Half::B, 1), part(SERVICE, Half::B, 2), part(SERVICE, Half::B, 3)]);
        let third = secret(3_000, 3);
        save(&fake, &third);
        assert_eq!(fake.targets(), [SERVICE.to_owned(), part(SERVICE, Half::A, 1), part(SERVICE, Half::A, 2)]);
        assert_eq!(read(&fake, SERVICE), Ok(Some(third)));
    }

    #[test]
    fn a_save_that_stops_part_way_leaves_the_old_secret_readable() {
        for old_len in [200, 7_000] {
            // Every write of the new secret's save in turn: each part, then the head.
            for failing in 1..=5 {
                let fake = Fake::default();
                let old = secret(old_len, 1);
                save(&fake, &old);
                fake.fail_in(failing);
                let new = secret(8_000, 2);
                let saved = write(&fake, SERVICE, "youtube", &new, LIMIT);
                assert!(matches!(saved, Err(SplitError::Store(_))), "write {failing}: {saved:?}");
                assert_eq!(read(&fake, SERVICE), Ok(Some(old.clone())), "write {failing} of a save over {old_len} bytes");
                // The next save works and clears what the stopped one left.
                fake.fail_write.set(None);
                save(&fake, &new);
                assert_eq!(read(&fake, SERVICE), Ok(Some(new.clone())));
                assert_eq!(fake.targets().len(), 5, "the head and four parts, nothing left over");
            }
        }
    }

    #[test]
    fn a_small_save_over_a_split_one_removes_its_parts() {
        let fake = Fake::default();
        save(&fake, &secret(7_000, 1));
        let small = secret(100, 2);
        save(&fake, &small);
        assert_eq!(fake.targets(), [SERVICE]);
        assert_eq!(read(&fake, SERVICE), Ok(Some(small)));
    }

    #[test]
    fn parts_left_behind_are_reported_but_the_save_stands() {
        let fake = Fake::default();
        save(&fake, &secret(7_000, 1));
        fake.fail_delete.set(true);
        let small = secret(100, 2);
        assert_eq!(write(&fake, SERVICE, "youtube", &small, LIMIT), Ok(Outcome::Leftovers(CredentialError::Denied)));
        assert_eq!(read(&fake, SERVICE), Ok(Some(small)));
    }

    #[test]
    fn sign_out_removes_the_head_and_every_part() {
        let fake = Fake::default();
        save(&fake, &secret(9_000, 1));
        // Parts of a save that stopped before its head, in the other half.
        fake.fail_in(3);
        write(&fake, SERVICE, "youtube", &secret(9_000, 2), LIMIT).expect_err("the third write fails");
        fake.fail_write.set(None);
        assert!(fake.targets().len() > 5);
        fake.map.borrow_mut().insert("ghost-tv.twitch-session".into(), b"other".to_vec());
        assert_eq!(delete(&fake, SERVICE, LIMIT), Ok(Outcome::Clean));
        assert_eq!(fake.targets(), ["ghost-tv.twitch-session"], "only another slot's entry is left");
        assert_eq!(read(&fake, SERVICE), Ok(None));
    }

    #[test]
    fn a_sign_out_that_cant_remove_the_head_says_so() {
        let fake = Fake::default();
        save(&fake, &secret(100, 1));
        fake.fail_delete.set(true);
        assert_eq!(delete(&fake, SERVICE, LIMIT), Err(SplitError::Store(CredentialError::Denied)));
        assert_eq!(read(&fake, SERVICE), Ok(Some(secret(100, 1))), "still signed in");
    }

    #[test]
    fn a_sign_out_that_removes_the_head_but_not_every_part_signs_out_with_leftovers() {
        let fake = Fake::default();
        save(&fake, &secret(6_000, 1));
        fake.fail_part_delete.set(true);
        assert_eq!(delete(&fake, SERVICE, LIMIT), Ok(Outcome::Leftovers(CredentialError::Denied)));
        assert_eq!(read(&fake, SERVICE), Ok(None), "signed out: nothing reads as saved");
        assert!(fake.targets().iter().all(|t| t.starts_with(&format!("{SERVICE}.part-a"))));
    }

    #[test]
    fn missing_or_changed_parts_read_as_damaged_never_as_a_secret() {
        let fake = Fake::default();
        save(&fake, &secret(6_000, 1));
        let second = part(SERVICE, Half::A, 2);
        fake.map.borrow_mut().insert(second.clone(), secret(BLOB_LIMIT, 9));
        assert_eq!(read(&fake, SERVICE), Err(SplitError::Damaged("its parts don't add up to what was saved")));
        fake.map.borrow_mut().remove(&second);
        assert_eq!(read(&fake, SERVICE), Err(SplitError::Damaged("one of its parts is missing")));
        fake.map.borrow_mut().insert(SERVICE.into(), format!("{PREFIX}{VERSION} c 2").into_bytes());
        assert_eq!(read(&fake, SERVICE), Err(SplitError::Damaged("its list of parts can't be read")));
    }

    /// A head whose `bytes` field is `bytes`, over `parts` parts.
    fn head_claiming(parts: usize, bytes: usize) -> Vec<u8> {
        format!("{PREFIX}{VERSION} a {parts} {bytes} {}", "0".repeat(64)).into_bytes()
    }

    #[test]
    fn a_head_claiming_more_bytes_than_its_parts_hold_is_damaged_not_a_huge_buffer() {
        const DAMAGED: SplitError = SplitError::Damaged("its list of parts can't be read");
        let fake = Fake::default();
        for (parts, bytes) in [(MAX_PARTS, usize::MAX), (2, 2 * BLOB_LIMIT + 1), (MAX_PARTS, MAX_PARTS * BLOB_LIMIT + 1)] {
            fake.map.borrow_mut().insert(SERVICE.into(), head_claiming(parts, bytes));
            assert_eq!(read(&fake, SERVICE), Err(DAMAGED), "{parts} parts, {bytes} bytes");
        }
        // At the bound the head is well-formed: what's checked next is the parts.
        assert!(Head::parse(&head_claiming(2, 2 * BLOB_LIMIT)).is_ok());
        assert!(Head::parse(&head_claiming(MAX_PARTS, MAX_PARTS * BLOB_LIMIT)).is_ok());
        fake.map.borrow_mut().insert(SERVICE.into(), head_claiming(2, 2 * BLOB_LIMIT));
        assert_eq!(read(&fake, SERVICE), Err(SplitError::Damaged("one of its parts is missing")));
    }

    #[test]
    fn a_head_from_a_newer_ghost_tv_is_an_error_never_the_session_and_stays() {
        for newer in ["ghost-tv-split v2 a 3 7000 abc", "ghost-tv-split v10 whatever comes next"] {
            let fake = Fake::default();
            fake.map.borrow_mut().insert(SERVICE.into(), newer.as_bytes().to_vec());
            fake.map.borrow_mut().insert(format!("{SERVICE}.part-a1"), secret(100, 1));
            let before = fake.map.borrow().clone();
            assert_eq!(read(&fake, SERVICE), Err(SplitError::Newer), "{newer}");
            assert_eq!(*fake.map.borrow(), before, "left as it is");
        }
        assert_eq!(
            SplitError::Newer.to_string(),
            "a newer ghost-tv saved it, and it is left as it is; update ghost-tv to use it, or sign in again"
        );
    }

    #[test]
    fn a_secret_that_looks_like_a_head_is_refused() {
        let fake = Fake::default();
        for looks_like_one in [Head::of(b"x", Half::A, 1).encode(), "ghost-tv-split v2 a".into(), "ghost-tv-split ".into()] {
            assert_eq!(write(&fake, SERVICE, "youtube", looks_like_one.as_bytes(), LIMIT), Err(SplitError::Reserved));
            assert_eq!(write(&fake, SERVICE, "youtube", looks_like_one.as_bytes(), None), Err(SplitError::Reserved));
        }
        assert!(fake.targets().is_empty());
    }

    #[test]
    fn without_a_limit_any_secret_is_one_entry_and_sign_out_touches_only_it() {
        let fake = Fake::default();
        let big = secret(70_000, 1);
        assert_eq!(write(&fake, SERVICE, "youtube", &big, None), Ok(Outcome::Clean));
        assert_eq!((fake.writes.get(), fake.reads.get()), (1, 0), "one write, no read first");
        assert_eq!(fake.targets(), [SERVICE]);
        assert_eq!(read(&fake, SERVICE), Ok(Some(big)));
        assert_eq!(delete(&fake, SERVICE, None), Ok(Outcome::Clean));
        assert!(fake.targets().is_empty());
    }

    #[test]
    fn heads_round_trip_and_reject_what_isnt_one() {
        let head = Head::of(b"secret", Half::B, 3);
        assert_eq!(Head::parse(head.encode().as_bytes()), Ok(head));
        let digest = "0".repeat(64);
        for bad in ["ghost-tv-split v1 a 0 1 00", "ghost-tv-split v1 a 33 1 00", "ghost-tv-split vx a 1 1 00", "ghost-tv-split", "SID=abc; HSID=def"] {
            assert_eq!(Head::parse(bad.as_bytes()), Err(SplitError::Damaged("its list of parts can't be read")), "{bad}");
        }
        assert!(Head::parse(format!("ghost-tv-split v1 a 1 1 {digest} extra").as_bytes()).is_err());
    }

    #[test]
    fn errors_never_show_the_secret() {
        let e = SplitError::TooLarge { bytes: 90_000, max: 81_920 };
        assert_eq!(e.to_string(), "it is 90000 bytes, more than the 81920 it can keep");
        assert_eq!(SplitError::Store(CredentialError::Denied).to_string(), "access to the credential store was denied");
    }
}
