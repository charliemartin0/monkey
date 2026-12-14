//! Which engine sits behind the port.
//!
//! With `[engine]` in `config.toml`, one omp child per awake thread answers, and
//! the daemon supervises it. Without it, the plain model endpoint keeps answering
//! through the same port, so the route, the store and the window see one shape
//! either way.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use monkey_app::{
    Cost, Dispatcher, Engine, EngineError, EngineEvent, EngineState, Model, ModelError, Prompt,
    Session, SessionRequest,
};

use crate::config::EngineConfig;

/// What the daemon got: the engine to hand the routes, and the supervisor it
/// ticks when the engine is omp.
pub struct Started {
    pub engine: Arc<dyn Engine>,
    pub omp: Option<Arc<monkey_omp::OmpEngine>>,
    /// The same engine, for background work: a dispatch is one `task` item, not
    /// a conversation, so it has its own port and its own runs.
    pub dispatcher: Option<Arc<dyn Dispatcher>>,
}

/// Reads `[engine]` and starts what it names.
pub fn start(state: &Path, model: Arc<dyn Model>) -> Result<Started, String> {
    match EngineConfig::load(state).map_err(|error| error.to_string())? {
        Some(section) => {
            let config = monkey_omp::EngineConfig {
                bin: omp_bin(),
                model: section.model,
                agent_dir: section.agent_dir,
                overlay: section.overlay,
                key_file: section.key_file,
                // The root bot's own thread is about no project: it works in the
                // state root, which is the daemon's own folder.
                work_dir: state.to_path_buf(),
                ..monkey_omp::EngineConfig::default()
            };
            let engine = Arc::new(
                monkey_omp::OmpEngine::start(config).map_err(|error| error.to_string())?,
            );
            let dispatcher = monkey_omp::OmpDispatcher::new(&engine)
                .map_err(|error| error.to_string())?;
            Ok(Started {
                engine: Arc::clone(&engine) as Arc<dyn Engine>,
                omp: Some(engine),
                dispatcher: Some(Arc::new(dispatcher) as Arc<dyn Dispatcher>),
            })
        }
        None => {
            let engine = Arc::new(ModelEngine::new(model));
            Ok(Started {
                engine: Arc::clone(&engine) as Arc<dyn Engine>,
                omp: None,
                dispatcher: None,
            })
        }
    }
}

/// The `omp` executable: `$MONKEY_OMP`, else a bun global install, else `PATH`.
///
/// A daemon has no shell startup file, so the bun install is named explicitly
/// rather than hoped for.
fn omp_bin() -> PathBuf {
    if let Some(path) = std::env::var_os("MONKEY_OMP") {
        return PathBuf::from(path);
    }
    if let Some(home) = std::env::var_os("HOME") {
        let installed = Path::new(&home).join(".bun/bin/omp");
        if installed.exists() {
            return installed;
        }
    }
    PathBuf::from("omp")
}

/// The pre-engine path: one model call per turn, behind the engine port.
pub struct ModelEngine {
    model: Arc<dyn Model>,
}

impl ModelEngine {
    pub fn new(model: Arc<dyn Model>) -> ModelEngine {
        ModelEngine { model }
    }
}

impl Engine for ModelEngine {
    fn open(&self, request: &SessionRequest<'_>) -> Result<Arc<dyn Session>, EngineError> {
        Ok(Arc::new(ModelSession {
            model: Arc::clone(&self.model),
            prompt: request.prompt.clone(),
            events: Mutex::new(VecDeque::new()),
        }))
    }
}

struct ModelSession {
    model: Arc<dyn Model>,
    prompt: Prompt,
    events: Mutex<VecDeque<EngineEvent>>,
}

impl Session for ModelSession {
    /// One model call, made here so a configuration error reaches the person as
    /// an error and leaves only their own words in the transcript.
    fn prompt(&self, _text: &str) -> Result<(), EngineError> {
        let reply = self.model.reply(&self.prompt).map_err(from_model)?;
        let mut events = self.events.lock().expect("session lock poisoned");
        events.push_back(EngineEvent::Text {
            id: String::new(),
            text: reply,
        });
        events.push_back(EngineEvent::Settled);
        Ok(())
    }

    fn next(&self, _wait: Duration) -> Result<Option<EngineEvent>, EngineError> {
        Ok(self
            .events
            .lock()
            .expect("session lock poisoned")
            .pop_front())
    }

    fn answer(&self, _ask: &monkey_domain::Id, _value: &str) -> Result<(), EngineError> {
        Err(EngineError::Unconfigured(
            "the model endpoint asks no questions".to_string(),
        ))
    }

    fn decline(&self, _ask: &monkey_domain::Id) -> Result<(), EngineError> {
        Err(EngineError::Unconfigured(
            "the model endpoint asks no questions".to_string(),
        ))
    }

    fn cost(&self) -> Result<Option<Cost>, EngineError> {
        Ok(None)
    }

    fn state(&self) -> Result<EngineState, EngineError> {
        Ok(EngineState {
            streaming: false,
            settled: true,
            pending_async: false,
            context_percent: None,
            queued: 0,
        })
    }

    fn park(&self) {}
}

fn from_model(error: ModelError) -> EngineError {
    match error {
        ModelError::Unconfigured(message) => EngineError::Unconfigured(message),
        other => EngineError::Failed(other.to_string()),
    }
}
