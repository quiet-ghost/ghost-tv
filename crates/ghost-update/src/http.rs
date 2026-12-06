//! The feed (revalidated by ETag) and downloads, hashed as they stream and cut off past the
//! signed size. Requests send only `User-Agent: ghost-tv/<version>`, nothing that identifies the
//! install.
//!
//! Adapted from opencode-rune's `features/updater` (MIT, see `LICENSE.opencode-rune`).

use std::io::{Read as _, Write as _};
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use crate::error::{Fetch, UpdateError};
use crate::feed::{Target, Transport, loopback};
use crate::version::Version;

const FEED_TIMEOUT: Duration = Duration::from_secs(60);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(3600);
/// A feed is a few hundred bytes; anything past this isn't one.
pub const MAX_FEED_BYTES: u64 = 256 * 1024;
/// A `.minisig` file is about 300 bytes.
pub const MAX_SIGNATURE_BYTES: u64 = 4 * 1024;

/// Not yet verified.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signed {
    pub feed: Vec<u8>,
    pub signature: String,
}

struct Cached {
    url: String,
    etag: String,
    signed: Signed,
}

pub struct Client {
    transport: Transport,
    user_agent: String,
    cache: Mutex<Option<Cached>>,
}

impl Client {
    pub fn new(transport: Transport, running: &Version) -> Self {
        Self { transport, user_agent: format!("{}/{running}", crate::APP), cache: Mutex::new(None) }
    }

    fn agent(&self, url: &str, timeout: Duration) -> Result<ureq::Agent, UpdateError> {
        if !self.transport.allows(url) {
            return Err(UpdateError::InsecureUrl { url: url.to_owned() });
        }
        let https_only = !(self.transport == Transport::AllowLoopback && loopback(url));
        Ok(ureq::Agent::config_builder()
            .timeout_global(Some(timeout))
            .http_status_as_error(false)
            .https_only(https_only)
            .user_agent(self.user_agent.as_str())
            .build()
            .into())
    }

    fn get(&self, fetch: Fetch, url: &str, timeout: Duration, etag: Option<&str>) -> Result<ureq::http::Response<ureq::Body>, UpdateError> {
        let agent = self.agent(url, timeout)?;
        let mut request = agent.get(url);
        if let Some(etag) = etag {
            request = request.header("If-None-Match", etag);
        }
        let response = request.call().map_err(|e| UpdateError::Network { fetch, detail: e.to_string() })?;
        let status = response.status().as_u16();
        if (200..300).contains(&status) || (status == 304 && etag.is_some()) {
            Ok(response)
        } else {
            Err(UpdateError::Status { fetch, status })
        }
    }

    fn read_limited(fetch: Fetch, response: &mut ureq::http::Response<ureq::Body>, limit: u64) -> Result<Vec<u8>, UpdateError> {
        response.body_mut().with_config().limit(limit).read_to_vec().map_err(|e| match e {
            ureq::Error::BodyExceedsLimit(_) => UpdateError::TooLarge { fetch, limit },
            e => UpdateError::Network { fetch, detail: e.to_string() },
        })
    }

    /// An unchanged feed (304) reuses the cached signature.
    pub fn fetch_feed(&self, url: &str) -> Result<Signed, UpdateError> {
        self.fetch_signed(url, Fetch::Feed, Fetch::Signature)
    }

    /// A small file read whole, cut off past `limit` bytes; no cache, so a moved pointer is seen.
    pub fn fetch_small(&self, url: &str, what: Fetch, limit: u64) -> Result<Vec<u8>, UpdateError> {
        let mut response = self.get(what, url, FEED_TIMEOUT, None)?;
        Self::read_limited(what, &mut response, limit)
    }

    /// A small signed file and its `.minisig` beside it (the feed, the tools list), not yet verified.
    pub fn fetch_signed(&self, url: &str, what: Fetch, signature_of: Fetch) -> Result<Signed, UpdateError> {
        let mut cache = self.cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let etag = cache.as_ref().filter(|c| c.url == url).map(|c| c.etag.clone());
        let mut response = self.get(what, url, FEED_TIMEOUT, etag.as_deref())?;
        if response.status().as_u16() == 304
            && let Some(cached) = cache.as_ref()
        {
            return Ok(cached.signed.clone());
        }
        let new_etag = response
            .headers()
            .get("etag")
            .and_then(|v| v.to_str().ok())
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty() && !v.chars().any(char::is_control));
        let feed = Self::read_limited(what, &mut response, MAX_FEED_BYTES)?;
        let signature_url = format!("{url}.minisig");
        let mut response = self.get(signature_of, &signature_url, FEED_TIMEOUT, None)?;
        let signature = Self::read_limited(signature_of, &mut response, MAX_SIGNATURE_BYTES)?;
        let signature = String::from_utf8(signature).map_err(|_| UpdateError::Signature(crate::SignatureError::Malformed("not text".into())))?;
        let signed = Signed { feed, signature };
        *cache = new_etag.map(|etag| Cached { url: url.to_owned(), etag, signed: signed.clone() });
        Ok(signed)
    }

    /// A failed download leaves no file.
    pub fn download(&self, target: &Target, dest: &Path, progress: &mut dyn FnMut(u64, u64)) -> Result<(), UpdateError> {
        self.download_as(Fetch::Download, target, dest, progress)
    }

    /// [`Client::download`], with errors naming `what`.
    pub fn download_as(&self, what: Fetch, target: &Target, dest: &Path, progress: &mut dyn FnMut(u64, u64)) -> Result<(), UpdateError> {
        let result = self.download_inner(what, target, dest, progress);
        if result.is_err() {
            std::fs::remove_file(dest).ok();
        }
        result
    }

    fn download_inner(&self, what: Fetch, target: &Target, dest: &Path, progress: &mut dyn FnMut(u64, u64)) -> Result<(), UpdateError> {
        let mut response = self.get(what, &target.url, DOWNLOAD_TIMEOUT, None)?;
        let mut file = std::fs::File::create(dest).map_err(|e| UpdateError::io("create", dest, &e))?;
        let mut reader = response.body_mut().as_reader();
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 64 * 1024];
        let mut written: u64 = 0;
        progress(0, target.size);
        loop {
            let n = reader.read(&mut buf).map_err(|e| UpdateError::Network { fetch: what, detail: e.to_string() })?;
            if n == 0 {
                break;
            }
            written += n as u64;
            if written > target.size {
                return Err(UpdateError::TooLarge { fetch: what, limit: target.size });
            }
            let chunk = buf.get(..n).unwrap_or_default();
            hasher.update(chunk);
            file.write_all(chunk).map_err(|e| UpdateError::io("write", dest, &e))?;
            progress(written, target.size);
        }
        file.sync_all().map_err(|e| UpdateError::io("write", dest, &e))?;
        if written != target.size {
            return Err(UpdateError::Size { expected: target.size, actual: written });
        }
        if hasher.hex() != target.sha256 {
            return Err(UpdateError::Hash);
        }
        Ok(())
    }
}

pub struct Sha256(ring::digest::Context);

impl Sha256 {
    pub fn new() -> Self {
        Self(ring::digest::Context::new(&ring::digest::SHA256))
    }

    pub fn update(&mut self, data: &[u8]) {
        self.0.update(data);
    }

    pub fn hex(self) -> String {
        self.0.finish().as_ref().iter().map(|b| format!("{b:02x}")).collect()
    }

    pub fn of(data: &[u8]) -> String {
        let mut h = Self::new();
        h.update(data);
        h.hex()
    }
}

impl Default for Sha256 {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_of_known_input() {
        assert_eq!(Sha256::of(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn refuses_plain_http_before_asking() {
        let client = Client::new(Transport::HttpsOnly, &Version::parse("0.1.0").unwrap());
        assert!(matches!(client.fetch_feed("http://example.com/stable.json"), Err(UpdateError::InsecureUrl { .. })));
        let loopback = Client::new(Transport::HttpsOnly, &Version::parse("0.1.0").unwrap());
        assert!(matches!(loopback.fetch_feed("http://127.0.0.1:9/stable.json"), Err(UpdateError::InsecureUrl { .. })), "loopback only for test builds");
    }
}
