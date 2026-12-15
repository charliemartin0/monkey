//! The routine scheduler: every tick, wake whichever captain has a routine due.
//!
//! A wake-up appends a transcript entry and records the routine's last run. No
//! model is called here; the captain answers the wake-up on its next turn.

use std::sync::Arc;
use std::thread;
use std::time::Duration;

use monkey_app::{Clock, ProjectStore, use_cases};

/// How often the scheduler looks for work.
pub const TICK: Duration = Duration::from_secs(1);

/// Runs the scheduler forever. It is a thread, not a task queue: state is the
/// schedule, so a restart loses nothing.
pub fn run(store: Arc<dyn ProjectStore>, clock: Arc<dyn Clock>, tick: Duration) {
    loop {
        match use_cases::fire_due_routines(&*store, &*clock) {
            Ok(fired) => {
                for wake in fired {
                    eprintln!(
                        "monkeyd: routine {} woke project {}",
                        wake.routine.name(),
                        wake.project
                    );
                }
            }
            Err(error) => eprintln!("monkeyd: scheduler: {error}"),
        }
        thread::sleep(tick);
    }
}

/// Starts the scheduler on its own thread.
pub fn spawn(store: Arc<dyn ProjectStore>, clock: Arc<dyn Clock>, tick: Duration) {
    thread::spawn(move || run(store, clock, tick));
}

/// How often open linked pull requests are polled while the daemon is up.
pub const PULL_TICK: Duration = Duration::from_secs(60);

/// Polls linked pull requests until the process stops. It files asks; it does
/// not act. A repo it cannot read is recorded by the use case, once.
pub fn watch(
    store: Arc<dyn ProjectStore>,
    clock: Arc<dyn Clock>,
    reader: Arc<dyn monkey_app::PullReader>,
    tick: Duration,
) {
    loop {
        match monkey_app::pulls::poll(&*store, &*clock, &*reader) {
            Ok(report) if report.asked > 0 => {
                eprintln!("monkeyd: pull watch filed {} ask(s)", report.asked);
            }
            Ok(_) => {}
            Err(error) => eprintln!("monkeyd: pull watch: {error}"),
        }
        thread::sleep(tick);
    }
}

/// Starts the pull watch on its own thread. Not a cron: it lives with the daemon.
pub fn spawn_watch(
    store: Arc<dyn ProjectStore>,
    clock: Arc<dyn Clock>,
    reader: Arc<dyn monkey_app::PullReader>,
    tick: Duration,
) {
    thread::spawn(move || watch(store, clock, reader, tick));
}

/// How often the supervisor looks for sessions to park.
pub const SUPERVISE_TICK: Duration = Duration::from_secs(60);

/// Runs the supervisor forever: it parks every engine session that has been
/// quiet for `idle`. Parking is a kill, not a loss: the conversation is on disk
/// and the next prompt resumes it.
pub fn supervise(engine: std::sync::Arc<monkey_omp::OmpEngine>, idle: Duration) {
    let engine = Arc::downgrade(&engine);
    thread::spawn(move || {
        loop {
            let Some(engine) = engine.upgrade() else {
                break;
            };
            let parked = engine.reap(idle);
            if parked > 0 {
                eprintln!("monkeyd: parked {parked} engine session(s)");
            }
            drop(engine);
            thread::sleep(SUPERVISE_TICK);
        }
    });
}
