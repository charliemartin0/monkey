//! The adoption doctor: one read-only pass over a state root and the machine
//! around it, telling a person plainly what works and what to fix next.
//!
//! `monkeyd doctor` runs it on the command line with no daemon, and
//! `GET /doctor` serves the same checks as typed JSON for the window's
//! first-run wizard — one source of truth. A doctor run writes nothing: it
//! reads files' metadata and runs the engines' own probes, and every failing
//! check says its fix in the words the rest of the daemon already uses. No
//! credential byte, key value or engine path beyond the state root is ever
//! printed — no more than `/config` already exposes.

use std::path::{Path, PathBuf};

use monkey_app::{EngineKind, EngineStatus};

use crate::config::{ConfigError, EngineConfig, ModelConfig, ServerConfig};
use crate::engine;
use crate::github;

/// What a check found. `Fail` is something to fix before Monkey works as
/// configured; `Warn` is something to know (optional tooling, a fresh state
/// root, the daemon not running); `Skip` does not apply to this install.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Ok,
    Warn,
    Fail,
    Skip,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Warn => "warn",
            Self::Fail => "fail",
            Self::Skip => "skip",
        }
    }
}

/// The band a check belongs to: the window groups by it, the CLI prints a
/// heading per band.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Band {
    Config,
    Engine,
    Tool,
    State,
    Daemon,
}

impl Band {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Config => "config",
            Self::Engine => "engine",
            Self::Tool => "tool",
            Self::State => "state",
            Self::Daemon => "daemon",
        }
    }

    fn heading(self) -> &'static str {
        match self {
            Self::Config => "config.toml",
            Self::Engine => "engines",
            Self::Tool => "tools",
            Self::State => "state root",
            Self::Daemon => "daemon",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub name: String,
    pub status: Status,
    pub band: Band,
    pub detail: String,
}

impl Check {
    fn new(name: impl Into<String>, status: Status, band: Band, detail: impl Into<String>) -> Self {
        Check {
            name: name.into(),
            status,
            band,
            detail: detail.into(),
        }
    }

    pub fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "name": self.name,
            "status": self.status.as_str(),
            "kind": self.band.as_str(),
            "detail": self.detail,
        })
    }
}

/// The whole pass. A doctor holds the state root only, never a store, so no
/// run creates, upgrades or reconciles anything.
pub struct Doctor {
    state_root: PathBuf,
}

/// The report a pass produced, and how the two surfacings read it.
pub struct Report {
    checks: Vec<Check>,
}

impl Report {
    pub fn checks(&self) -> &[Check] {
        &self.checks
    }

    pub fn failed(&self) -> usize {
        self.checks
            .iter()
            .filter(|check| check.status == Status::Fail)
            .count()
    }

    /// The typed shape the window's first-run wizard renders.
    pub fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "checks": self.checks.iter().map(Check::json).collect::<Vec<_>>(),
            "summary": {
                "ok": self.failed() == 0,
                "failed": self.failed(),
            },
        })
    }

    /// The human-readable lines the CLI prints, one band at a time.
    pub fn text(&self) -> String {
        let mut out = String::new();
        for band in [
            Band::Config,
            Band::Engine,
            Band::Tool,
            Band::State,
            Band::Daemon,
        ] {
            let checks: Vec<&Check> = self
                .checks
                .iter()
                .filter(|check| check.band == band)
                .collect();
            if checks.is_empty() {
                continue;
            }
            out.push_str(&format!("\n{}\n", band.heading()));
            for check in checks {
                let mark = match check.status {
                    Status::Ok => "ok  ",
                    Status::Warn => "warn",
                    Status::Fail => "FAIL",
                    Status::Skip => "skip",
                };
                out.push_str(&format!("  [{mark}] {}\n", check.name));
                if !check.detail.trim().is_empty() {
                    for line in check.detail.lines() {
                        out.push_str(&format!("        {line}\n"));
                    }
                }
            }
        }
        let warnings = self
            .checks
            .iter()
            .filter(|check| check.status == Status::Warn)
            .count();
        out.push_str(&format!(
            "\n{} check(s): {} failed, {warnings} warning(s)\n",
            self.checks.len(),
            self.failed(),
        ));
        out
    }
}

impl Doctor {
    pub fn new(state_root: impl Into<PathBuf>) -> Doctor {
        Doctor {
            state_root: state_root.into(),
        }
    }

    pub fn examine(self) -> Report {
        let engine = EngineConfig::load(&self.state_root);
        let section = engine.as_ref().ok().and_then(Option::as_ref).cloned();
        let selected = section.as_ref().map(|engine| engine.kind);
        let mut checks = vec![self.config_check(&engine)];
        for kind in EngineKind::ALL {
            checks.push(engine_check(kind, selected));
        }
        checks.push(omp_key_check(section.as_ref()));
        checks.push(omp_agent_dir_check(section.as_ref()));
        checks.push(bun_check(selected));
        checks.push(gh_check());
        checks.push(self.state_root_check());
        checks.push(self.dir_check("bots dir", "bots"));
        checks.push(self.dir_check("projects dir", "projects"));
        checks.push(self.daemon_check());
        checks.push(self.remote_listener_check());
        checks.push(self.server_token_check());
        Report { checks }
    }

    /// The opt-in remote listener: off by default, or up and demanding a
    /// token. Probed without the token — a bare 401 is the healthy answer —
    /// so the doctor never holds the secret it checks on.
    fn remote_listener_check(&self) -> Check {
        let name = "remote listener";
        let config = match ServerConfig::load(&self.state_root) {
            Ok(config) => config,
            Err(error) => {
                return Check::new(name, Status::Fail, Band::Daemon, error.to_string())
            }
        };
        if !config.enabled {
            return Check::new(
                name,
                Status::Skip,
                Band::Daemon,
                "disabled (the default): no remote connection is accepted; enable [server] \
                 in config.toml to drive this daemon from another machine"
                    .to_string(),
            );
        }
        let addr = config.addr();
        // Port 0 asks the OS for a free port at start, so the configured
        // address is not the one listening: nothing can be probed here.
        if config.port == 0 {
            return Check::new(
                name,
                Status::Warn,
                Band::Daemon,
                "enabled with port = 0: the daemon logs the address it took; fix a port in \
                 [server] so the doctor can probe it and the tailnet ACL grant stays stable"
                    .to_string(),
            );
        }
        match crate::http::request_remote(&addr, "GET", "/health", None, None) {
            Ok((401, _)) => Check::new(
                name,
                Status::Ok,
                Band::Daemon,
                format!("listening on {addr}; a bearer token is required"),
            ),
            Ok((status, _)) => Check::new(
                name,
                Status::Fail,
                Band::Daemon,
                format!(
                    "answered {status} on {addr} without a token; restart the daemon so \
                     the listener demands one"
                ),
            ),
            Err(error) => Check::new(
                name,
                Status::Fail,
                Band::Daemon,
                format!(
                    "nothing answers on {addr} ({error}); the daemon log names why \
                     (`monkeyd --state {} serve`)",
                    self.state_root.display()
                ),
            ),
        }
    }

    /// The `[server]` token file when the listener is enabled: present, and
    /// readable by its owner only. Metadata only — the doctor never reads the
    /// bytes, so they cannot leak into a report.
    fn server_token_check(&self) -> Check {
        let name = "server token";
        let config = match ServerConfig::load(&self.state_root) {
            Ok(config) => config,
            Err(error) => {
                return Check::new(name, Status::Fail, Band::Daemon, error.to_string())
            }
        };
        if !config.enabled {
            return Check::new(
                name,
                Status::Skip,
                Band::Daemon,
                "the remote listener is disabled".to_string(),
            );
        }
        let path = config.token_file;
        if !std::fs::metadata(&path).is_ok_and(|meta| meta.is_file()) {
            return Check::new(
                name,
                Status::Fail,
                Band::Daemon,
                format!(
                    "{} is missing; the daemon generates it on first start — check the \
                     daemon log for the listener's line",
                    path.display()
                ),
            );
        }
        let mode = mode_of(&path).unwrap_or(0);
        if mode & 0o077 == 0 {
            return Check::new(
                name,
                Status::Ok,
                Band::Daemon,
                format!("{} is present with mode {mode:04o}", path.display()),
            );
        }
        Check::new(
            name,
            Status::Fail,
            Band::Daemon,
            format!(
                "{} is readable by other users ({mode:04o}); chmod 600 it",
                path.display()
            ),
        )
    }

    /// `config.toml` parses and says something the daemon can boot from: the
    /// same loads the boot performs. A managed engine install keeps its model
    /// endpoint in `[engine]`, so `[model]` is only demanded on the plain
    /// path.
    fn config_check(&self, engine: &Result<Option<EngineConfig>, ConfigError>) -> Check {
        let name = "config.toml";
        if let Err(error) = engine {
            return Check::new(name, Status::Fail, Band::Config, error.to_string());
        }
        let managed = crate::onboarding::is_managed(&self.state_root);
        let section = engine.as_ref().ok().and_then(Option::as_ref);
        let model = if managed {
            None
        } else {
            match ModelConfig::load(&self.state_root) {
                Ok(model) => Some(model),
                Err(error) => {
                    return Check::new(name, Status::Fail, Band::Config, error.to_string())
                }
            }
        };
        let mut detail = String::from("valid");
        if let Some(model) = &model {
            detail.push_str(&format!("; model `{}`", model.model));
        }
        match section {
            Some(section) if managed => detail.push_str(&format!(
                "; engine `{}` with its managed model endpoint in [engine]",
                section.kind.as_str()
            )),
            Some(section) => {
                detail.push_str(&format!("; engine `{}`", section.kind.as_str()));
            }
            None => {
                detail.push_str("; no [engine] section, the model endpoint answers");
            }
        }
        Check::new(name, Status::Ok, Band::Config, detail)
    }

    /// The state root itself: present, readable, writable. Never written to.
    fn state_root_check(&self) -> Check {
        let name = "state root";
        let path = self.state_root.display();
        let Ok(meta) = std::fs::metadata(&self.state_root) else {
            return Check::new(
                name,
                Status::Fail,
                Band::State,
                format!(
                    "{path} does not exist; the daemon creates it on first start \
                     (`monkeyd --state DIR serve`)"
                ),
            );
        };
        if !meta.is_dir() {
            return Check::new(name, Status::Fail, Band::State, format!("{path} is not a folder"));
        }
        let readable = std::fs::read_dir(&self.state_root).is_ok();
        let writable = mode_of(&self.state_root).is_some_and(|mode| mode & 0o222 != 0);
        match (readable, writable) {
            (true, true) => Check::new(
                name,
                Status::Ok,
                Band::State,
                format!("{path} is a readable, writable folder"),
            ),
            (false, _) => Check::new(
                name,
                Status::Fail,
                Band::State,
                format!("cannot list {path}: check the folder's permissions"),
            ),
            (true, false) => Check::new(
                name,
                Status::Fail,
                Band::State,
                format!("{path} is not writable; the daemon needs to write records there"),
            ),
        }
    }

    /// One of the folders a state root carries. The daemon makes them, so a
    /// missing one is a fresh install, not something to fix by hand.
    fn dir_check(&self, name: &str, dir: &str) -> Check {
        let path = self.state_root.join(dir);
        if path.is_dir() {
            Check::new(
                name,
                Status::Ok,
                Band::State,
                format!("{} exists", path.display()),
            )
        } else {
            Check::new(
                name,
                Status::Warn,
                Band::State,
                format!(
                    "{} is missing; the daemon creates it on first start",
                    path.display()
                ),
            )
        }
    }

    /// Whether a daemon answers on this state root's socket, and which
    /// monkeyd it is.
    fn daemon_check(&self) -> Check {
        let name = "daemon";
        let socket = self.state_root.join("monkey.sock");
        if !socket.exists() {
            return Check::new(
                name,
                Status::Warn,
                Band::Daemon,
                format!(
                    "no daemon is listening on {}; start one with \
                     `monkeyd --state DIR serve`",
                    socket.display()
                ),
            );
        }
        match crate::http::request(&socket, "GET", "/health", None) {
            Ok((200, body)) => {
                let version = serde_json::from_str::<serde_json::Value>(&body)
                    .ok()
                    .and_then(|value| {
                        value
                            .get("version")
                            .and_then(serde_json::Value::as_str)
                            .map(str::to_string)
                    });
                match version {
                    Some(version) => Check::new(
                        name,
                        Status::Ok,
                        Band::Daemon,
                        format!("listening; monkeyd {version}"),
                    ),
                    None => Check::new(
                        name,
                        Status::Warn,
                        Band::Daemon,
                        "listening on the socket, but /health named no version".to_string(),
                    ),
                }
            }
            _ => Check::new(
                name,
                Status::Fail,
                Band::Daemon,
                format!(
                    "{} exists but no daemon answers on it; a dead daemon may have left it \
                     behind, and starting the daemon replaces it",
                    socket.display()
                ),
            ),
        }
    }
}

/// One engine kind: its binary, its version, and its own sign-in check, in
/// the probes' own words. The selected engine that does not answer is a
/// failure; anything else is information.
fn engine_check(kind: EngineKind, selected: Option<EngineKind>) -> Check {
    let name = format!("engine {}", kind.as_str());
    let probe = engine::probe(kind);
    let bin = engine::bin_for(kind);
    let configured = selected == Some(kind);
    let mut facts = Vec::new();
    if let Some(path) = locate(&bin) {
        facts.push(format!("binary found at {}", path.display()));
    }
    if let Some(version) = &probe.version {
        facts.push(format!("version {version}"));
    }
    if let Some(detail) = &probe.detail {
        facts.push(detail.clone());
    }
    let (status, advice): (Status, String) = match probe.status {
        EngineStatus::Ok => {
            let state = if configured {
                "the selected engine"
            } else {
                "not the selected engine"
            };
            (Status::Ok, state.to_string())
        }
        EngineStatus::LoggedOut if configured => (Status::Fail, engine_hint(kind).1.to_string()),
        _ if configured => (
            Status::Fail,
            format!(
                "{hint} (probe status: {status})",
                hint = engine_hint(kind).0,
                status = probe.status.as_str()
            ),
        ),
        _ => (Status::Warn, "not the selected engine".to_string()),
    };
    facts.push(advice);
    Check::new(name, status, Band::Engine, facts.join("; "))
}

/// The install and the sign-in hint a failing engine gives, in the words
/// onboarding already says.
fn engine_hint(kind: EngineKind) -> (&'static str, &'static str) {
    crate::onboarding::engine_hints(kind)
}

/// The omp key file: present, and readable by its owner only. Metadata only —
/// the doctor never reads the bytes, so they cannot leak into a report.
fn omp_key_check(section: Option<&EngineConfig>) -> Check {
    let name = "omp key";
    let Some(section) = section.filter(|section| section.kind == EngineKind::Omp) else {
        return match section {
            Some(section) => Check::new(
                name,
                Status::Skip,
                Band::Engine,
                format!("engine is `{}`, only omp keeps a key file", section.kind.as_str()),
            ),
            None => Check::new(
                name,
                Status::Skip,
                Band::Engine,
                "no [engine] section; the model endpoint answers".to_string(),
            ),
        };
    };
    let path = &section.key_file;
    if !std::fs::metadata(path).is_ok_and(|meta| meta.is_file()) {
        return Check::new(
            name,
            Status::Fail,
            Band::Engine,
            ConfigError::KeyMissing(path.clone()).to_string(),
        );
    }
    let mode = mode_of(path).unwrap_or(0);
    if mode & 0o777 == 0o600 {
        return Check::new(
            name,
            Status::Ok,
            Band::Engine,
            format!("{} is present with mode 0600", path.display()),
        );
    }
    Check::new(
        name,
        Status::Fail,
        Band::Engine,
        format!(
            "{} is present with mode {mode:04o}, expected 0600; chmod 600 it",
            path.display()
        ),
    )
}

/// The omp agent directory: the adapter makes it when the engine starts, so a
/// missing one is a fresh install, not a broken one.
fn omp_agent_dir_check(section: Option<&EngineConfig>) -> Check {
    let name = "omp agent dir";
    let Some(section) = section.filter(|section| section.kind == EngineKind::Omp) else {
        return match section {
            Some(section) => Check::new(
                name,
                Status::Skip,
                Band::Engine,
                format!("engine is `{}`; only omp uses an agent dir", section.kind.as_str()),
            ),
            None => Check::new(
                name,
                Status::Skip,
                Band::Engine,
                "no [engine] section; the model endpoint answers".to_string(),
            ),
        };
    };
    let path = &section.agent_dir;
    if path.is_dir() {
        Check::new(
            name,
            Status::Ok,
            Band::Engine,
            format!("{} exists", path.display()),
        )
    } else {
        Check::new(
            name,
            Status::Warn,
            Band::Engine,
            format!(
                "{} is missing; the daemon creates it when the engine starts",
                path.display()
            ),
        )
    }
}

/// `bun`: omp runs as a Bun script, so a selected omp needs it. The other
/// engines and the plain model endpoint do not.
fn bun_check(selected: Option<EngineKind>) -> Check {
    let name = "bun";
    match locate(Path::new("bun")) {
        Some(path) => Check::new(
            name,
            Status::Ok,
            Band::Tool,
            format!("found at {} on PATH", path.display()),
        ),
        None => match selected {
            Some(EngineKind::Omp) => Check::new(
                name,
                Status::Fail,
                Band::Tool,
                "bun was not found on PATH; omp on this install is a Bun script, so \
                 install Bun and make it usable by the daemon's children"
                    .to_string(),
            ),
            Some(kind) => Check::new(
                name,
                Status::Skip,
                Band::Tool,
                format!("bun was not found on PATH; engine is `{}`", kind.as_str()),
            ),
            None => Check::new(
                name,
                Status::Warn,
                Band::Tool,
                "bun was not found on PATH; it is needed when the omp engine is used"
                    .to_string(),
            ),
        },
    }
}

/// `gh`, for the PR tools, dispatch landing and repository cloning: typed
/// present / signed-in states from the adapter's own errors, with no output
/// from the CLI itself ever echoed.
fn gh_check() -> Check {
    let name = "gh";
    let context = "PR tools, dispatch landing and repository cloning";
    match github::auth_status() {
        Ok(()) => Check::new(
            name,
            Status::Ok,
            Band::Tool,
            format!("signed in, so {context} can act"),
        ),
        Err(error) => Check::new(
            name,
            Status::Warn,
            Band::Tool,
            format!("not usable yet, so {context} stay unavailable: {error}"),
        ),
    }
}

/// Where a named binary actually is: its own path when it names one, else the
/// first PATH entry that holds an executable of that name.
fn locate(bin: &Path) -> Option<PathBuf> {
    if bin.parent().is_some_and(|parent| !parent.as_os_str().is_empty()) {
        return is_executable(bin).then(|| bin.to_path_buf());
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(bin))
        .find(|candidate| is_executable(candidate))
}

fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path)
            .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

fn mode_of(path: &Path) -> Option<u32> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path)
            .ok()
            .map(|meta| meta.permissions().mode() & 0o777)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}
