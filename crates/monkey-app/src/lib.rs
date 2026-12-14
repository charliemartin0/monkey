//! Monkey's use cases and the ports they need. Domain rules live in
//! `monkey-domain`; this crate only decides what happens, in what order.

pub mod live;
pub mod ports;
pub mod prompt;
pub mod tail;
pub mod use_cases;

pub use live::{Activity, Live, LiveTool, LiveTurn, LiveView};
pub use ports::{
    AskDraft, AskKind, Clock, Cost, DispatchEvent, DispatchRequest, DispatchRun, Dispatcher, Engine,
    EngineError, EngineEvent, EngineState, Model, BotRules, CatchUp, ModelError, ProjectStore,
    Prompt, PromptLine, RosterThread, Root, Session, SessionRequest, Speaker, StoreError, Subagent,
    ThreadRef, Tunables, UseCaseError,
};
