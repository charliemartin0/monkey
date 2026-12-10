//! The Monkey window: a Rune view of one project on a local monkeyd.
//!
//! `state` holds what the daemon last said and the worker that fetches it;
//! `client` speaks the daemon's socket; `view` draws the window; `theme` is the paint;
//! `markdown` reads the little of it a plan and a report need.

pub mod client;
pub mod markdown;
pub mod state;
pub mod theme;
pub mod view;
