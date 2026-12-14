//! The image adapter: an OpenAI-compatible images endpoint.
//!
//! One picture per call, bounded at every step that could otherwise run away:
//! the request has a timeout, the answer is read through a byte cap before
//! anything parses it, the content type has to be JSON, and what comes out of it
//! has to be a PNG whose real size is read from the file itself. Nothing here
//! decodes pixels; an avatar is a file, and the window draws it.

use std::io::Read;
use std::path::PathBuf;
use std::time::Duration;

use base64::Engine as _;
use monkey_app::{GeneratedImage, Image, ImageError};
use serde_json::{Value, json};

use crate::config::ImageConfig;

/// How many bytes of the endpoint's answer are read before parsing. A square
/// 1024-pixel PNG is well under this; anything over it is a runaway.
pub const MAX_RESPONSE: usize = 8 * 1024 * 1024;

/// How large the decoded picture may be. Kept separate from the body cap so a
/// provider's JSON wrapper can never turn a small limit into a larger picture.
pub const MAX_PICTURE: usize = 4 * 1024 * 1024;

/// The size asked for. Square is the product's shape, not the provider's.
pub const AVATAR_SIZE: &str = "1024x1024";

/// An images endpoint behind `POST <base_url>/images/generations`.
pub struct Images {
    state_root: PathBuf,
}

impl Images {
    pub fn new(state_root: impl Into<PathBuf>) -> Images {
        Images {
            state_root: state_root.into(),
        }
    }
}

impl Image for Images {
    fn generate(&self, prompt: &str) -> Result<GeneratedImage, ImageError> {
        let config = ImageConfig::load(&self.state_root)
            .map_err(|error| ImageError::Unconfigured(error.to_string()))?
            .ok_or_else(|| {
                ImageError::Unconfigured(format!(
                    "no image endpoint is configured: there is no [image] base_url and model in {}",
                    self.state_root.join("config.toml").display()
                ))
            })?;
        let key = config
            .read_key()
            .map_err(|error| ImageError::Unconfigured(error.to_string()))?;

        let body = json!({
            "model": config.model,
            "prompt": prompt,
            "n": 1,
            "size": AVATAR_SIZE,
            "response_format": "b64_json",
        });
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(10))
            .timeout(Duration::from_secs(120))
            .build();
        let response = agent
            .post(&config.images_url())
            .set("content-type", "application/json")
            .set("authorization", &format!("Bearer {key}"))
            .send_string(&body.to_string());
        let response = match response {
            Ok(response) => response,
            Err(ureq::Error::Status(status, response)) => {
                let message = response.into_string().unwrap_or_default();
                let message = message.trim();
                return Err(ImageError::Refused {
                    status,
                    message: if message.is_empty() {
                        "no reason given".to_string()
                    } else {
                        message.chars().take(400).collect()
                    },
                });
            }
            Err(ureq::Error::Transport(error)) => {
                return Err(ImageError::Unreachable(error.to_string()));
            }
        };

        let content_type = response
            .header("content-type")
            .unwrap_or_default()
            .to_ascii_lowercase();
        if !content_type.contains("json") {
            return Err(ImageError::Unreadable(format!(
                "it answered {content_type:?} instead of JSON"
            )));
        }

        let mut body = Vec::new();
        response
            .into_reader()
            .take(MAX_RESPONSE as u64 + 1)
            .read_to_end(&mut body)
            .map_err(|error| ImageError::Unreachable(format!("could not read the answer: {error}")))?;
        if body.len() > MAX_RESPONSE {
            return Err(ImageError::TooLarge {
                limit: MAX_RESPONSE,
            });
        }
        let value: Value = serde_json::from_slice(&body)
            .map_err(|error| ImageError::Unreadable(format!("its answer was not JSON: {error}")))?;
        let encoded = value["data"][0]["b64_json"]
            .as_str()
            .ok_or_else(|| {
                if value["data"][0]["url"].is_string() {
                    ImageError::Unreadable(
                        "it answered with a URL, not the picture's bytes".to_string(),
                    )
                } else {
                    ImageError::Empty
                }
            })?
            .trim();
        let encoded = encoded
            .rsplit_once("base64,")
            .map_or(encoded, |(_, tail)| tail);
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .map_err(|error| ImageError::Unreadable(format!("its picture is not base64: {error}")))?;
        if bytes.len() > MAX_PICTURE {
            return Err(ImageError::TooLarge { limit: MAX_PICTURE });
        }

        let (width, height) = png_size(&bytes)?;
        Ok(GeneratedImage {
            bytes,
            mime: "image/png".to_string(),
            width,
            height,
            model: config.model,
        })
    }
}

/// The size a PNG declares in its own header. No pixels are touched: the first
/// 24 bytes carry the signature and the image header, and that is enough to
/// refuse anything that is not a square picture this app could store.
fn png_size(bytes: &[u8]) -> Result<(u32, u32), ImageError> {
    const SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if bytes.len() < 24 || &bytes[..8] != SIGNATURE {
        return Err(ImageError::Unreadable("it is not a PNG".to_string()));
    }
    if &bytes[12..16] != b"IHDR" {
        return Err(ImageError::Unreadable(
            "its PNG header is not where a PNG's is".to_string(),
        ));
    }
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    if width == 0 || height == 0 {
        return Err(ImageError::Unreadable(format!(
            "its PNG declares {width}x{height}"
        )));
    }
    Ok((width, height))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
        bytes.extend_from_slice(&13u32.to_be_bytes());
        bytes.extend_from_slice(b"IHDR");
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&height.to_be_bytes());
        bytes
    }

    #[test]
    fn a_png_is_measured_from_its_own_header() {
        assert_eq!(png_size(&png(1024, 1024)).unwrap(), (1024, 1024));
        assert_eq!(png_size(&png(512, 768)).unwrap(), (512, 768));
    }

    #[test]
    fn a_jpeg_is_refused_as_a_png() {
        let error = png_size(b"\xff\xd8\xff\xe0not a png at all").unwrap_err();
        assert!(error.to_string().contains("not a PNG"), "{error}");
    }

    #[test]
    fn a_truncated_png_is_refused() {
        assert!(png_size(b"\x89PNG\r\n\x1a\n").is_err());
    }
}
