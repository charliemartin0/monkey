//! Monkey's use cases and the ports they need. Domain rules live in
//! `monkey-domain`; this crate only decides what happens, in what order.

pub mod ports;
pub mod prompt;
pub mod use_cases;

pub use ports::{
    AskDraft, AskKind, Clock, Cost, Engine, EngineError, EngineEvent, EngineState, Model,
    ModelError, ProjectRules, ProjectStore, Prompt, PromptLine, Root, Session, SessionRequest,
    Speaker, StoreError, Subagent, UseCaseError,
};
