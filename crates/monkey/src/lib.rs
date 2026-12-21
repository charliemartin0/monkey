//! The Monkey window: a Rune view of one project on a local monkeyd.
//!
//! `state` holds what the daemon last said and the worker that fetches it;
//! `client` speaks the daemon's socket; `view` draws the window.

pub mod attention;
pub mod client;
pub mod demo;
pub mod diff;
pub mod doctor;
pub mod dispatch_diff;
pub mod engine;
pub mod engine_settings;
pub mod evidence;
pub mod github;
pub mod mark;
pub mod markdown;
pub mod mermaid;
pub mod onboarding;
pub mod parts;
pub mod perf;
pub mod route;
pub mod root_answer;
pub mod shortcuts;
pub mod sigil;
pub mod avatars;
pub mod state;
pub mod theme;
pub mod view;
