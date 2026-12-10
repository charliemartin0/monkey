//! The filesystem adapter: Monkey's kit state under one root.
//!
//! This is the only crate that knows a project is a directory, that a transcript
//! is JSONL, or that a manifest is TOML.

pub mod dto;
pub mod store;

pub use store::FsStore;
