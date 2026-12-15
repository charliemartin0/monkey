//! The public GitHub release for charliemartin0/monkey.
//!
//! One request reads the latest release. Asset bytes are fetched only after
//! the person accepts, from the https URLs that read returned. No token, no
//! second release poll, no account.

use std::collections::HashMap;
use std::io::Read;
use std::sync::Mutex;
use std::time::Duration;

use monkey_app::release::{ReleaseError, ReleaseIndex, ReleaseListing};

const LATEST: &str = "https://api.github.com/repos/charliemartin0/monkey/releases/latest";
const USER_AGENT: &str = concat!("monkey/", env!("CARGO_PKG_VERSION"));
/// A release binary is not a disk image. Past this, the asset is refused.
const ASSET_CAP: u64 = 256 * 1024 * 1024;

pub struct GithubRelease {
    urls: Mutex<HashMap<String, String>>,
}

impl GithubRelease {
    pub fn new() -> Self {
        Self {
            urls: Mutex::new(HashMap::new()),
        }
    }
}

impl Default for GithubRelease {
    fn default() -> Self {
        Self::new()
    }
}

impl ReleaseIndex for GithubRelease {
    fn latest(&self) -> Result<ReleaseListing, ReleaseError> {
        let body = api_get(LATEST)?;
        let (listing, urls) = parse_latest(&body)?;
        *self.urls.lock().expect("release urls") = urls;
        Ok(listing)
    }

    fn fetch(&self, name: &str) -> Result<Vec<u8>, ReleaseError> {
        let url = self
            .urls
            .lock()
            .expect("release urls")
            .get(name)
            .cloned()
            .ok_or_else(|| ReleaseError::Failed(format!("{name} is not in the release")))?;
        download(&url)
    }
}

fn api_get(url: &str) -> Result<String, ReleaseError> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(5))
        .timeout(Duration::from_secs(15))
        .build();
    match agent
        .get(url)
        .set("User-Agent", USER_AGENT)
        .set("Accept", "application/vnd.github+json")
        .call()
    {
        Ok(response) => response
            .into_string()
            .map_err(|_| ReleaseError::Failed("the release could not be read".into())),
        Err(ureq::Error::Status(404, _)) => Err(ReleaseError::Missing),
        Err(ureq::Error::Transport(_)) => {
            Err(ReleaseError::Unreachable("The network is down.".into()))
        }
        Err(ureq::Error::Status(status, _)) => {
            Err(ReleaseError::Failed(format!("GitHub answered {status}")))
        }
    }
}

fn download(url: &str) -> Result<Vec<u8>, ReleaseError> {
    if !url.starts_with("https://") {
        return Err(ReleaseError::Failed("the asset url is not https".into()));
    }
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(5))
        .timeout(Duration::from_secs(60))
        .build();
    match agent.get(url).set("User-Agent", USER_AGENT).call() {
        Ok(response) => {
            let mut bytes = Vec::new();
            response
                .into_reader()
                .take(ASSET_CAP + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| ReleaseError::Unreachable("The network is down.".into()))?;
            if bytes.len() as u64 > ASSET_CAP {
                return Err(ReleaseError::Failed(
                    "the asset is larger than a release binary".into(),
                ));
            }
            Ok(bytes)
        }
        Err(ureq::Error::Transport(_)) => {
            Err(ReleaseError::Unreachable("The network is down.".into()))
        }
        Err(ureq::Error::Status(status, _)) => {
            Err(ReleaseError::Failed(format!("GitHub answered {status}")))
        }
    }
}

fn parse_latest(body: &str) -> Result<(ReleaseListing, HashMap<String, String>), ReleaseError> {
    let value: serde_json::Value = serde_json::from_str(body)
        .map_err(|_| ReleaseError::Failed("the release could not be read".into()))?;
    let tag = value
        .get("tag_name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if tag.is_empty() {
        return Err(ReleaseError::Failed("the release has no tag".into()));
    }
    let mut names = Vec::new();
    let mut urls = HashMap::new();
    let Some(assets) = value.get("assets").and_then(|v| v.as_array()) else {
        return Err(ReleaseError::Failed("the release has no assets".into()));
    };
    for asset in assets {
        let name = asset.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let url = asset
            .get("browser_download_url")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if name.is_empty() || !url.starts_with("https://") {
            continue;
        }
        names.push(name.to_string());
        urls.insert(name.to_string(), url.to_string());
    }
    Ok((ReleaseListing { tag, names }, urls))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_release_payload_keeps_https_asset_urls() {
        let body = r#"{
            "tag_name": "v0.2.0",
            "assets": [
                {"name": "monkey", "browser_download_url": "https://github.com/charliemartin0/monkey/releases/download/v0.2.0/monkey"},
                {"name": "SHA256SUMS", "browser_download_url": "http://example.invalid/SHA256SUMS"}
            ]
        }"#;
        let (listing, urls) = parse_latest(body).unwrap();
        assert_eq!(listing.tag, "v0.2.0");
        assert_eq!(listing.names, vec!["monkey".to_string()]);
        assert!(urls["monkey"].starts_with("https://"));
        assert!(!urls.contains_key("SHA256SUMS"));
    }
}
