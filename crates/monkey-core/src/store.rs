//! The on-disk layout.
//!
//! ```text
//! <state>/
//!   projects/<id>/
//!     project.toml        id, name, roots, created, thread, model
//!     captain.md          the captain's own rules
//!     notes.md            the captain's notes
//!     crew.md             rules every crew thread will read
//!     threads/<id>/transcript.jsonl
//!     plans/<id>/plan.toml, v1.md, v2.md, ..., annotations.jsonl
//!     routines/<name>.toml
//! ```
//!
//! `AGENTS.md` is never written here: it travels with the code, in a project root.

use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use chrono::{DateTime, Utc};

use crate::id::{is_valid_id, new_id};
use crate::model::{Annotation, AnnotationKind, Entry, Plan, PlanVersion, Project, Role};

/// Everything a turn is built from, read fresh on every turn.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rules {
    /// `captain.md` in kit state.
    pub captain: String,
    /// `notes.md` in kit state.
    pub notes: String,
    /// `crew.md` in kit state.
    pub crew: String,
    /// `AGENTS.md` from each project root, with the root it came from.
    pub agents: Vec<(String, String)>,
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("io error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("cannot read toml at {path}: {source}")]
    Toml {
        path: PathBuf,
        #[source]
        source: toml::de::Error,
    },
    #[error("cannot write toml for {path}: {source}")]
    TomlEncode {
        path: PathBuf,
        #[source]
        source: toml::ser::Error,
    },
    #[error("cannot read json at {path}: {source}")]
    Json {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("{kind} {id} not found")]
    NotFound { kind: &'static str, id: String },
    #[error("project {id} already covers {root}")]
    AlreadyExists { id: String, root: String },
    #[error("{0}")]
    Invalid(String),
}

impl StoreError {
    fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        StoreError::Io {
            path: path.into(),
            source,
        }
    }
}

type Result<T> = std::result::Result<T, StoreError>;

/// The state root. Cheap to open; holds no cached state, so a reopened `Store`
/// sees exactly what is on disk.
pub struct Store {
    root: PathBuf,
    write_lock: Mutex<()>,
}

impl Store {
    /// Opens (creating if needed) a state root.
    pub fn open(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        fs::create_dir_all(root.join("projects"))
            .map_err(|e| StoreError::io(root.join("projects"), e))?;
        set_mode(&root, 0o700);
        Ok(Store {
            root,
            write_lock: Mutex::new(()),
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The daemon's unix socket, inside the state root.
    pub fn socket_path(&self) -> PathBuf {
        self.root.join("monkey.sock")
    }

    pub fn project_dir(&self, id: &str) -> PathBuf {
        self.root.join("projects").join(id)
    }

    /// Creates a project from a folder, and its captain with it.
    pub fn create_project(&self, folder: &Path) -> Result<Project> {
        let folder = fs::canonicalize(folder).map_err(|e| StoreError::io(folder, e))?;
        if !folder.is_dir() {
            return Err(StoreError::Invalid(format!(
                "{} is not a folder",
                folder.display()
            )));
        }
        let root = folder.to_string_lossy().to_string();
        if let Some(existing) = self.list_projects()?.into_iter().find(|p| p.roots.contains(&root)) {
            return Err(StoreError::AlreadyExists {
                id: existing.id,
                root,
            });
        }
        let name = folder
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "project".to_string());

        let project = Project {
            id: new_id(),
            name,
            roots: vec![root],
            created: Utc::now(),
            thread: new_id(),
            model: None,
        };

        let dir = self.project_dir(&project.id);
        let _guard = self.write_lock.lock().expect("store lock poisoned");
        fs::create_dir_all(&dir).map_err(|e| StoreError::io(&dir, e))?;
        let thread_dir = dir.join("threads").join(&project.thread);
        fs::create_dir_all(&thread_dir).map_err(|e| StoreError::io(&thread_dir, e))?;
        write_new(&thread_dir.join("transcript.jsonl"))?;
        fs::create_dir_all(dir.join("plans")).map_err(|e| StoreError::io(dir.join("plans"), e))?;
        fs::create_dir_all(dir.join("routines"))
            .map_err(|e| StoreError::io(dir.join("routines"), e))?;

        write_toml(&dir.join("project.toml"), &project)?;
        write_text(&dir.join("captain.md"), &captain_template(&project))?;
        write_text(&dir.join("crew.md"), CREW_TEMPLATE)?;
        write_text(&dir.join("notes.md"), NOTES_TEMPLATE)?;
        Ok(project)
    }

    pub fn list_projects(&self) -> Result<Vec<Project>> {
        let dir = self.root.join("projects");
        let mut out = Vec::new();
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
            Err(e) => return Err(StoreError::io(&dir, e)),
        };
        for entry in entries {
            let entry = entry.map_err(|e| StoreError::io(&dir, e))?;
            if !entry.path().is_dir() {
                continue;
            }
            let manifest = entry.path().join("project.toml");
            if manifest.exists() {
                out.push(read_toml(&manifest)?);
            }
        }
        out.sort_by(|a: &Project, b: &Project| a.created.cmp(&b.created));
        Ok(out)
    }

    pub fn project(&self, id: &str) -> Result<Project> {
        let manifest = self.project_dir(id).join("project.toml");
        if !manifest.exists() {
            return Err(StoreError::NotFound {
                kind: "project",
                id: id.to_string(),
            });
        }
        read_toml(&manifest)
    }

    fn thread_file(&self, project: &str, thread: &str) -> Result<PathBuf> {
        let project = self.project(project)?;
        if project.thread != thread {
            return Err(StoreError::NotFound {
                kind: "thread",
                id: thread.to_string(),
            });
        }
        Ok(self
            .project_dir(&project.id)
            .join("threads")
            .join(thread)
            .join("transcript.jsonl"))
    }

    pub fn transcript(&self, project: &str, thread: &str) -> Result<Vec<Entry>> {
        let path = self.thread_file(project, thread)?;
        let file = match File::open(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(StoreError::io(&path, e)),
        };
        let mut out = Vec::new();
        for line in BufReader::new(file).lines() {
            let line = line.map_err(|e| StoreError::io(&path, e))?;
            if line.trim().is_empty() {
                continue;
            }
            out.push(serde_json::from_str(&line).map_err(|source| StoreError::Json {
                path: path.clone(),
                source,
            })?);
        }
        Ok(out)
    }

    /// Appends an entry and returns it, stamped now.
    pub fn append(&self, project: &str, thread: &str, role: Role, text: impl Into<String>) -> Result<Entry> {
        let entry = Entry::new(role, text);
        self.append_entries(project, thread, std::slice::from_ref(&entry))?;
        Ok(entry)
    }

    /// Appends several entries in one write, so a turn lands whole or not at all.
    pub fn append_entries(&self, project: &str, thread: &str, entries: &[Entry]) -> Result<()> {
        let path = self.thread_file(project, thread)?;
        let _guard = self.write_lock.lock().expect("store lock poisoned");
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|e| StoreError::io(&path, e))?;
        let mut buf = String::new();
        for entry in entries {
            buf.push_str(&serde_json::to_string(entry).map_err(|source| StoreError::Json {
                path: path.clone(),
                source,
            })?);
            buf.push('\n');
        }
        file.write_all(buf.as_bytes())
            .map_err(|e| StoreError::io(&path, e))
    }

    /// Reads the rules a turn is built from, fresh from disk.
    pub fn rules(&self, project: &Project) -> Result<Rules> {
        let dir = self.project_dir(&project.id);
        let mut agents = Vec::new();
        for root in &project.roots {
            let path = Path::new(root).join("AGENTS.md");
            if let Some(text) = read_text(&path)? {
                agents.push((path.to_string_lossy().to_string(), text));
            }
        }
        Ok(Rules {
            captain: read_text(&dir.join("captain.md"))?.unwrap_or_default(),
            notes: read_text(&dir.join("notes.md"))?.unwrap_or_default(),
            crew: read_text(&dir.join("crew.md"))?.unwrap_or_default(),
            agents,
        })
    }

    fn plans_dir(&self, project: &str) -> Result<PathBuf> {
        let project = self.project(project)?;
        Ok(self.project_dir(&project.id).join("plans"))
    }

    /// Stores a plan document, returning its record at version 1.
    pub fn create_plan(&self, project: &str, title: &str, markdown: &str) -> Result<Plan> {
        if title.trim().is_empty() {
            return Err(StoreError::Invalid("a plan needs a title".into()));
        }
        let plans = self.plans_dir(project)?;
        let plan = Plan {
            id: new_id(),
            title: title.trim().to_string(),
            created: Utc::now(),
        };
        let dir = plans.join(&plan.id);
        fs::create_dir_all(&dir).map_err(|e| StoreError::io(&dir, e))?;
        write_toml(&dir.join("plan.toml"), &plan)?;
        write_text(&dir.join("v1.md"), markdown)?;
        write_new(&dir.join("annotations.jsonl"))?;
        Ok(plan)
    }

    pub fn list_plans(&self, project: &str) -> Result<Vec<Plan>> {
        let dir = self.plans_dir(project)?;
        let mut out = Vec::new();
        for entry in fs::read_dir(&dir).map_err(|e| StoreError::io(&dir, e))? {
            let entry = entry.map_err(|e| StoreError::io(&dir, e))?;
            let manifest = entry.path().join("plan.toml");
            if manifest.exists() {
                out.push(read_toml(&manifest)?);
            }
        }
        out.sort_by(|a: &Plan, b: &Plan| a.created.cmp(&b.created));
        Ok(out)
    }

    fn plan_dir(&self, project: &str, plan: &str) -> Result<PathBuf> {
        if !is_valid_id(plan) {
            return Err(StoreError::Invalid(format!("{plan:?} is not a plan id")));
        }
        let dir = self.plans_dir(project)?.join(plan);
        if !dir.join("plan.toml").exists() {
            return Err(StoreError::NotFound {
                kind: "plan",
                id: plan.to_string(),
            });
        }
        Ok(dir)
    }

    pub fn plan_versions(&self, project: &str, plan: &str) -> Result<Vec<u32>> {
        let dir = self.plan_dir(project, plan)?;
        let mut versions: Vec<u32> = fs::read_dir(&dir)
            .map_err(|e| StoreError::io(&dir, e))?
            .filter_map(|entry| {
                let path = entry.ok()?.path();
                let name = path.file_name()?.to_str()?.to_string();
                let number = name.strip_prefix('v')?.strip_suffix(".md")?.parse().ok()?;
                Some(number)
            })
            .collect();
        versions.sort_unstable();
        Ok(versions)
    }

    /// Saves the next revision of a plan.
    pub fn add_version(&self, project: &str, plan: &str, markdown: &str) -> Result<PlanVersion> {
        let dir = self.plan_dir(project, plan)?;
        let next = self
            .plan_versions(project, plan)?
            .last()
            .copied()
            .unwrap_or(0)
            + 1;
        let path = dir.join(format!("v{next}.md"));
        write_text(&path, markdown)?;
        let saved = modified(&path)?;
        Ok(PlanVersion {
            plan: plan.to_string(),
            version: next,
            markdown: markdown.to_string(),
            saved,
        })
    }

    pub fn plan_version(&self, project: &str, plan: &str, version: u32) -> Result<PlanVersion> {
        let dir = self.plan_dir(project, plan)?;
        let path = dir.join(format!("v{version}.md"));
        let markdown = read_text(&path)?.ok_or_else(|| StoreError::NotFound {
            kind: "plan version",
            id: format!("{plan} v{version}"),
        })?;
        Ok(PlanVersion {
            plan: plan.to_string(),
            version,
            markdown,
            saved: modified(&path)?,
        })
    }

    pub fn latest_version(&self, project: &str, plan: &str) -> Result<PlanVersion> {
        let latest = self
            .plan_versions(project, plan)?
            .last()
            .copied()
            .ok_or_else(|| StoreError::NotFound {
                kind: "plan version",
                id: plan.to_string(),
            })?;
        self.plan_version(project, plan, latest)
    }

    /// Records what a person marked up on one plan version.
    pub fn annotate(
        &self,
        project: &str,
        plan: &str,
        version: u32,
        anchor: &str,
        kind: AnnotationKind,
        body: &str,
        replacement: Option<&str>,
    ) -> Result<Annotation> {
        self.plan_version(project, plan, version)?;
        let annotation = Annotation {
            id: new_id(),
            plan: plan.to_string(),
            version,
            anchor: anchor.to_string(),
            kind,
            body: body.to_string(),
            replacement: replacement.map(|r| r.to_string()),
            created: Utc::now(),
        };
        annotation.validate().map_err(StoreError::Invalid)?;
        let path = self.plan_dir(project, plan)?.join("annotations.jsonl");
        let _guard = self.write_lock.lock().expect("store lock poisoned");
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|e| StoreError::io(&path, e))?;
        let line = serde_json::to_string(&annotation).map_err(|source| StoreError::Json {
            path: path.clone(),
            source,
        })?;
        file.write_all(format!("{line}\n").as_bytes())
            .map_err(|e| StoreError::io(&path, e))?;
        Ok(annotation)
    }

    pub fn annotations(&self, project: &str, plan: &str) -> Result<Vec<Annotation>> {
        let path = self.plan_dir(project, plan)?.join("annotations.jsonl");
        let file = match File::open(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(StoreError::io(&path, e)),
        };
        let mut out = Vec::new();
        for line in BufReader::new(file).lines() {
            let line = line.map_err(|e| StoreError::io(&path, e))?;
            if line.trim().is_empty() {
                continue;
            }
            out.push(serde_json::from_str(&line).map_err(|source| StoreError::Json {
                path: path.clone(),
                source,
            })?);
        }
        Ok(out)
    }
}

const CREW_TEMPLATE: &str = "\
# Crew

Rules every crew thread on this project reads.

- Work inside the project's roots.
- Ask before pushing, sending, or deleting anything outside them.
";

const NOTES_TEMPLATE: &str = "\
# Notes

The captain's own notes. Edit them freely; the next turn reads what is here.
";

fn captain_template(project: &Project) -> String {
    format!(
        "# Captain for {name}\n\n\
         You are the captain for this Monkey project. There is one captain per project and\n\
         every thread belongs to it. You keep the notes, answer the person, and write plans\n\
         before any work is implemented.\n\n\
         Project roots:\n{roots}\n\n\
         ## Rules\n\n\
         - Say what you did and what you could not do.\n\
         - A plan is not implemented until the person approves it in the window.\n\
         - Nothing here is a cloud service: if the model endpoint is missing, say so.\n",
        name = project.name,
        roots = project
            .roots
            .iter()
            .map(|r| format!("- {r}"))
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

fn read_text(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(StoreError::io(path, e)),
    }
}

fn read_toml<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let text = fs::read_to_string(path).map_err(|e| StoreError::io(path, e))?;
    toml::from_str(&text).map_err(|source| StoreError::Toml {
        path: path.to_path_buf(),
        source,
    })
}

fn write_toml<T: serde::Serialize>(path: &Path, value: &T) -> Result<()> {
    let text = toml::to_string(value).map_err(|source| StoreError::TomlEncode {
        path: path.to_path_buf(),
        source,
    })?;
    write_text(path, &text)
}

fn write_text(path: &Path, text: &str) -> Result<()> {
    fs::write(path, text).map_err(|e| StoreError::io(path, e))
}

fn write_new(path: &Path) -> Result<()> {
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map(|_| ())
        .map_err(|e| StoreError::io(path, e))
}

fn modified(path: &Path) -> Result<DateTime<Utc>> {
    let meta = fs::metadata(path).map_err(|e| StoreError::io(path, e))?;
    let stamp = meta.modified().map_err(|e| StoreError::io(path, e))?;
    Ok(DateTime::<Utc>::from(stamp))
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode));
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: u32) {}
