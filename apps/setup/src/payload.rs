//! The setup's payload: the update zip appended to the setup program, then a trailer that says
//! where it is and what its SHA-256 is.
//!
//! ```text
//! [setup program][zip][sha256: 32 bytes][zip length: u64 LE][b"GTVSETUP"]   ([signature])
//! ```
//!
//! Signing appends an Authenticode signature after everything else; [`locate`] reads the PE
//! header's certificate table, so a signed setup finds its trailer just before the signature. The
//! uninstaller is the same program with no trailer.

use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;

use sha2::{Digest, Sha256};

const MAGIC: &[u8; 8] = b"GTVSETUP";
const TRAILER: u64 = 32 + 8 + 8;

/// Where the zip is in the setup, and its digest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Payload {
    pub offset: u64,
    pub len: u64,
    pub sha256: [u8; 32],
}

#[derive(Debug)]
pub enum PayloadError {
    Io(io::Error),
    /// The trailer names bytes the file doesn't have.
    Truncated,
    Mismatch { expected: String, actual: String },
}

impl std::fmt::Display for PayloadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PayloadError::Io(e) => write!(f, "the setup couldn't read itself ({e})"),
            PayloadError::Truncated => f.write_str("the setup file is incomplete (a download that stopped early?)"),
            PayloadError::Mismatch { expected, actual } => {
                write!(f, "the setup file is damaged: its contents have SHA-256 {actual}, but it was built with {expected}")
            }
        }
    }
}

impl From<io::Error> for PayloadError {
    fn from(e: io::Error) -> Self {
        PayloadError::Io(e)
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Writes `stub`, then `zip`, then the trailer, to `out`.
pub fn append(stub: &Path, zip: &Path, out: &Path) -> io::Result<Payload> {
    let mut output = io::BufWriter::new(std::fs::File::create(out)?);
    let offset = io::copy(&mut std::fs::File::open(stub)?, &mut output)?;
    let mut hasher = Sha256::new();
    let mut input = std::fs::File::open(zip)?;
    let mut buf = vec![0u8; 1 << 20];
    let mut len = 0u64;
    loop {
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        output.write_all(&buf[..n])?;
        len += n as u64;
    }
    let sha256: [u8; 32] = hasher.finalize().into();
    output.write_all(&sha256)?;
    output.write_all(&len.to_le_bytes())?;
    output.write_all(MAGIC)?;
    output.flush()?;
    Ok(Payload { offset, len, sha256 })
}

/// The payload `file` carries, or `None` for a program without one (the uninstaller).
pub fn locate<R: Read + Seek>(file: &mut R) -> Result<Option<Payload>, PayloadError> {
    let end = end_of_data(file)?;
    if end < TRAILER {
        return Ok(None);
    }
    file.seek(SeekFrom::Start(end - TRAILER))?;
    let mut trailer = [0u8; TRAILER as usize];
    file.read_exact(&mut trailer)?;
    if &trailer[40..] != MAGIC {
        return Ok(None);
    }
    let mut sha256 = [0u8; 32];
    sha256.copy_from_slice(&trailer[..32]);
    let mut len = [0u8; 8];
    len.copy_from_slice(&trailer[32..40]);
    let len = u64::from_le_bytes(len);
    let offset = (end - TRAILER).checked_sub(len).ok_or(PayloadError::Truncated)?;
    Ok(Some(Payload { offset, len, sha256 }))
}

/// Checks the payload's SHA-256, reading it whole; nothing is written.
pub fn verify<R: Read + Seek>(file: &mut R, payload: &Payload) -> Result<(), PayloadError> {
    file.seek(SeekFrom::Start(payload.offset))?;
    let mut hasher = Sha256::new();
    let copied = io::copy(&mut file.take(payload.len), &mut HashWriter(&mut hasher))?;
    if copied != payload.len {
        return Err(PayloadError::Truncated);
    }
    let actual: [u8; 32] = hasher.finalize().into();
    if actual != payload.sha256 {
        return Err(PayloadError::Mismatch { expected: hex(&payload.sha256), actual: hex(&actual) });
    }
    Ok(())
}

struct HashWriter<'a>(&'a mut Sha256);

impl Write for HashWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.update(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Where the data ends: before an Authenticode signature at the file's end, else the file's end.
fn end_of_data<R: Read + Seek>(file: &mut R) -> io::Result<u64> {
    let len = file.seek(SeekFrom::End(0))?;
    Ok(certificate_table(file)?.filter(|(at, size)| at.checked_add(*size).is_some_and(|e| e == len)).map_or(len, |(at, _)| at))
}

/// The PE certificate table's file offset and size, if the file is a PE image that has one.
fn certificate_table<R: Read + Seek>(file: &mut R) -> io::Result<Option<(u64, u64)>> {
    let read_u32 = |file: &mut R, at: u64| -> io::Result<Option<u32>> {
        file.seek(SeekFrom::Start(at))?;
        let mut b = [0u8; 4];
        match file.read_exact(&mut b) {
            Ok(()) => Ok(Some(u32::from_le_bytes(b))),
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(None),
            Err(e) => Err(e),
        }
    };
    let read_u16 = |file: &mut R, at: u64| -> io::Result<Option<u16>> {
        file.seek(SeekFrom::Start(at))?;
        let mut b = [0u8; 2];
        match file.read_exact(&mut b) {
            Ok(()) => Ok(Some(u16::from_le_bytes(b))),
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(None),
            Err(e) => Err(e),
        }
    };
    if read_u16(file, 0)? != Some(0x5a4d) {
        return Ok(None);
    }
    let Some(pe) = read_u32(file, 0x3c)?.map(u64::from) else { return Ok(None) };
    if read_u32(file, pe)? != Some(0x0000_4550) {
        return Ok(None);
    }
    let optional = pe + 24;
    // The data directories start 96 bytes into a PE32 optional header, 112 into PE32+; the
    // certificate table is the fifth.
    let directories = match read_u16(file, optional)? {
        Some(0x10b) => optional + 96,
        Some(0x20b) => optional + 112,
        _ => return Ok(None),
    };
    let (Some(at), Some(size)) = (read_u32(file, directories + 4 * 8)?, read_u32(file, directories + 4 * 8 + 4)?) else { return Ok(None) };
    Ok((at != 0 && size != 0).then_some((u64::from(at), u64::from(size))))
}

/// The payload's bytes as a file of their own, for the zip reader.
pub struct Window<R> {
    inner: R,
    start: u64,
    len: u64,
    pos: u64,
}

impl<R: Read + Seek> Window<R> {
    pub fn new(mut inner: R, payload: &Payload) -> io::Result<Self> {
        inner.seek(SeekFrom::Start(payload.offset))?;
        Ok(Self { inner, start: payload.offset, len: payload.len, pos: 0 })
    }
}

impl<R: Read + Seek> Read for Window<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let left = self.len.saturating_sub(self.pos);
        let want = usize::try_from(left).unwrap_or(usize::MAX).min(buf.len());
        if want == 0 {
            return Ok(0);
        }
        let n = self.inner.read(&mut buf[..want])?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl<R: Read + Seek> Seek for Window<R> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let target = match to {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::End(d) => self.len.checked_add_signed(d),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
        };
        let target = target.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "seek before the payload's start"))?;
        self.inner.seek(SeekFrom::Start(self.start + target))?;
        self.pos = target;
        Ok(target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn setup_of(stub: &[u8], zip: &[u8]) -> Vec<u8> {
        let dir = tempfile::tempdir().unwrap();
        let (s, z, o) = (dir.path().join("stub"), dir.path().join("zip"), dir.path().join("out"));
        std::fs::write(&s, stub).unwrap();
        std::fs::write(&z, zip).unwrap();
        let p = append(&s, &z, &o).unwrap();
        assert_eq!((p.offset, p.len), (stub.len() as u64, zip.len() as u64));
        std::fs::read(&o).unwrap()
    }

    #[test]
    fn finds_and_verifies_the_payload() {
        let bytes = setup_of(b"MZ-not-really-a-program", b"the zip");
        let mut file = Cursor::new(bytes);
        let payload = locate(&mut file).unwrap().unwrap();
        verify(&mut file, &payload).unwrap();
        let mut inside = String::new();
        Window::new(&mut file, &payload).unwrap().read_to_string(&mut inside).unwrap();
        assert_eq!(inside, "the zip");
    }

    #[test]
    fn the_uninstaller_has_no_payload() {
        assert!(locate(&mut Cursor::new(b"MZ a program with nothing after it".to_vec())).unwrap().is_none());
        assert!(locate(&mut Cursor::new(Vec::new())).unwrap().is_none());
    }

    #[test]
    fn a_damaged_or_short_payload_is_refused() {
        let mut bytes = setup_of(b"stub", b"the zip, long enough to damage");
        bytes[10] ^= 0xff;
        let mut file = Cursor::new(bytes);
        let payload = locate(&mut file).unwrap().unwrap();
        assert!(matches!(verify(&mut file, &payload), Err(PayloadError::Mismatch { .. })));

        let bytes = setup_of(b"", b"zip");
        assert!(matches!(locate(&mut Cursor::new(bytes[2..].to_vec())), Err(PayloadError::Truncated)));
    }

    /// A minimal PE32+ header whose certificate table covers the file's last `sig` bytes.
    fn signed(body: &[u8], sig: usize) -> Vec<u8> {
        let mut file = body.to_vec();
        let at = file.len();
        file.extend(std::iter::repeat_n(0xaa, sig));
        let pe = 0x80usize;
        file[0..2].copy_from_slice(b"MZ");
        file[0x3c..0x40].copy_from_slice(&(pe as u32).to_le_bytes());
        file[pe..pe + 4].copy_from_slice(b"PE\0\0");
        file[pe + 24..pe + 26].copy_from_slice(&0x20bu16.to_le_bytes());
        let cert = pe + 24 + 112 + 32;
        file[cert..cert + 4].copy_from_slice(&(at as u32).to_le_bytes());
        file[cert + 4..cert + 8].copy_from_slice(&(sig as u32).to_le_bytes());
        file
    }

    #[test]
    fn a_signature_after_the_payload_is_skipped() {
        let stub = vec![0u8; 0x200];
        let unsigned = setup_of(&stub, b"zip bytes");
        let mut file = Cursor::new(signed(&unsigned, 64));
        let payload = locate(&mut file).unwrap().unwrap();
        assert_eq!((payload.offset, payload.len), (0x200, 9));
        verify(&mut file, &payload).unwrap();
    }

    #[test]
    fn the_window_seeks_within_the_payload() {
        let bytes = setup_of(b"0123", b"abcdef");
        let mut file = Cursor::new(bytes);
        let payload = locate(&mut file).unwrap().unwrap();
        let mut w = Window::new(file, &payload).unwrap();
        assert_eq!(w.seek(SeekFrom::End(-2)).unwrap(), 4);
        let mut rest = String::new();
        w.read_to_string(&mut rest).unwrap();
        assert_eq!(rest, "ef");
        assert!(w.seek(SeekFrom::Current(-10)).is_err());
    }
}
