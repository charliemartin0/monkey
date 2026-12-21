//! The model endpoint's configuration and its key, and the engine's.
//!
//! `<state>/config.toml` holds where the model is and which one it is:
//!
//! ```toml
//! [model]
//! base_url = "http://127.0.0.1:8080/v1"
//! model = "a-model-id"
//! # key_file = "model.key"   # relative to the state root
//!
//! [engine]
//! model = "synthetic/hf:deepseek-ai/DeepSeek-V4.1-Flash-1017"
//! overlay = "engine/extra-overlay.yml"  # optional, relative to the state root
//! # key_file = "model.key"              # defaults to the model's key
//! # agent_dir = "engine/omp"            # defaults to inside the state root
//!
//! [image]                                # optional: bot avatars
//! base_url = "http://127.0.0.1:8081/v1"  # an OpenAI-compatible images API
//! model = "an-image-model"
//! # key_file = "image.key"              # the image endpoint's own key
//!
//! [server]                               # optional: remote window, opt-in
//! enabled = false                        # off unless the file says true
//! # bind = "100.64.0.1"                  # required when enabled: one interface
//! # port = 7636                          # address, the machine's tailnet 100.x
//! # token_file = "server.token"          # 0600, generated at first enable
//!
//! [digest]                               # optional: grounded assistant digest
//! # model = "a-digest-model"            # pins a model on the [model] endpoint
//! # timeout_ms = 20000                  # clamped to 5000-60000
//!
//! [root_answer]                          # optional: typed root answer cards
//! enabled = false                        # off unless the file says true
//! ```
//!
//! `[image]` is optional and additive: absent, or with an empty `base_url` or
//! `model`, means this install generates no avatars, and the route that asks for
//! one says exactly that. Its key is its own — `image.key` under the state root
//! unless the section names a file — and is never the engine's or the model's.
//!
//! `[server]` is the opt-in remote listener: the same HTTP wire the unix
//! socket carries, over TCP, for a window driving this daemon from another
//! machine. Its token is a credential like every other key here — `server.token`
//! under the state root unless the section names a file, written 0600, never in
//! a log, never in argv, never in the window — and `bind` must name one
//! interface address (the machine's tailnet 100.x address in the server
//! install), never the wildcard. The security boundary is in
//! docs/architecture.md.
//!
//! The key lives in a file of its own — `model.key` by default — readable only by
//! its owner. It is never in this file, never in argv, never in a log and never
//! in the window.

use std::fs;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::time::Duration;

use monkey_app::{
    DEFAULT_JEV_BASE_URL, DEFAULT_JEV_MAX_INSTRUCTION_CHARS, DEFAULT_JEV_MIN_MARGIN,
    DEFAULT_JEV_MIN_FITS_NOUL, DEFAULT_JEV_MIN_PROBABILITY, DEFAULT_JEV_MODEL,
    DEFAULT_JEV_TIMEOUT_MS, EngineKind, JevPolicy, ModelCandidate, ModelError, RouteBackend,
    RouteMode, RoutePolicy,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error(
        "no model configured: write {0} with [model] base_url and model, then `monkeyd config key`"
    )]
    Missing(PathBuf),
    #[error("cannot read {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("cannot read {path}: {source}")]
    Toml {
        path: PathBuf,
        #[source]
        source: toml::de::Error,
    },
    #[error("cannot write {path}: {source}")]
    TomlEncode {
        path: PathBuf,
        #[source]
        source: toml::ser::Error,
    },
    #[error("{0} is missing from {1}")]
    MissingField(&'static str, PathBuf),
    #[error("[engine] kind {kind:?} in {path} is not one of omp, claude-code, codex, grok-build")]
    UnknownEngineKind { path: PathBuf, kind: String },
    #[error("the model key is missing: put it in {0} with `monkeyd config key`")]
    KeyMissing(PathBuf),
    #[error("the model key at {0} is readable by other users ({1:04o}); chmod 600 it")]
    KeyInsecure(PathBuf, u32),
    #[error("the model key at {0} is empty")]
    KeyEmpty(PathBuf),
    #[error("the image key is missing: put it in {0} with `monkeyd config image set --key-file`")]
    ImageKeyMissing(PathBuf),
    #[error("the image key at {0} is readable by other users ({1:04o}); chmod 600 it")]
    ImageKeyInsecure(PathBuf, u32),
    #[error("the image key at {0} is empty")]
    ImageKeyEmpty(PathBuf),
    #[error("[server] in {path}: {message}")]
    Server { path: PathBuf, message: String },
    #[error("[dispatch] in {path}: {message}")]
    Dispatch { path: PathBuf, message: String },
    #[error("[digest] in {path}: {message}")]
    Digest { path: PathBuf, message: String },
    #[error("[root_answer] in {path}: {message}")]
    RootAnswer { path: PathBuf, message: String },
}

/// What reading a key file can go wrong with, before it is told in the words of
/// whichever endpoint the key belongs to.
pub(crate) enum KeyProblem {
    Missing,
    Insecure(u32),
    Empty,
    Io(std::io::Error),
}

/// Where the model is, which model it is, and where its key lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelConfig {
    /// The OpenAI-compatible base URL, without a trailing slash.
    pub base_url: String,
    pub model: String,
    /// The key file, resolved against the state root.
    pub key_file: PathBuf,
}

impl ModelConfig {
    pub fn path(state_root: &Path) -> PathBuf {
        state_root.join("config.toml")
    }

    pub fn load(state_root: &Path) -> Result<ModelConfig, ConfigError> {
        let path = ModelConfig::path(state_root);
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(ConfigError::Missing(path));
            }
            Err(source) => return Err(ConfigError::Io { path, source }),
        };
        let file: ConfigFile = toml::from_str(&text).map_err(|source| ConfigError::Toml {
            path: path.clone(),
            source,
        })?;
        let base_url = file.model.base_url.trim().trim_end_matches('/').to_string();
        if base_url.is_empty() {
            return Err(ConfigError::MissingField("base_url", path));
        }
        if file.model.model.trim().is_empty() {
            return Err(ConfigError::MissingField("model", path));
        }
        let key_file = match file.model.key_file.as_deref() {
            Some(relative) if !relative.trim().is_empty() => {
                let relative = PathBuf::from(relative);
                if relative.is_absolute() {
                    relative
                } else {
                    state_root.join(relative)
                }
            }
            _ => state_root.join("model.key"),
        };
        Ok(ModelConfig {
            base_url,
            model: file.model.model.trim().to_string(),
            key_file,
        })
    }

    /// Reads the key. A file other users can read is refused.
    pub fn read_key(&self) -> Result<String, ConfigError> {
        read_key_at(&self.key_file).map_err(|problem| match problem {
            KeyProblem::Missing => ConfigError::KeyMissing(self.key_file.clone()),
            KeyProblem::Insecure(mode) => ConfigError::KeyInsecure(self.key_file.clone(), mode),
            KeyProblem::Empty => ConfigError::KeyEmpty(self.key_file.clone()),
            KeyProblem::Io(source) => ConfigError::Io {
                path: self.key_file.clone(),
                source,
            },
        })
    }

    /// `POST <base_url>/chat/completions`.
    pub fn chat_url(&self) -> String {
        format!("{}/chat/completions", self.base_url)
    }
}

/// Where avatars are drawn: an OpenAI-compatible images API, which model, and
/// where its key lives. Absent or empty means this install generates none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageConfig {
    /// The OpenAI-compatible base URL, without a trailing slash.
    pub base_url: String,
    pub model: String,
    /// The image endpoint's own key file, resolved against the state root.
    pub key_file: PathBuf,
}

impl ImageConfig {
    /// The `[image]` section, or `None` when this install draws no avatars.
    pub fn load(state_root: &Path) -> Result<Option<ImageConfig>, ConfigError> {
        let path = ModelConfig::path(state_root);
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(source) => return Err(ConfigError::Io { path, source }),
        };
        let file: ConfigFile = toml::from_str(&text).map_err(|source| ConfigError::Toml {
            path: path.clone(),
            source,
        })?;
        let Some(image) = file.image else {
            return Ok(None);
        };
        let base_url = image.base_url.trim().trim_end_matches('/').to_string();
        let model = image.model.trim().to_string();
        if base_url.is_empty() || model.is_empty() {
            return Ok(None);
        }
        let key_file = match image.key_file.as_deref() {
            Some(relative) if !relative.trim().is_empty() => resolve(state_root, relative),
            _ => state_root.join("image.key"),
        };
        Ok(Some(ImageConfig {
            base_url,
            model,
            key_file,
        }))
    }

    /// Reads the key. A file other users can read is refused.
    pub fn read_key(&self) -> Result<String, ConfigError> {
        read_key_at(&self.key_file).map_err(|problem| match problem {
            KeyProblem::Missing => ConfigError::ImageKeyMissing(self.key_file.clone()),
            KeyProblem::Insecure(mode) => {
                ConfigError::ImageKeyInsecure(self.key_file.clone(), mode)
            }
            KeyProblem::Empty => ConfigError::ImageKeyEmpty(self.key_file.clone()),
            KeyProblem::Io(source) => ConfigError::Io {
                path: self.key_file.clone(),
                source,
            },
        })
    }

    /// `POST <base_url>/images/generations`.
    pub fn images_url(&self) -> String {
        format!("{}/images/generations", self.base_url)
    }
}

/// The bounded wall-clock budget a dispatch may run before omp stops it.
pub const DEFAULT_DISPATCH_TIMEOUT_MS: u64 = 30 * 60 * 1000;
pub const MIN_DISPATCH_TIMEOUT_MS: u64 = 1_000;
pub const MAX_DISPATCH_TIMEOUT_MS: u64 = 24 * 60 * 60 * 1000;
pub const DISPATCH_TIMEOUT_GRACE: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DispatchConfig {
    pub timeout_ms: u64,
}

impl Default for DispatchConfig {
    fn default() -> Self {
        DispatchConfig {
            timeout_ms: DEFAULT_DISPATCH_TIMEOUT_MS,
        }
    }
}

impl DispatchConfig {
    pub fn load(state_root: &Path) -> Result<DispatchConfig, ConfigError> {
        let path = ModelConfig::path(state_root);
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(DispatchConfig::default());
            }
            Err(source) => return Err(ConfigError::Io { path, source }),
        };
        let file: ConfigFile = toml::from_str(&text).map_err(|source| ConfigError::Toml {
            path: path.clone(),
            source,
        })?;
        let Some(section) = file.dispatch else {
            return Ok(DispatchConfig::default());
        };
        let table = section.as_table().ok_or_else(|| ConfigError::Dispatch {
            path: path.clone(),
            message: "must be a table".to_string(),
        })?;
        let timeout_ms = match table.get("timeout_ms") {
            None => DEFAULT_DISPATCH_TIMEOUT_MS,
            Some(value) => value
                .as_integer()
                .and_then(|value| u64::try_from(value).ok())
                .filter(|value| {
                    (MIN_DISPATCH_TIMEOUT_MS..=MAX_DISPATCH_TIMEOUT_MS).contains(value)
                })
                .ok_or_else(|| ConfigError::Dispatch {
                    path: path.clone(),
                    message: format!(
                        "timeout_ms must be between {MIN_DISPATCH_TIMEOUT_MS} and {MAX_DISPATCH_TIMEOUT_MS}"
                    ),
                })?,
        };
        Ok(DispatchConfig { timeout_ms })
    }

    pub fn budget(&self) -> Duration {
        Duration::from_millis(self.timeout_ms)
    }

    pub fn hard_deadline(&self) -> Duration {
        self.budget() + DISPATCH_TIMEOUT_GRACE
    }
}

/// The optional `[root_answer]` section: the default-off gate for the typed
/// root answer annotation on settled root person turns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RootAnswerConfig {
    pub enabled: bool,
}

impl Default for RootAnswerConfig {
    fn default() -> Self {
        RootAnswerConfig { enabled: false }
    }
}

impl RootAnswerConfig {
    pub fn load(state_root: &Path) -> Result<RootAnswerConfig, ConfigError> {
        let path = ModelConfig::path(state_root);
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(RootAnswerConfig::default());
            }
            Err(source) => return Err(ConfigError::Io { path, source }),
        };
        let file: ConfigFile = toml::from_str(&text).map_err(|source| ConfigError::Toml {
            path: path.clone(),
            source,
        })?;
        let Some(section) = file.root_answer else {
            return Ok(RootAnswerConfig::default());
        };
        let table = section.as_table().ok_or_else(|| ConfigError::RootAnswer {
            path: path.clone(),
            message: "must be a table".to_string(),
        })?;
        let enabled = match table.get("enabled") {
            None => false,
            Some(value) => value.as_bool().ok_or_else(|| ConfigError::RootAnswer {
                path,
                message: "enabled must be a boolean".to_string(),
            })?,
        };
        Ok(RootAnswerConfig { enabled })
    }
}

/// The optional `[digest]` section: a model pin for the digest call on the
/// configured `[model]` endpoint and its bounded wall-clock box.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DigestConfig {
    /// A model id on the `[model]` endpoint; `None` uses `[model].model`.
    pub model: Option<String>,
    /// Call timeout in milliseconds, clamped to the supported range.
    pub timeout_ms: u64,
}

impl Default for DigestConfig {
    fn default() -> Self {
        DigestConfig {
            model: None,
            timeout_ms: monkey_app::digest::DEFAULT_DIGEST_TIMEOUT_MS,
        }
    }
}

impl DigestConfig {
    pub fn load(state_root: &Path) -> Result<DigestConfig, ConfigError> {
        let path = ModelConfig::path(state_root);
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(DigestConfig::default());
            }
            Err(source) => return Err(ConfigError::Io { path, source }),
        };
        let file: ConfigFile = toml::from_str(&text).map_err(|source| ConfigError::Toml {
            path: path.clone(),
            source,
        })?;
        let Some(section) = file.digest else {
            return Ok(DigestConfig::default());
        };
        let table = section.as_table().ok_or_else(|| ConfigError::Digest {
            path: path.clone(),
            message: "must be a table".to_string(),
        })?;
        let model = match table.get("model") {
            None => None,
            Some(value) => match value.as_str() {
                Some(text) if !text.trim().is_empty() => Some(text.trim().to_string()),
                Some(_) => None,
                None => {
                    return Err(ConfigError::Digest {
                        path,
                        message: "model must be a string".to_string(),
                    });
                }
            },
        };
        let timeout_ms = match table.get("timeout_ms") {
            None => monkey_app::digest::DEFAULT_DIGEST_TIMEOUT_MS,
            Some(value) => {
                let raw = value
                    .as_integer()
                    .and_then(|value| u64::try_from(value).ok())
                    .ok_or_else(|| ConfigError::Digest {
                        path: path.clone(),
                        message: "timeout_ms must be a non-negative integer".to_string(),
                    })?;
                raw.clamp(
                    monkey_app::digest::MIN_DIGEST_TIMEOUT_MS,
                    monkey_app::digest::MAX_DIGEST_TIMEOUT_MS,
                )
            }
        };
        Ok(DigestConfig { model, timeout_ms })
    }

    pub fn budget(&self) -> Duration {
        Duration::from_millis(self.timeout_ms)
    }
}

/// Where the engine is, which model it answers with, and where its state lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineConfig {
    /// Which engine answers: omp, or one of the vendor CLIs.
    pub kind: EngineKind,
    /// `provider/model-id` for omp (required); optional model for a CLI engine.
    pub model: String,
    /// An extra omp overlay, after the one the adapter writes.
    pub overlay: Option<PathBuf>,
    /// The 0600 file holding the credential. Used by omp only.
    pub key_file: PathBuf,
    /// The engine's own state directory inside monkey's state root.
    pub agent_dir: PathBuf,
}

impl EngineConfig {
    /// The `[engine]` section, or `None` when the daemon should keep answering
    /// through the plain model endpoint.
    pub fn load(state_root: &Path) -> Result<Option<EngineConfig>, ConfigError> {
        let path = ModelConfig::path(state_root);
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(source) => return Err(ConfigError::Io { path, source }),
        };
        let file: ConfigFile = toml::from_str(&text).map_err(|source| ConfigError::Toml {
            path: path.clone(),
            source,
        })?;
        let Some(engine) = file.engine else {
            return Ok(None);
        };
        // An existing `[engine]` written before kinds existed is omp.
        let kind = match engine.kind.as_deref().map(str::trim) {
            None | Some("") => EngineKind::Omp,
            Some(value) => {
                EngineKind::parse(value).ok_or_else(|| ConfigError::UnknownEngineKind {
                    path: path.clone(),
                    kind: value.to_string(),
                })?
            }
        };
        if kind.model_required() && engine.model.trim().is_empty() {
            return Err(ConfigError::MissingField("engine.model", path));
        }
        let key_file = match engine.key_file.as_deref() {
            Some(relative) if !relative.trim().is_empty() => resolve(state_root, relative),
            _ => match file.model.key_file.as_deref() {
                Some(relative) if !relative.trim().is_empty() => resolve(state_root, relative),
                _ => state_root.join("model.key"),
            },
        };
        let default_dir = match kind {
            EngineKind::Omp => "omp",
            EngineKind::ClaudeCode => "claude",
            EngineKind::Codex => "codex",
            EngineKind::GrokBuild => "grok",
        };
        let agent_dir = match engine.agent_dir.as_deref() {
            Some(relative) if !relative.trim().is_empty() => resolve(state_root, relative),
            _ => state_root.join("engine").join(default_dir),
        };
        let overlay = engine
            .overlay
            .as_deref()
            .filter(|relative| !relative.trim().is_empty())
            .map(|relative| resolve(state_root, relative));
        Ok(Some(EngineConfig {
            kind,
            model: engine.model.trim().to_string(),
            overlay,
            key_file,
            agent_dir,
        }))
    }
}

/// The default port of the opt-in remote listener. 7636 is unassigned in the
/// IANA registry (checked 2026-12-19) and inside the registered range, so it
/// never races an ephemeral client port; Otter's server role documents only
/// TCP 22 (sshd).
pub const DEFAULT_SERVER_PORT: u16 = 7636;

/// The opt-in `[server]` section: a token-authenticated TCP listener that
/// carries the same HTTP wire the unix socket does, for a window driving a
/// daemon on another machine. Off unless the file says `enabled = true`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerConfig {
    pub enabled: bool,
    /// One named interface address — the machine's tailnet 100.x address in
    /// the server install. A wildcard is refused at load, never bound.
    pub bind: IpAddr,
    /// `port = 0` asks the OS for a free port at start; the daemon logs the
    /// address it took. A fixed port keeps Otter's port-scoped tailnet ACL
    /// grant stable across restarts.
    pub port: u16,
    /// The 0600 bearer-token file, resolved against the state root.
    pub token_file: PathBuf,
}

impl ServerConfig {
    /// Reads `[server]` tolerantly: absent, disabled or short of a `bind` that
    /// is not asked for, the section takes the opt-out defaults; a present but
    /// invalid `bind` or `port` is a named error whenever it is read, so
    /// flipping `enabled = true` never smuggles a wildcard in.
    pub fn load(state_root: &Path) -> Result<ServerConfig, ConfigError> {
        let path = ModelConfig::path(state_root);
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(ServerConfig::off(state_root));
            }
            Err(source) => return Err(ConfigError::Io { path, source }),
        };
        let file: ConfigFile = toml::from_str(&text).map_err(|source| ConfigError::Toml {
            path: path.clone(),
            source,
        })?;
        let Some(section) = file.server else {
            return Ok(ServerConfig::off(state_root));
        };
        let fail = |message: String| ConfigError::Server {
            path: path.clone(),
            message,
        };
        let table = match section {
            toml::Value::Table(table) => table,
            _ => return Err(fail("the section is not a table".to_string())),
        };
        let enabled = table
            .get("enabled")
            .and_then(toml::Value::as_bool)
            .unwrap_or(false);
        let port = match table.get("port") {
            None => DEFAULT_SERVER_PORT,
            Some(value) => match value.as_integer() {
                Some(port) if (0..=65535).contains(&port) => port as u16,
                _ => return Err(fail(format!("port `{value}` is not a port number 0-65535"))),
            },
        };
        let token_file = match table.get("token_file").and_then(toml::Value::as_str) {
            Some(relative) if !relative.trim().is_empty() => resolve(state_root, relative),
            _ => state_root.join("server.token"),
        };
        let bind = match table.get("bind").and_then(toml::Value::as_str) {
            None if !enabled => Ipv4Addr::LOCALHOST.into(),
            None => {
                return Err(fail(
                    "bind is missing: name one interface address, this machine's \
                     tailnet 100.x address"
                        .to_string(),
                ))
            }
            Some(address) => match address.trim().parse::<IpAddr>() {
                Ok(address) if address.is_unspecified() => {
                    return Err(fail(format!(
                        "bind `{address}` is a wildcard; name one interface address, this \
                         machine's tailnet 100.x address"
                    )))
                }
                Ok(address) => address,
                Err(_) => {
                    return Err(fail(format!(
                        "bind `{address}` is not an ip address"
                    )))
                }
            },
        };
        Ok(ServerConfig {
            enabled,
            bind,
            port,
            token_file,
        })
    }

    fn off(state_root: &Path) -> ServerConfig {
        ServerConfig {
            enabled: false,
            bind: Ipv4Addr::LOCALHOST.into(),
            port: DEFAULT_SERVER_PORT,
            token_file: state_root.join("server.token"),
        }
    }

    /// Where the listener binds when enabled.
    pub fn addr(&self) -> SocketAddr {
        SocketAddr::new(self.bind, self.port)
    }
}

/// One model in `[[route.models]]`: user-supplied preference inputs for the
/// deterministic rules. Monkey ships no default strength or burn numbers.
#[derive(Debug, Clone, PartialEq)]
pub struct RouteModelConfig {
    /// Which engine kind this model is routed on; None binds it to the
    /// configured engine kind.
    pub engine_kind: Option<EngineKind>,
    pub model: String,
    pub strength: f64,
    pub burn: f64,
    pub subscription_eligible: bool,
    pub context_tokens: Option<u32>,
    pub ability: Option<f64>,
}

/// One row in `[[route.price_overrides]]`: a user price override keyed by
/// `(model, engine_kind)` (or the base `"*"` row). Overrides always win over
/// the embedded Synthetic price snapshot.
#[derive(Debug, Clone, PartialEq)]
pub struct RoutePriceConfig {
    pub model: String,
    pub engine_kind: Option<EngineKind>,
    pub input_usd_per_mtok: f64,
    pub cached_input_usd_per_mtok: f64,
    pub output_usd_per_mtok: f64,
    pub context_tokens: Option<u32>,
    pub currency: String,
    pub billing_route: String,
}

/// `[route.subscription]`: where quota reads go and how often they refresh.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubscriptionConfig {
    pub provider: String,
    pub quota_base_url: String,
    pub key_file: PathBuf,
    pub refresh_secs: u64,
}

/// `[route.jev]`: the System One endpoint, pinned model, 0600 key file and
/// thresholds. The section's presence is recorded separately: an absent
/// `[route.jev]` means the Jev backend is not configured and degrades with
/// `jev_not_configured`.
#[derive(Debug, Clone, PartialEq)]
pub struct JevConfig {
    pub base_url: String,
    pub model: String,
    pub key_file: PathBuf,
    pub min_probability: f64,
    pub timeout_ms: u64,
    pub max_instruction_chars: usize,
}

/// The `[route]` section of `config.toml`: opt-in, enabled only when the file
/// says `enabled = true`.
#[derive(Debug, Clone, PartialEq)]
pub struct RouteConfig {
    pub enabled: bool,
    pub mode: String,
    pub backend: String,
    pub reserve_pct: f32,
    pub spend_down_hours: f32,
    pub allow_overage: bool,
    pub models: Vec<RouteModelConfig>,
    pub subscription: SubscriptionConfig,
    pub jev: JevConfig,
    /// True when config.toml carries a `[route.jev]` table.
    pub jev_section_present: bool,
    pub default_model: Option<String>,
    pub ability_floor: Option<f64>,
    pub price_overrides: Vec<RoutePriceConfig>,
}

impl RouteConfig {
    fn default_for(state_root: &Path) -> RouteConfig {
        RouteConfig {
            enabled: false,
            mode: "subscription".to_string(),
            backend: "rules".to_string(),
            reserve_pct: monkey_app::DEFAULT_RESERVE_PCT,
            spend_down_hours: monkey_app::DEFAULT_SPEND_DOWN_HOURS,
            allow_overage: false,
            models: Vec::new(),
            subscription: SubscriptionConfig {
                provider: "synthetic".to_string(),
                quota_base_url: "https://api.synthetic.new".to_string(),
                key_file: state_root.join("model.key"),
                refresh_secs: 60,
            },
            jev: JevConfig {
                base_url: DEFAULT_JEV_BASE_URL.to_string(),
                model: DEFAULT_JEV_MODEL.to_string(),
                key_file: state_root.join("jev.key"),
                min_probability: DEFAULT_JEV_MIN_PROBABILITY,
                timeout_ms: DEFAULT_JEV_TIMEOUT_MS,
                max_instruction_chars: DEFAULT_JEV_MAX_INSTRUCTION_CHARS,
            },
            jev_section_present: false,
            default_model: None,
            ability_floor: None,
            price_overrides: Vec::new(),
        }
    }

    /// Reads `[route]` from `config.toml`, tolerantly: absent sections take the
    /// opt-in defaults and unknown fields are ignored.
    pub fn load(state_root: &Path) -> Result<RouteConfig, ConfigError> {
        let path = ModelConfig::path(state_root);
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(RouteConfig::default_for(state_root));
            }
            Err(source) => return Err(ConfigError::Io { path, source }),
        };
        let value: toml::Value = toml::from_str(&text).map_err(|source| ConfigError::Toml {
            path: path.clone(),
            source,
        })?;
        Ok(RouteConfig::from_value(state_root, &value))
    }

    pub fn from_value(state_root: &Path, value: &toml::Value) -> RouteConfig {
        let mut config = RouteConfig::default_for(state_root);
        config.default_model = str_at(value, "engine", "model")
            .map(str::trim)
            .filter(|model| !model.is_empty())
            .or_else(|| {
                str_at(value, "model", "model")
                    .map(str::trim)
                    .filter(|model| !model.is_empty())
            })
            .map(str::to_string);
        let Some(route) = value.get("route").and_then(toml::Value::as_table) else {
            return config;
        };
        if let Some(enabled) = route.get("enabled").and_then(toml::Value::as_bool) {
            config.enabled = enabled;
        }
        if let Some(mode) = route
            .get("mode")
            .and_then(toml::Value::as_str)
            .map(str::trim)
            .filter(|mode| !mode.is_empty())
        {
            config.mode = mode.to_string();
        }
        if let Some(backend) = route
            .get("backend")
            .and_then(toml::Value::as_str)
            .map(str::trim)
            .filter(|backend| !backend.is_empty())
        {
            config.backend = backend.to_string();
        }
        if let Some(reserve) = route.get("reserve_pct").and_then(number) {
            config.reserve_pct = reserve as f32;
        }
        if let Some(hours) = route.get("spend_down_hours").and_then(number) {
            config.spend_down_hours = hours as f32;
        }
        if let Some(overage) = route.get("allow_overage").and_then(toml::Value::as_bool) {
            config.allow_overage = overage;
        }
        if let Some(models) = route.get("models").and_then(toml::Value::as_array) {
            for entry in models {
                let Some(table) = entry.as_table() else {
                    continue;
                };
                let Some(model) = table
                    .get("model")
                    .and_then(toml::Value::as_str)
                    .map(str::trim)
                    .filter(|model| !model.is_empty())
                else {
                    continue;
                };
                let Some(strength) = table.get("strength").and_then(number) else {
                    continue;
                };
                let Some(burn) = table.get("burn").and_then(number) else {
                    continue;
                };
                if !strength.is_finite() || !burn.is_finite() || burn < 0.0 {
                    continue;
                }
                let subscription_eligible = table
                    .get("subscription_eligible")
                    .and_then(toml::Value::as_bool)
                    .unwrap_or(true);
                let context_tokens = table
                    .get("context_tokens")
                    .and_then(|value| value.as_integer())
                    .and_then(|value| u32::try_from(value).ok())
                    .filter(|value| *value > 0);
                let engine_kind = match table
                    .get("engine_kind")
                    .and_then(toml::Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                {
                    None => None,
                    Some(value) => match EngineKind::parse(value) {
                        Some(kind) => Some(kind),
                        None => continue,
                    },
                };
                let ability = table
                    .get("ability")
                    .and_then(number)
                    .filter(|value| value.is_finite() && (0.0..=1.0).contains(value));
                config.models.push(RouteModelConfig {
                    engine_kind,
                    model: model.to_string(),
                    strength,
                    burn,
                    subscription_eligible,
                    context_tokens,
                    ability,
                });
            }
        }
        if let Some(floor) = route.get("ability_floor").and_then(number)
            && floor.is_finite()
            && (0.0..=1.0).contains(&floor)
        {
            config.ability_floor = Some(floor);
        }
        if let Some(overrides) = route.get("price_overrides").and_then(toml::Value::as_array) {
            for entry in overrides {
                let Some(table) = entry.as_table() else {
                    continue;
                };
                let Some(model) = table
                    .get("model")
                    .and_then(toml::Value::as_str)
                    .map(str::trim)
                    .filter(|model| !model.is_empty())
                else {
                    continue;
                };
                let engine_kind = match table
                    .get("engine_kind")
                    .and_then(toml::Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                {
                    None | Some("*") => None,
                    Some(value) => match EngineKind::parse(value) {
                        Some(kind) => Some(kind),
                        None => continue,
                    },
                };
                let (Some(input), Some(cached), Some(output)) = (
                    table
                        .get("input_usd_per_mtok")
                        .and_then(number)
                        .filter(|value| value.is_finite() && *value >= 0.0),
                    table
                        .get("cached_input_usd_per_mtok")
                        .and_then(number)
                        .filter(|value| value.is_finite() && *value >= 0.0),
                    table
                        .get("output_usd_per_mtok")
                        .and_then(number)
                        .filter(|value| value.is_finite() && *value >= 0.0),
                ) else {
                    continue;
                };
                let context_tokens = table
                    .get("context_tokens")
                    .and_then(|value| value.as_integer())
                    .and_then(|value| u32::try_from(value).ok())
                    .filter(|value| *value > 0);
                let currency = table
                    .get("currency")
                    .and_then(toml::Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .unwrap_or("USD")
                    .to_string();
                let billing_route = table
                    .get("billing_route")
                    .and_then(toml::Value::as_str)
                    .map(str::trim)
                    .filter(|value| matches!(*value, "usage" | "subscription_discounted"))
                    .unwrap_or("usage")
                    .to_string();
                config.price_overrides.push(RoutePriceConfig {
                    model: model.to_string(),
                    engine_kind,
                    input_usd_per_mtok: input,
                    cached_input_usd_per_mtok: cached,
                    output_usd_per_mtok: output,
                    context_tokens,
                    currency,
                    billing_route,
                });
            }
        }
        if let Some(jev) = route.get("jev").and_then(toml::Value::as_table) {
            config.jev_section_present = true;
            if let Some(base) = jev
                .get("base_url")
                .or_else(|| jev.get("endpoint"))
                .and_then(toml::Value::as_str)
                .map(str::trim)
                .map(|base| base.trim_end_matches('/'))
                .filter(|base| !base.is_empty())
            {
                config.jev.base_url = base.to_string();
            }
            if let Some(model) = jev
                .get("model")
                .and_then(toml::Value::as_str)
                .map(str::trim)
                .filter(|model| !model.is_empty())
            {
                config.jev.model = model.to_string();
            }
            if let Some(relative) = jev
                .get("key_file")
                .and_then(toml::Value::as_str)
                .map(str::trim)
                .filter(|relative| !relative.is_empty())
            {
                config.jev.key_file = resolve(state_root, relative);
            }
            if let Some(probability) = jev.get("min_probability").and_then(number)
                && probability.is_finite()
                && (0.0..=1.0).contains(&probability)
            {
                config.jev.min_probability = probability;
            }
            if let Some(timeout) = jev
                .get("timeout_ms")
                .and_then(|value| value.as_integer())
                .and_then(|value| u64::try_from(value).ok())
                .filter(|value| *value > 0)
            {
                config.jev.timeout_ms = timeout;
            }
            if let Some(max_chars) = jev
                .get("max_instruction_chars")
                .and_then(|value| value.as_integer())
                .and_then(|value| usize::try_from(value).ok())
                .filter(|value| *value > 0)
            {
                config.jev.max_instruction_chars =
                    max_chars.min(DEFAULT_JEV_MAX_INSTRUCTION_CHARS);
            }
        }
        if let Some(subscription) = route.get("subscription").and_then(toml::Value::as_table) {
            if let Some(provider) = subscription
                .get("provider")
                .and_then(toml::Value::as_str)
                .map(str::trim)
                .filter(|provider| !provider.is_empty())
            {
                config.subscription.provider = provider.to_string();
            }
            if let Some(base) = subscription
                .get("quota_base_url")
                .and_then(toml::Value::as_str)
                .map(str::trim)
                .map(|base| base.trim_end_matches('/'))
                .filter(|base| !base.is_empty())
            {
                config.subscription.quota_base_url = base.to_string();
            }
            if let Some(relative) = subscription
                .get("key_file")
                .and_then(toml::Value::as_str)
                .map(str::trim)
                .filter(|relative| !relative.is_empty())
            {
                config.subscription.key_file = resolve(state_root, relative);
            } else if let Some(relative) = str_at(value, "engine", "key_file")
                .or_else(|| str_at(value, "model", "key_file"))
                .map(str::trim)
                .filter(|relative| !relative.is_empty())
            {
                config.subscription.key_file = resolve(state_root, relative);
            }
            if let Some(refresh) = subscription
                .get("refresh_secs")
                .and_then(toml::Value::as_integer)
                .and_then(|value| u64::try_from(value).ok())
            {
                config.subscription.refresh_secs = refresh;
            }
        }
        config
    }

    /// The app-side policy; unknown modes/backends degrade in the use case
    /// rather than silently running a backend the build does not implement.
    pub fn policy(&self) -> RoutePolicy {
        let (backend, backend_valid) = match RouteBackend::parse(&self.backend) {
            Some(backend) => (backend, true),
            None => (RouteBackend::Rules, false),
        };
        RoutePolicy {
            enabled: self.enabled,
            mode: RouteMode::parse(&self.mode).unwrap_or(RouteMode::Unsupported),
            backend,
            backend_valid,
            jev: JevPolicy {
                model: self.jev.model.clone(),
                min_probability: self.jev.min_probability,
                min_margin: DEFAULT_JEV_MIN_MARGIN,
                min_fits_noul: DEFAULT_JEV_MIN_FITS_NOUL,
                max_instruction_chars: self
                    .jev
                    .max_instruction_chars
                    .clamp(1, DEFAULT_JEV_MAX_INSTRUCTION_CHARS),
            },
            reserve_pct: self.reserve_pct,
            spend_down_hours: self.spend_down_hours,
            allow_overage: self.allow_overage,
            models: self
                .models
                .iter()
                .map(|model| ModelCandidate {
                    engine_kind: model.engine_kind,
                    model: model.model.clone(),
                    strength: model.strength,
                    burn: model.burn,
                    subscription_eligible: model.subscription_eligible,
                    context_tokens: model.context_tokens,
                    ability: model.ability,
                })
                .collect(),
            default_model: self.default_model.clone(),
            ability_floor: self.ability_floor,
            price_overrides: self
                .price_overrides
                .iter()
                .map(|row| monkey_app::PriceOverride {
                    model: row.model.clone(),
                    engine_kind: row.engine_kind,
                    input_usd_per_mtok: row.input_usd_per_mtok,
                    cached_input_usd_per_mtok: row.cached_input_usd_per_mtok,
                    output_usd_per_mtok: row.output_usd_per_mtok,
                    context_tokens: row.context_tokens,
                    currency: row.currency.clone(),
                    billing_route: row.billing_route.clone(),
                })
                .collect(),
        }
    }
}

/// Routing settings as the route settings endpoint saves them. Each field is
/// what the request said: None keeps the stored value, Some(None) clears it
/// back to its default, Some(Some(value)) sets it.
#[derive(Debug)]
pub struct RouteSettings {
    pub enabled: Option<Option<bool>>,
    pub mode: Option<Option<String>>,
    pub backend: Option<Option<String>>,
    pub reserve_pct: Option<Option<f32>>,
    pub spend_down_hours: Option<Option<f32>>,
    pub allow_overage: Option<Option<bool>>,
    pub models: Option<Option<Vec<RouteModelConfig>>>,
    pub ability_floor: Option<Option<f64>>,
    pub price_overrides: Option<Option<Vec<RoutePriceConfig>>>,
    pub jev: Option<Option<JevSettings>>,
}

/// `[route.jev]` as the settings endpoint writes it. Key bytes are never part
/// of this shape; only the path to the 0600 key file is stored.
#[derive(Debug, Clone, PartialEq)]
pub struct JevSettings {
    pub base_url: String,
    pub model: String,
    pub key_file: String,
    pub min_probability: f64,
    pub timeout_ms: u64,
    pub max_instruction_chars: usize,
}

/// Writes the [route] settings, keeping [route.subscription] and every other
/// section in config.toml. A cleared field is removed so the loader's default
/// applies; the key files are never touched here.
pub fn save_route_settings(
    state_root: &Path,
    settings: RouteSettings,
) -> Result<(), ConfigError> {
    let path = ModelConfig::path(state_root);
    let mut value: toml::Value = match fs::read_to_string(&path) {
        Ok(text) => toml::from_str(&text).map_err(|source| ConfigError::Toml {
            path: path.clone(),
            source,
        })?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            toml::Value::Table(toml::map::Map::new())
        }
        Err(source) => return Err(ConfigError::Io { path, source }),
    };
    let table = value
        .as_table_mut()
        .ok_or_else(|| ConfigError::MissingField("table", path.clone()))?;
    let route = table
        .entry("route".to_string())
        .or_insert_with(|| toml::Value::Table(toml::map::Map::new()));
    let route = route
        .as_table_mut()
        .ok_or_else(|| ConfigError::MissingField("route", path.clone()))?;

    if let Some(enabled) = settings.enabled {
        match enabled {
            Some(value) => {
                route.insert("enabled".to_string(), toml::Value::Boolean(value));
            }
            None => {
                route.remove("enabled");
            }
        }
    }
    for (key, update) in [
        ("mode", settings.mode),
        ("backend", settings.backend),
    ] {
        if let Some(value) = update {
            match value {
                Some(value) => {
                    route.insert(key.to_string(), toml::Value::String(value));
                }
                None => {
                    route.remove(key);
                }
            }
        }
    }
    for (key, update) in [
        ("reserve_pct", settings.reserve_pct),
        ("spend_down_hours", settings.spend_down_hours),
    ] {
        if let Some(value) = update {
            match value {
                Some(value) => {
                    route.insert(key.to_string(), toml::Value::Float(f64::from(value)));
                }
                None => {
                    route.remove(key);
                }
            }
        }
    }
    if let Some(allow_overage) = settings.allow_overage {
        match allow_overage {
            Some(value) => {
                route.insert("allow_overage".to_string(), toml::Value::Boolean(value));
            }
            None => {
                route.remove("allow_overage");
            }
        }
    }
    if let Some(models) = settings.models {
        match models {
            Some(models) => {
                let entries: Vec<toml::Value> = models
                    .iter()
                    .map(|model| {
                        let mut entry = toml::map::Map::new();
                        if let Some(kind) = model.engine_kind {
                            entry.insert(
                                "engine_kind".to_string(),
                                toml::Value::String(kind.as_str().to_string()),
                            );
                        }
                        entry.insert(
                            "model".to_string(),
                            toml::Value::String(model.model.clone()),
                        );
                        entry.insert(
                            "strength".to_string(),
                            toml::Value::Float(model.strength),
                        );
                        entry.insert("burn".to_string(), toml::Value::Float(model.burn));
                        entry.insert(
                            "subscription_eligible".to_string(),
                            toml::Value::Boolean(model.subscription_eligible),
                        );
                        if let Some(context_tokens) = model.context_tokens {
                            entry.insert(
                                "context_tokens".to_string(),
                                toml::Value::Integer(i64::from(context_tokens)),
                            );
                        }
                        if let Some(ability) = model.ability {
                            entry.insert("ability".to_string(), toml::Value::Float(ability));
                        }
                        toml::Value::Table(entry)
                    })
                    .collect();
                route.insert("models".to_string(), toml::Value::Array(entries));
            }
            None => {
                route.remove("models");
            }
        }
    }
    if let Some(floor) = settings.ability_floor {
        match floor {
            Some(value) => {
                route.insert("ability_floor".to_string(), toml::Value::Float(value));
            }
            None => {
                route.remove("ability_floor");
            }
        }
    }
    if let Some(overrides) = settings.price_overrides {
        match overrides {
            Some(overrides) => {
                let entries: Vec<toml::Value> = overrides
                    .iter()
                    .map(|row| {
                        let mut entry = toml::map::Map::new();
                        entry.insert(
                            "model".to_string(),
                            toml::Value::String(row.model.clone()),
                        );
                        entry.insert(
                            "engine_kind".to_string(),
                            toml::Value::String(match row.engine_kind {
                                Some(kind) => kind.as_str().to_string(),
                                None => "*".to_string(),
                            }),
                        );
                        entry.insert(
                            "input_usd_per_mtok".to_string(),
                            toml::Value::Float(row.input_usd_per_mtok),
                        );
                        entry.insert(
                            "cached_input_usd_per_mtok".to_string(),
                            toml::Value::Float(row.cached_input_usd_per_mtok),
                        );
                        entry.insert(
                            "output_usd_per_mtok".to_string(),
                            toml::Value::Float(row.output_usd_per_mtok),
                        );
                        if let Some(context_tokens) = row.context_tokens {
                            entry.insert(
                                "context_tokens".to_string(),
                                toml::Value::Integer(i64::from(context_tokens)),
                            );
                        }
                        entry.insert(
                            "currency".to_string(),
                            toml::Value::String(row.currency.clone()),
                        );
                        entry.insert(
                            "billing_route".to_string(),
                            toml::Value::String(row.billing_route.clone()),
                        );
                        toml::Value::Table(entry)
                    })
                    .collect();
                route.insert(
                    "price_overrides".to_string(),
                    toml::Value::Array(entries),
                );
            }
            None => {
                route.remove("price_overrides");
            }
        }
    }
    if let Some(jev) = settings.jev {
        match jev {
            Some(jev) => {
                let mut entry = toml::map::Map::new();
                entry.insert(
                    "base_url".to_string(),
                    toml::Value::String(jev.base_url.clone()),
                );
                entry.insert(
                    "model".to_string(),
                    toml::Value::String(jev.model.clone()),
                );
                entry.insert(
                    "key_file".to_string(),
                    toml::Value::String(jev.key_file.clone()),
                );
                entry.insert(
                    "min_probability".to_string(),
                    toml::Value::Float(jev.min_probability),
                );
                entry.insert(
                    "timeout_ms".to_string(),
                    toml::Value::Integer(jev.timeout_ms as i64),
                );
                entry.insert(
                    "max_instruction_chars".to_string(),
                    toml::Value::Integer(jev.max_instruction_chars as i64),
                );
                route.insert("jev".to_string(), toml::Value::Table(entry));
            }
            None => {
                route.remove("jev");
            }
        }
    }
    let text = toml::to_string(&value).map_err(|source| ConfigError::TomlEncode {
        path: path.clone(),
        source,
    })?;
    fs::create_dir_all(state_root).map_err(|source| ConfigError::Io {
        path: state_root.to_path_buf(),
        source,
    })?;
    let mut temp = tempfile::NamedTempFile::new_in(state_root).map_err(|source| ConfigError::Io {
        path: path.clone(),
        source,
    })?;
    use std::io::Write;
    temp.write_all(text.as_bytes())
        .map_err(|source| ConfigError::Io {
            path: path.clone(),
            source,
        })?;
    temp.as_file().sync_all().map_err(|source| ConfigError::Io {
        path: path.clone(),
        source,
    })?;
    temp.persist(&path).map_err(|error| ConfigError::Io {
        path: path.clone(),
        source: error.error,
    })?;
    Ok(())
}

fn str_at<'a>(config: &'a toml::Value, section: &str, field: &str) -> Option<&'a str> {
    config.get(section)?.get(field)?.as_str()
}

fn number(value: &toml::Value) -> Option<f64> {
    value
        .as_float()
        .or_else(|| value.as_integer().map(|integer| integer as f64))
}

fn resolve(state_root: &Path, relative: &str) -> PathBuf {
    let relative = PathBuf::from(relative);
    if relative.is_absolute() {
        relative
    } else {
        state_root.join(relative)
    }
}

/// Reads a key file, refusing one other users can read. The problem is named
/// generically here; each endpoint says it in its own words.
pub(crate) fn read_key_at(path: &Path) -> Result<String, KeyProblem> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(KeyProblem::Missing);
        }
        Err(source) => return Err(KeyProblem::Io(source)),
    };
    if let Some(mode) = mode_of(path)
        && mode & 0o077 != 0
    {
        return Err(KeyProblem::Insecure(mode));
    }
    let key = text.trim().to_string();
    if key.is_empty() {
        return Err(KeyProblem::Empty);
    }
    Ok(key)
}

impl From<ConfigError> for ModelError {
    fn from(error: ConfigError) -> Self {
        ModelError::Unconfigured(error.to_string())
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct ConfigFile {
    #[serde(default)]
    model: ModelSection,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    image: Option<ImageSection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    engine: Option<EngineSection>,
    /// Kept verbatim so writing another section never drops `[route]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    route: Option<toml::Value>,
    /// Kept verbatim so writing another section never drops `[server]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    server: Option<toml::Value>,
    /// Kept verbatim so writing another section never drops `[dispatch]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    dispatch: Option<toml::Value>,
    /// Kept verbatim so writing another section never drops `[digest]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    digest: Option<toml::Value>,
    /// Kept verbatim so writing another section never drops `[root_answer]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    root_answer: Option<toml::Value>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
struct ImageSection {
    #[serde(default)]
    base_url: String,
    #[serde(default)]
    model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key_file: Option<String>,
    #[serde(default)]
    skipped: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    probed: Option<bool>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
struct EngineSection {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    kind: Option<String>,
    #[serde(default)]
    model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    overlay: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key_file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    agent_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    base_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    probed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    legacy_agent_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    context_window: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    max_output_tokens: Option<u32>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct ModelSection {
    #[serde(default)]
    base_url: String,
    #[serde(default)]
    model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key_file: Option<String>,
}

/// Writes the endpoint and model id, keeping the configured key file name.
pub fn save_config(
    state_root: &Path,
    base_url: &str,
    model: &str,
    key_file: Option<&str>,
) -> Result<(), ConfigError> {
    let path = ModelConfig::path(state_root);
    let existing = fs::read_to_string(&path)
        .ok()
        .and_then(|text| toml::from_str::<ConfigFile>(&text).ok());
    let image = existing.as_ref().and_then(|file| file.image.clone());
    let route = existing.as_ref().and_then(|file| file.route.clone());
    let server = existing.as_ref().and_then(|file| file.server.clone());
    let dispatch = existing.as_ref().and_then(|file| file.dispatch.clone());
    let digest = existing.as_ref().and_then(|file| file.digest.clone());
    let root_answer = existing.as_ref().and_then(|file| file.root_answer.clone());
    let engine = existing.and_then(|file| file.engine);
    let file = ConfigFile {
        model: ModelSection {
            base_url: base_url.trim().to_string(),
            model: model.trim().to_string(),
            key_file: key_file.map(str::to_string),
        },
        image,
        engine,
        route,
        server,
        dispatch,
        digest,
        root_answer,
    };
    let text = toml::to_string(&file).map_err(|source| ConfigError::TomlEncode {
        path: path.clone(),
        source,
    })?;
    fs::create_dir_all(state_root).map_err(|source| ConfigError::Io {
        path: state_root.to_path_buf(),
        source,
    })?;
    fs::write(&path, text).map_err(|source| ConfigError::Io { path, source })
}

/// Writes the `[engine]` section, keeping the model section as it is.
pub fn save_engine(
    state_root: &Path,
    model: &str,
    overlay: Option<&str>,
    key_file: Option<&str>,
    agent_dir: Option<&str>,
) -> Result<(), ConfigError> {
    let path = ModelConfig::path(state_root);
    let mut file: ConfigFile = fs::read_to_string(&path)
        .ok()
        .and_then(|text| toml::from_str(&text).ok())
        .unwrap_or_default();
    file.engine = Some(EngineSection {
        kind: Some(EngineKind::Omp.as_str().to_string()),
        model: model.trim().to_string(),
        overlay: overlay.map(str::to_string),
        key_file: key_file.map(str::to_string),
        agent_dir: agent_dir.map(str::to_string),
        base_url: None,
        probed: None,
        legacy_agent_dir: None,
        context_window: None,
        max_output_tokens: None,
    });
    let text = toml::to_string(&file).map_err(|source| ConfigError::TomlEncode {
        path: path.clone(),
        source,
    })?;
    fs::create_dir_all(state_root).map_err(|source| ConfigError::Io {
        path: state_root.to_path_buf(),
        source,
    })?;
    fs::write(&path, text).map_err(|source| ConfigError::Io { path, source })
}

/// Selects the engine kind in `[engine]`, keeping the model section and the
/// image section. Switching kind clears the fields that only the old engine
/// understood; it never rewrites the selected engine to omp behind the person.
pub fn set_engine_kind(
    state_root: &Path,
    kind: EngineKind,
    model: Option<&str>,
) -> Result<(), ConfigError> {
    let path = ModelConfig::path(state_root);
    let mut file: ConfigFile = fs::read_to_string(&path)
        .ok()
        .and_then(|text| toml::from_str(&text).ok())
        .unwrap_or_default();
    let previous = file.engine.clone().unwrap_or_default();
    let previous_kind = previous
        .kind
        .as_deref()
        .and_then(EngineKind::parse)
        .unwrap_or(EngineKind::Omp);
    let same = previous_kind == kind;
    let requested = model.map(str::trim).filter(|value| !value.is_empty());
    let model = match requested {
        Some(model) => model.to_string(),
        None if same => previous.model.trim().to_string(),
        None => String::new(),
    };
    if kind.model_required() && model.is_empty() {
        return Err(ConfigError::MissingField("engine.model", path));
    }
    file.engine = Some(EngineSection {
        kind: Some(kind.as_str().to_string()),
        model,
        overlay: if same { previous.overlay } else { None },
        key_file: previous.key_file,
        agent_dir: if same { previous.agent_dir } else { None },
        base_url: if same { previous.base_url } else { None },
        probed: if same { previous.probed } else { None },
        legacy_agent_dir: if same {
            previous.legacy_agent_dir
        } else {
            None
        },
        context_window: if same { previous.context_window } else { None },
        max_output_tokens: if same {
            previous.max_output_tokens
        } else {
            None
        },
    });
    write_config(state_root, &path, &file)
}

/// One engine kind's settings as the window saves them. Each field is what the
/// request said: `None` keeps the value as it is, `Some(None)` clears it back
/// to its default, `Some(Some(value))` sets it.
#[derive(Debug)]
pub struct EngineSettings {
    pub kind: EngineKind,
    pub model: Option<Option<String>>,
    pub overlay: Option<Option<String>>,
    pub agent_dir: Option<Option<String>>,
}

/// Writes one engine kind's settings into `[engine]`, keeping the model and
/// image sections and the key file as they are. The kind is the one the
/// settings belong to: posting a different kind than the one stored switches
/// to it, clearing the fields only the old engine understood — the same rule
/// `set_engine_kind` applies.
pub fn save_engine_settings(
    state_root: &Path,
    settings: EngineSettings,
) -> Result<(), ConfigError> {
    let path = ModelConfig::path(state_root);
    let mut file: ConfigFile = fs::read_to_string(&path)
        .ok()
        .and_then(|text| toml::from_str(&text).ok())
        .unwrap_or_default();
    let previous = file.engine.clone().unwrap_or_default();
    let previous_kind = previous
        .kind
        .as_deref()
        .map(str::trim)
        .and_then(EngineKind::parse)
        .unwrap_or(EngineKind::Omp);
    let same = previous_kind == settings.kind;
    let model = match settings.model {
        Some(Some(value)) => value.trim().to_string(),
        Some(None) => String::new(),
        None if same => previous.model.trim().to_string(),
        None => String::new(),
    };
    if settings.kind.model_required() && model.is_empty() {
        return Err(ConfigError::MissingField("engine.model", path));
    }
    let text_setting = |update: Option<Option<String>>, stored: Option<String>| {
        match update {
            Some(value) => value
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty()),
            None if same => stored,
            None => None,
        }
    };
    file.engine = Some(EngineSection {
        kind: Some(settings.kind.as_str().to_string()),
        model,
        overlay: text_setting(settings.overlay, previous.overlay),
        agent_dir: text_setting(settings.agent_dir, previous.agent_dir),
        key_file: previous.key_file,
        base_url: if same { previous.base_url } else { None },
        probed: if same { previous.probed } else { None },
        legacy_agent_dir: if same {
            previous.legacy_agent_dir
        } else {
            None
        },
        context_window: if same { previous.context_window } else { None },
        max_output_tokens: if same {
            previous.max_output_tokens
        } else {
            None
        },
    });
    write_config(state_root, &path, &file)
}

/// Writes the `[image]` section, keeping everything else as it is.
pub fn save_image(
    state_root: &Path,
    base_url: &str,
    model: &str,
    key_file: Option<&str>,
) -> Result<(), ConfigError> {
    let path = ModelConfig::path(state_root);
    let mut file: ConfigFile = fs::read_to_string(&path)
        .ok()
        .and_then(|text| toml::from_str(&text).ok())
        .unwrap_or_default();
    file.image = Some(ImageSection {
        base_url: base_url.trim().to_string(),
        model: model.trim().to_string(),
        key_file: key_file.map(str::to_string),
        skipped: false,
        probed: None,
    });
    write_config(state_root, &path, &file)
}

/// Removes the `[image]` section: no avatars are generated here any more.
pub fn clear_image(state_root: &Path) -> Result<(), ConfigError> {
    let path = ModelConfig::path(state_root);
    let mut file: ConfigFile = fs::read_to_string(&path)
        .ok()
        .and_then(|text| toml::from_str(&text).ok())
        .unwrap_or_default();
    file.image = None;
    write_config(state_root, &path, &file)
}

fn write_config(state_root: &Path, path: &Path, file: &ConfigFile) -> Result<(), ConfigError> {
    let text = toml::to_string(file).map_err(|source| ConfigError::TomlEncode {
        path: path.to_path_buf(),
        source,
    })?;
    fs::create_dir_all(state_root).map_err(|source| ConfigError::Io {
        path: state_root.to_path_buf(),
        source,
    })?;
    fs::write(path, text).map_err(|source| ConfigError::Io {
        path: path.to_path_buf(),
        source,
    })
}

/// Removes the `[engine]` section, so the daemon answers through the model again.
pub fn clear_engine(state_root: &Path) -> Result<(), ConfigError> {
    let path = ModelConfig::path(state_root);
    let mut file: ConfigFile = fs::read_to_string(&path)
        .ok()
        .and_then(|text| toml::from_str(&text).ok())
        .unwrap_or_default();
    file.engine = None;
    let text = toml::to_string(&file).map_err(|source| ConfigError::TomlEncode {
        path: path.clone(),
        source,
    })?;
    fs::write(&path, text).map_err(|source| ConfigError::Io { path, source })
}

/// Writes the key to its own file, mode 0600.
pub fn save_key(state_root: &Path, key: &str) -> Result<PathBuf, ConfigError> {
    let key = key.trim();
    if key.is_empty() {
        return Err(ConfigError::KeyEmpty(state_root.join("model.key")));
    }
    let path = ModelConfig::load(state_root)
        .map(|config| config.key_file)
        .unwrap_or_else(|_| state_root.join("model.key"));
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|source| ConfigError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    fs::write(&path, format!("{key}\n")).map_err(|source| ConfigError::Io {
        path: path.clone(),
        source,
    })?;
    set_mode(&path, 0o600);
    Ok(path)
}

fn mode_of(path: &Path) -> Option<u32> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path)
            .ok()
            .map(|meta| meta.permissions().mode() & 0o777)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode));
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: u32) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_image_section_is_optional() {
        let dir = tempfile::TempDir::new().unwrap();
        let root = dir.path();
        assert!(
            ImageConfig::load(root).unwrap().is_none(),
            "no file, no avatars"
        );

        save_config(root, "http://127.0.0.1:8080/v1", "a-model", None).unwrap();
        assert!(
            ImageConfig::load(root).unwrap().is_none(),
            "no [image], no avatars"
        );

        save_image(root, "", "an-image-model", None).unwrap();
        assert!(
            ImageConfig::load(root).unwrap().is_none(),
            "an empty base_url means no avatars"
        );
        save_image(root, "http://127.0.0.1:8081/v1/", "  ", None).unwrap();
        assert!(
            ImageConfig::load(root).unwrap().is_none(),
            "an empty model means no avatars"
        );
    }

    #[test]
    fn the_image_key_is_its_own_and_never_the_engine_key() {
        let dir = tempfile::TempDir::new().unwrap();
        let root = dir.path();
        save_config(
            root,
            "http://127.0.0.1:8080/v1",
            "a-model",
            Some("model.key"),
        )
        .unwrap();
        save_engine(root, "synthetic/a-model", None, Some("engine.key"), None).unwrap();
        save_image(root, "http://127.0.0.1:8081/v1/", "an-image-model", None).unwrap();
        let image = ImageConfig::load(root).unwrap().unwrap();
        assert_eq!(
            image.key_file,
            root.join("image.key"),
            "the image key has a file of its own, whatever the engine names"
        );
        assert_eq!(
            image.images_url(),
            "http://127.0.0.1:8081/v1/images/generations"
        );
        let refused = image.read_key().unwrap_err().to_string();
        assert!(refused.contains("image.key"), "{refused}");

        save_image(
            root,
            "http://127.0.0.1:8081/v1",
            "an-image-model",
            Some("pictures.key"),
        )
        .unwrap();
        let image = ImageConfig::load(root).unwrap().unwrap();
        assert_eq!(image.key_file, root.join("pictures.key"));
    }

    #[test]
    fn engine_kind_defaults_to_omp_and_selects_a_cli_without_a_model() {
        let dir = tempfile::TempDir::new().unwrap();
        let root = dir.path();
        save_engine(root, "synthetic/a-model", None, None, None).unwrap();
        let omp = EngineConfig::load(root).unwrap().unwrap();
        assert_eq!(omp.kind, EngineKind::Omp);

        // An older [engine] without kind is still omp.
        let path = root.join("config.toml");
        let text = fs::read_to_string(&path)
            .unwrap()
            .replace("kind = \"omp\"\n", "");
        fs::write(&path, text).unwrap();
        let legacy = EngineConfig::load(root).unwrap().unwrap();
        assert_eq!(legacy.kind, EngineKind::Omp);
        assert_eq!(legacy.model, "synthetic/a-model");

        // A CLI kind does not need omp's provider/model fields.
        set_engine_kind(root, EngineKind::ClaudeCode, None).unwrap();
        let claude = EngineConfig::load(root).unwrap().unwrap();
        assert_eq!(claude.kind, EngineKind::ClaudeCode);
        assert_eq!(claude.model, "");
        assert_eq!(claude.agent_dir, root.join("engine/claude"));
        assert_eq!(claude.key_file, root.join("model.key"));

        // Switching kinds clears the previous engine's omp-only model.
        set_engine_kind(root, EngineKind::Codex, None).unwrap();
        let codex = EngineConfig::load(root).unwrap().unwrap();
        assert_eq!(codex.kind, EngineKind::Codex);
        assert_eq!(codex.model, "");
        assert_eq!(codex.agent_dir, root.join("engine/codex"));

        // An unknown kind is a config error, not a fallback.
        fs::write(&path, "[model]\nbase_url=\"http://127.0.0.1:1/v1\"\nmodel=\"m\"\n[engine]\nkind=\"opencode\"\n").unwrap();
        assert!(matches!(
            EngineConfig::load(root),
            Err(ConfigError::UnknownEngineKind { .. })
        ));

        // omp still requires its model selector.
        assert!(matches!(
            set_engine_kind(root, EngineKind::Omp, None),
            Err(ConfigError::MissingField("engine.model", _))
        ));
        set_engine_kind(root, EngineKind::Omp, Some("synthetic/a-model")).unwrap();
        let back = EngineConfig::load(root).unwrap().unwrap();
        assert_eq!(back.kind, EngineKind::Omp);
        assert_eq!(back.agent_dir, root.join("engine/omp"));
    }

    #[test]
    fn engine_settings_save_sets_clears_and_switches_without_clobbering() {
        let dir = tempfile::TempDir::new().unwrap();
        let root = dir.path();
        save_config(root, "http://127.0.0.1:9/v1", "mock-model", None).unwrap();
        save_engine(root, "synthetic/a-model", None, Some("engine.key"), None).unwrap();
        save_image(root, "http://127.0.0.1:8/v1", "an-image-model", None).unwrap();

        // A settings save touches only the fields it names.
        save_engine_settings(
            root,
            EngineSettings {
                kind: EngineKind::Omp,
                model: None,
                overlay: Some(Some("engine/extra.yml".to_string())),
                agent_dir: Some(Some("engine/custom".to_string())),
            },
        )
        .unwrap();
        let omp = EngineConfig::load(root).unwrap().unwrap();
        assert_eq!(omp.kind, EngineKind::Omp);
        assert_eq!(omp.model, "synthetic/a-model");
        assert_eq!(omp.overlay, Some(root.join("engine/extra.yml")));
        assert_eq!(omp.agent_dir, root.join("engine/custom"));
        assert_eq!(omp.key_file, root.join("engine.key"));
        assert!(
            ImageConfig::load(root).unwrap().is_some(),
            "the image section survived the settings save"
        );

        // A null clears; what was not named keeps its value.
        save_engine_settings(
            root,
            EngineSettings {
                kind: EngineKind::Omp,
                model: Some(Some("synthetic/next".to_string())),
                overlay: Some(None),
                agent_dir: None,
            },
        )
        .unwrap();
        let omp = EngineConfig::load(root).unwrap().unwrap();
        assert_eq!(omp.model, "synthetic/next");
        assert_eq!(omp.overlay, None);
        assert_eq!(omp.agent_dir, root.join("engine/custom"));

        // Posting another kind switches to it, clearing omp-only fields.
        save_engine_settings(
            root,
            EngineSettings {
                kind: EngineKind::Codex,
                model: None,
                overlay: Some(Some("engine/codex-extra.yml".to_string())),
                agent_dir: None,
            },
        )
        .unwrap();
        let codex = EngineConfig::load(root).unwrap().unwrap();
        assert_eq!(codex.kind, EngineKind::Codex);
        assert_eq!(codex.model, "");
        assert_eq!(codex.overlay, Some(root.join("engine/codex-extra.yml")));
        assert_eq!(codex.agent_dir, root.join("engine/codex"));

        // omp still requires its model selector, whichever way it is dropped.
        for model in [None, Some(None), Some(Some("  ".to_string()))] {
            assert!(matches!(
                save_engine_settings(
                    root,
                    EngineSettings {
                        kind: EngineKind::Omp,
                        model,
                        overlay: None,
                        agent_dir: None,
                    },
                ),
                Err(ConfigError::MissingField("engine.model", _))
            ));
        }
    }

    #[test]
    fn writing_the_model_section_never_clobbers_the_image_section() {
        let dir = tempfile::TempDir::new().unwrap();
        let root = dir.path();
        save_image(root, "http://127.0.0.1:8081/v1", "an-image-model", None).unwrap();
        save_config(root, "http://127.0.0.1:8080/v1", "a-model", None).unwrap();
        save_engine(root, "synthetic/a-model", None, None, None).unwrap();

        let image = ImageConfig::load(root)
            .unwrap()
            .expect("[image] survived both writes");
        assert_eq!(image.model, "an-image-model");
        clear_image(root).unwrap();
        assert!(ImageConfig::load(root).unwrap().is_none());
        // The other sections are untouched by clearing the image endpoint.
        assert_eq!(ModelConfig::load(root).unwrap().model, "a-model");
        assert_eq!(
            EngineConfig::load(root).unwrap().unwrap().model,
            "synthetic/a-model"
        );
    }
    #[test]
    fn writing_other_sections_never_drops_the_route_section() {
        let dir = tempfile::TempDir::new().unwrap();
        let root = dir.path();
        fs::write(
            root.join("config.toml"),
            r#"[model]
base_url = "http://127.0.0.1:9/v1"
model = "mock-model"

[route]
enabled = true
mode = "subscription"
backend = "rules"
reserve_pct = 15.0
spend_down_hours = 12.0

[[route.models]]
model = "synthetic/strong"
strength = 10.0
burn = 2.0

[route.subscription]
provider = "synthetic"
quota_base_url = "http://127.0.0.1:8080"
refresh_secs = 0
"#,
        )
        .unwrap();
        let route = RouteConfig::load(root).unwrap();
        assert!(route.enabled);
        assert_eq!(route.models.len(), 1);
        assert_eq!(route.models[0].model, "synthetic/strong");
        assert_eq!(route.reserve_pct, 15.0);
        assert_eq!(route.subscription.refresh_secs, 0);

        save_engine(root, "synthetic/next", None, None, None).unwrap();
        save_config(root, "http://127.0.0.1:9/v1", "next-model", None).unwrap();
        save_image(root, "http://127.0.0.1:9/v1", "image-model", None).unwrap();
        let route = RouteConfig::load(root).unwrap();
        assert!(route.enabled, "[route] survived other section writes");
        assert_eq!(route.models.len(), 1);
        assert_eq!(route.models[0].burn, 2.0);
        assert_eq!(route.subscription.quota_base_url, "http://127.0.0.1:8080");
        assert_eq!(route.default_model.as_deref(), Some("synthetic/next"));
    }


    #[test]
    fn dispatch_timeout_is_bounded_and_survives_other_config_writes() {
        let dir = tempfile::TempDir::new().unwrap();
        let root = dir.path();
        assert_eq!(
            DispatchConfig::load(root).unwrap(),
            DispatchConfig::default()
        );
        fs::write(
            root.join("config.toml"),
            "[model]\nbase_url = \"http://127.0.0.1:9/v1\"\nmodel = \"mock-model\"\n\n[dispatch]\ntimeout_ms = 45000\n",
        )
        .unwrap();
        let dispatch = DispatchConfig::load(root).unwrap();
        assert_eq!(dispatch.timeout_ms, 45_000);
        assert_eq!(dispatch.budget(), Duration::from_secs(45));
        assert_eq!(dispatch.hard_deadline(), Duration::from_secs(75));

        save_engine(root, "synthetic/next", None, None, None).unwrap();
        save_config(root, "http://127.0.0.1:9/v1", "next-model", None).unwrap();
        let kept = DispatchConfig::load(root).unwrap();
        assert_eq!(kept.timeout_ms, 45_000, "[dispatch] survived other writes");

        for bad in [
            "[dispatch]\ntimeout_ms = 0\n",
            "[dispatch]\ntimeout_ms = 999\n",
            "[dispatch]\ntimeout_ms = 86400001\n",
            "[dispatch]\ntimeout_ms = \"30m\"\n",
            "[dispatch]\ntimeout_ms = -5\n",
            "dispatch = \"fast\"\n",
        ] {
            fs::write(root.join("config.toml"), bad).unwrap();
            assert!(
                matches!(DispatchConfig::load(root), Err(ConfigError::Dispatch { .. })),
                "accepted {bad}"
            );
        }
        fs::write(
            root.join("config.toml"),
            "[dispatch]\ntimeout_ms = 1000\n",
        )
        .unwrap();
        assert_eq!(DispatchConfig::load(root).unwrap().timeout_ms, 1_000);
        fs::write(
            root.join("config.toml"),
            "[dispatch]\ntimeout_ms = 86400000\n",
        )
        .unwrap();
        assert_eq!(DispatchConfig::load(root).unwrap().timeout_ms, 86_400_000);
    }

    #[test]
    fn route_models_carry_an_optional_engine_kind_and_settings_keep_it() {
        let dir = tempfile::TempDir::new().unwrap();
        let root = dir.path();
        fs::write(
            root.join("config.toml"),
            r#"[engine]
kind = "omp"
model = "synthetic/default"

[route]
enabled = true
mode = "subscription"

[[route.models]]
model = "synthetic/omp"
strength = 5.0
burn = 1.0

[[route.models]]
engine_kind = "claude-code"
model = "claude/model"
strength = 9.0
burn = 0.5

[[route.models]]
engine_kind = "pi"
model = "ignored/bad-kind"
strength = 9.0
burn = 0.5
"#,
        )
        .unwrap();
        let route = RouteConfig::load(root).unwrap();
        assert_eq!(route.models.len(), 2);
        assert_eq!(route.models[0].engine_kind, None);
        assert_eq!(route.models[1].engine_kind, Some(EngineKind::ClaudeCode));
        let policy = route.policy();
        assert_eq!(policy.models[1].engine_kind, Some(EngineKind::ClaudeCode));

        save_route_settings(
            root,
            RouteSettings {
                enabled: None,
                mode: None,
                backend: None,
                reserve_pct: None,
                spend_down_hours: None,
                allow_overage: None,
                models: Some(Some(vec![RouteModelConfig {
                    engine_kind: Some(EngineKind::Codex),
                    model: "codex/model".to_string(),
                    strength: 3.0,
                    burn: 0.25,
                    subscription_eligible: true,
                    context_tokens: None,
                    ability: None,
                }])),
                ability_floor: None,
                price_overrides: None,
                jev: None,
            },
        )
        .unwrap();
        let saved = RouteConfig::load(root).unwrap();
        assert_eq!(saved.models.len(), 1);
        assert_eq!(saved.models[0].engine_kind, Some(EngineKind::Codex));
        assert_eq!(saved.models[0].model, "codex/model");
    }

    #[test]
    fn digest_config_defaults_pins_clamps_and_survives_other_writes() {
        let dir = tempfile::TempDir::new().unwrap();
        let root = dir.path();
        assert_eq!(DigestConfig::load(root).unwrap(), DigestConfig::default());
        assert_eq!(DigestConfig::load(root).unwrap().timeout_ms, 20_000);
        assert_eq!(
            DigestConfig::load(root).unwrap().budget(),
            Duration::from_secs(20)
        );

        fs::write(
            root.join("config.toml"),
            "[model]\nbase_url = \"http://127.0.0.1:9/v1\"\nmodel = \"mock-model\"\n\n[digest]\nmodel = \"digest-model\"\ntimeout_ms = 45000\n",
        )
        .unwrap();
        let digest = DigestConfig::load(root).unwrap();
        assert_eq!(digest.model.as_deref(), Some("digest-model"));
        assert_eq!(digest.timeout_ms, 45_000);

        save_engine(root, "synthetic/next", None, None, None).unwrap();
        save_config(root, "http://127.0.0.1:9/v1", "next-model", None).unwrap();
        save_image(root, "http://127.0.0.1:9/v1", "image", None).unwrap();
        let kept = DigestConfig::load(root).unwrap();
        assert_eq!(kept.model.as_deref(), Some("digest-model"));
        assert_eq!(kept.timeout_ms, 45_000, "[digest] survived other writes");
        assert_eq!(ModelConfig::load(root).unwrap().model, "next-model");

        for (raw, clamped) in [(0, 5_000), (1, 5_000), (4_999, 5_000), (60_001, 60_000), (999_999, 60_000)] {
            fs::write(
                root.join("config.toml"),
                format!("[digest]\ntimeout_ms = {raw}\n"),
            )
            .unwrap();
            let loaded = DigestConfig::load(root).unwrap();
            assert_eq!(loaded.timeout_ms, clamped, "timeout_ms = {raw}");
            assert_eq!(loaded.model, None, "an empty pin falls back to [model]");
        }
        fs::write(
            root.join("config.toml"),
            "[digest]\nmodel = \"  \"\ntimeout_ms = 5000\n",
        )
        .unwrap();
        assert_eq!(DigestConfig::load(root).unwrap().model, None);
        for bad in [
            "[digest]\ntimeout_ms = \"20s\"\n",
            "[digest]\ntimeout_ms = -1\n",
            "[digest]\nmodel = 3\n",
            "digest = \"fast\"\n",
        ] {
            fs::write(root.join("config.toml"), bad).unwrap();
            assert!(
                matches!(DigestConfig::load(root), Err(ConfigError::Digest { .. })),
                "accepted {bad}"
            );
        }
    }
    #[test]
    fn root_answer_gate_is_default_off_validates_and_survives_other_writes() {
        let dir = tempfile::TempDir::new().unwrap();
        let root = dir.path();
        assert_eq!(RootAnswerConfig::load(root).unwrap(), RootAnswerConfig::default());
        assert!(!RootAnswerConfig::load(root).unwrap().enabled);

        fs::write(
            root.join("config.toml"),
            "[model]\nbase_url = \"http://127.0.0.1:9/v1\"\nmodel = \"mock-model\"\n",
        )
        .unwrap();
        assert!(!RootAnswerConfig::load(root).unwrap().enabled);

        fs::write(root.join("config.toml"), "[root_answer]\n").unwrap();
        assert!(!RootAnswerConfig::load(root).unwrap().enabled);

        fs::write(root.join("config.toml"), "[root_answer]\nenabled = true\n").unwrap();
        assert!(RootAnswerConfig::load(root).unwrap().enabled);

        save_engine(root, "synthetic/next", None, None, None).unwrap();
        save_config(root, "http://127.0.0.1:9/v1", "next-model", None).unwrap();
        save_image(root, "http://127.0.0.1:9/v1", "image", None).unwrap();
        assert!(
            RootAnswerConfig::load(root).unwrap().enabled,
            "[root_answer] survived other config writes"
        );
        assert_eq!(ModelConfig::load(root).unwrap().model, "next-model");

        fs::write(root.join("config.toml"), "[root_answer]\nenabled = false\n").unwrap();
        assert!(!RootAnswerConfig::load(root).unwrap().enabled);

        for bad in [
            "[root_answer]\nenabled = \"yes\"\n",
            "root_answer = true\n",
            "[root_answer]\nenabled = 1\n",
        ] {
            fs::write(root.join("config.toml"), bad).unwrap();
            assert!(
                matches!(RootAnswerConfig::load(root), Err(ConfigError::RootAnswer { .. })),
                "accepted {bad}"
            );
        }
    }

}
