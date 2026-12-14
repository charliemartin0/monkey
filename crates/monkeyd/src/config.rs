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
//! ```
//!
//! The key lives in a file of its own — `model.key` by default — readable only by
//! its owner. It is never in this file, never in argv, never in a log and never
//! in the window.

use std::fs;
use std::path::{Path, PathBuf};

use monkey_app::ModelError;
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
    #[error("the model key is missing: put it in {0} with `monkeyd config key`")]
    KeyMissing(PathBuf),
    #[error("the model key at {0} is readable by other users ({1:04o}); chmod 600 it")]
    KeyInsecure(PathBuf, u32),
    #[error("the model key at {0} is empty")]
    KeyEmpty(PathBuf),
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
        let text = match fs::read_to_string(&self.key_file) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(ConfigError::KeyMissing(self.key_file.clone()));
            }
            Err(source) => {
                return Err(ConfigError::Io {
                    path: self.key_file.clone(),
                    source,
                });
            }
        };
        if let Some(mode) = mode_of(&self.key_file)
            && mode & 0o077 != 0
        {
            return Err(ConfigError::KeyInsecure(self.key_file.clone(), mode));
        }
        let key = text.trim().to_string();
        if key.is_empty() {
            return Err(ConfigError::KeyEmpty(self.key_file.clone()));
        }
        Ok(key)
    }

    /// `POST <base_url>/chat/completions`.
    pub fn chat_url(&self) -> String {
        format!("{}/chat/completions", self.base_url)
    }
}

/// Where the engine is, which model it answers with, and where its state lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineConfig {
    /// `provider/model-id`, pinned so no environment default can move it.
    pub model: String,
    /// An extra omp overlay, after the one the adapter writes.
    pub overlay: Option<PathBuf>,
    /// The 0600 file holding the credential.
    pub key_file: PathBuf,
    /// omp's agent directory, inside monkey's state root.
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
        if engine.model.trim().is_empty() {
            return Err(ConfigError::MissingField("engine.model", path));
        }
        let key_file = match engine.key_file.as_deref() {
            Some(relative) if !relative.trim().is_empty() => {
                resolve(state_root, relative)
            }
            _ => match file.model.key_file.as_deref() {
                Some(relative) if !relative.trim().is_empty() => resolve(state_root, relative),
                _ => state_root.join("model.key"),
            },
        };
        let agent_dir = match engine.agent_dir.as_deref() {
            Some(relative) if !relative.trim().is_empty() => resolve(state_root, relative),
            _ => state_root.join("engine").join("omp"),
        };
        let overlay = engine
            .overlay
            .as_deref()
            .filter(|relative| !relative.trim().is_empty())
            .map(|relative| resolve(state_root, relative));
        Ok(Some(EngineConfig {
            model: engine.model.trim().to_string(),
            overlay,
            key_file,
            agent_dir,
        }))
    }
}

fn resolve(state_root: &Path, relative: &str) -> PathBuf {
    let relative = PathBuf::from(relative);
    if relative.is_absolute() {
        relative
    } else {
        state_root.join(relative)
    }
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
    engine: Option<EngineSection>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct EngineSection {
    #[serde(default)]
    model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    overlay: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key_file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    agent_dir: Option<String>,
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
    let engine = fs::read_to_string(&path)
        .ok()
        .and_then(|text| toml::from_str::<ConfigFile>(&text).ok())
        .and_then(|file| file.engine);
    let file = ConfigFile {
        model: ModelSection {
            base_url: base_url.trim().to_string(),
            model: model.trim().to_string(),
            key_file: key_file.map(str::to_string),
        },
        engine,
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
        model: model.trim().to_string(),
        overlay: overlay.map(str::to_string),
        key_file: key_file.map(str::to_string),
        agent_dir: agent_dir.map(str::to_string),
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
        fs::metadata(path).ok().map(|meta| meta.permissions().mode() & 0o777)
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
