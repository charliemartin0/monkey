//! Monkey's state: the on-disk layout, the types stored in it, and the prompt a
//! captain turn is built from. No UI, no network.

pub mod id;
pub mod model;
pub mod store;

pub use id::new_id;
pub use model::{
    Annotation, AnnotationKind, Entry, Plan, PlanVersion, Project, Role,
};
pub use store::{Rules, Store, StoreError};

use std::path::{Path, PathBuf};

/// The default state root: `$MONKEY_STATE`, else `$XDG_DATA_HOME/monkey`, else
/// `~/.local/share/monkey`.
///
/// A server install uses `/var/lib/otter/monkey` and passes it with `--state`;
/// nothing here requires root.
pub fn default_state_root() -> PathBuf {
    if let Some(dir) = std::env::var_os("MONKEY_STATE") {
        return PathBuf::from(dir);
    }
    if let Some(dir) = std::env::var_os("XDG_DATA_HOME") {
        return Path::new(&dir).join("monkey");
    }
    if let Some(home) = std::env::var_os("HOME") {
        return Path::new(&home).join(".local/share/monkey");
    }
    PathBuf::from("monkey-state")
}
