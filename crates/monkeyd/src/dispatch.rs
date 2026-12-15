//! The dispatches the daemon is running right now.
//!
//! A dispatch outlives the connection that asked for it, so the route only files
//! it: one thread drives it to its terminal state, and this registry keeps the
//! handle that a steer or a cancel needs. The record in the store is the truth;
//! losing a handle (a restart, a finished run) never loses the dispatch.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use monkey_app::{Clock, DispatchRun, Dispatcher, ProjectStore, StoreError, UseCaseError, use_cases};
use monkey_domain::Dispatch;
use monkey_fs::FsStore;

pub struct Dispatches {
    store: Arc<FsStore>,
    clock: Arc<dyn Clock>,
    dispatcher: Option<Arc<dyn Dispatcher>>,
    runs: Mutex<HashMap<String, Arc<dyn DispatchRun>>>,
    starting: AtomicUsize,
}

impl Dispatches {
    pub fn file_issue(
        &self,
        thread: &str,
        project: &str,
        title: &str,
        description: &str,
        status: &str,
    ) -> Result<monkey_domain::Issue, UseCaseError> {
        use_cases::file_issue_from_root(
            &*self.store,
            &*self.clock,
            thread,
            project,
            title,
            description,
            status,
        )
    }

    pub fn comment_issue(
        &self,
        thread: &str,
        project: &str,
        issue: &str,
        body: &str,
    ) -> Result<monkey_domain::Issue, UseCaseError> {
        use_cases::comment_from_thread(&*self.store, &*self.clock, thread, project, issue, body)
    }

    pub fn propose_bot(
        &self,
        thread: &str,
        pattern: &str,
        name: &str,
        charter: &str,
        evidence: &[String],
    ) -> Result<monkey_domain::Proposal, UseCaseError> {
        use_cases::file_bot_proposal(
            &*self.store,
            &*self.clock,
            thread,
            pattern,
            name,
            charter,
            evidence,
        )
    }

    pub fn running(&self) -> usize {
        self.starting.load(Ordering::SeqCst) + self.runs.lock().expect("dispatch lock poisoned").len()
    }

    pub fn new(
        store: Arc<FsStore>,
        clock: Arc<dyn Clock>,
        dispatcher: Option<Arc<dyn Dispatcher>>,
    ) -> Dispatches {
        Dispatches {
            store,
            clock,
            dispatcher,
            runs: Mutex::new(HashMap::new()),
            starting: AtomicUsize::new(0),
        }
    }

    pub fn start_promptly(
        self: &Arc<Self>,
        bot: &str,
        project: &str,
        instruction: &str,
        thread: &str,
        issue: Option<&str>,
    ) -> Result<Dispatch, UseCaseError> {
        let dispatcher = self.dispatcher.clone().ok_or_else(|| {
            UseCaseError::from(monkey_app::EngineError::Unconfigured(
                "no engine configured for dispatch".to_string(),
            ))
        })?;
        let dispatch = use_cases::file_dispatch_linked(
            &*self.store,
            &*self.clock,
            bot,
            project,
            instruction,
            Some(thread),
            issue,
        )?;
        let this = Arc::clone(self);
        let filed = dispatch.clone();
        self.starting.fetch_add(1, Ordering::SeqCst);
        let spawn = thread::Builder::new()
            .name(format!("dispatch-{}", dispatch.id()))
            .spawn(move || {
                let created = use_cases::launch_dispatch(&*this.store, dispatcher.as_ref(), filed.clone());
                match created {
                    Ok(created) => {
                        if let Some(run) = created.run {
                            this.runs.lock().expect("dispatch lock poisoned").insert(filed.id().to_string(), Arc::clone(&run));
                            this.starting.fetch_sub(1, Ordering::SeqCst);
                            if let Ok(current) = use_cases::dispatch(&*this.store, filed.id().as_str())
                                && current.state().is_terminal()
                            {
                                let _ = run.cancel("dispatch already ended");
                            }
                            if let Err(error) = use_cases::drive_dispatch(&*this.store, &*this.clock, &created.dispatch, run.as_ref(), use_cases::DISPATCH_TIMEOUT) {
                                eprintln!("monkeyd: dispatch {} stopped: {error}", filed.id());
                            }
                            this.runs.lock().expect("dispatch lock poisoned").remove(filed.id().as_str());
                        } else {
                            this.starting.fetch_sub(1, Ordering::SeqCst);
                        }
                    }
                    Err(error) => {
                        let mut failed = filed;
                        if failed.fail(format!("the engine did not start it: {error}"), None).is_ok() {
                            let _ = this.store.save_live_dispatch(&failed);
                        }
                        this.starting.fetch_sub(1, Ordering::SeqCst);
                    }
                }
            });
        if let Err(error) = spawn {
            self.starting.fetch_sub(1, Ordering::SeqCst);
            let mut failed = dispatch.clone();
            failed.fail(format!("cannot start the dispatch thread: {error}"), None)?;
            self.store.save_live_dispatch(&failed)?;
            return Err(UseCaseError::from(StoreError::Failed(format!("cannot start the dispatch thread: {error}"))));
        }
        Ok(dispatch)
    }

    /// Files one dispatch and drives it on its own thread. The record comes back
    /// as it stands: queued, running, or already failed with the reason.
    pub fn start(
        self: &Arc<Self>,
        bot: &str,
        project: &str,
        instruction: &str,
        thread: Option<&str>,
        issue: Option<&str>,
    ) -> Result<Dispatch, UseCaseError> {
        let dispatcher = self.dispatcher.as_ref().ok_or_else(|| {
            UseCaseError::from(monkey_app::EngineError::Unconfigured(
                "no engine: write [engine] model in config.toml to dispatch work".to_string(),
            ))
        })?;
        let created = match issue {
            Some(issue) => use_cases::create_linked_dispatch(
                &*self.store,
                &*self.clock,
                dispatcher.as_ref(),
                bot,
                project,
                instruction,
                thread,
                issue,
            )?,
            None => use_cases::create_dispatch(
                &*self.store,
                &*self.clock,
                dispatcher.as_ref(),
                bot,
                project,
                instruction,
                thread,
            )?,
        };
        let Some(run) = created.run else {
            return Ok(created.dispatch);
        };
        let dispatch = created.dispatch;
        self.runs
            .lock()
            .expect("dispatch lock poisoned")
            .insert(dispatch.id().to_string(), Arc::clone(&run));
        let this = Arc::clone(self);
        let driving = dispatch.clone();
        thread::Builder::new()
            .name(format!("dispatch-{}", dispatch.id()))
            .spawn(move || {
                let ended = use_cases::drive_dispatch(
                    &*this.store,
                    &*this.clock,
                    &driving,
                    run.as_ref(),
                    use_cases::DISPATCH_TIMEOUT,
                );
                if let Err(error) = ended {
                    eprintln!("monkeyd: dispatch {} stopped: {error}", driving.id());
                }
                this.runs
                    .lock()
                    .expect("dispatch lock poisoned")
                    .remove(driving.id().as_str());
            })
            .map_err(|error| {
                UseCaseError::from(StoreError::Failed(format!(
                    "cannot start the dispatch thread: {error}"
                )))
            })?;
        Ok(dispatch)
    }

    /// Hands the running agent new words mid-flight.
    pub fn steer(&self, id: &str, text: &str) -> Result<(), UseCaseError> {
        if text.trim().is_empty() {
            return Err(UseCaseError::Domain(monkey_domain::DomainError::Invalid(
                "steering a dispatch needs something to say".to_string(),
            )));
        }
        let run = self
            .runs
            .lock()
            .expect("dispatch lock poisoned")
            .get(id)
            .cloned();
        let run = run.ok_or_else(|| {
            UseCaseError::Domain(monkey_domain::DomainError::Invalid(format!(
                "dispatch {id} is not running here"
            )))
        })?;
        run.steer(text).map_err(UseCaseError::from)
    }

    /// Marks a dispatch cancelled, and stops the engine's own work when this
    /// daemon still holds it.
    pub fn cancel(&self, id: &str, reason: &str) -> Result<Dispatch, UseCaseError> {
        // The record first, then the engine. The engine's abort arrives as a
        // failed task result, and a driver that wrote that over a cancellation
        // the person just made would turn a cancel into a failure.
        let cancelled = use_cases::cancel_dispatch(&*self.store, id, reason)?;
        let run = self
            .runs
            .lock()
            .expect("dispatch lock poisoned")
            .get(id)
            .cloned();
        if let Some(run) = run {
            // A refusal here means the agent is already gone; the record is
            // still what the person reads, so it stays cancelled either way.
            if let Err(error) = run.cancel(reason) {
                eprintln!("monkeyd: dispatch {id}: the engine would not stop it: {error}");
            }
        }
        Ok(cancelled)
    }
}
