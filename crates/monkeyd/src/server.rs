//! The daemon: one unix socket per state root, one thread per connection, and a
//! refusal to start when another monkeyd already holds the socket. The
//! opt-in remote listener in [`crate::remote`] serves the same wire over TCP
//! beside it.

use std::fs;
use std::io;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;

use monkey_app::{Clock, ProjectStore, use_cases};
use monkey_fs::FsStore;

use crate::api::Api;
use crate::clock::SystemClock;
use crate::http;
use crate::model::ChatCompletions;

#[derive(Debug, thiserror::Error)]
pub enum ServerError {
    #[error("another monkeyd is already listening on {0}")]
    AlreadyRunning(PathBuf),
    #[error("state error: {0}")]
    Store(#[from] monkey_app::StoreError),
    #[error("io error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("the engine cannot start: {0}")]
    Engine(String),
}

/// Binds the socket, refusing when a live daemon already holds it. A socket file
/// left behind by a dead daemon is removed, never clobbered under a live one.
pub fn bind(socket: &Path) -> Result<UnixListener, ServerError> {
    if socket.exists() {
        match UnixStream::connect(socket) {
            Ok(_) => return Err(ServerError::AlreadyRunning(socket.to_path_buf())),
            Err(_) => fs::remove_file(socket).map_err(|source| ServerError::Io {
                path: socket.to_path_buf(),
                source,
            })?,
        }
    }
    let listener = UnixListener::bind(socket).map_err(|source| ServerError::Io {
        path: socket.to_path_buf(),
        source,
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(socket, fs::Permissions::from_mode(0o600));
    }
    Ok(listener)
}

/// Serves until the process is stopped.
pub fn serve(state_root: &Path) -> Result<(), ServerError> {
    let executable = crate::update::ExecutableIdentity::capture();
    if let Ok(from) = std::env::var("MONKEY_UPDATE_FROM_VERSION") {
        eprintln!(
            "monkeyd: activated update {from} -> {}",
            env!("CARGO_PKG_VERSION")
        );
    }
    crate::activity::mark_started();
    let store = Arc::new(FsStore::open(state_root)?);
    let socket = store.socket_path();
    let listener = bind(&socket)?;
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let configured = crate::config::EngineConfig::load(state_root)
        .map_err(|error| ServerError::Engine(error.to_string()))?;
    let omp_managed = configured
        .as_ref()
        .is_some_and(|engine| engine.kind == monkey_app::EngineKind::Omp)
        && crate::onboarding::is_managed(state_root);
    let version = if omp_managed {
        crate::engine::check_version()
    } else {
        crate::engine::VersionStatus::Unchecked
    };
    let started = if omp_managed
        && version != crate::engine::VersionStatus::Unchecked
        && version != crate::engine::VersionStatus::Ok
    {
        crate::engine::unavailable()
    } else {
        match crate::engine::start(state_root, Arc::new(ChatCompletions::new(state_root))) {
            Ok(started) => started,
            Err(error) => {
                let missing_key = configured.as_ref().is_some_and(|engine| {
                    engine.kind == monkey_app::EngineKind::Omp
                        && !crate::onboarding::legacy_key_usable(&engine.key_file)
                });
                if missing_key {
                    crate::engine::unavailable()
                } else {
                    return Err(ServerError::Engine(error));
                }
            }
        }
    };
    let binding = Arc::new(crate::engine::Binding::new(started, version));
    let live = Arc::new(monkey_app::Live::new());
    let dispatches = Arc::new(crate::dispatch::Dispatches::new(
        Arc::clone(&store),
        Arc::clone(&clock),
        Some(Arc::clone(&binding) as Arc<dyn monkey_app::Dispatcher>),
    ));
    dispatches.bind_live(Arc::clone(&live));
    dispatches.bind_engines(Arc::new(crate::engine::EngineRegistry::new(state_root)));
    binding.set_state(state_root);
    binding.set_dispatches(&dispatches);
    let github: Arc<dyn monkey_app::GitHub> = Arc::new(crate::github::GhCli::new());
    binding.set_github(Arc::clone(&github));

    // A turn the previous daemon left in flight is closed before anyone can read
    // the transcript, and the engine is asked what it was doing when it stopped.
    let store_port: Arc<dyn ProjectStore> = Arc::clone(&store) as Arc<dyn ProjectStore>;
    let filed = use_cases::reconcile_interrupted(&*store_port, Some(&*binding), &*clock)
        .map_err(|error| ServerError::Engine(error.to_string()))?;
    if filed > 0 {
        eprintln!("monkeyd: filed {filed} interrupted turn(s)");
    }
    // A dispatch the last daemon was running has no engine behind it now: it is
    // failed with that reason rather than left looking alive forever.
    let interrupted = use_cases::reconcile_dispatches(&*store_port)
        .map_err(|error| ServerError::Engine(error.to_string()))?;
    use_cases::reconcile_dispatch_journals(&*store_port, &*clock)
        .map_err(|error| ServerError::Engine(error.to_string()))?;
    use_cases::reconcile_dispatch_pulls(&*store_port, &*clock, &crate::landing::GitLanding)
        .map_err(|error| ServerError::Engine(error.to_string()))?;
    let orphaned_answers = use_cases::reconcile_parent_answers(&*store_port, &*clock)
        .map_err(|error| ServerError::Engine(error.to_string()))?;
    if orphaned_answers > 0 {
        eprintln!("monkeyd: escalated {orphaned_answers} interrupted child question(s)");
    }
    if interrupted > 0 {
        eprintln!("monkeyd: failed {interrupted} dispatch(es) the last daemon was running");
    }
    if let Some(omp) = binding.omp() {
        // One record, two projections: every bot's agent definition is rewritten
        // from its record before anything can spawn it.
        let written = crate::bots::project(&*store_port, &omp);
        eprintln!("monkeyd: projected {written} bot definition(s)");
        crate::scheduler::supervise(
            Arc::clone(&omp),
            monkey_omp::EngineConfig::IDLE,
            Arc::clone(dispatches.drain()),
        );
    }
    crate::scheduler::spawn(
        Arc::clone(&store_port),
        Arc::clone(&clock),
        crate::scheduler::TICK,
        Arc::clone(dispatches.drain()),
    );
    crate::scheduler::spawn_watch(
        Arc::clone(&store_port),
        Arc::clone(&clock),
        Arc::new(crate::pulls::GhPulls),
        crate::scheduler::PULL_TICK,
        Arc::clone(dispatches.drain()),
    );
    let api = Arc::new(Api {
        engine: Arc::clone(&binding) as Arc<dyn monkey_app::Engine>,
        omp: None,
        binding: Some(binding),
        clock,
        store,
        live,
        dispatches,
        image: Arc::new(crate::image::Images::new(state_root)),
        summarizer: Arc::new(crate::digest::DigestChat::new(state_root)),
        github,
    });
    crate::scheduler::spawn_parents(
        Arc::clone(&api.store) as Arc<dyn ProjectStore>,
        Arc::clone(&api.clock),
        Arc::clone(&api.engine),
        Arc::clone(&api.live),
        Arc::clone(&api.dispatches),
        crate::scheduler::PARENT_TICK,
    );
    // The opt-in remote listener: the same wire over TCP, a bearer token
    // required. A failure never takes the daemon down — the unix socket keeps
    // serving, the reason reaches the log and `monkeyd doctor`.
    match crate::remote::start(state_root, Arc::clone(&api)) {
        Ok(Some(addr)) => eprintln!("monkeyd remote listener on {addr}"),
        Ok(None) => {}
        Err(error) => eprintln!("monkeyd: remote listener not started: {error}"),
    }
    match executable {
        Ok(executable) => monitor_updates(executable, Arc::clone(api.dispatches.drain())),
        Err(error) => eprintln!("monkeyd: cannot monitor executable updates: {error}"),
    }
    eprintln!("monkeyd listening on {}", socket.display());
    for connection in listener.incoming() {
        let stream = match connection {
            Ok(stream) => stream,
            Err(error) => {
                eprintln!("monkeyd: accept failed: {error}");
                continue;
            }
        };
        let api = Arc::clone(&api);
        thread::spawn(move || handle(api, stream));
    }
    Ok(())
}

fn monitor_updates(
    executable: crate::update::ExecutableIdentity,
    drain: Arc<crate::update::Drain>,
) {
    use crate::update::UpdateDecision;
    use std::time::Duration;

    thread::spawn(move || {
        let mut reported_unreadable = false;
        let mut reported_exec_failure = false;
        loop {
            thread::sleep(Duration::from_secs(10));
            match crate::update::check_executable(&executable) {
                UpdateDecision::Unchanged => {
                    drain.set_monitoring(true);
                    drain.set_pending(false);
                    reported_unreadable = false;
                    reported_exec_failure = false;
                }
                UpdateDecision::Unreadable => {
                    drain.set_monitoring(false);
                    if !reported_unreadable {
                        eprintln!(
                            "monkeyd: installed executable is unreadable or not executable; update activation deferred"
                        );
                        reported_unreadable = true;
                    }
                }
                UpdateDecision::Changed => {
                    drain.set_monitoring(true);
                    drain.set_pending(true);
                    reported_unreadable = false;
                    if !drain.try_begin_draining_if_idle() {
                        continue;
                    }
                    let error = crate::update::exec_self(executable.path());
                    drain.resume();
                    if !reported_exec_failure {
                        eprintln!(
                            "monkeyd: update activation failed: {error}; continuing with the running daemon"
                        );
                        reported_exec_failure = true;
                    }
                    thread::sleep(Duration::from_secs(60));
                }
            }
        }
    });
}

fn handle(api: Arc<Api>, mut stream: UnixStream) {
    let Some(guard) = api.dispatches.drain().enter() else {
        let _ = http::write_response(
            &mut stream,
            &http::Response::error(503, "daemon is restarting; retry shortly"),
        );
        return;
    };
    let response = match http::read_request(&mut stream) {
        Ok(Some(request)) => {
            if Api::is_inbox_wait(&request) {
                drop(guard);
            }
            api.handle_while_connected(&request, &|| http::peer_disconnected(&stream))
        }
        Ok(None) => return,
        Err(error) => http::Response::error(400, error.to_string()),
    };
    if let Err(error) = http::write_response(&mut stream, &response) {
        eprintln!("monkeyd: could not answer: {error}");
    }
    let _ = stream.shutdown(std::net::Shutdown::Both);
}
