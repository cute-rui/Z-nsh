//! Offline-first synchronization of an explicitly selected library.
//! No credentials, absolute paths, caches or media bytes enter the Git tree.
mod crypto;
mod delivery;
mod engine;
mod git;
mod media;
mod releases;
mod reports;
pub use releases::Installer;
mod service;
pub use service::{camera_tag, scan_luma, SessionCounts, SyncService};

pub use crypto::Recovery;
pub use engine::*;
pub use git::{ConfigStore, GitStore};
pub use media::{MediaStore, RemoteMedia};

use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};
use zeroize::Zeroize;

pub type Result<T> = std::result::Result<T, Error>;

/// Deliberately closed errors. Transport errors can contain signed URLs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    InvalidConfig,
    InvalidPath,
    WrongKey,
    VaultMismatch,
    RemoteChanged,
    Auth,
    Network,
    RateLimit,
    Quota,
    Integrity,
    Unsupported,
    LocalIo,
    Locked,
    Paused,
    Conflict,
    NotFound,
    NeedsMedia,
    Keyring,
    HostKey,
    InvalidDocument,
    TooLarge,
    CatalogLimit,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for Error {}
impl From<std::io::Error> for Error {
    fn from(_: std::io::Error) -> Self {
        Self::LocalIo
    }
}
impl From<serde_json::Error> for Error {
    fn from(_: serde_json::Error) -> Self {
        Self::InvalidDocument
    }
}
impl From<rust_git::Error> for Error {
    fn from(error: rust_git::Error) -> Self {
        match error {
            rust_git::Error::TooLarge(_) => Self::CatalogLimit,
            _ => Self::Integrity,
        }
    }
}
impl From<ureq::Error> for Error {
    fn from(e: ureq::Error) -> Self {
        match e {
            ureq::Error::Status(401 | 403, _) => Self::Auth,
            ureq::Error::Status(404, _) => Self::NotFound,
            ureq::Error::Status(409 | 412, _) => Self::RemoteChanged,
            ureq::Error::Status(429, _) => Self::RateLimit,
            ureq::Error::Status(507, _) => Self::Quota,
            ureq::Error::Status(408 | 500..=599, _) | ureq::Error::Transport(_) => Self::Network,
            _ => Self::Unsupported,
        }
    }
}

pub(crate) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

#[derive(Serialize, Deserialize, Default, Zeroize)]
#[zeroize(drop)]
pub struct Credentials {
    pub git_token: String,
    #[serde(default)]
    pub media_secret: String,
    pub recovery: String,
}

fn client() -> ureq::Agent {
    client_builder().build()
}

fn client_builder() -> ureq::AgentBuilder {
    use std::time::Duration;
    ureq::AgentBuilder::new()
        .redirects(0)
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(90))
        .timeout_write(Duration::from_secs(90))
}

fn endpoint(raw: &str) -> Result<url::Url> {
    let url = url::Url::parse(raw).map_err(|_| Error::InvalidConfig)?;
    if !(url.scheme() == "https"
        || (cfg!(test) && url.scheme() == "http" && url.host_str() == Some("127.0.0.1")))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.host_str().is_none()
    {
        return Err(Error::InvalidConfig);
    }
    Ok(url)
}
fn basic(user: &str, password: &str) -> Result<String> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    if user.contains(':') || password.is_empty() {
        return Err(Error::InvalidConfig);
    }
    Ok(format!(
        "Basic {}",
        STANDARD.encode(zeroize::Zeroizing::new(format!("{user}:{password}")).as_bytes())
    ))
}
fn read_limited(mut reader: impl Read, max: usize) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    reader
        .by_ref()
        .take(max as u64 + 1)
        .read_to_end(&mut data)?;
    if data.len() > max {
        return Err(Error::TooLarge);
    }
    Ok(data)
}
fn atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let parent = path.parent().ok_or(Error::InvalidPath)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path).map_err(|_| Error::LocalIo)?;
    Ok(())
}

#[cfg(test)]
mod tests;
