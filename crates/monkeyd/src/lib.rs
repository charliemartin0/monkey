//! monkeyd: the composition root. It wires the filesystem adapter, the model
//! adapter and the clock behind a unix socket. No rule lives here.

pub mod activity;
pub mod api;
pub mod bots;
pub mod briefing;
pub mod client;
pub mod clock;
pub mod config;
pub mod digest;
pub mod dispatch;
pub mod doctor;
pub mod engine;
pub mod evidence;
pub mod github;
pub mod http;
pub mod image;
pub mod jev;
pub mod landing;
pub mod mcp;
pub mod model;
pub mod onboarding;
pub mod pull_list;
pub mod pulls;
pub mod quota;
pub mod remote;
pub mod scheduler;
pub mod server;
pub mod status;
pub mod update;

pub use client::{Client, ClientError};
pub use clock::SystemClock;
pub use config::{
    ConfigError, DigestConfig, EngineConfig, ImageConfig, ModelConfig, RootAnswerConfig,
};
pub use digest::DigestChat;
pub use dispatch::Dispatches;
pub use engine::Started;
pub use image::Images;
pub use jev::JevClient;
pub use model::ChatCompletions;
pub use quota::SyntheticQuota;
pub use server::{ServerError, serve};

use std::path::{Path, PathBuf};

/// The default state root: `$MONKEY_STATE`, else `$XDG_DATA_HOME/monkey`, else
/// `~/.local/share/monkey`.
///
/// A server install uses `/var/lib/otter/monkey` and passes it with `--state`;
/// nothing here requires root.
pub fn default_state_root() -> PathBuf {
    if let Some(dir) = std::env::var_os("MONKEY_STATE") {
        return PathBuf::from(dir);
    }
    if let Some(dir) = std::env::var_os("XDG_DATA_HOME") {
        return Path::new(&dir).join("monkey");
    }
    if let Some(home) = std::env::var_os("HOME") {
        return Path::new(&home).join(".local/share/monkey");
    }
    PathBuf::from("monkey-state")
}
