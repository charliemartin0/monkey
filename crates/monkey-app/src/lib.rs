//! Monkey's use cases and the ports they need. Domain rules live in
//! `monkey-domain`; this crate only decides what happens, in what order.

pub mod ports;
pub mod prompt;
pub mod use_cases;

pub use ports::{
    Clock, Model, ModelError, ProjectRules, ProjectStore, Prompt, PromptLine, Root, Speaker,
    StoreError, UseCaseError,
};
