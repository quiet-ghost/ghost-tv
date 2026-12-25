//! A pointer: a number as decimal text and a newline, read before the signed file it leads to (the
//! current tools list's sequence at [`super::POINTER_URL`], the dev channel's newest build
//! number). It isn't signed, so it is read strictly and only ever names which signed file to fetch.

use std::fmt;

use super::list::MAX_SEQUENCE;

/// Read at most this much: a number is at most 12 digits.
pub const MAX_BYTES: u64 = 32;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PointerError {
    Empty,
    /// Anything but ASCII digits and one final newline (a sign, spaces, CR, a BOM, more lines).
    NotDigits,
    LeadingZero,
    TooHigh,
}

impl fmt::Display for PointerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PointerError::Empty => write!(f, "it's empty"),
            PointerError::NotDigits => write!(f, "it holds more than digits and a newline"),
            PointerError::LeadingZero => write!(f, "it starts with 0"),
            PointerError::TooHigh => write!(f, "it's past {MAX_SEQUENCE}"),
        }
    }
}

impl std::error::Error for PointerError {}

/// The number `body` names: 1 to [`MAX_SEQUENCE`], decimal, no leading zero, optionally
/// followed by `\n`; nothing else.
pub fn parse(body: &[u8]) -> Result<u64, PointerError> {
    let digits = body.strip_suffix(b"\n").unwrap_or(body);
    if digits.is_empty() {
        return Err(PointerError::Empty);
    }
    if !digits.iter().all(u8::is_ascii_digit) {
        return Err(PointerError::NotDigits);
    }
    if digits.first() == Some(&b'0') {
        return Err(PointerError::LeadingZero);
    }
    if digits.len() > 12 {
        return Err(PointerError::TooHigh);
    }
    let n = digits.iter().fold(0u64, |n, d| n * 10 + u64::from(d - b'0'));
    if n > MAX_SEQUENCE { Err(PointerError::TooHigh) } else { Ok(n) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_sequence_and_nothing_else() {
        assert_eq!(parse(b"1796472000\n"), Ok(1_796_472_000));
        assert_eq!(parse(b"1796472000"), Ok(1_796_472_000), "no final newline");
        assert_eq!(parse(b"1\n"), Ok(1));
        assert_eq!(parse(b"100000000000\n"), Ok(MAX_SEQUENCE), "the bound itself");
        for (body, error) in [
            (&b""[..], PointerError::Empty),
            (b"\n", PointerError::Empty),
            (b"\n\n", PointerError::NotDigits),
            (b"garbage", PointerError::NotDigits),
            (b"-1\n", PointerError::NotDigits),
            (b"+1\n", PointerError::NotDigits),
            (b" 1\n", PointerError::NotDigits),
            (b"1 \n", PointerError::NotDigits),
            (b"1\r\n", PointerError::NotDigits),
            (b"\xef\xbb\xbf1\n", PointerError::NotDigits),
            (b"1\n2\n", PointerError::NotDigits),
            (b"1\nx", PointerError::NotDigits),
            (b"1e9\n", PointerError::NotDigits),
            (b"0x1f\n", PointerError::NotDigits),
            (b"0\n", PointerError::LeadingZero),
            (b"007\n", PointerError::LeadingZero),
            (b"100000000001\n", PointerError::TooHigh),
            (b"999999999999\n", PointerError::TooHigh),
            (b"18446744073709551616\n", PointerError::TooHigh),
            (b"99999999999999999999999999999\n", PointerError::TooHigh),
        ] {
            assert_eq!(parse(body), Err(error), "{:?}", String::from_utf8_lossy(body));
        }
    }
}