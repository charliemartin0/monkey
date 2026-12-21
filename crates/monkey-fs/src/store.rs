//! The filesystem adapter: bots and projects under one state root.
//!
//! ```text
//! <state>/
//!   bots/<id>/
//!     bot.toml            id, name, kind, charter, engine tunables
//!     avatar.toml         which avatar file is current, and what made it
//!     avatar.png          the avatar's bytes, named by avatar.toml
//!     rules.md            the bot's own rules
//!     notes.md            the bot's notes
//!     AGENTS.md           the person's rules for this bot; empty until they write
//!     catch-up.md         what changed, rewritten by the daemon from facts
//!     threads/<id>/thread.toml, transcript.jsonl, cost.toml
//!     asks/<id>.toml      a projectless thread's questions
//!     proposals/<id>.toml the root bot's suggestions
//!     dispatch-acks/<id>-<revision>.toml  each acknowledged completion revision
//!   projects/<id>/
//!     project.toml        version 2: id, name, roots, created, bots
//!     project.toml.v1     the old file, kept beside itself by the upgrade
//!     crew.md             rules every crew thread reads
//!     threads/<id>/thread.toml, transcript.jsonl, cost.toml
//!     asks/<id>.toml      one per question the engine asked, with its answer
//!     plans/<id>/plan.toml, v1.md, v2.md, ..., annotations.jsonl
//!     routines/<name>.toml
//!     issues/<id>.toml
//!   dispatches/<id>.toml  background work, at the root, with its content revision
//!   digests/<bot>/current.toml  the bot's current grounded digest record
//! ```
//!
//! A project's threads live in its folder; a bot's own threads, the ones about no
//! folder, live in the bot's folder. A thread's project is where its file lives,
//! so there is no second place for it to drift.
//!
//! A project's `AGENTS.md` is never written here: it stays in the folder it
//! belongs to. A bot's own `AGENTS.md` lives in the bot folder. Creating a bot
//! writes an empty one when the file is missing, and never overwrites text
//! that is already there.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use monkey_app::{
    AcknowledgeOutcome, AttachmentError, AttachmentRequest, BotRules, CatchUp, Cost,
    MAX_ATTACHMENT_FILE_BYTES, MAX_ATTACHMENT_TOTAL_BYTES, ProjectStore, Root, RosterThread,
    StoreChanges, StoreError, StoredAttachment, ThreadRef, ThreadUnread, Tunables,
};
use monkey_domain::{
    Ask, Avatar, Bot, BotKind, Digest, Dispatch, DispatchAcknowledgement, DispatchState, Entry, Id,
    Issue, Plan, Project, Proposal, Routine, SessionId, Thread, Timestamp,
};

use crate::dto::{
    self, AnnotationDto, AskDto, AvatarDto, BotDto, CostDto, DigestDto, DispatchAcknowledgementDto,
    DispatchDto, EntryDto, IssueDto, PlanDto, ProjectDto, ProposalDto, RouteRecordDto, RoutineDto,
    ThreadFile,
};

pub struct FsStore {
    root: PathBuf,
    /// Serialises appends, so two writers never interleave a line.
    write_lock: Mutex<()>,
    changes: StoreChanges,
}

impl FsStore {
    /// Writes one dispatch file, bumping its content revision when any content
    /// field changed and keeping the stored revision when the content is the
    /// same. The caller holds the store's write lock.
    fn write_dispatch(&self, dispatch: &Dispatch) -> Result<Dispatch, StoreError> {
        let dir = self.root.join("dispatches");
        let path = dir.join(format!("{}.toml", dispatch.id()));
        let previous = if path.exists() {
            Some(dispatch_from_dto(read_toml(&path)?)?)
        } else {
            None
        };
        let saved = dispatch
            .clone()
            .with_revision(next_dispatch_revision(previous.as_ref(), dispatch)?);
        fs::create_dir_all(&dir).map_err(|e| failed(&dir, e))?;
        write_toml(&path, &dispatch_to_dto(&saved))?;
        if saved.state() == DispatchState::Settled {
            self.changes.mark(saved.bot().as_str());
        }
        Ok(saved)
    }

    fn ack_path(&self, bot: &Id, dispatch: &Id, revision: u64) -> PathBuf {
        self.bot_dir(bot)
            .join("dispatch-acks")
            .join(format!("{dispatch}-{revision}.toml"))
    }

    /// Opens a state root: creates what is missing, upgrades a version 1 project
    /// in place, and makes sure the root bot exists.
    pub fn open(root: impl Into<PathBuf>) -> Result<FsStore, StoreError> {
        let root = root.into();
        for dir in ["projects", "bots", "dispatches"] {
            fs::create_dir_all(root.join(dir)).map_err(|e| failed(&root, e))?;
        }
        set_mode(&root, 0o700);
        let store = FsStore {
            root,
            write_lock: Mutex::new(()),
            changes: StoreChanges::new(),
        };
        store.upgrade_projects()?;
        store.ensure_root_bot()?;
        store.ensure_agents_files()?;
        Ok(store)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The daemon's socket, inside the state root.
    pub fn socket_path(&self) -> PathBuf {
        self.root.join("monkey.sock")
    }

    pub fn changes(&self) -> &StoreChanges {
        &self.changes
    }

    fn bots_dir(&self) -> PathBuf {
        self.root.join("bots")
    }

    fn bot_dir(&self, id: &Id) -> PathBuf {
        self.bots_dir().join(id.as_str())
    }

    fn avatar_path(&self, bot: &Id) -> PathBuf {
        self.bot_dir(bot).join("avatar.toml")
    }

    fn digest_path(&self, bot: &Id) -> PathBuf {
        self.root
            .join("digests")
            .join(bot.as_str())
            .join("current.toml")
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

    fn project_dirs(&self) -> Result<Vec<PathBuf>, StoreError> {
        dirs(&self.root.join("projects"))
    }

    fn bot_dirs(&self) -> Result<Vec<PathBuf>, StoreError> {
        dirs(&self.bots_dir())
    }

    /// The folder a thread lives in: with its project when it has one, with its
    /// bot when it does not.
    fn thread_dir(&self, bot: &Id, thread: &Id) -> Result<PathBuf, StoreError> {
        let under_bot = self.bot_dir(bot).join("threads").join(thread.as_str());
        if under_bot.join("thread.toml").exists() {
            return Ok(under_bot);
        }
        for project in self.project_dirs()? {
            let candidate = project.join("threads").join(thread.as_str());
            if candidate.join("thread.toml").exists() {
                return Ok(candidate);
            }
        }
        Err(StoreError::NotFound {
            kind: "thread",
            id: thread.to_string(),
        })
    }

    /// The project a thread folder belongs to, from where it lives.
    fn project_of(&self, dir: &Path) -> Option<Id> {
        let project_dir = dir.parent()?.parent()?;
        if project_dir.parent()? != self.root.join("projects").as_path() {
            return None;
        }
        Id::parse(project_dir.file_name()?.to_str()?).ok()
    }

    /// Where a thread's asks live: beside the threads folder, with the project or
    /// the bot the thread belongs to.
    fn ask_dir(&self, dir: &Path) -> Result<PathBuf, StoreError> {
        let holder = dir
            .parent()
            .and_then(Path::parent)
            .ok_or_else(|| StoreError::Invalid {
                what: "thread",
                why: format!("{} has no folder above it", dir.display()),
            })?;
        Ok(holder.join("asks"))
    }

    /// Writes a bot's record and its companion prose. Prose that is already there
    /// is never overwritten: it is the person's to edit.
    fn write_bot(
        &self,
        bot: &Bot,
        rules: Option<&str>,
        notes: Option<&str>,
    ) -> Result<(), StoreError> {
        let dir = self.bot_dir(bot.id());
        for sub in ["threads", "proposals", "asks"] {
            fs::create_dir_all(dir.join(sub)).map_err(|e| failed(&dir, e))?;
        }
        let tunables = self.tunables(bot.id()).unwrap_or_default();
        write_toml(
            &dir.join("bot.toml"),
            &BotDto {
                id: bot.id().to_string(),
                name: bot.name().to_string(),
                kind: bot.kind().as_str().to_string(),
                charter: bot.charter().to_string(),
                model_role: tunables.model_role.clone(),
                tools: tunables.tools.clone(),
                mcp: tunables.mcp.clone(),
            },
        )?;
        for (name, text) in [
            ("rules.md", rules.map(str::to_string)),
            ("notes.md", notes.map(str::to_string)),
        ] {
            let path = dir.join(name);
            if !path.exists() {
                write(
                    &path,
                    &text.unwrap_or_else(|| match name {
                        "rules.md" => rules_template(bot),
                        _ => NOTES_TEMPLATE.to_string(),
                    }),
                )?;
            }
        }
        let catch_up = dir.join("catch-up.md");
        if !catch_up.exists() {
            write(&catch_up, INITIAL_CATCH_UP)?;
        }
        // Empty until the person writes it. A file that already has text is
        // theirs; this path never replaces it.
        let agents = dir.join("AGENTS.md");
        if !agents.exists() {
            write(&agents, "")?;
        }
        self.changes.mark(bot.id().as_str());
        Ok(())
    }

    /// Existing bots written before `AGENTS.md` was a bot file get an empty one.
    /// A file that is already there, empty or not, is left alone.
    fn ensure_agents_files(&self) -> Result<(), StoreError> {
        for dir in self.bot_dirs()? {
            if !dir.join("bot.toml").exists() {
                continue;
            }
            let path = dir.join("AGENTS.md");
            if !path.exists() {
                write(&path, "")?;
            }
        }
        Ok(())
    }

    /// The root bot: exactly one, created when the store is first opened. It is
    /// never deleted, and it always has a thread of its own.
    fn ensure_root_bot(&self) -> Result<(), StoreError> {
        let root = self.bots()?.into_iter().find(Bot::is_root);
        let root = match root {
            Some(root) => root,
            None => {
                let bot = Bot::start(
                    mint(),
                    "Monkey",
                    BotKind::Root,
                    monkey_app::use_cases::ROOT_CHARTER,
                )
                .map_err(|error| StoreError::Invalid {
                    what: "bot",
                    why: error.to_string(),
                })?;
                self.write_bot(&bot, None, None)?;
                bot
            }
        };
        let has_thread = self
            .threads()?
            .iter()
            .any(|named| &named.bot == root.id());
        if !has_thread {
            let session = SessionId::parse(uuid::Uuid::new_v4().to_string()).map_err(|error| {
                StoreError::Invalid {
                    what: "thread",
                    why: error.to_string(),
                }
            })?;
            let thread = Thread::start(mint(), root.id().clone(), None, session);
            self.save_thread(&thread)?;
        }
        Ok(())
    }

    /// Upgrades every version 1 project in place: captains become bots, each
    /// thread gets its own file, and the old project file is kept beside itself.
    /// Transcripts, sessions and asks are not touched.
    fn upgrade_projects(&self) -> Result<(), StoreError> {
        for dir in self.project_dirs()? {
            let manifest = dir.join("project.toml");
            if !manifest.exists() {
                continue;
            }
            let raw = fs::read_to_string(&manifest).map_err(|e| failed(&manifest, e))?;
            let dto: ProjectDto = toml::from_str(&raw).map_err(|error| StoreError::Invalid {
                what: "project.toml",
                why: format!("{}: {error}", manifest.display()),
            })?;
            if dto.version >= 2 && !dto.bots.is_empty() {
                continue;
            }
            self.upgrade_project(&dir, &manifest, dto, &raw)?;
        }
        Ok(())
    }

    fn upgrade_project(
        &self,
        dir: &Path,
        manifest: &Path,
        dto: ProjectDto,
        raw: &str,
    ) -> Result<(), StoreError> {
        let captains = dto.captains();
        if captains.is_empty() {
            return Err(StoreError::Invalid {
                what: "project.toml",
                why: format!("{} has no captains to upgrade", manifest.display()),
            });
        }
        let backup = dir.join("project.toml.v1");
        if !backup.exists() {
            write(&backup, raw)?;
        }
        let captain_md = read_text(&dir.join("captain.md"))?.unwrap_or_default();
        let notes_md = read_text(&dir.join("notes.md"))?.unwrap_or_default();
        // The charter is new prose, so the bot starts with the record's own: the
        // old kit file becomes its rules, and its stale words stay where the
        // person can read and edit them.
        let root = dto.roots.first().cloned().unwrap_or_default();
        let charter = monkey_app::use_cases::project_charter(&dto.name, &root);

        let mut bots = Vec::new();
        for (index, captain) in captains.iter().enumerate() {
            let id = Id::parse(captain.id.clone()).map_err(|error| StoreError::Invalid {
                what: "project.toml",
                why: error.to_string(),
            })?;
            let kind = if index == 0 {
                BotKind::Project
            } else {
                BotKind::Specialist
            };
            let bot = Bot::start(id.clone(), captain.name.clone(), kind, charter.clone()).map_err(
                |error| StoreError::Invalid {
                    what: "project.toml",
                    why: error.to_string(),
                },
            )?;
            let first = index == 0;
            self.write_bot(
                &bot,
                if first && !captain_md.trim().is_empty() {
                    Some(&captain_md)
                } else {
                    None
                },
                if first && !notes_md.trim().is_empty() {
                    Some(&notes_md)
                } else {
                    None
                },
            )?;
            for thread in &captain.threads {
                let thread_id =
                    Id::parse(thread.id()).map_err(|error| StoreError::Invalid {
                        what: "project.toml",
                        why: error.to_string(),
                    })?;
                let thread_dir = dir.join("threads").join(thread_id.as_str());
                if !thread_dir.join("thread.toml").exists() {
                    fs::create_dir_all(&thread_dir).map_err(|e| failed(&thread_dir, e))?;
                    write_toml(
                        &thread_dir.join("thread.toml"),
                        &ThreadFile {
                            id: thread_id.to_string(),
                            session: thread.session(),
                            bot: id.to_string(),
                            seen: None,
                        },
                    )?;
                    let transcript = thread_dir.join("transcript.jsonl");
                    if !transcript.exists() {
                        OpenOptions::new()
                            .create(true)
                            .append(true)
                            .open(&transcript)
                            .map_err(|error| failed(&transcript, error))?;
                    }
                }
            }
            bots.push(id);
        }
        let id = Id::parse(dto.id).map_err(|error| StoreError::Invalid {
            what: "project.toml",
            why: error.to_string(),
        })?;
        let created = dto::stamp_from_string(&dto.created).ok_or_else(|| StoreError::Invalid {
            what: "project.toml",
            why: format!("unknown time {:?}", dto.created),
        })?;
        let project = Project::restore(id, dto.name, dto.roots, created, bots).map_err(|error| {
            StoreError::Invalid {
                what: "project.toml",
                why: error.to_string(),
            }
        })?;
        write_toml(manifest, &dto::project_from_domain(&project))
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
                monkey_domain::PlanVersion::restore(number, markdown).map_err(|error| {
                    StoreError::Invalid {
                        what: "plan revision",
                        why: error.to_string(),
                    }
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

    /// The default bot of a project: the first one in its list.
    fn default_bot(&self, project: &Id) -> Result<Id, StoreError> {
        let dto: ProjectDto = read_toml(&self.project_dir(project).join("project.toml"))?;
        dto.bots
            .first()
            .and_then(|bot| Id::parse(bot.clone()).ok())
            .ok_or_else(|| StoreError::NotFound {
                kind: "bot",
                id: project.to_string(),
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
        let mut projects = Vec::new();
        for dir in self.project_dirs()? {
            let manifest = dir.join("project.toml");
            if !manifest.exists() {
                continue;
            }
            let dto: ProjectDto = read_toml(&manifest)?;
            projects.push(dto::project_to_domain(dto)?);
        }
        projects.sort_by_key(|project| project.created());
        Ok(projects)
    }

    fn project(&self, id: &Id) -> Result<Project, StoreError> {
        let manifest = self.project_dir(id).join("project.toml");
        if !manifest.exists() {
            return Err(StoreError::NotFound {
                kind: "project",
                id: id.to_string(),
            });
        }
        let dto: ProjectDto = read_toml(&manifest)?;
        dto::project_to_domain(dto)
    }

    fn save_project(&self, project: &Project) -> Result<(), StoreError> {
        let dir = self.project_dir(project.id());
        fs::create_dir_all(dir.join("plans")).map_err(|e| failed(&dir, e))?;
        fs::create_dir_all(dir.join("routines")).map_err(|e| failed(&dir, e))?;
        fs::create_dir_all(dir.join("threads")).map_err(|e| failed(&dir, e))?;
        let crew = dir.join("crew.md");
        if !crew.exists() {
            write(&crew, CREW_TEMPLATE)?;
        }
        write_toml(&dir.join("project.toml"), &dto::project_from_domain(project))
    }

    fn bots(&self) -> Result<Vec<Bot>, StoreError> {
        let mut bots = Vec::new();
        for dir in self.bot_dirs()? {
            let manifest = dir.join("bot.toml");
            if !manifest.exists() {
                continue;
            }
            let dto: BotDto = read_toml(&manifest)?;
            bots.push(bot_from_dto(dto)?);
        }
        bots.sort_by_key(|bot| (!bot.is_root(), bot.name().to_string()));
        Ok(bots)
    }

    fn bot(&self, id: &Id) -> Result<Bot, StoreError> {
        let manifest = self.bot_dir(id).join("bot.toml");
        if !manifest.exists() {
            return Err(StoreError::NotFound {
                kind: "bot",
                id: id.to_string(),
            });
        }
        let dto: BotDto = read_toml(&manifest)?;
        bot_from_dto(dto)
    }

    fn save_bot(&self, bot: &Bot) -> Result<(), StoreError> {
        self.write_bot(bot, None, None)
    }

    fn avatar(&self, bot: &Id) -> Result<Option<Avatar>, StoreError> {
        let path = self.avatar_path(bot);
        if !path.exists() {
            return Ok(None);
        }
        let dto: AvatarDto = read_toml(&path)?;
        Ok(Some(dto::avatar_to_domain(dto)?))
    }

    fn avatar_bytes(&self, bot: &Id, avatar: &Avatar) -> Result<Vec<u8>, StoreError> {
        let path = self.bot_dir(bot).join(avatar.file());
        fs::read(&path).map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => StoreError::Invalid {
                what: "avatar",
                why: format!("{} names a file that is not there", path.display()),
            },
            _ => failed(&path, error),
        })
    }

    /// Writes the picture, then the record that names it — after checking the
    /// record is still the one this generation started from.
    fn save_avatar(
        &self,
        bot: &Id,
        expected: Option<&Id>,
        avatar: &Avatar,
        bytes: &[u8],
    ) -> Result<bool, StoreError> {
        let _guard = self.write_lock.lock().expect("store lock poisoned");
        self.bot(bot)?;
        if self.avatar(bot)?.as_ref().map(Avatar::id) != expected {
            return Ok(false);
        }
        write_bytes(&self.bot_dir(bot).join(avatar.file()), bytes)?;
        write_toml(&self.avatar_path(bot), &dto::avatar_from_domain(avatar))?;
        Ok(true)
    }

    /// The record goes first, so nothing ever names a file that is gone.
    fn clear_avatar(&self, bot: &Id) -> Result<(), StoreError> {
        let _guard = self.write_lock.lock().expect("store lock poisoned");
        let path = self.avatar_path(bot);
        let named = match read_text(&path)? {
            Some(text) => toml::from_str::<AvatarDto>(&text).ok(),
            None => None,
        };
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(failed(&path, error)),
        }
        if let Some(dto) = named {
            let file = self.bot_dir(bot).join(dto.file);
            match fs::remove_file(&file) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(failed(&file, error)),
            }
        }
        Ok(())
    }

    fn tunables(&self, bot: &Id) -> Result<Tunables, StoreError> {
        let manifest = self.bot_dir(bot).join("bot.toml");
        if !manifest.exists() {
            return Err(StoreError::NotFound {
                kind: "bot",
                id: bot.to_string(),
            });
        }
        let dto: BotDto = read_toml(&manifest)?;
        Ok(Tunables {
            model_role: dto.model_role,
            tools: dto.tools,
            mcp: dto.mcp,
        })
    }

    fn threads(&self) -> Result<Vec<ThreadRef>, StoreError> {
        let mut out = Vec::new();
        for project in self.project_dirs()? {
            let Some(project_id) = Id::parse(
                project
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or_default(),
            )
            .ok() else {
                continue;
            };
            for entry in self.roster(&project_id)? {
                out.push(ThreadRef {
                    thread: entry.thread,
                    bot: entry.bot,
                    project: Some(project_id.clone()),
                });
            }
        }
        for dir in self.bot_dirs()? {
            for (thread, bot) in thread_files(&dir.join("threads"))? {
                out.push(ThreadRef {
                    thread,
                    bot,
                    project: None,
                });
            }
        }
        Ok(out)
    }

    fn thread(&self, bot: &Id, thread: &Id) -> Result<Thread, StoreError> {
        let dir = self.thread_dir(bot, thread)?;
        let file: ThreadFile = read_toml(&dir.join("thread.toml"))?;
        let owner = Id::parse(file.bot.clone()).map_err(|error| StoreError::Invalid {
            what: "thread.toml",
            why: error.to_string(),
        })?;
        if &owner != bot {
            return Err(StoreError::NotFound {
                kind: "thread",
                id: thread.to_string(),
            });
        }
        let session = dto::session_from(&file.session)?;
        let entries = read_entries(&dir.join("transcript.jsonl"))?;
        let project = self.project_of(&dir);
        Ok(Thread::restore(thread.clone(), owner, project, session, entries).with_seen(file.seen))
    }

    fn thread_unread(&self, bot: &Id, thread: &Id) -> Result<ThreadUnread, StoreError> {
        let dir = self.thread_dir(bot, thread)?;
        let manifest = dir.join("thread.toml");
        let file: ThreadFile = read_toml(&manifest)?;
        let owner = Id::parse(file.bot.clone()).map_err(|error| StoreError::Invalid {
            what: "thread.toml",
            why: error.to_string(),
        })?;
        if &owner != bot {
            return Err(StoreError::NotFound {
                kind: "thread",
                id: thread.to_string(),
            });
        }
        let entries = count_entries(&dir.join("transcript.jsonl"))?;
        let unread_count = match file.seen {
            Some(seen) => entries.saturating_sub(seen.min(entries)),
            None => 0,
        };
        Ok(ThreadUnread {
            seen: file.seen,
            unread_count,
        })
    }

    fn save_thread(&self, thread: &Thread) -> Result<(), StoreError> {
        let _guard = self.write_lock.lock().expect("store lock poisoned");
        let dir = match thread.project() {
            Some(project) => {
                let holder = self.project_dir(project);
                if !holder.join("project.toml").exists() {
                    return Err(StoreError::NotFound {
                        kind: "project",
                        id: project.to_string(),
                    });
                }
                holder.join("threads").join(thread.id().as_str())
            }
            None => self
                .bot_dir(thread.bot())
                .join("threads")
                .join(thread.id().as_str()),
        };
        fs::create_dir_all(&dir).map_err(|e| failed(&dir, e))?;
        write_toml(
            &dir.join("thread.toml"),
            &ThreadFile {
                id: thread.id().to_string(),
                session: thread.session_id().to_string(),
                bot: thread.bot().to_string(),
                seen: thread.seen(),
            },
        )?;
        self.changes.mark(thread.bot().as_str());
        let transcript = dir.join("transcript.jsonl");
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(&transcript)
            .map_err(|error| failed(&transcript, error))?;
        Ok(())
    }

    fn create_thread_if_missing(&self, thread: &Thread) -> Result<(), StoreError> {
        let _guard = self.write_lock.lock().expect("store lock poisoned");
        let dir = match thread.project() {
            Some(project) => {
                let holder = self.project_dir(project);
                if !holder.join("project.toml").exists() {
                    return Err(StoreError::NotFound {
                        kind: "project",
                        id: project.to_string(),
                    });
                }
                holder.join("threads").join(thread.id().as_str())
            }
            None => self.bot_dir(thread.bot()).join("threads").join(thread.id().as_str()),
        };
        let manifest = dir.join("thread.toml");
        if manifest.exists() {
            let file: ThreadFile = read_toml(&manifest)?;
            if file.bot != thread.bot().as_str() {
                return Err(StoreError::Invalid {
                    what: "thread",
                    why: "thread id belongs to a different bot".to_string(),
                });
            }
            return Ok(());
        }
        fs::create_dir_all(&dir).map_err(|e| failed(&dir, e))?;
        write_toml(
            &manifest,
            &ThreadFile {
                id: thread.id().to_string(),
                session: thread.session_id().to_string(),
                bot: thread.bot().to_string(),
                seen: thread.seen(),
            },
        )?;
        self.changes.mark(thread.bot().as_str());
        let transcript = dir.join("transcript.jsonl");
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(&transcript)
            .map_err(|error| failed(&transcript, error))?;
        Ok(())
    }

    fn roster(&self, id: &Id) -> Result<Vec<RosterThread>, StoreError> {
        if !self.project_dir(id).join("project.toml").exists() {
            return Err(StoreError::NotFound {
                kind: "project",
                id: id.to_string(),
            });
        }
        let mut roster = Vec::new();
        for (thread, bot) in thread_files(&self.project_dir(id).join("threads"))? {
            roster.push(RosterThread { bot, thread });
        }
        Ok(roster)
    }

    fn save_thread_seen(&self, bot: &Id, thread: &Id, seen: usize) -> Result<(), StoreError> {
        let dir = self.thread_dir(bot, thread)?;
        let manifest = dir.join("thread.toml");
        let _guard = self.write_lock.lock().expect("store lock poisoned");
        let mut file: ThreadFile = read_toml(&manifest)?;
        let owner = Id::parse(file.bot.clone()).map_err(|error| StoreError::Invalid {
            what: "thread.toml",
            why: error.to_string(),
        })?;
        if &owner != bot {
            return Err(StoreError::NotFound {
                kind: "thread",
                id: thread.to_string(),
            });
        }
        let entries = count_entries(&dir.join("transcript.jsonl"))?;
        let through = seen.min(entries);
        file.seen = Some(file.seen.unwrap_or(0).max(through));
        write_toml(&manifest, &file)
    }

    fn append_entry(&self, bot: &Id, thread: &Id, entry: &Entry) -> Result<(), StoreError> {
        let dir = self.thread_dir(bot, thread)?;
        let path = dir.join("transcript.jsonl");
        let _guard = self.write_lock.lock().expect("store lock poisoned");
        baseline_seen(&dir, &path)?;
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

    fn append_entry_once(&self, bot: &Id, thread: &Id, entry: &Entry) -> Result<bool, StoreError> {
        let dir = self.thread_dir(bot, thread)?;
        let path = dir.join("transcript.jsonl");
        let _guard = self.write_lock.lock().expect("store lock poisoned");
        if read_entries(&path)?.iter().any(|known| known.id() == entry.id()) {
            return Ok(false);
        }
        baseline_seen(&dir, &path)?;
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
            .map_err(|error| failed(&path, error))?;
        Ok(true)
    }

    #[allow(clippy::too_many_arguments)]
    fn store_attachment(
        &self,
        bot: &Id,
        thread: &Id,
        entry: &Id,
        index: usize,
        request: &AttachmentRequest,
        roots: &[String],
        total_before: u64,
    ) -> Result<StoredAttachment, AttachmentError> {
        let given = request.path.as_str();
        let source = resolve_attachment_source(given, roots)?;
        let metadata = fs::metadata(&source).map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => AttachmentError::Missing {
                path: given.to_string(),
            },
            _ => AttachmentError::Unreadable {
                path: given.to_string(),
                why: error.to_string(),
            },
        })?;
        if !metadata.is_file() {
            return Err(AttachmentError::NotAFile {
                path: given.to_string(),
            });
        }
        let declared = metadata.len();
        if declared > MAX_ATTACHMENT_FILE_BYTES {
            return Err(AttachmentError::FileTooLarge {
                path: given.to_string(),
                size: declared,
                limit: MAX_ATTACHMENT_FILE_BYTES,
            });
        }
        if total_before.saturating_add(declared) > MAX_ATTACHMENT_TOTAL_BYTES {
            return Err(AttachmentError::TotalTooLarge {
                path: given.to_string(),
                limit: MAX_ATTACHMENT_TOTAL_BYTES,
            });
        }
        let bytes = fs::read(&source).map_err(|error| AttachmentError::Unreadable {
            path: given.to_string(),
            why: error.to_string(),
        })?;
        let size = bytes.len() as u64;
        if size > MAX_ATTACHMENT_FILE_BYTES {
            return Err(AttachmentError::FileTooLarge {
                path: given.to_string(),
                size,
                limit: MAX_ATTACHMENT_FILE_BYTES,
            });
        }
        if total_before.saturating_add(size) > MAX_ATTACHMENT_TOTAL_BYTES {
            return Err(AttachmentError::TotalTooLarge {
                path: given.to_string(),
                limit: MAX_ATTACHMENT_TOTAL_BYTES,
            });
        }
        let name = request
            .name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .or_else(|| {
                source
                    .file_name()
                    .and_then(|name| name.to_str())
                    .map(str::to_string)
            })
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| "file".to_string());
        let thread_dir = self.thread_dir(bot, thread).map_err(|error| AttachmentError::Store {
            path: given.to_string(),
            why: error.to_string(),
        })?;
        let dir = thread_dir.join("attachments").join(entry.as_str());
        let file_name = format!("{index}-{}", attachment_slug(&name));
        let dest = dir.join(&file_name);
        fs::create_dir_all(&dir).map_err(|error| AttachmentError::Store {
            path: given.to_string(),
            why: error.to_string(),
        })?;
        set_mode(&dir, 0o700);
        fs::write(&dest, &bytes).map_err(|error| {
            let _ = fs::remove_file(&dest);
            AttachmentError::Store {
                path: given.to_string(),
                why: error.to_string(),
            }
        })?;
        set_mode(&dest, 0o600);
        let stored = dir
            .canonicalize()
            .map(|canonical| canonical.join(&file_name))
            .unwrap_or(dest)
            .to_string_lossy()
            .to_string();
        Ok(StoredAttachment {
            name,
            size,
            path: stored,
        })
    }

    fn discard_attachments(&self, bot: &Id, thread: &Id, entry: &Id) -> Result<(), StoreError> {
        let dir = self
            .thread_dir(bot, thread)?
            .join("attachments")
            .join(entry.as_str());
        match fs::remove_dir_all(&dir) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(failed(&dir, error)),
        }
    }

    fn save_ask(&self, bot: &Id, thread: &Id, ask: &Ask) -> Result<(), StoreError> {
        let dir = self.ask_dir(&self.thread_dir(bot, thread)?)?;
        fs::create_dir_all(&dir).map_err(|e| failed(&dir, e))?;
        write_toml(
            &dir.join(format!("{}.toml", ask.id())),
            &AskDto::from_domain(thread, ask),
        )?;
        self.changes.mark(bot.as_str());
        Ok(())
    }

    fn ask(&self, bot: &Id, thread: &Id, ask: &Id) -> Result<Ask, StoreError> {
        let path = self
            .ask_dir(&self.thread_dir(bot, thread)?)?
            .join(format!("{ask}.toml"));
        if !path.exists() {
            return Err(StoreError::NotFound {
                kind: "ask",
                id: ask.to_string(),
            });
        }
        let file: AskDto = read_toml(&path)?;
        file.to_domain()
    }

    fn asks(&self, bot: &Id, thread: &Id) -> Result<Vec<Ask>, StoreError> {
        let dir = self.ask_dir(&self.thread_dir(bot, thread)?)?;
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

    fn save_cost(&self, bot: &Id, thread: &Id, cost: &Cost) -> Result<(), StoreError> {
        let path = self.thread_dir(bot, thread)?.join("cost.toml");
        write_toml(&path, &CostDto::from_domain(cost))
    }

    fn cost(&self, bot: &Id, thread: &Id) -> Result<Option<Cost>, StoreError> {
        let path = self.thread_dir(bot, thread)?.join("cost.toml");
        if !path.exists() {
            return Ok(None);
        }
        let file: CostDto = read_toml(&path)?;
        Ok(Some(file.to_domain()))
    }

    fn rules(&self, bot: &Bot, project: Option<&Project>) -> Result<BotRules, StoreError> {
        let dir = self.bot_dir(bot.id());
        let mut agents = Vec::new();
        let mut crew = String::new();
        if let Some(project) = project {
            for root in project.roots() {
                let path = Path::new(root).join("AGENTS.md");
                if let Some(text) = read_text(&path)? {
                    agents.push((path.to_string_lossy().to_string(), text));
                }
            }
            crew = read_text(&self.project_dir(project.id()).join("crew.md"))?.unwrap_or_default();
        }
        Ok(BotRules {
            name: bot.name().to_string(),
            charter: bot.charter().to_string(),
            rules: read_text(&dir.join("rules.md"))?.unwrap_or_default(),
            crew,
            notes: read_text(&dir.join("notes.md"))?.unwrap_or_default(),
            agents,
            kind: bot.kind().as_str().to_string(),
            agents_md: read_text(&dir.join("AGENTS.md"))?.unwrap_or_default(),
            roster: Vec::new(),
        })
    }

    fn save_agents(&self, bot: &Id, text: &str) -> Result<(), StoreError> {
        let dir = self.bot_dir(bot);
        if !dir.join("bot.toml").exists() {
            return Err(StoreError::NotFound {
                kind: "bot",
                id: bot.to_string(),
            });
        }
        write(&dir.join("AGENTS.md"), text)
    }

    fn catch_up(&self, bot: &Id) -> Result<Option<CatchUp>, StoreError> {
        let path = self.bot_dir(bot).join("catch-up.md");
        let Some(text) = read_text(&path)? else {
            return Ok(None);
        };
        let at = fs::metadata(&path)
            .ok()
            .and_then(|meta| meta.modified().ok())
            .map(millis_of)
            .map(Timestamp::from_millis)
            .filter(|at| at.millis() > 0);
        Ok(Some(CatchUp { text, at }))
    }

    fn save_catch_up(&self, bot: &Id, text: &str) -> Result<(), StoreError> {
        let dir = self.bot_dir(bot);
        fs::create_dir_all(&dir).map_err(|e| failed(&dir, e))?;
        write(&dir.join("catch-up.md"), text)
    }

    fn digest(&self, bot: &Id) -> Result<Option<Digest>, StoreError> {
        let path = self.digest_path(bot);
        let Some(text) = read_text(&path)? else {
            return Ok(None);
        };
        let dto: DigestDto = toml::from_str(&text).map_err(|error| StoreError::Invalid {
            what: "digest",
            why: format!("{}: {error}", path.display()),
        })?;
        let digest = dto.to_domain()?;
        if digest.bot() != bot {
            return Err(StoreError::Invalid {
                what: "digest",
                why: format!(
                    "{} holds the digest for {}, not {bot}",
                    path.display(),
                    digest.bot()
                ),
            });
        }
        Ok(Some(digest))
    }

    fn save_digest(&self, digest: &Digest) -> Result<(), StoreError> {
        self.bot(digest.bot())?;
        let dir = self.root.join("digests").join(digest.bot().as_str());
        fs::create_dir_all(&dir).map_err(|e| failed(&dir, e))?;
        write_toml(
            &dir.join("current.toml"),
            &DigestDto::from_domain(digest),
        )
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
            let line = serde_json::to_string(&dto::annotation_from_domain(annotation)).map_err(
                |error| StoreError::Invalid {
                    what: "annotation",
                    why: error.to_string(),
                },
            )?;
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
                    file.last_run_ms.map(Timestamp::from_millis),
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
        let bot = self.default_bot(project)?;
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
            issues.push(file.to_domain(&bot)?);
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
        file.to_domain(&self.default_bot(project)?)
    }

    fn save_issue(&self, project: &Id, issue: &Issue) -> Result<(), StoreError> {
        let _guard = self.write_lock.lock().expect("store lock poisoned");
        let dir = self.issue_dir(project);
        fs::create_dir_all(&dir).map_err(|e| failed(&dir, e))?;
        write_toml(
            &dir.join(format!("{}.toml", issue.id())),
            &IssueDto::from_domain(issue),
        )
    }

    fn save_issue_if_unchanged(
        &self,
        project: &Id,
        expected: &Issue,
        issue: &Issue,
    ) -> Result<bool, StoreError> {
        let _guard = self.write_lock.lock().expect("store lock poisoned");
        if self.issue(project, expected.id())? != *expected {
            return Ok(false);
        }
        let dir = self.issue_dir(project);
        fs::create_dir_all(&dir).map_err(|e| failed(&dir, e))?;
        write_toml(
            &dir.join(format!("{}.toml", issue.id())),
            &IssueDto::from_domain(issue),
        )?;
        Ok(true)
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

    fn dispatches(&self) -> Result<Vec<Dispatch>, StoreError> {
        let dir = self.root.join("dispatches");
        let mut out = Vec::new();
        for path in files(&dir)? {
            if path.extension().and_then(|e| e.to_str()) != Some("toml") {
                continue;
            }
            let dto: DispatchDto = read_toml(&path)?;
            out.push(dispatch_from_dto(dto)?);
        }
        Ok(out)
    }

    fn dispatch(&self, id: &Id) -> Result<Dispatch, StoreError> {
        let path = self.root.join("dispatches").join(format!("{id}.toml"));
        if !path.exists() {
            return Err(StoreError::NotFound {
                kind: "dispatch",
                id: id.to_string(),
            });
        }
        dispatch_from_dto(read_toml(&path)?)
    }

    fn save_dispatch(&self, dispatch: &Dispatch) -> Result<Dispatch, StoreError> {
        let _guard = self.write_lock.lock().expect("store lock poisoned");
        self.write_dispatch(dispatch)
    }

    fn save_live_dispatch(&self, dispatch: &Dispatch) -> Result<Dispatch, StoreError> {
        let _guard = self.write_lock.lock().expect("store lock poisoned");
        let current = self.dispatch(dispatch.id())?;
        if current.state().is_terminal() {
            return Ok(current);
        }
        self.write_dispatch(dispatch)
    }

    fn dispatch_acknowledgements(
        &self,
        bot: &Id,
    ) -> Result<Vec<DispatchAcknowledgement>, StoreError> {
        let dir = self.bot_dir(bot).join("dispatch-acks");
        let mut out = Vec::new();
        for path in files(&dir)? {
            if path.extension().and_then(|extension| extension.to_str()) != Some("toml") {
                continue;
            }
            let acknowledgement = read_ack(&path)?;
            if acknowledgement.bot() != bot {
                return Err(StoreError::Invalid {
                    what: "dispatch-ack",
                    why: format!(
                        "{} names bot {}, not the folder's bot {bot}",
                        path.display(),
                        acknowledgement.bot()
                    ),
                });
            }
            out.push(acknowledgement);
        }
        out.sort_by(|left, right| left.dispatch().cmp(right.dispatch()));
        Ok(out)
    }

    fn acknowledge_dispatch(
        &self,
        acknowledgement: &DispatchAcknowledgement,
    ) -> Result<AcknowledgeOutcome, StoreError> {
        let _guard = self.write_lock.lock().expect("store lock poisoned");
        let manifest = self.bot_dir(acknowledgement.bot()).join("bot.toml");
        if !manifest.exists() {
            return Err(StoreError::NotFound {
                kind: "bot",
                id: acknowledgement.bot().to_string(),
            });
        }
        let dispatch = self.dispatch(acknowledgement.dispatch())?;
        if dispatch.bot() != acknowledgement.bot() {
            return Err(StoreError::NotFound {
                kind: "dispatch",
                id: acknowledgement.dispatch().to_string(),
            });
        }
        if dispatch.state() != DispatchState::Settled {
            return Ok(AcknowledgeOutcome::NotSettled {
                state: dispatch.state(),
            });
        }
        if dispatch.revision() != acknowledgement.revision() {
            return Ok(AcknowledgeOutcome::Stale {
                current_revision: dispatch.revision(),
            });
        }
        let existing = self.dispatch_acknowledgements(acknowledgement.bot())?;
        if let Some(record) = existing.iter().find(|record| {
            record.dispatch() == acknowledgement.dispatch()
                && record.revision() == acknowledgement.revision()
        }) {
            return Ok(AcknowledgeOutcome::AlreadyAcknowledged(record.clone()));
        }
        if let Some(newer) = existing
            .iter()
            .filter(|record| record.dispatch() == acknowledgement.dispatch())
            .map(DispatchAcknowledgement::revision)
            .filter(|revision| *revision > acknowledgement.revision())
            .max()
        {
            return Ok(AcknowledgeOutcome::Stale {
                current_revision: newer,
            });
        }
        let path = self.ack_path(
            acknowledgement.bot(),
            acknowledgement.dispatch(),
            acknowledgement.revision(),
        );
        let dir = path.parent().ok_or_else(|| {
            StoreError::Failed("acknowledgement path has no folder".to_string())
        })?;
        fs::create_dir_all(dir).map_err(|error| failed(dir, error))?;
        write_toml(
            &path,
            &DispatchAcknowledgementDto::from_domain(acknowledgement),
        )?;
        self.changes.mark(acknowledgement.bot().as_str());
        Ok(AcknowledgeOutcome::Recorded(acknowledgement.clone()))
    }

    fn proposals(&self, bot: &Id) -> Result<Vec<Proposal>, StoreError> {
        let dir = self.bot_dir(bot).join("proposals");
        let mut out = Vec::new();
        for path in files(&dir)? {
            if path.extension().and_then(|e| e.to_str()) != Some("toml") {
                continue;
            }
            let dto: ProposalDto = read_toml(&path)?;
            let proposal = dto.to_domain()?;
            // Old proposal files wrote no proposing bot; the folder that holds
            // the proposal is the bot that raised it.
            let proposal = match proposal.proposer() {
                Some(_) => proposal,
                None => proposal.with_proposer(bot.clone()),
            };
            out.push(proposal);
        }
        out.sort_by(|a, b| a.id().cmp(b.id()));
        Ok(out)
    }

    fn save_proposal(&self, bot: &Id, proposal: &Proposal) -> Result<(), StoreError> {
        let dir = self.bot_dir(bot).join("proposals");
        fs::create_dir_all(&dir).map_err(|error| failed(&dir, error))?;
        write_toml(
            &dir.join(format!("{}.toml", proposal.id())),
            &ProposalDto::from_domain(proposal),
        )?;
        self.changes.mark(bot.as_str());
        Ok(())
    }
}

fn bot_from_dto(dto: BotDto) -> Result<Bot, StoreError> {
    let invalid = |error: monkey_domain::DomainError| StoreError::Invalid {
        what: "bot.toml",
        why: error.to_string(),
    };
    let id = Id::parse(dto.id).map_err(invalid)?;
    let kind = BotKind::parse(&dto.kind).ok_or_else(|| StoreError::Invalid {
        what: "bot.toml",
        why: format!("unknown bot kind {:?}", dto.kind),
    })?;
    Bot::restore(id, dto.name, kind, dto.charter).map_err(invalid)
}

fn dispatch_from_dto(dto: DispatchDto) -> Result<Dispatch, StoreError> {
    let invalid = |error: monkey_domain::DomainError| StoreError::Invalid {
        what: "dispatch",
        why: error.to_string(),
    };
    let id = |value: &str| Id::parse(value.to_string()).map_err(invalid);
    let state = monkey_domain::DispatchState::parse(&dto.state).ok_or_else(|| {
        StoreError::Invalid {
            what: "dispatch",
            why: format!("unknown state {:?}", dto.state),
        }
    })?;
    let at = dto::stamp_from_string(&dto.at).ok_or_else(|| StoreError::Invalid {
        what: "dispatch",
        why: format!("unknown time {:?}", dto.at),
    })?;
    let engine = match dto.session {
        Some(session) => Some(
            monkey_domain::DispatchEngine::restore(session, dto.agent, dto.session_file)
                .map_err(invalid)?,
        ),
        None => None,
    };
    let result = dto.result.as_ref().map(|result| result.to_domain()).transpose()?;
    let pull = match (dto.pull_url, dto.pull_number) {
        (None, None) => None,
        (Some(url), Some(number)) => {
            Some(monkey_domain::DispatchPull::new(url, number).map_err(invalid)?)
        }
        _ => {
            return Err(StoreError::Invalid {
                what: "dispatch",
                why: "a pull request needs both a url and a number".to_string(),
            });
        }
    };
    let issue = dto.issue.as_deref().map(id).transpose()?;
    let route = match &dto.route {
        Some(route) => Some(route.to_domain("dispatch")?),
        None => None,
    };
    Ok(Dispatch::restore(
        id(&dto.id)?,
        id(&dto.bot)?,
        dto.thread.as_deref().map(id).transpose()?,
        dto.project.as_deref().map(id).transpose()?,
        dto.assignment,
        state,
        at,
        engine,
        dto.branch,
        dto.artifact,
        dto.cost,
        result,
        dto.reason,
    )
    .map_err(invalid)?
    .with_issue(issue)
    .with_route(route)
    .with_landing(dto.applied, pull)
    .map_err(invalid)?
    .with_duration_ms(dto.duration_ms)
    .with_revision(dto.revision.unwrap_or(0)))
}

fn next_dispatch_revision(
    previous: Option<&Dispatch>,
    dispatch: &Dispatch,
) -> Result<u64, StoreError> {
    match previous {
        None => Ok(1),
        Some(previous) if previous.same_content(dispatch) => Ok(previous.revision()),
        Some(previous) => previous.revision().checked_add(1).ok_or_else(|| {
            StoreError::Failed(format!(
                "dispatch {} content revision overflowed",
                dispatch.id()
            ))
        }),
    }
}

fn read_ack(path: &Path) -> Result<DispatchAcknowledgement, StoreError> {
    let dto: DispatchAcknowledgementDto = read_toml(path)?;
    dto.to_domain()
}

/// One dispatch as it is written to `dispatches/<id>.toml`.
fn dispatch_to_dto(dispatch: &Dispatch) -> DispatchDto {
    DispatchDto {
        id: dispatch.id().to_string(),
        bot: dispatch.bot().to_string(),
        thread: dispatch.thread().map(|thread| thread.to_string()),
        project: dispatch.project().map(|project| project.to_string()),
        assignment: dispatch.assignment().to_string(),
        state: dispatch.state().as_str().to_string(),
        at: dto::stamp_to_string(dispatch.at()),
        session: dispatch
            .engine()
            .map(|engine| engine.session().to_string()),
        agent: dispatch
            .engine()
            .and_then(|engine| engine.agent().map(str::to_string)),
        session_file: dispatch
            .engine()
            .and_then(|engine| engine.session_file().map(str::to_string)),
        branch: dispatch.branch().map(str::to_string),
        artifact: dispatch.artifact().map(str::to_string),
        cost: dispatch.cost(),
        result: dispatch
            .result()
            .map(crate::dto::DispatchResultDto::from_domain),
        reason: dispatch.reason().map(str::to_string),
        issue: dispatch.issue().map(|issue| issue.to_string()),
        applied: dispatch.applied(),
        pull_url: dispatch.pull().map(|pull| pull.url().to_string()),
        pull_number: dispatch.pull().map(|pull| pull.number()),
        route: dispatch.route().map(RouteRecordDto::from_domain),
        duration_ms: dispatch.duration_ms(),
        revision: (dispatch.revision() > 0).then_some(dispatch.revision()),
    }
}

/// The threads under one `threads/` folder: each id with the bot that owns it.
fn thread_files(dir: &Path) -> Result<Vec<(Id, Id)>, StoreError> {
    let mut out = Vec::new();
    for path in dirs(dir)? {
        let manifest = path.join("thread.toml");
        if !manifest.exists() {
            continue;
        }
        let file: ThreadFile = read_toml(&manifest)?;
        let thread = Id::parse(file.id).map_err(|error| StoreError::Invalid {
            what: "thread.toml",
            why: error.to_string(),
        })?;
        let bot = Id::parse(file.bot).map_err(|error| StoreError::Invalid {
            what: "thread.toml",
            why: error.to_string(),
        })?;
        out.push((thread, bot));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

fn resolve_attachment_source(given: &str, roots: &[String]) -> Result<PathBuf, AttachmentError> {
    let path = Path::new(given);
    if path.is_absolute() {
        return Ok(path.to_path_buf());
    }
    if roots.is_empty() {
        return Err(AttachmentError::Unresolvable {
            path: given.to_string(),
            why: "the thread runs in no project, so a relative path has no project root"
                .to_string(),
        });
    }
    for root in roots {
        let candidate = Path::new(root).join(path);
        if candidate.exists() {
            return Ok(candidate);
        }
    }
    Err(AttachmentError::Missing {
        path: given.to_string(),
    })
}

fn attachment_slug(name: &str) -> String {
    let mapped: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let mut slug = mapped
        .trim_start_matches(['.', '-'])
        .to_string();
    slug.truncate(64);
    if slug.is_empty() {
        "file".to_string()
    } else {
        slug
    }
}

/// A thread file written before seen state existed has no cursor. Count its
/// existing entries as seen right before the first new one lands, so old
/// history stays quiet while what is said after the upgrade is unread.
fn baseline_seen(dir: &Path, transcript: &Path) -> Result<(), StoreError> {
    let manifest = dir.join("thread.toml");
    let mut file: ThreadFile = read_toml(&manifest)?;
    if file.seen.is_some() {
        return Ok(());
    }
    file.seen = Some(count_entries(transcript)?);
    write_toml(&manifest, &file)
}

/// Counts journal entries without parsing them: every entry is one JSON line.
fn count_entries(path: &Path) -> Result<usize, StoreError> {
    let Some(text) = read_text(path)? else {
        return Ok(0);
    };
    Ok(text.lines().filter(|line| !line.trim().is_empty()).count())
}

fn read_entries(path: &Path) -> Result<Vec<Entry>, StoreError> {
    let Some(text) = read_text(path)? else {
        return Ok(Vec::new());
    };
    let mut entries = Vec::new();
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let dto: EntryDto = serde_json::from_str(line).map_err(|error| StoreError::Invalid {
            what: "transcript",
            why: error.to_string(),
        })?;
        entries.push(dto.to_domain()?);
    }
    Ok(entries)
}

fn millis_of(time: SystemTime) -> u64 {
    time.duration_since(SystemTime::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or_default()
}

/// A fresh id for a record the store creates on its own: the root bot and its
/// first thread. Random, never repeated, and never a folder that escapes.
fn mint() -> Id {
    Id::parse(uuid::Uuid::new_v4().simple().to_string()).expect("a uuid is an id")
}

fn dirs(dir: &Path) -> Result<Vec<PathBuf>, StoreError> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(failed(dir, error)),
    };
    let mut out = Vec::new();
    for entry in entries {
        let path = entry.map_err(|e| failed(dir, e))?.path();
        if path.is_dir() {
            out.push(path);
        }
    }
    out.sort();
    Ok(out)
}

fn files(dir: &Path) -> Result<Vec<PathBuf>, StoreError> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(failed(dir, error)),
    };
    let mut out = Vec::new();
    for entry in entries {
        let path = entry.map_err(|e| failed(dir, e))?.path();
        if path.is_file() {
            out.push(path);
        }
    }
    out.sort();
    Ok(out)
}

const CREW_TEMPLATE: &str = "\
# Crew

Rules every crew thread on this project reads.

- Work inside the project's roots.
- Ask before pushing, sending, or deleting anything outside them.
";

const NOTES_TEMPLATE: &str = "\
# Notes

Your own notes. Edit them freely; the next turn reads what is here.
";

const INITIAL_CATCH_UP: &str = "\
Nothing has changed since you were last here.
";

fn rules_template(bot: &Bot) -> String {
    format!(
        "# {name}\n\n\
         Your rules. Edit them freely; the next turn reads what is here.\n\n\
         ## Charter\n\n\
         {charter}\n\n\
         ## Rules\n\n\
         - Say what you did and what you could not do.\n\
         - A plan is not implemented until the person approves it.\n\
         - Nothing here is a cloud service: if the model endpoint is missing, say so.\n",
        name = bot.name(),
        charter = bot.charter(),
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

fn write_bytes(path: &Path, bytes: &[u8]) -> Result<(), StoreError> {
    write_bytes_atomic(path, bytes)
}

/// Writes beside the file and renames, so a reader never sees half a transcript.
fn write_atomic(path: &Path, text: &str) -> Result<(), StoreError> {
    write_bytes_atomic(path, text.as_bytes())
}

/// The same, for bytes that are not text: an avatar's picture.
fn write_bytes_atomic(path: &Path, bytes: &[u8]) -> Result<(), StoreError> {
    let temporary = path.with_extension("tmp");
    let mut file = File::create(&temporary).map_err(|error| failed(&temporary, error))?;
    file.write_all(bytes)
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
