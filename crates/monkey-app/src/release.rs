//! Whether a published release is worth asking about, and what accepting does.
//!
//! The check is one read of the latest release. It does not download. Accepting
//! downloads the assets named in `SHA256SUMS`, checks each checksum, and writes
//! only into the directory the caller named. A mismatch writes nothing. A
//! decline does not fetch. Nothing here replaces a running binary.

use std::fs;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use monkey_domain::{DomainError, ReleaseVersion};

/// The checksum file a release attaches beside the binaries.
pub const CHECKSUMS: &str = "SHA256SUMS";

/// What the latest release listed. Names only: the check does not download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseListing {
    pub tag: String,
    pub names: Vec<String>,
}

/// The one public read, and a later download of one named asset.
pub trait ReleaseIndex: Send + Sync {
    fn latest(&self) -> Result<ReleaseListing, ReleaseError>;
    fn fetch(&self, name: &str) -> Result<Vec<u8>, ReleaseError>;
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ReleaseError {
    /// No release has been published. That is not a failure of the network.
    #[error("no release has been published")]
    Missing,
    /// The read did not reach GitHub.
    #[error("{0}")]
    Unreachable(String),
    /// GitHub answered, and the answer could not be used.
    #[error("{0}")]
    Failed(String),
}

/// What a check means for this build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateCheck {
    /// Same version, older, or no release. Nothing to ask.
    Quiet,
    Ask(UpdateOffer),
}

/// The ask, in the words the window shows. Accepting has not downloaded yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateOffer {
    pub tag: String,
    pub question: String,
    pub detail: String,
    pub accept: String,
    pub decline: String,
}

/// What the person did with the ask.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    Accept,
    Decline,
}

/// What answering did. Decline installs nothing. Accept stops at a path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answered {
    Declined,
    Ready { path: String },
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StageError {
    #[error("{0}")]
    Unreachable(String),
    /// The bytes did not match `SHA256SUMS`. Nothing was written.
    #[error("the checksum did not match")]
    Checksum,
    #[error("{0}")]
    Failed(String),
}

/// Reads the latest release and compares it with this build's version.
///
/// Does not call [`ReleaseIndex::fetch`]. A missing release is quiet, not an
/// error: there is nothing to ask about yet.
pub fn check(current: &str, index: &dyn ReleaseIndex) -> Result<UpdateCheck, ReleaseError> {
    let listing = match index.latest() {
        Ok(listing) => listing,
        Err(ReleaseError::Missing) => return Ok(UpdateCheck::Quiet),
        Err(error) => return Err(error),
    };
    let published = ReleaseVersion::parse(&listing.tag).map_err(release_version)?;
    let current = ReleaseVersion::parse(current).map_err(release_version)?;
    if !published.is_newer_than(&current) {
        return Ok(UpdateCheck::Quiet);
    }
    let tag = listing.tag;
    Ok(UpdateCheck::Ask(UpdateOffer {
        question: "A newer monkey is published.".to_string(),
        detail: format!(
            "{tag} — downloading checks the checksum and stops. Nothing running is replaced."
        ),
        accept: "Download".to_string(),
        decline: "Not now".to_string(),
        tag,
    }))
}

/// Accepts or declines an ask.
///
/// Decline does not fetch and does not write. Accept verifies every checksum
/// before the first write, and writes only under `dest`.
pub fn answer(
    choice: Choice,
    index: &dyn ReleaseIndex,
    dest: &Path,
) -> Result<Answered, StageError> {
    match choice {
        Choice::Decline => Ok(Answered::Declined),
        Choice::Accept => stage(index, dest).map(|path| Answered::Ready { path }),
    }
}

/// A temp directory for one tag. The tag is reduced to a single path segment.
pub fn stage_directory(tag: &str) -> PathBuf {
    let safe: String = tag
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .collect();
    let safe = if safe.is_empty() {
        "release".to_string()
    } else {
        safe
    };
    std::env::temp_dir().join(format!("monkey-update-{safe}"))
}

fn stage(index: &dyn ReleaseIndex, dest: &Path) -> Result<String, StageError> {
    let sums = index.fetch(CHECKSUMS)?;
    let expected = parse_sums(&sums)?;
    let mut files = Vec::with_capacity(expected.len());
    for (name, hex) in &expected {
        let bytes = index.fetch(name)?;
        if sha256_hex(&bytes) != *hex {
            return Err(StageError::Checksum);
        }
        files.push((name.clone(), bytes));
    }
    fs::create_dir_all(dest).map_err(|error| StageError::Failed(error.to_string()))?;
    let mut written = Vec::new();
    for (name, bytes) in &files {
        let path = dest.join(name);
        if path.parent() != Some(dest) {
            cleanup(&written);
            return Err(StageError::Failed(format!(
                "{name} is not a file in the release"
            )));
        }
        if let Err(error) = fs::write(&path, bytes) {
            cleanup(&written);
            return Err(StageError::Failed(error.to_string()));
        }
        written.push(path);
    }
    let sums_path = dest.join(CHECKSUMS);
    if let Err(error) = fs::write(&sums_path, &sums) {
        cleanup(&written);
        return Err(StageError::Failed(error.to_string()));
    }
    Ok(dest.display().to_string())
}

fn cleanup(written: &[PathBuf]) {
    for path in written {
        let _ = fs::remove_file(path);
    }
}

fn parse_sums(body: &[u8]) -> Result<Vec<(String, String)>, StageError> {
    let body = std::str::from_utf8(body)
        .map_err(|_| StageError::Failed("the checksum file is not text".into()))?;
    let mut rows = Vec::new();
    for line in body.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let hex = parts.next().unwrap_or("");
        let name = parts.next().unwrap_or("");
        if parts.next().is_some() || hex.len() != 64 || !hex.chars().all(|c| c.is_ascii_hexdigit())
        {
            return Err(StageError::Failed(
                "a checksum line could not be read".into(),
            ));
        }
        let name = name.strip_prefix('*').unwrap_or(name);
        if !asset_name(name) {
            return Err(StageError::Failed(
                "a checksum names something other than a release file".into(),
            ));
        }
        rows.push((name.to_string(), hex.to_ascii_lowercase()));
    }
    if rows.is_empty() {
        return Err(StageError::Failed("the checksum file is empty".into()));
    }
    Ok(rows)
}

fn asset_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains("..")
}

fn sha256_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0xf) as usize] as char);
    }
    out
}

fn release_version(error: DomainError) -> ReleaseError {
    ReleaseError::Failed(error.to_string())
}

impl From<ReleaseError> for StageError {
    fn from(error: ReleaseError) -> Self {
        match error {
            ReleaseError::Unreachable(message) => StageError::Unreachable(message),
            ReleaseError::Missing => StageError::Failed("no release has been published".into()),
            ReleaseError::Failed(message) => StageError::Failed(message),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use super::*;

    struct Fake {
        latest: Mutex<Result<ReleaseListing, ReleaseError>>,
        files: Mutex<HashMap<String, Vec<u8>>>,
        fetches: Mutex<Vec<String>>,
    }

    impl Fake {
        fn release(tag: &str, files: HashMap<String, Vec<u8>>) -> Self {
            let names = files.keys().cloned().collect();
            Self {
                latest: Mutex::new(Ok(ReleaseListing {
                    tag: tag.to_string(),
                    names,
                })),
                files: Mutex::new(files),
                fetches: Mutex::new(Vec::new()),
            }
        }
    }

    impl ReleaseIndex for Fake {
        fn latest(&self) -> Result<ReleaseListing, ReleaseError> {
            self.latest.lock().expect("latest").clone()
        }

        fn fetch(&self, name: &str) -> Result<Vec<u8>, ReleaseError> {
            self.fetches.lock().expect("fetches").push(name.to_string());
            self.files
                .lock()
                .expect("files")
                .get(name)
                .cloned()
                .ok_or_else(|| ReleaseError::Failed(format!("{name} is not in the release")))
        }
    }

    fn good_files() -> HashMap<String, Vec<u8>> {
        let monkey = b"monkey-bytes".to_vec();
        let monkeyd = b"monkeyd-bytes".to_vec();
        let sums = format!(
            "{}  monkey\n{}  monkeyd\n",
            sha256_hex(&monkey),
            sha256_hex(&monkeyd)
        );
        HashMap::from([
            ("monkey".to_string(), monkey),
            ("monkeyd".to_string(), monkeyd),
            (CHECKSUMS.to_string(), sums.into_bytes()),
        ])
    }

    #[test]
    fn a_newer_release_is_an_ask_and_downloads_nothing() {
        let fake = Fake::release("v0.2.0", good_files());
        let check = check("0.1.0", &fake).unwrap();
        let UpdateCheck::Ask(offer) = check else {
            panic!("expected an ask");
        };
        assert_eq!(offer.tag, "v0.2.0");
        assert!(offer.detail.contains("v0.2.0"));
        assert!(offer.detail.contains("Nothing running is replaced"));
        assert!(fake.fetches.lock().unwrap().is_empty());
    }

    #[test]
    fn the_same_version_is_not_an_ask() {
        let fake = Fake::release("v0.1.0", good_files());
        assert!(matches!(check("0.1.0", &fake).unwrap(), UpdateCheck::Quiet));
        assert!(fake.fetches.lock().unwrap().is_empty());
    }

    #[test]
    fn a_bad_checksum_is_refused() {
        let monkey = b"monkey-bytes".to_vec();
        let sums = format!("{}  monkey\n", "ab".repeat(32));
        let fake = Fake::release(
            "v0.2.0",
            HashMap::from([
                ("monkey".to_string(), monkey),
                (CHECKSUMS.to_string(), sums.into_bytes()),
            ]),
        );
        let dir = tempfile::tempdir().unwrap();
        let error = answer(Choice::Accept, &fake, dir.path()).unwrap_err();
        assert!(matches!(error, StageError::Checksum));
        assert!(!dir.path().join("monkey").exists());
        assert!(dir.path().read_dir().unwrap().next().is_none());
    }

    #[test]
    fn a_declined_ask_installs_nothing() {
        let fake = Fake::release("v0.2.0", good_files());
        let UpdateCheck::Ask(_) = check("0.1.0", &fake).unwrap() else {
            panic!("expected an ask");
        };
        let dir = tempfile::tempdir().unwrap();
        let answered = answer(Choice::Decline, &fake, dir.path()).unwrap();
        assert_eq!(answered, Answered::Declined);
        assert!(fake.fetches.lock().unwrap().is_empty());
        assert!(dir.path().read_dir().unwrap().next().is_none());
    }

    #[test]
    fn a_matching_checksum_is_ready_inside_the_given_directory() {
        let fake = Fake::release("v0.2.0", good_files());
        let dir = tempfile::tempdir().unwrap();
        let answered = answer(Choice::Accept, &fake, dir.path()).unwrap();
        let Answered::Ready { path } = answered else {
            panic!("expected a ready path");
        };
        assert_eq!(path, dir.path().display().to_string());
        assert_eq!(
            fs::read(dir.path().join("monkey")).unwrap(),
            b"monkey-bytes"
        );
        assert_eq!(
            fs::read(dir.path().join("monkeyd")).unwrap(),
            b"monkeyd-bytes"
        );
    }
}
