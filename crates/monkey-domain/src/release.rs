//! A published version of this build.
//!
//! Comparing two versions is a rule, not a view: `v0.1.0` and `0.1.0` are the
//! same release, and only a strictly newer one is worth asking about. Nothing
//! here fetches, writes, or hashes.

use crate::DomainError;

/// `major.minor.patch`, optionally a pre-release, with or without a leading `v`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseVersion {
    major: u64,
    minor: u64,
    patch: u64,
    pre: Option<String>,
}

impl ReleaseVersion {
    pub fn parse(raw: &str) -> Result<Self, DomainError> {
        let raw = raw.trim();
        let raw = raw.strip_prefix('v').unwrap_or(raw);
        if raw.is_empty() {
            return Err(DomainError::invalid("a release version is empty"));
        }
        let (numeric, pre) = match raw.split_once('-') {
            Some((numeric, pre)) => (numeric, Some(pre)),
            None => (raw, None),
        };
        let mut parts = numeric.split('.');
        let major = parse_part(parts.next())?;
        let minor = parse_part(parts.next())?;
        let patch = parse_part(parts.next())?;
        if parts.next().is_some() {
            return Err(DomainError::invalid(
                "a release version is major.minor.patch",
            ));
        }
        let pre = match pre {
            None => None,
            Some("") => return Err(DomainError::invalid("a pre-release suffix is empty")),
            Some(pre) if pre.chars().all(|c| c.is_ascii_alphanumeric() || c == '.') => {
                Some(pre.to_string())
            }
            Some(_) => {
                return Err(DomainError::invalid(
                    "a pre-release suffix has characters a version cannot carry",
                ));
            }
        };
        Ok(Self {
            major,
            minor,
            patch,
            pre,
        })
    }

    /// True when this version should be offered over `current`.
    ///
    /// A pre-release is older than the same numeric release. Equal versions,
    /// including `v0.1.0` against `0.1.0`, are not newer.
    pub fn is_newer_than(&self, current: &Self) -> bool {
        let ours = (self.major, self.minor, self.patch);
        let theirs = (current.major, current.minor, current.patch);
        if ours != theirs {
            return ours > theirs;
        }
        match (&self.pre, &current.pre) {
            (None, None) | (Some(_), None) => false,
            (None, Some(_)) => true,
            (Some(ours), Some(theirs)) => ours > theirs,
        }
    }
}

fn parse_part(part: Option<&str>) -> Result<u64, DomainError> {
    let Some(part) = part else {
        return Err(DomainError::invalid(
            "a release version is major.minor.patch",
        ));
    };
    if part.is_empty() || !part.chars().all(|c| c.is_ascii_digit()) {
        return Err(DomainError::invalid(
            "a release version is major.minor.patch",
        ));
    }
    part.parse()
        .map_err(|_| DomainError::invalid("a release version is major.minor.patch"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_v_prefix_is_the_same_version() {
        let tagged = ReleaseVersion::parse("v0.1.0").unwrap();
        let bare = ReleaseVersion::parse("0.1.0").unwrap();
        assert!(!tagged.is_newer_than(&bare));
        assert!(!bare.is_newer_than(&tagged));
    }

    #[test]
    fn a_greater_patch_is_newer() {
        let next = ReleaseVersion::parse("v0.2.0").unwrap();
        let current = ReleaseVersion::parse("0.1.0").unwrap();
        assert!(next.is_newer_than(&current));
        assert!(!current.is_newer_than(&next));
    }
}
