//! monkey: the Rune window. It lists the project, shows the captain's
//! transcript, renders the stored plan, and sends what the person types.
//!
//! It stores nothing. Everything it shows comes from a local `monkeyd` over
//! `<state>/monkey.sock`; when that daemon is not there, it says so.

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use rune::{AppSpec, Tx, Waker};

use monkey::client::UnixBackend;
use monkey::state::{Link, State};

struct Launch {
    state_root: PathBuf,
    project: Option<String>,
}

static LAUNCH: OnceLock<Launch> = OnceLock::new();

const USAGE: &str = "\
monkey - the Monkey window

Usage:
  monkey [--state DIR] [--project ID]

The state root defaults to $MONKEY_STATE, else $XDG_DATA_HOME/monkey, else
~/.local/share/monkey. The window reads <state>/monkey.sock, so start monkeyd
first. Without --project it shows the only project there is.
";

fn main() {
    let launch = match launch() {
        Ok(Some(launch)) => launch,
        Ok(None) => return,
        Err(message) => {
            eprintln!("monkey: {message}");
            std::process::exit(2);
        }
    };
    let _ = LAUNCH.set(launch);

    rune::run(AppSpec {
        setup: Some(setup),
        poll: Some(poll),
        // Capy's face, which is on this machine.
        families: ("Noto Sans", "Adwaita Mono"),
        ..AppSpec::new("Monkey", (1080.0, 720.0), init, monkey::view::view)
    });
}

fn launch() -> Result<Option<Launch>, String> {
    let mut state_root = None;
    let mut project = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--state" => state_root = Some(PathBuf::from(args.next().ok_or("--state needs a folder")?)),
            "--project" => project = Some(args.next().ok_or("--project needs an id")?),
            "-h" | "--help" => {
                print!("{USAGE}");
                return Ok(None);
            }
            "-V" | "--version" => {
                println!("monkey {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            other => {
                if let Some(dir) = other.strip_prefix("--state=") {
                    state_root = Some(PathBuf::from(dir));
                }
                // Everything else belongs to Rune's own headless flags
                // (`--snap`, `--tree`, `--scene`, ...), which it reads itself.
            }
        }
    }
    Ok(Some(Launch {
        state_root: state_root.unwrap_or_else(default_state_root),
        project,
    }))
}

fn default_state_root() -> PathBuf {
    if let Some(dir) = std::env::var_os("MONKEY_STATE") {
        return PathBuf::from(dir);
    }
    if let Some(dir) = std::env::var_os("XDG_DATA_HOME") {
        return PathBuf::from(dir).join("monkey");
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home).join(".local/share/monkey");
    }
    PathBuf::from("monkey-state")
}

fn init() -> State {
    let launch = LAUNCH.get().expect("launch arguments");
    let backend = Arc::new(UnixBackend::new(
        launch.state_root.join("monkey.sock"),
        launch.project.clone(),
    ));
    State::new(Link::new(backend))
}

fn setup(state: &mut State, waker: Waker) {
    state.link.set_waker(waker);
    state.link.refresh();
    state.apply();
}

fn poll(state: &mut State, _: f64, tx: &mut Tx) -> bool {
    let changed = state.apply();
    if changed {
        tx.instant();
    }
    changed
}
