//! The filesystem adapter: kit state under one root.
//!
//! ```text
//! <state>/
//!   projects/<id>/
//!     project.toml        id, name, roots, created, thread
//!     captain.md          the captain's own rules
//!     notes.md            the captain's notes
//!     crew.md             rules every crew thread reads
//!     threads/<id>/transcript.jsonl, cost.toml
//!     asks/<id>.toml      one per question the engine asked, with its answer
//!     plans/<id>/plan.toml, v1.md, v2.md, ..., annotations.jsonl
//!     routines/<name>.toml
//!     issues/<id>.toml
//! ```
//!
//! `AGENTS.md` is never written here: it stays in the folder it belongs to.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use monkey_app::{Cost, ProjectRules, ProjectStore, Root, RosterThread, StoreError};
use monkey_domain::{Ask, Entry, Id, Issue, Plan, Project, Routine, Thread};

use crate::dto::{
    self, AnnotationDto, AskDto, CostDto, EntryDto, IssueDto, PlanDto, ProjectDto, RoutineDto,
};

pub struct FsStore {
    root: PathBuf,
    /// Serialises appends, so two writers never interleave a line.
    write_lock: Mutex<()>,
}

impl FsStore {
    pub fn open(root: impl Into<PathBuf>) -> Result<FsStore, StoreError> {
        let root = root.into();
        fs::create_dir_all(root.join("projects")).map_err(|e| failed(&root, e))?;
        set_mode(&root, 0o700);
        Ok(FsStore {
            root,
            write_lock: Mutex::new(()),
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The daemon's socket, inside the state root.
    pub fn socket_path(&self) -> PathBuf {
        self.root.join("monkey.sock")
    }

    fn project_dir(&self, id: &Id) -> PathBuf {
        self.root.join("projects").join(id.as_str())
    }

    fn issue_dir(&self, project: &Id) -> PathBuf {
        self.project_dir(project).join("issues")
    }

    fn plan_dir(&self, project: &Id, plan: &Id) -> PathBuf {
        self.project_dir(project).join("plans").join(plan.as_str())
    }

    fn ensure_kit_files(&self, project: &Project) -> Result<(), StoreError> {
        let dir = self.project_dir(project.id());
        for (name, template) in [
            ("captain.md", captain_template(project)),
            ("crew.md", CREW_TEMPLATE.to_string()),
            ("notes.md", NOTES_TEMPLATE.to_string()),
        ] {
            let path = dir.join(name);
            if !path.exists() {
                write(&path, &template)?;
            }
        }
        Ok(())
    }

    fn load_plan(&self, project: &Id, plan: &Id) -> Result<Plan, StoreError> {
        let dir = self.plan_dir(project, plan);
        let manifest: PlanDto = read_toml(&dir.join("plan.toml"))?;
        let mut versions = Vec::new();
        let entries = fs::read_dir(&dir).map_err(|e| failed(&dir, e))?;
        for entry in entries {
            let path = entry.map_err(|e| failed(&dir, e))?.path();
            let Some(number) = path
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| name.strip_prefix('v'))
                .and_then(|name| name.strip_suffix(".md"))
                .and_then(|number| number.parse::<u32>().ok())
            else {
                continue;
            };
            let markdown = read_text(&path)?.unwrap_or_default();
            versions.push(
                monkey_domain::PlanVersion::restore(number, markdown)
                    .map_err(|error| StoreError::Invalid {
                        what: "plan revision",
                        why: error.to_string(),
                    })?,
            );
        }
        versions.sort_by_key(|version| version.number());
        let annotations = read_annotations(&dir.join("annotations.jsonl"))?;
        let gate = dto::gate_from_str(&manifest.gate).ok_or_else(|| StoreError::Invalid {
            what: "plan.toml",
            why: format!("unknown gate {:?}", manifest.gate),
        })?;
        let id = Id::parse(manifest.id).map_err(|error| StoreError::Invalid {
            what: "plan.toml",
            why: error.to_string(),
        })?;
        Plan::restore(id, manifest.title, versions, annotations, gate).map_err(|error| {
            StoreError::Invalid {
                what: "plan.toml",
                why: error.to_string(),
            }
        })
    }
}

impl ProjectStore for FsStore {
    fn resolve_root(&self, folder: &str) -> Result<Root, StoreError> {
        let canonical = fs::canonicalize(folder).map_err(|error| StoreError::Invalid {
            what: "folder",
            why: format!("{folder}: {error}"),
        })?;
        if !canonical.is_dir() {
            return Err(StoreError::Invalid {
                what: "folder",
                why: format!("{folder} is not a folder"),
            });
        }
        let name = canonical
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "project".to_string());
        Ok(Root {
            path: canonical.to_string_lossy().to_string(),
            name,
        })
    }

    fn projects(&self) -> Result<Vec<Project>, StoreError> {
        let dir = self.root.join("projects");
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(failed(&dir, error)),
        };
        let mut projects = Vec::new();
        for entry in entries {
            let path = entry.map_err(|e| failed(&dir, e))?.path();
            let manifest = path.join("project.toml");
            if !manifest.exists() {
                continue;
            }
            let dto: ProjectDto = read_toml(&manifest)?;
            let captains = self.load_captains(&path, &dto)?;
            projects.push(dto::project_to_domain(dto, captains)?);
        }
        projects.sort_by_key(|project| project.created());
        Ok(projects)
    }

    fn project(&self, id: &Id) -> Result<Project, StoreError> {
        let dir = self.project_dir(id);
        let manifest = dir.join("project.toml");
        if !manifest.exists() {
            return Err(StoreError::NotFound {
                kind: "project",
                id: id.to_string(),
            });
        }
        let dto: ProjectDto = read_toml(&manifest)?;
        let captains = self.load_captains(&dir, &dto)?;
        dto::project_to_domain(dto, captains)
    }

    fn roster(&self, id: &Id) -> Result<Vec<RosterThread>, StoreError> {
        let dir = self.project_dir(id);
        let manifest = dir.join("project.toml");
        if !manifest.exists() {
            return Err(StoreError::NotFound {
                kind: "project",
                id: id.to_string(),
            });
        }
        let dto: ProjectDto = read_toml(&manifest)?;
        let mut roster = Vec::new();
        for captain in dto.captains() {
            let owner = captain_id(&captain.id)?;
            for thread in &captain.threads {
                roster.push(RosterThread {
                    captain: owner.clone(),
                    thread: thread_id(thread.id())?,
                });
            }
        }
        Ok(roster)
    }

    fn save_project(&self, project: &Project) -> Result<(), StoreError> {
        let dir = self.project_dir(project.id());
        for thread in project
            .captains()
            .iter()
            .flat_map(|captain| captain.threads())
        {
            let transcript = dir
                .join("threads")
                .join(thread.id().as_str())
                .join("transcript.jsonl");
            fs::create_dir_all(transcript.parent().expect("a transcript has a folder"))
                .map_err(|e| failed(&dir, e))?;
            OpenOptions::new()
                .create(true)
                .append(true)
                .open(&transcript)
                .map_err(|error| failed(&transcript, error))?;
        }
        fs::create_dir_all(dir.join("plans")).map_err(|e| failed(&dir, e))?;
        fs::create_dir_all(dir.join("routines")).map_err(|e| failed(&dir, e))?;
        self.ensure_kit_files(project)?;
        write_toml(&dir.join("project.toml"), &dto::project_from_domain(project))
    }

    fn append_entry(&self, project: &Id, thread: &Id, entry: &Entry) -> Result<(), StoreError> {
        let path = self
            .project_dir(project)
            .join("threads")
            .join(thread.as_str())
            .join("transcript.jsonl");
        let _guard = self.write_lock.lock().expect("store lock poisoned");
        let line = serde_json::to_string(&EntryDto::from_domain(entry)).map_err(|error| {
            StoreError::Invalid {
                what: "transcript",
                why: error.to_string(),
            }
        })?;
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|error| failed(&path, error))?;
        file.write_all(format!("{line}\n").as_bytes())
            .map_err(|error| failed(&path, error))
    }

    fn save_ask(&self, project: &Id, thread: &Id, ask: &Ask) -> Result<(), StoreError> {
        let dir = self.project_dir(project).join("asks");
        fs::create_dir_all(&dir).map_err(|e| failed(&dir, e))?;
        write_toml(
            &dir.join(format!("{}.toml", ask.id())),
            &AskDto::from_domain(thread, ask),
        )
    }

    fn ask(&self, project: &Id, ask: &Id) -> Result<Ask, StoreError> {
        let path = self.project_dir(project).join("asks").join(format!("{ask}.toml"));
        if !path.exists() {
            return Err(StoreError::NotFound {
                kind: "ask",
                id: ask.to_string(),
            });
        }
        let file: AskDto = read_toml(&path)?;
        file.to_domain()
    }

    fn asks(&self, project: &Id, thread: &Id) -> Result<Vec<Ask>, StoreError> {
        let dir = self.project_dir(project).join("asks");
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(failed(&dir, error)),
        };
        let mut asks = Vec::new();
        for entry in entries {
            let path = entry.map_err(|e| failed(&dir, e))?.path();
            if path.extension().and_then(|extension| extension.to_str()) != Some("toml") {
                continue;
            }
            let file: AskDto = read_toml(&path)?;
            if file.thread == thread.as_str() {
                asks.push(file.to_domain()?);
            }
        }
        asks.sort_by_key(|ask| ask.at());
        Ok(asks)
    }

    fn save_cost(&self, project: &Id, thread: &Id, cost: &Cost) -> Result<(), StoreError> {
        let path = self
            .project_dir(project)
            .join("threads")
            .join(thread.as_str())
            .join("cost.toml");
        write_toml(&path, &CostDto::from_domain(cost))
    }

    fn cost(&self, project: &Id, thread: &Id) -> Result<Option<Cost>, StoreError> {
        let path = self
            .project_dir(project)
            .join("threads")
            .join(thread.as_str())
            .join("cost.toml");
        if !path.exists() {
            return Ok(None);
        }
        let file: CostDto = read_toml(&path)?;
        Ok(Some(file.to_domain()))
    }

    fn rules(&self, project: &Project) -> Result<ProjectRules, StoreError> {
        let dir = self.project_dir(project.id());
        let mut agents = Vec::new();
        for root in project.roots() {
            let path = Path::new(root).join("AGENTS.md");
            if let Some(text) = read_text(&path)? {
                agents.push((path.to_string_lossy().to_string(), text));
            }
        }
        Ok(ProjectRules {
            captain: read_text(&dir.join("captain.md"))?.unwrap_or_default(),
            crew: read_text(&dir.join("crew.md"))?.unwrap_or_default(),
            notes: read_text(&dir.join("notes.md"))?.unwrap_or_default(),
            agents,
        })
    }

    fn plans(&self, project: &Id) -> Result<Vec<Plan>, StoreError> {
        let dir = self.project_dir(project).join("plans");
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(failed(&dir, error)),
        };
        let mut plans = Vec::new();
        for entry in entries {
            let path = entry.map_err(|e| failed(&dir, e))?.path();
            let manifest = path.join("plan.toml");
            if !manifest.exists() {
                continue;
            }
            if let Some(id) = path.file_name().and_then(|name| name.to_str())
                && let Ok(id) = Id::parse(id)
            {
                plans.push(self.load_plan(project, &id)?);
            }
        }
        plans.sort_by_key(|plan| plan.id().clone());
        Ok(plans)
    }

    fn plan(&self, project: &Id, plan: &Id) -> Result<Plan, StoreError> {
        if !self.plan_dir(project, plan).join("plan.toml").exists() {
            return Err(StoreError::NotFound {
                kind: "plan",
                id: plan.to_string(),
            });
        }
        self.load_plan(project, plan)
    }

    fn save_plan(&self, project: &Id, plan: &Plan) -> Result<(), StoreError> {
        let dir = self.plan_dir(project, plan.id());
        fs::create_dir_all(&dir).map_err(|e| failed(&dir, e))?;
        for version in plan.versions() {
            write(
                &dir.join(format!("v{}.md", version.number())),
                version.markdown(),
            )?;
        }
        write_toml(
            &dir.join("plan.toml"),
            &PlanDto {
                id: plan.id().to_string(),
                title: plan.title().to_string(),
                gate: dto::gate_to_str(plan.gate()).to_string(),
            },
        )?;
        let mut journal = String::new();
        for annotation in plan.annotations() {
            let line = serde_json::to_string(&dto::annotation_from_domain(annotation))
                .map_err(|error| StoreError::Invalid {
                    what: "annotation",
                    why: error.to_string(),
                })?;
            journal.push_str(&line);
            journal.push('\n');
        }
        write(&dir.join("annotations.jsonl"), &journal)
    }

    fn routines(&self, project: &Id) -> Result<Vec<Routine>, StoreError> {
        let dir = self.project_dir(project).join("routines");
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(failed(&dir, error)),
        };
        let mut routines = Vec::new();
        for entry in entries {
            let path = entry.map_err(|e| failed(&dir, e))?.path();
            if path.extension().and_then(|e| e.to_str()) != Some("toml") {
                continue;
            }
            let file: RoutineDto = read_toml(&path)?;
            routines.push(
                Routine::restore(
                    file.name,
                    file.prompt,
                    std::time::Duration::from_secs(file.every_secs),
                    file.last_run_ms.map(monkey_domain::Timestamp::from_millis),
                    file.enabled,
                )
                .map_err(|error| StoreError::Invalid {
                    what: "routine",
                    why: error.to_string(),
                })?,
            );
        }
        routines.sort_by(|a, b| a.name().cmp(b.name()));
        Ok(routines)
    }

    fn issues(&self, project: &Id) -> Result<Vec<Issue>, StoreError> {
        let captain = self.first_captain(project)?;
        let dir = self.issue_dir(project);
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(failed(&dir, error)),
        };
        let mut issues = Vec::new();
        for entry in entries {
            let path = entry.map_err(|e| failed(&dir, e))?.path();
            if path.extension().and_then(|extension| extension.to_str()) != Some("toml") {
                continue;
            }
            let file: IssueDto = read_toml(&path)?;
            issues.push(file.to_domain(&captain)?);
        }
        issues.sort_by(|a, b| a.id().cmp(b.id()));
        Ok(issues)
    }

    fn issue(&self, project: &Id, issue: &Id) -> Result<Issue, StoreError> {
        let path = self.issue_dir(project).join(format!("{issue}.toml"));
        if !path.exists() {
            return Err(StoreError::NotFound {
                kind: "issue",
                id: issue.to_string(),
            });
        }
        let file: IssueDto = read_toml(&path)?;
        file.to_domain(&self.first_captain(project)?)
    }

    fn save_issue(&self, project: &Id, issue: &Issue) -> Result<(), StoreError> {
        let dir = self.issue_dir(project);
        fs::create_dir_all(&dir).map_err(|e| failed(&dir, e))?;
        write_toml(
            &dir.join(format!("{}.toml", issue.id())),
            &IssueDto::from_domain(issue),
        )
    }

    fn save_routine(&self, project: &Id, routine: &Routine) -> Result<(), StoreError> {
        let dir = self.project_dir(project).join("routines");
        fs::create_dir_all(&dir).map_err(|e| failed(&dir, e))?;
        let path = dir.join(format!("{}.toml", routine.name()));
        write_toml(
            &path,
            &RoutineDto {
                name: routine.name().to_string(),
                prompt: routine.prompt().to_string(),
                every_secs: routine.every().as_secs(),
                last_run_ms: routine.last_run().map(|at| at.millis()),
                enabled: routine.enabled(),
            },
        )
    }
}

impl FsStore {
    /// The captain a project starts with: the one an issue filed before captains falls to.
    fn first_captain(&self, project: &Id) -> Result<Id, StoreError> {
        let manifest = self.project_dir(project).join("project.toml");
        let dto: ProjectDto = read_toml(&manifest)?;
        let first = dto.captains().into_iter().next().ok_or_else(|| StoreError::NotFound {
            kind: "captain",
            id: project.to_string(),
        })?;
        captain_id(&first.id)
    }

    fn load_captains(
        &self,
        project_dir: &Path,
        dto: &ProjectDto,
    ) -> Result<Vec<monkey_domain::Captain>, StoreError> {
        let mut captains = Vec::new();
        for captain in dto.captains() {
            let id = captain_id(&captain.id)?;
            let mut threads = Vec::new();
            for thread in &captain.threads {
                let id = thread_id(thread.id())?;
                let session = dto::session_from(&thread.session())?;
                threads.push(self.load_thread(project_dir, &id, &session)?);
            }
            captains.push(
                monkey_domain::Captain::restore(id, captain.name, threads)
                    .map_err(|error| StoreError::Invalid {
                        what: "project.toml",
                        why: error.to_string(),
                    })?,
            );
        }
        Ok(captains)
    }

    fn load_thread(
        &self,
        project_dir: &Path,
        id: &Id,
        session: &monkey_domain::SessionId,
    ) -> Result<Thread, StoreError> {
        let path = project_dir
            .join("threads")
            .join(id.as_str())
            .join("transcript.jsonl");
        let mut entries = Vec::new();
        if let Some(text) = read_text(&path)? {
            for line in text.lines() {
                if line.trim().is_empty() {
                    continue;
                }
                let dto: EntryDto =
                    serde_json::from_str(line).map_err(|error| StoreError::Invalid {
                        what: "transcript",
                        why: error.to_string(),
                    })?;
                entries.push(dto.to_domain()?);
            }
        }
        Ok(Thread::restore(id.clone(), session.clone(), entries))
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
        name = project.name(),
        roots = project
            .roots()
            .iter()
            .map(|root| format!("- {root}"))
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

fn read_annotations(path: &Path) -> Result<Vec<monkey_domain::Annotation>, StoreError> {
    let Some(text) = read_text(path)? else {
        return Ok(Vec::new());
    };
    let mut annotations = Vec::new();
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let dto: AnnotationDto = serde_json::from_str(line).map_err(|error| StoreError::Invalid {
            what: "annotations",
            why: error.to_string(),
        })?;
        annotations.push(dto::annotation_to_domain(dto)?);
    }
    Ok(annotations)
}

fn read_text(path: &Path) -> Result<Option<String>, StoreError> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(failed(path, error)),
    }
}

fn read_toml<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, StoreError> {
    let text = fs::read_to_string(path).map_err(|error| failed(path, error))?;
    toml::from_str(&text).map_err(|error| StoreError::Invalid {
        what: "toml",
        why: format!("{}: {error}", path.display()),
    })
}

fn write_toml<T: serde::Serialize>(path: &Path, value: &T) -> Result<(), StoreError> {
    let text = toml::to_string(value).map_err(|error| StoreError::Invalid {
        what: "toml",
        why: error.to_string(),
    })?;
    write(path, &text)
}

fn write(path: &Path, text: &str) -> Result<(), StoreError> {
    write_atomic(path, text)
}

fn captain_id(value: &str) -> Result<Id, StoreError> {
    Id::parse(value).map_err(|error| StoreError::Invalid {
        what: "project.toml",
        why: error.to_string(),
    })
}

fn thread_id(value: &str) -> Result<Id, StoreError> {
    Id::parse(value).map_err(|error| StoreError::Invalid {
        what: "project.toml",
        why: error.to_string(),
    })
}

/// Writes beside the file and renames, so a reader never sees half a transcript.
fn write_atomic(path: &Path, text: &str) -> Result<(), StoreError> {
    let temporary = path.with_extension("tmp");
    let mut file = File::create(&temporary).map_err(|error| failed(&temporary, error))?;
    file.write_all(text.as_bytes())
        .map_err(|error| failed(&temporary, error))?;
    file.sync_all().map_err(|error| failed(&temporary, error))?;
    fs::rename(&temporary, path).map_err(|error| failed(path, error))
}

fn failed(path: &Path, error: std::io::Error) -> StoreError {
    StoreError::Failed(format!("{}: {error}", path.display()))
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode));
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: u32) {}
