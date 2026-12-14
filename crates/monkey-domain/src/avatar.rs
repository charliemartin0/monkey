//! A bot's avatar: which file is current, who made it, and when.
//!
//! The record is the only truth about which file is current; the bytes live
//! beside it in the bot's own folder. A bot with no avatar is normal, and an
//! avatar that is replaced or cleared must never be brought back by a generation
//! that started earlier.

use crate::{DomainError, Id, Timestamp};

/// The file an avatar lives in, inside the bot's folder.
pub const AVATAR_FILE: &str = "avatar.png";

/// How an avatar came to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AvatarSource {
    /// Made by the image endpoint from the bot's own description.
    Generated,
    /// A file the person put there themselves.
    Custom,
}

impl AvatarSource {
    pub fn as_str(self) -> &'static str {
        match self {
            AvatarSource::Generated => "generated",
            AvatarSource::Custom => "custom",
        }
    }

    pub fn parse(value: &str) -> Option<AvatarSource> {
        match value.trim() {
            "generated" => Some(AvatarSource::Generated),
            "custom" => Some(AvatarSource::Custom),
            _ => None,
        }
    }
}

/// One avatar: its identity (used to match a generation against the record it
/// started from), the file it lives in, and how it was made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Avatar {
    id: Id,
    source: AvatarSource,
    file: String,
    prompt: Option<String>,
    model: Option<String>,
    at: Timestamp,
}

impl Avatar {
    /// An avatar the image endpoint made. A generated avatar names the prompt it
    /// answered and the model that answered it, so the picture can be explained
    /// later.
    pub fn generated(
        id: Id,
        file: impl Into<String>,
        prompt: impl Into<String>,
        model: impl Into<String>,
        at: Timestamp,
    ) -> Result<Avatar, DomainError> {
        Avatar::restore(
            id,
            AvatarSource::Generated,
            file,
            Some(prompt.into()),
            Some(model.into()),
            at,
        )
    }

    /// An avatar the person supplied. Nothing generated it, so nothing is
    /// claimed about it.
    pub fn custom(
        id: Id,
        file: impl Into<String>,
        at: Timestamp,
    ) -> Result<Avatar, DomainError> {
        Avatar::restore(id, AvatarSource::Custom, file, None, None, at)
    }

    /// Rebuilds an avatar read from storage, checking the same invariants.
    pub fn restore(
        id: Id,
        source: AvatarSource,
        file: impl Into<String>,
        prompt: Option<String>,
        model: Option<String>,
        at: Timestamp,
    ) -> Result<Avatar, DomainError> {
        let file = file.into().trim().to_string();
        if file.is_empty() {
            return Err(DomainError::invalid("an avatar needs a file"));
        }
        if file.len() > 64 || file.contains('/') || file.contains('\\') || file == ".." {
            return Err(DomainError::invalid(format!(
                "an avatar's file is a bare name inside the bot's folder, not {file:?}"
            )));
        }
        let prompt = prompt.map(|prompt| prompt.trim().to_string());
        let model = model.map(|model| model.trim().to_string());
        match source {
            AvatarSource::Generated => {
                if prompt.as_deref().is_none_or(str::is_empty) {
                    return Err(DomainError::invalid(
                        "a generated avatar names the prompt that made it",
                    ));
                }
                if model.as_deref().is_none_or(str::is_empty) {
                    return Err(DomainError::invalid(
                        "a generated avatar names the model that made it",
                    ));
                }
            }
            AvatarSource::Custom => {
                if prompt.is_some() || model.is_some() {
                    return Err(DomainError::invalid(
                        "a custom avatar was not made by a prompt or a model",
                    ));
                }
            }
        }
        Ok(Avatar {
            id,
            source,
            file,
            prompt,
            model,
            at,
        })
    }

    pub fn id(&self) -> &Id {
        &self.id
    }

    pub fn source(&self) -> AvatarSource {
        self.source
    }

    pub fn file(&self) -> &str {
        &self.file
    }

    pub fn prompt(&self) -> Option<&str> {
        self.prompt.as_deref()
    }

    pub fn model(&self) -> Option<&str> {
        self.model.as_deref()
    }

    pub fn at(&self) -> Timestamp {
        self.at
    }
}
