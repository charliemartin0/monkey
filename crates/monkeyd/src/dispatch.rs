//! The dispatches the daemon is running right now.
//!
//! A dispatch outlives the connection that asked for it, so the route only files
//! it: one thread drives it to its terminal state, and this registry keeps the
//! handle that a steer or a cancel needs. The record in the store is the truth;
//! losing a handle (a restart, a finished run) never loses the dispatch.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::Duration;

use monkey_app::use_cases::{RoutePreview, SessionRouting};
use monkey_app::{
    Budget, BudgetError, Clock, DispatchEvent, DispatchRun, Dispatcher, EngineCandidate,
    EngineError, EngineKind, EngineStatus, Live, ProjectStore, QuotaProvider, RoutePolicy, Router,
    RulesRouter, StoreError, SystemOne, UseCaseError, WorkClass, build_engines, use_cases,
};
use monkey_domain::{Dispatch, Id};
use monkey_fs::FsStore;

use crate::jev::JevClient;
use crate::quota::SyntheticQuota;

pub struct Dispatches {
    drain: Arc<crate::update::Drain>,
    store: Arc<FsStore>,
    clock: Arc<dyn Clock>,
    dispatcher: Option<Arc<dyn Dispatcher>>,
    runs: Mutex<HashMap<String, Arc<dyn DispatchRun>>>,
    starting: AtomicUsize,
    live: Mutex<Option<Arc<Live>>>,
    locations: Mutex<HashMap<String, (Id, Id)>>,
    journal_start: Mutex<()>,
    quota: Arc<SyntheticQuota>,
    jev: Arc<dyn SystemOne>,
    router: Arc<dyn Router>,
    engines: RwLock<Option<Arc<crate::engine::EngineRegistry>>>,
    timeout: Duration,
    timeout_error: Option<String>,
}

struct ObservedRun<'a> {
    run: &'a dyn DispatchRun,
    live: Option<Arc<Live>>,
    clock: &'a dyn Clock,
    bot: &'a Id,
    thread: &'a Id,
    work: &'a Id,
}

impl DispatchRun for ObservedRun<'_> {
    fn session(&self) -> String { self.run.session() }
    fn next(&self, wait: Duration) -> Result<Option<DispatchEvent>, EngineError> {
        let event = self.run.next(wait)?;
        if let (Some(live), Some(DispatchEvent::Progress(progress))) = (&self.live, &event) {
            live.observe_work(self.bot, self.thread, self.work, progress, self.clock.now());
        }
        Ok(event)
    }
    fn progress(&self) -> monkey_app::DispatchProgress { self.run.progress() }
    fn steer(&self, text: &str) -> Result<(), EngineError> { self.run.steer(text) }
    fn cancel(&self, reason: &str) -> Result<(), EngineError> { self.run.cancel(reason) }
    fn timeout(&self, reason: &str) -> Result<Option<String>, EngineError> { self.run.timeout(reason) }
    fn park(&self) { self.run.park() }
}

struct StagedDispatcher {
    inner: Arc<dyn Dispatcher>,
    store: Arc<FsStore>,
}

impl Dispatcher for StagedDispatcher {
    fn start(&self, request: &monkey_app::DispatchRequest<'_>) -> Result<Arc<dyn DispatchRun>, EngineError> {
        self.start_with_issue(request, None)
    }

    fn start_with_issue(
        &self,
        request: &monkey_app::DispatchRequest<'_>,
        issue: Option<&monkey_domain::Issue>,
    ) -> Result<Arc<dyn DispatchRun>, EngineError> {
        let staging = crate::evidence::Staging::new()
            .map_err(|error| EngineError::Spawn(format!("cannot create evidence staging: {error}")))?;
        let path = staging.path().to_str()
            .ok_or_else(|| EngineError::Spawn("evidence staging path is not UTF-8".into()))?;
        let scoped = monkey_app::DispatchRequest { evidence_dir: Some(path), ..*request };
        let run = self.inner.start_with_issue(&scoped, issue)?;
        Ok(Arc::new(StagedRun {
            run,
            staging,
            store: Arc::clone(&self.store),
            id: request.dispatch.id().clone(),
        }))
    }
}

struct StagedRun {
    run: Arc<dyn DispatchRun>,
    staging: crate::evidence::Staging,
    store: Arc<FsStore>,
    id: Id,
}

impl DispatchRun for StagedRun {
    fn session(&self) -> String { self.run.session() }
    fn next(&self, wait: Duration) -> Result<Option<DispatchEvent>, EngineError> {
        match self.run.next(wait)? {
            Some(DispatchEvent::Settled { result, branch, artifact, cost }) => {
                let current = self.store.dispatch(&self.id)
                    .map_err(|error| EngineError::Failed(format!("cannot read dispatch before capturing evidence: {error}")))?;
                if current.state().is_terminal() {
                    return Ok(Some(DispatchEvent::Cancelled));
                }
                Ok(Some(DispatchEvent::Settled {
                    result: crate::evidence::capture(
                        self.store.root(),
                        self.id.as_str(),
                        &self.staging,
                        result,
                    ),
                    branch,
                    artifact,
                    cost,
                }))
            }
            other => Ok(other),
        }
    }
    fn progress(&self) -> monkey_app::DispatchProgress { self.run.progress() }
    fn steer(&self, text: &str) -> Result<(), EngineError> { self.run.steer(text) }
    fn cancel(&self, reason: &str) -> Result<(), EngineError> { self.run.cancel(reason) }
    fn park(&self) { self.run.park() }
}

impl Dispatches {
    pub fn drain(&self) -> &Arc<crate::update::Drain> {
        &self.drain
    }
    pub fn report_to_parent(
        &self,
        thread: &str,
        dispatch: &str,
        status: &str,
        body: &str,
    ) -> Result<(), UseCaseError> {
        use_cases::report_from_thread(&*self.store, &*self.clock, thread, dispatch, status, body)
            .map(|_| ())
    }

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

    pub fn store(&self) -> &Arc<FsStore> {
        &self.store
    }

    pub fn clock(&self) -> &Arc<dyn Clock> {
        &self.clock
    }

    pub fn running(&self) -> usize {
        self.starting.load(Ordering::SeqCst)
            + self.runs.lock().expect("dispatch lock poisoned").len()
    }

    pub fn progress(&self, id: &str) -> Option<monkey_app::DispatchProgress> {
        let run = self
            .runs
            .lock()
            .expect("dispatch lock poisoned")
            .get(id)
            .cloned()?;
        let record = use_cases::dispatch(&*self.store, id).ok()?;
        if record.state().is_terminal() {
            return None;
        }
        Some(run.progress())
    }

    pub fn new(
        store: Arc<FsStore>,
        clock: Arc<dyn Clock>,
        dispatcher: Option<Arc<dyn Dispatcher>>,
    ) -> Dispatches {
        let root = store.root().to_path_buf();
        let quota = Arc::new(SyntheticQuota::new(root.clone(), Arc::clone(&clock)));
        let config = crate::config::DispatchConfig::load(&root);
        let timeout = config.as_ref().copied().unwrap_or_default().hard_deadline();
        let timeout_error = config.err().map(|error| error.to_string());
        Dispatches {
            drain: crate::update::Drain::new(),
            timeout,
            timeout_error,
            store,
            clock,
            dispatcher,
            runs: Mutex::new(HashMap::new()),
            starting: AtomicUsize::new(0),
            live: Mutex::new(None),
            locations: Mutex::new(HashMap::new()),
            journal_start: Mutex::new(()),
            quota,
            jev: Arc::new(JevClient::new(root)),
            router: Arc::new(RulesRouter),
            engines: RwLock::new(None),
        }
    }

    /// Binds the daemon's per-kind probe registry so routing sees every engine
    /// kind's real availability. Without one (single-kind tests), only the
    /// configured kind is treated as available.
    pub fn bind_engines(&self, registry: Arc<crate::engine::EngineRegistry>) {
        *self.engines.write().expect("engine registry lock poisoned") = Some(registry);
    }

    /// The daemon's cached probes of every engine kind, when a registry is
    /// bound. A read-only snapshot reads these instead of probing again.
    pub fn engine_probes(&self) -> Option<Vec<(EngineKind, crate::engine::Probe)>> {
        self.engines
            .read()
            .expect("engine registry lock poisoned")
            .as_ref()
            .map(|registry| registry.probes())
    }

    fn engine_candidates(
        &self,
        policy: &RoutePolicy,
        configured: EngineKind,
    ) -> Vec<EngineCandidate> {
        let statuses: Vec<(EngineKind, EngineStatus)> = match self
            .engines
            .read()
            .expect("engine registry lock poisoned")
            .clone()
        {
            Some(registry) => registry.statuses(),
            None => EngineKind::ALL
                .into_iter()
                .map(|kind| (kind, EngineStatus::Ok))
                .collect(),
        };
        build_engines(policy, configured, |kind| {
            statuses
                .iter()
                .find(|(probed, _)| *probed == kind)
                .map(|(_, status)| *status)
                .unwrap_or(EngineStatus::Unchecked)
        })
    }

    /// The routing inputs session opens and route previews share: the fresh
    /// [route] policy, the rules router, the quota adapter and the configured
    /// engine's capabilities.
    pub fn session_routing(&self) -> SessionRouting {
        let policy = self.route_policy();
        let configured = self.configured_engine_kind();
        let engines = self.engine_candidates(&policy, configured);
        SessionRouting {
            policy,
            router: Arc::clone(&self.router),
            quota: Arc::clone(&self.quota) as Arc<dyn QuotaProvider>,
            jev: Arc::clone(&self.jev),
            engines,
        }
    }

    /// One explicit quota read for the quota view; never called implicitly by
    /// /config.
    pub fn read_quota(&self) -> Result<Budget, BudgetError> {
        self.quota.read_quotas()
    }

    pub fn configured_engine_kind(&self) -> EngineKind {
        crate::config::EngineConfig::load(self.store.root())
            .ok()
            .flatten()
            .map(|engine| engine.kind)
            .unwrap_or(EngineKind::Omp)
    }

    pub fn route_preview(
        &self,
        work: WorkClass,
        instruction: &str,
        context_tokens: Option<u32>,
        engine_kind: EngineKind,
        needs: monkey_app::WorkNeeds,
    ) -> RoutePreview {
        let routing = self.session_routing();
        use_cases::preview_route(
            &routing,
            &*self.clock,
            work,
            instruction,
            context_tokens,
            engine_kind,
            needs,
        )
    }

    fn route_policy(&self) -> RoutePolicy {
        crate::config::RouteConfig::load(self.store.root())
            .map(|config| config.policy())
            .unwrap_or_default()
    }

    fn route(&self, dispatch: &mut Dispatch) -> Result<(), UseCaseError> {
        let policy = self.route_policy();
        if !policy.enabled {
            return Ok(());
        }
        let engines = self.engine_candidates(&policy, self.configured_engine_kind());
        let routing = use_cases::DispatchRouting {
            clock: &*self.clock,
            router: &*self.router,
            policy: &policy,
            quota: &*self.quota,
            jev: &*self.jev,
            engines: &engines,
        };
        use_cases::route_dispatch(&*self.store, dispatch, &routing)
    }

    pub fn bind_live(&self, live: Arc<Live>) {
        *self.live.lock().expect("live lock poisoned") = Some(live);
    }

    fn begin_journal(&self, dispatch: &Dispatch) -> Result<Id, UseCaseError> {
        let _guard = self.journal_start.lock().expect("journal lock poisoned");
        use_cases::dispatch_execution_start(&*self.store, &*self.clock, dispatch)
    }

    fn drive(&self, dispatch: &Dispatch, run: &dyn DispatchRun) -> Result<Dispatch, UseCaseError> {
        let current = self.store.dispatch(dispatch.id())?;
        let thread = match self.begin_journal(&current) {
            Ok(thread) => thread,
            Err(error) => {
                eprintln!("monkeyd: cannot journal dispatch {}: {error}", dispatch.id());
                let ended = use_cases::drive_dispatch(&*self.store, &*self.clock, dispatch, run, self.timeout)?;
                if let Err(error) = use_cases::settle_dispatch_changes(
                    &*self.store, &*self.clock, &crate::landing::GitLanding, &ended,
                ) {
                    eprintln!("monkeyd: dispatch {} draft pull request: {error}", dispatch.id());
                }
                return Ok(ended);
            }
        };
        let live = self.live.lock().expect("live lock poisoned").clone();
        {
            let mut locations = self.locations.lock().expect("dispatch locations lock poisoned");
            if !self.store.dispatch(dispatch.id())?.state().is_terminal() {
                if let Some(live) = &live {
                    live.begin_work(dispatch.bot(), &thread, dispatch.id(), self.clock.now());
                }
                locations.insert(dispatch.id().to_string(), (dispatch.bot().clone(), thread.clone()));
            }
        }
        let observed = ObservedRun {
            run,
            live: live.clone(),
            clock: &*self.clock,
            bot: dispatch.bot(),
            thread: &thread,
            work: dispatch.id(),
        };
        let result = use_cases::drive_dispatch(&*self.store, &*self.clock, &current, &observed, self.timeout);
        if let Some(live) = &live {
            live.end_work(dispatch.bot(), &thread, dispatch.id());
        }
        self.locations.lock().expect("dispatch locations lock poisoned").remove(dispatch.id().as_str());
        if !current.state().is_terminal() && let Ok(ended) = &result {
            use_cases::dispatch_execution_status(&*self.store, &*self.clock, ended, &thread)?;
        }
        if let Ok(ended) = &result && ended.state() == monkey_domain::DispatchState::Settled {
            // A settle with changes owes the person a draft pull request. The
            // push and `gh` go through the same landing port the person's own
            // routes use, and a refusal degrades inside the use case: the
            // settle stands and the reason is journalled, so the daemon's own
            // work never looks dead because the machine would not push.
            if let Err(error) = use_cases::settle_dispatch_changes(
                &*self.store,
                &*self.clock,
                &crate::landing::GitLanding,
                ended,
            ) {
                eprintln!("monkeyd: dispatch {} draft pull request: {error}", dispatch.id());
            }
        }
        result
    }

    pub fn start_promptly(
        self: &Arc<Self>,
        bot: &str,
        project: &str,
        instruction: &str,
        thread: &str,
        issue: Option<&str>,
    ) -> Result<Dispatch, UseCaseError> {
        let guard = self.drain.enter().ok_or_else(|| {
            EngineError::Unconfigured("daemon is restarting; retry shortly".into())
        })?;
        if let Some(error) = &self.timeout_error {
            return Err(EngineError::Unconfigured(error.clone()).into());
        }
        let dispatcher = self.dispatcher.clone().ok_or_else(|| {
            UseCaseError::from(monkey_app::EngineError::Unconfigured(
                "no engine configured for dispatch".to_string(),
            ))
        })?;
        let dispatcher = StagedDispatcher { inner: dispatcher, store: Arc::clone(&self.store) };
        let mut dispatch = use_cases::file_dispatch_linked(
            &*self.store,
            &*self.clock,
            bot,
            project,
            instruction,
            Some(thread),
            issue,
        )?;
        self.route(&mut dispatch)?;
        let this = Arc::clone(self);
        let filed = dispatch.clone();
        self.starting.fetch_add(1, Ordering::SeqCst);
        let spawn = thread::Builder::new()
            .name(format!("dispatch-{}", dispatch.id()))
            .spawn(move || {
                let _guard = guard;
                let created =
                    use_cases::launch_dispatch(&*this.store, &dispatcher, filed.clone());
                match created {
                    Ok(created) => {
                        if let Some(run) = created.run {
                            this.runs
                                .lock()
                                .expect("dispatch lock poisoned")
                                .insert(filed.id().to_string(), Arc::clone(&run));
                            this.starting.fetch_sub(1, Ordering::SeqCst);
                            if let Ok(current) =
                                use_cases::dispatch(&*this.store, filed.id().as_str())
                                && current.state().is_terminal()
                            {
                                let _ = run.cancel("dispatch already ended");
                            }
                            if let Err(error) = this.drive(&created.dispatch, run.as_ref()) {
                                eprintln!("monkeyd: dispatch {} stopped: {error}", filed.id());
                            }
                            this.runs
                                .lock()
                                .expect("dispatch lock poisoned")
                                .remove(filed.id().as_str());
                        } else {
                            if let Err(error) = this.begin_journal(&created.dispatch) {
                                eprintln!("monkeyd: cannot journal dispatch {}: {error}", filed.id());
                            }
                            this.starting.fetch_sub(1, Ordering::SeqCst);
                        }
                    }
                    Err(error) => {
                        let mut failed = filed;
                        if failed
                            .fail(format!("the engine did not start it: {error}"), None)
                            .is_ok()
                        {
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
            return Err(UseCaseError::from(StoreError::Failed(format!(
                "cannot start the dispatch thread: {error}"
            ))));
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
        self.start_with_retry(bot, project, instruction, thread, issue, false)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn start_with_retry(
        self: &Arc<Self>,
        bot: &str,
        project: &str,
        instruction: &str,
        thread: Option<&str>,
        issue: Option<&str>,
        retry_fresh: bool,
    ) -> Result<Dispatch, UseCaseError> {
        let guard = self.drain.enter().ok_or_else(|| {
            EngineError::Unconfigured("daemon is restarting; retry shortly".into())
        })?;
        if let Some(error) = &self.timeout_error {
            return Err(EngineError::Unconfigured(error.clone()).into());
        }
        let dispatcher = self.dispatcher.as_ref().ok_or_else(|| {
            UseCaseError::from(monkey_app::EngineError::Unconfigured(
                "no engine: write [engine] model in config.toml to dispatch work".to_string(),
            ))
        })?;
        let mut filed = use_cases::file_dispatch_linked_with_retry(
            &*self.store,
            &*self.clock,
            bot,
            project,
            instruction,
            thread,
            issue,
            retry_fresh,
        )?;
        self.route(&mut filed)?;
        let dispatcher = StagedDispatcher { inner: Arc::clone(dispatcher), store: Arc::clone(&self.store) };
        let created = use_cases::launch_dispatch(&*self.store, &dispatcher, filed)?;
        let Some(run) = created.run else {
            if let Err(error) = self.begin_journal(&created.dispatch) {
                eprintln!("monkeyd: cannot journal dispatch {}: {error}", created.dispatch.id());
            }
            return Ok(created.dispatch);
        };
        let dispatch = created.dispatch;
        self.runs
            .lock()
            .expect("dispatch lock poisoned")
            .insert(dispatch.id().to_string(), Arc::clone(&run));
        let this = Arc::clone(self);
        let driving = dispatch.clone();
        let spawn = thread::Builder::new()
            .name(format!("dispatch-{}", dispatch.id()))
            .spawn(move || {
                let _guard = guard;
                let ended = this.drive(&driving, run.as_ref());
                if let Err(error) = ended {
                    eprintln!("monkeyd: dispatch {} stopped: {error}", driving.id());
                }
                this.runs
                    .lock()
                    .expect("dispatch lock poisoned")
                    .remove(driving.id().as_str());
            });
        if let Err(error) = spawn {
            if let Some(run) = self.runs.lock().expect("dispatch lock poisoned").remove(dispatch.id().as_str()) {
                run.park();
            }
            let mut failed = dispatch.clone();
            if failed.fail(format!("cannot start the dispatch thread: {error}"), None).is_ok() {
                let _ = self.store.save_live_dispatch(&failed);
            }
            return Err(UseCaseError::from(StoreError::Failed(format!(
                "cannot start the dispatch thread: {error}"
            ))));
        }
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
        let cancelled = use_cases::cancel_dispatch(&*self.store, &*self.clock, id, reason)?;
        if let Some((bot, thread)) = self.locations.lock().expect("dispatch locations lock poisoned").get(id).cloned()
            && let Some(live) = self.live.lock().expect("live lock poisoned").as_ref()
        {
            live.end_work(&bot, &thread, cancelled.id());
        }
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
