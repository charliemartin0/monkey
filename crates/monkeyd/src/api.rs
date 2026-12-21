//! Routes: the JSON the window and the CLI speak. Every rule lives behind a use
//! case; this file only translates.
//!
//! The bot routes are the new axis (`/bots`, `/home`, a global answer). The
//! project routes keep every key they had, populated from bots, so a window built
//! against them keeps working while the vocabulary moves.

use std::collections::HashMap;
use std::sync::Arc;
use std::thread;

use base64::Engine as _;

use monkey_app::ports::{AttachmentError, EngineError, ImageError, ModelError, StoreError};
use monkey_app::{
    AttachmentRequest, BotRules, CheckItem, Clock, Engine, GitHub, GitHubError, Image,
    InboxWaitError, Live, ProjectStore, PullChecks, PullComments, PullOverview, Summarizer,
    UseCaseError, avatar, prs, use_cases,
};
use monkey_domain::{
    Annotation, AnnotationKind, Ask, Bot, BotKind, DispatchAcknowledgement, Entry, Id, Issue,
    IssuePriority, IssueStatus, Plan, Project, Thread,
};
use monkey_fs::FsStore;
use monkey_fs::dto::stamp_to_string;
use serde_json::{Value, json};

use crate::http::{Request, Response};

static CLONE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn refuse_overlap(store: &dyn ProjectStore, folder: &std::path::Path) -> Result<(), UseCaseError> {
    for project in store.projects()? {
        for known in project.roots() {
            let known = std::path::Path::new(known);
            if folder.starts_with(known) || known.starts_with(folder) {
                return Err(invalid("project folder overlaps an existing project"));
            }
        }
    }
    Ok(())
}

fn clone_project(store: &dyn ProjectStore, repo: &str) -> Result<String, UseCaseError> {
    let _guard = CLONE_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    let parts: Vec<_> = repo.split('/').collect();
    if parts.len() != 2
        || parts.iter().any(|part| {
            part.is_empty()
                || *part == "."
                || *part == ".."
                || !part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        })
    {
        return Err(invalid("repo must be owner/name"));
    }
    let home = std::env::var_os("HOME").ok_or_else(|| invalid("HOME is not set"))?;
    let root = std::path::PathBuf::from(home).join("Projects");
    std::fs::create_dir_all(&root).map_err(|_| invalid("could not create projects root"))?;
    let root = root
        .canonicalize()
        .map_err(|_| invalid("could not resolve projects root"))?;
    let folder = root.join(format!("{}--{}", parts[0], parts[1]));
    if folder.exists() {
        return Err(invalid("project destination already exists"));
    }
    refuse_overlap(store, &folder)?;
    let success = std::process::Command::new("gh")
        .args(["repo", "clone", repo])
        .arg(&folder)
        .env("GH_HOST", "github.com")
        .env("GH_PROMPT_DISABLED", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map_err(|_| invalid("could not start gh"))?
        .success();
    if !success {
        return Err(invalid(
            "could not read or clone repository using gh authentication",
        ));
    }
    folder
        .to_str()
        .map(str::to_owned)
        .ok_or_else(|| invalid("project path is not UTF-8"))
}

pub struct Api {
    pub store: Arc<FsStore>,
    pub engine: Arc<dyn Engine>,
    /// The omp supervisor, when the engine is omp: the daemon projects bots into
    /// agent definitions through it.
    pub omp: Option<Arc<monkey_omp::OmpEngine>>,
    pub binding: Option<Arc<crate::engine::Binding>>,
    pub clock: Arc<dyn Clock>,
    /// The turns in flight, written by every turn and read by every live poll.
    pub live: Arc<Live>,
    /// The dispatches this daemon is running, so a steer or a cancel has a
    /// handle to reach.
    pub dispatches: Arc<crate::dispatch::Dispatches>,
    /// The image endpoint, when one is configured. It is asked for a picture
    /// only when a route asks or a bot is created, and it says plainly when it
    /// has no endpoint to reach.
    pub image: Arc<dyn Image>,
    /// The digest's bounded one-shot summarizer. Asked only by an explicit
    /// POST that needs a fresh model call.
    pub summarizer: Arc<dyn Summarizer>,
    /// The GitHub adapter the PR tools use. It shells out to the machine's `gh`
    /// login and never merges, marks ready or approves.
    pub github: Arc<dyn GitHub>,
}

impl Api {
    fn store(&self) -> &dyn ProjectStore {
        &*self.store
    }

    fn turn_options(&self) -> Result<use_cases::TurnOptions, UseCaseError> {
        crate::config::RootAnswerConfig::load(self.store.root())
            .map(|config| use_cases::TurnOptions {
                root_answer: config.enabled,
            })
            .map_err(|error| UseCaseError::Store(StoreError::Failed(error.to_string())))
    }

    pub fn is_inbox_wait(request: &Request) -> bool {
        if request.method != "GET" {
            return false;
        }
        let path = request
            .path
            .split_once('?')
            .map(|(path, _)| path)
            .unwrap_or(request.path.as_str());
        let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
        matches!(segments.as_slice(), ["bots", _, "inbox", "wait"])
    }

    pub fn handle(&self, request: &Request) -> Response {
        self.handle_while_connected(request, &|| false)
    }

    pub fn handle_while_connected(
        &self,
        request: &Request,
        disconnected: &dyn Fn() -> bool,
    ) -> Response {
        let Some(guard) = self.dispatches.drain().enter() else {
            return Response::error(503, "daemon is restarting; retry shortly");
        };
        if Self::is_inbox_wait(request) {
            drop(guard);
        }
        let (path, query) = match request.path.split_once('?') {
            Some((path, query)) => (path, Some(query)),
            None => (request.path.as_str(), None),
        };
        let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
        let is_turn = request.method == "POST"
            && matches!(
                segments.as_slice(),
                ["bots", _, "threads", _, "messages"]
                    | ["projects", _, "threads", _, "messages"]
                    | ["dispatches"]
            );
        let _activity = if is_turn {
            self.binding
                .as_ref()
                .map(|binding| binding.activity.read().expect("activity lock poisoned"))
        } else {
            None
        };
        match self.route(request, &segments, query, disconnected) {
            Ok(response) => response,
            Err(error) => failure(error),
        }
    }

    fn current_omp(&self) -> Option<Arc<monkey_omp::OmpEngine>> {
        self.binding
            .as_ref()
            .and_then(|binding| binding.omp())
            .or_else(|| self.omp.clone())
    }

    fn route(
        &self,
        request: &Request,
        segments: &[&str],
        query: Option<&str>,
        disconnected: &dyn Fn() -> bool,
    ) -> Result<Response, UseCaseError> {
        let method = request.method.as_str();
        match (method, segments) {
            ("GET", ["health"]) => Ok(Response::ok(&json!({
                "ok": true,
                "version": env!("CARGO_PKG_VERSION"),
                "update": {
                    "pending": self.dispatches.drain().is_monitoring().then(|| self.dispatches.drain().is_pending()),
                    "running_version": env!("CARGO_PKG_VERSION"),
                    "on_disk_version": null,
                },
            }))),
            // The same checks `monkeyd doctor` prints, typed for the window's
            // first-run wizard; the doctor writes nothing.
            ("GET", ["doctor"]) => {
                let report = crate::doctor::Doctor::new(self.store.root()).examine();
                Ok(Response::ok(&report.json()))
            }
            ("GET", ["bootstrap"]) => Ok(crate::onboarding::bootstrap(self)),
            ("POST", ["bootstrap", "restart"]) => {
                let response = crate::onboarding::config(self);
                if response.status != 200 {
                    return Ok(response);
                }
                let config: Value = serde_json::from_slice(&response.body).unwrap_or(Value::Null);
                Ok(Response::ok(
                    &json!({"state":"rerun", "step":"engine", "config":config}),
                ))
            }
            ("POST", ["bootstrap", "engine"]) | ("POST", ["config", "engine"]) => Ok(
                crate::onboarding::save_endpoint(self, "engine", &request.body),
            ),
            ("POST", ["bootstrap", "engine", "kind"]) | ("POST", ["config", "engine", "kind"]) => {
                Ok(crate::onboarding::save_engine_kind(self, &request.body))
            }
            ("POST", ["bootstrap", "engine", "settings"])
            | ("POST", ["config", "engine", "settings"]) => {
                Ok(crate::onboarding::save_engine_settings(self, &request.body))
            }
            ("GET", ["config", "route"]) => Ok(crate::onboarding::route_view(self)),
            ("POST", ["bootstrap", "route", "settings"])
            | ("POST", ["config", "route", "settings"]) => {
                Ok(crate::onboarding::save_route_settings(self, &request.body))
            }
            ("POST", ["route", "preview"]) => {
                Ok(crate::onboarding::route_preview(self, &request.body))
            }
            ("POST", ["bootstrap", "image"]) | ("POST", ["config", "image"]) => Ok(
                crate::onboarding::save_endpoint(self, "image", &request.body),
            ),
            ("POST", ["bootstrap", "engine", "probe"]) => {
                Ok(crate::onboarding::probe(self, &request.body, "engine"))
            }
            ("POST", ["bootstrap", "image", "probe"]) => {
                Ok(crate::onboarding::probe(self, &request.body, "image"))
            }
            ("POST", ["bootstrap", "image", "skip"]) => Ok(crate::onboarding::skip_image(self)),
            ("POST", ["bootstrap", "project"]) => {
                Ok(crate::onboarding::project(self, &request.body))
            }

            // --- home: the person's one read -----------------------------
            ("GET", ["home"]) => {
                let home = use_cases::mission_home(self.store(), &self.live, &*self.clock)?;
                let mut value = home_json(&home, self.store.root());
                value["changed"]["dispatches"] = json!(
                    home.changed
                        .dispatches
                        .iter()
                        .map(|dispatch| self.dispatch_json(dispatch))
                        .collect::<Vec<_>>()
                );
                Ok(Response::ok(&value))
            }

            // --- activity: one cheap poll for the server TUI ----------------
            ("GET", ["activity"]) => crate::activity::snapshot(self),

            // --- briefing: grounded root projection for the person ----------
            ("GET", ["briefing"]) => crate::briefing::snapshot(self),

            // --- digest: grounded assistant cards over local facts ----------
            ("GET", ["bots", bot, "digest"]) => crate::digest::read_route(self, bot),
            ("POST", ["bots", bot, "digest"]) => {
                crate::digest::generate_route(self, bot, &request.body)
            }

            // --- dispatches: background work, not a conversation -----------
            ("GET", ["dispatches"]) => {
                let dispatches = use_cases::dispatches(self.store())?;
                Ok(Response::ok(&json!({
                    "dispatches": dispatches.iter().map(|d| self.dispatch_json(d)).collect::<Vec<_>>(),
                })))
            }
            ("POST", ["dispatches"]) => {
                let bot = field(&request.body, "bot")?;
                let project = field(&request.body, "project")?;
                let instruction = field(&request.body, "instruction")?;
                let thread = field_or_empty(&request.body, "thread")?;
                let thread = if thread.trim().is_empty() {
                    None
                } else {
                    Some(thread)
                };
                let issue = field_or_empty(&request.body, "issue")?;
                let issue = if issue.trim().is_empty() {
                    None
                } else {
                    Some(issue)
                };
                let retry = field_or_empty(&request.body, "retry")?;
                let retry_fresh = match retry.as_str() {
                    "" => false,
                    "fresh" => true,
                    _ => return Err(monkey_domain::DomainError::Invalid(
                        "retry must be \"fresh\" when supplied".to_string(),
                    ).into()),
                };
                // A dispatch names the bot as an engine agent, so the
                // definition is rewritten from the record first. Cheap, and it
                // cannot go stale behind a bot created after boot.
                if let Some(omp) = self.current_omp() {
                    crate::bots::project(self.store(), &omp);
                }
                let dispatch = self.dispatches.start_with_retry(
                    &bot,
                    &project,
                    &instruction,
                    thread.as_deref(),
                    issue.as_deref(),
                    retry_fresh,
                )?;
                Ok(Response::json(201, &self.dispatch_json(&dispatch)))
            }
            ("GET", ["dispatches", dispatch]) => {
                let found = use_cases::dispatch(self.store(), dispatch)?;
                Ok(Response::ok(&self.dispatch_json(&found)))
            }
            ("POST", ["dispatches", dispatch, "steer"]) => {
                let text = field(&request.body, "text")?;
                self.dispatches.steer(dispatch, &text)?;
                let found = use_cases::dispatch(self.store(), dispatch)?;
                Ok(Response::ok(&self.dispatch_json(&found)))
            }
            ("POST", ["dispatches", dispatch, "cancel"]) => {
                let reason = field_or_empty(&request.body, "reason")?;
                let cancelled = self.dispatches.cancel(dispatch, &reason)?;
                Ok(Response::ok(&self.dispatch_json(&cancelled)))
            }
            ("POST", ["dispatches", dispatch, "apply"]) => {
                let landed =
                    use_cases::apply_dispatch(self.store(), &crate::landing::GitLanding, dispatch)?;
                Ok(Response::ok(&self.dispatch_json(&landed)))
            }
            ("POST", ["dispatches", dispatch, "pull"]) => {
                let landed = use_cases::open_dispatch_pull(
                    self.store(),
                    &*self.clock,
                    &crate::landing::GitLanding,
                    dispatch,
                )?;
                Ok(Response::ok(&self.dispatch_json(&landed)))
            }
            // What a dispatch's branch changed, for a reader deciding whether
            // to land it. Reads only: nothing is copied, pushed or committed.
            ("GET", ["dispatches", dispatch, "files"]) => {
                let read =
                    use_cases::dispatch_changes(self.store(), &crate::landing::GitLanding, dispatch)?;
                Ok(Response::ok(&json!({
                    "dispatch": read.dispatch.id().as_str(),
                    "branch": read.branch,
                    "base": read.base,
                    "changes": read.changes.iter().map(|change| json!({
                        "status": change.status,
                        "path": change.path,
                        "from": change.from,
                    })).collect::<Vec<_>>(),
                })))
            }
            ("GET", ["dispatches", dispatch, "diff"]) => {
                let read =
                    use_cases::dispatch_diff(self.store(), &crate::landing::GitLanding, dispatch)?;
                Ok(Response::ok(&json!({
                    "dispatch": read.dispatch.id().as_str(),
                    "branch": read.branch,
                    "base": read.base,
                    "diff": read.text,
                    "truncated": read.truncated,
                })))
            }
            // The before/after evidence a settled dispatch carries: the list,
            // one item (with base64 bytes for an image artifact), or the image
            // itself. Paths stay inside this dispatch's evidence directory.
            ("GET", ["dispatches", dispatch, "evidence"]) => {
                let found = use_cases::dispatch(self.store(), dispatch)?;
                Ok(Response::ok(&evidence_list_json(self.store.root(), &found)))
            }
            ("GET", ["dispatches", dispatch, "evidence", index]) => {
                let found = use_cases::dispatch(self.store(), dispatch)?;
                let index = evidence_index(index)?;
                Ok(Response::ok(&evidence_item_json(
                    self.store.root(),
                    &found,
                    index,
                )?))
            }
            ("GET", ["dispatches", dispatch, "evidence", index, "raw"]) => {
                let found = use_cases::dispatch(self.store(), dispatch)?;
                let index = evidence_index(index)?;
                let (bytes, content_type) = evidence_raw(self.store.root(), &found, index)?;
                Ok(Response::bytes(200, bytes, content_type))
            }

            // --- bots -----------------------------------------------------
            ("GET", ["bots"]) => {
                let bots = use_cases::bots(self.store())?;
                let bots = bots
                    .iter()
                    .map(|bot| self.bot_summary_json(bot))
                    .collect::<Result<Vec<_>, UseCaseError>>()?;
                Ok(Response::ok(&json!({ "bots": bots })))
            }
            ("POST", ["bots"]) => {
                let name = field(&request.body, "name")?;
                let charter = field(&request.body, "charter")?;
                let kind = match field_or_empty(&request.body, "kind")? {
                    named if named.is_empty() => BotKind::Specialist,
                    named => BotKind::parse(&named).ok_or_else(|| {
                        invalid(format!(
                            "kind must be root, project or specialist, not {named:?}"
                        ))
                    })?,
                };
                let bot = use_cases::create_bot(self.store(), &*self.clock, &name, kind, &charter)?;
                if let Some(omp) = self.current_omp() {
                    crate::bots::project(self.store(), &omp);
                }
                // The bot exists now; the picture lands when it lands. A slow
                // generation can never overwrite a newer avatar (the store
                // matches it against the record it started from).
                self.draw_avatar_in_background(bot.id().clone());
                Ok(Response::json(201, &self.bot_json(&bot)?))
            }
            ("GET", ["bots", bot]) => {
                let bot = use_cases::bot(self.store(), bot)?;
                Ok(Response::ok(&self.bot_json(&bot)?))
            }
            ("GET", ["bots", bot, "inbox"]) => {
                let inbox = use_cases::bot_inbox(self.store(), bot)?;
                let proposals = self.store().proposals(inbox.bot.id())?;
                Ok(Response::ok(&bot_inbox_json(
                    &inbox,
                    &proposals,
                    self.store.root(),
                )))
            }
            ("GET", ["bots", bot, "inbox", "wait"]) => {
                let found = use_cases::bot(self.store(), bot)?;
                let timeout_ms = inbox_wait_timeout(query)?;
                let since = query_param(query, "since");
                let outcome = match self.store.changes().wait(
                    found.id().as_str(),
                    since.as_deref(),
                    timeout_ms,
                    disconnected,
                ) {
                    Ok(outcome) => outcome,
                    Err(InboxWaitError::MalformedCursor) => {
                        return Err(invalid("\"since\" must be an inbox cursor"));
                    }
                    Err(InboxWaitError::Capacity) => {
                        return Ok(Response::error(
                            503,
                            "inbox wait capacity reached; retry shortly",
                        ));
                    }
                };
                Ok(Response::ok(&json!({
                    "bot": found.id().as_str(),
                    "cursor": outcome.cursor,
                    "reason": outcome.reason.as_str(),
                    "timeout_ms": outcome.timeout_ms,
                })))
            }
            ("POST", ["bots", bot, "inbox", "completions", dispatch, "ack"]) => {
                let revision = ack_revision(&request.body)?;
                match use_cases::acknowledge_completion(
                    self.store(),
                    &*self.clock,
                    bot,
                    dispatch,
                    revision,
                )? {
                    use_cases::AcknowledgedCompletion::Acknowledged(ack)
                    | use_cases::AcknowledgedCompletion::AlreadyAcknowledged(ack) => {
                        Ok(Response::ok(&ack_json(&ack)))
                    }
                    use_cases::AcknowledgedCompletion::Stale { current_revision } => {
                        Ok(Response::error(
                            409,
                            format!(
                                "completion revision is now {current_revision}; observed revision {revision} is stale"
                            ),
                        ))
                    }
                    use_cases::AcknowledgedCompletion::NotSettled { state } => Ok(Response::error(
                        409,
                        format!(
                            "dispatch {dispatch} is {}; only settled completions can be acknowledged",
                            state.as_str()
                        ),
                    )),
                }
            }
            ("GET", ["bots", bot, "avatar"]) => {
                let current = avatar::avatar_bytes(self.store(), bot)?;
                Ok(Response::bytes(
                    200,
                    current.1,
                    avatar_content_type(current.0.file()),
                ))
            }
            ("POST", ["bots", bot, "avatar"]) => {
                match avatar::generate_avatar(self.store(), &*self.clock, &*self.image, bot)? {
                    avatar::AvatarGeneration::Written(record) => Ok(Response::json(
                        201,
                        &json!({ "avatar": avatar_json(bot, &record) }),
                    )),
                    avatar::AvatarGeneration::Superseded => Ok(Response::error(
                        409,
                        "the bot's avatar changed while this one was being drawn; nothing was written",
                    )),
                }
            }
            ("DELETE", ["bots", bot, "avatar"]) => {
                avatar::clear_avatar(self.store(), bot)?;
                Ok(Response::ok(&json!({ "avatar": Value::Null })))
            }
            ("GET", ["bots", bot, "threads"]) => {
                let bot = use_cases::bot(self.store(), bot)?;
                Ok(Response::ok(&json!({
                    "threads": self.threads_json(&bot)?.iter().map(|(thread, _)| json!({
                        "id": thread.id().as_str(),
                        "project": thread.project().map(|project| project.as_str()),
                        "session": thread.session_id().as_str(),
                        "unread": thread.is_unread(),
                        "unread_count": thread.unread_count(),
                    })).collect::<Vec<_>>(),
                })))
            }
            ("POST", ["bots", bot, "threads"]) => {
                let project = field_or_empty(&request.body, "project")?;
                let project = if project.trim().is_empty() {
                    None
                } else {
                    Some(project)
                };
                let thread =
                    use_cases::start_thread(self.store(), &*self.clock, bot, project.as_deref())?;
                Ok(Response::json(
                    201,
                    &json!({
                        "id": thread.id().as_str(),
                        "bot": thread.bot().as_str(),
                        "project": thread.project().map(|project| project.as_str()),
                        "session": thread.session_id().as_str(),
                        "unread": false,
                        "unread_count": 0,
                    }),
                ))
            }
            ("POST", ["bots", bot, "threads", thread, "seen"]) => {
                let bot = use_cases::bot(self.store(), bot)?;
                let entry = seen_entry(&request.body)?;
                let found = use_cases::mark_thread_seen(
                    self.store(),
                    bot.id().as_str(),
                    thread,
                    entry.as_deref(),
                )?;
                Ok(Response::ok(&seen_json(&found)))
            }
            ("GET", ["bots", bot, "threads", thread]) => {
                let bot = use_cases::bot(self.store(), bot)?;
                let found = use_cases::thread(self.store(), bot.id().as_str(), thread)?;
                let asks = use_cases::asks(self.store(), bot.id().as_str(), thread)?;
                let proposals = self.store().proposals(bot.id())?;
                Ok(Response::ok(&json!({
                    "id": found.id().as_str(),
                    "bot": found.bot().as_str(),
                    "project": found.project().map(|project| project.as_str()),
                    "session": found.session_id().as_str(),
                    "unread": found.is_unread(),
                    "unread_count": found.unread_count(),
                    "entries": found.entries().iter().map(entry_json).collect::<Vec<_>>(),
                    "cost": use_cases::cost(self.store(), bot.id().as_str(), thread)?
                        .map(cost_json),
                    "asks": asks.iter().map(|ask| ask_with_proposal(ask, &proposals)).collect::<Vec<_>>(),
                    "dispatches": use_cases::dispatches(self.store())?.iter()
                        .filter(|dispatch| use_cases::dispatch_belongs_to_thread(self.store(), dispatch, found.id()))
                        .map(|d| self.dispatch_json(d)).collect::<Vec<_>>(),
                })))
            }
            ("GET", ["bots", bot, "threads", thread, "live"]) => {
                let live = use_cases::live_thread(self.store(), &self.live, bot, thread)?;
                let mut value = live_thread_json(&live);
                let thread = Id::parse(*thread)?;
                value["dispatches"] = json!(
                    use_cases::dispatches(self.store())?
                        .iter()
                        .filter(|dispatch| use_cases::dispatch_belongs_to_thread(self.store(), dispatch, &thread))
                        .map(|d| self.dispatch_json(d))
                        .collect::<Vec<_>>()
                );
                Ok(Response::ok(&value))
            }
            ("POST", ["bots", bot, "threads", thread, "messages"]) => {
                let input = message_input(&request.body)?;
                let routing = self.dispatches.session_routing();
                let options = self.turn_options()?;
                let turn = use_cases::take_turn_live_routed_with_options(
                    self.store(),
                    &*self.engine,
                    &*self.clock,
                    &self.live,
                    &routing,
                    bot,
                    thread,
                    &input,
                    options,
                )?;
                Ok(Response::json(201, &turn_json(&turn)))
            }
            ("GET", ["bots", bot, "threads", thread, "tools", call]) => {
                let bot_id = Id::parse(*bot)?;
                let thread_id = Id::parse(*thread)?;
                if let Some(output) = self.live.tool_output(&bot_id, &thread_id, call) {
                    return Ok(Response::text(200, output));
                }
                match use_cases::tool_entry(self.store(), bot, thread, call)? {
                    Some(entry) => Ok(Response::json(
                        410,
                        &json!({
                            "error": "the turn settled: the store holds this call's output",
                            "settled": true,
                            "entry": entry.as_str(),
                            "transcript": format!("/bots/{bot}/threads/{thread}"),
                        }),
                    )),
                    None => Err(StoreError::NotFound {
                        kind: "tool call",
                        id: call.to_string(),
                    }
                    .into()),
                }
            }

            // --- projects (every key kept) --------------------------------
            ("GET", ["projects"]) => {
                let projects = use_cases::projects(self.store())?;
                Ok(Response::ok(&json!({
                    "projects": self.projects_json(&projects)?,
                })))
            }
            ("POST", ["projects"]) => {
                let input: Value = serde_json::from_str(&request.body)
                    .map_err(|_| invalid("body must be JSON"))?;
                let folder = match (input.get("folder"), input.get("repo")) {
                    (Some(Value::String(folder)), None)
                        if std::path::Path::new(folder).is_absolute() =>
                    {
                        let canonical = std::fs::canonicalize(folder)
                            .map_err(|_| invalid("could not resolve project folder"))?;
                        refuse_overlap(self.store(), &canonical)?;
                        folder.clone()
                    }
                    (None, Some(Value::String(repo))) => clone_project(self.store(), repo)?,
                    _ => {
                        return Err(invalid("provide exactly one of an absolute folder or repo"));
                    }
                };
                let project = use_cases::create_project(self.store(), &*self.clock, &folder)?;
                // The project's bot exists now, so its agent definition does
                // too: a dispatch must never name a bot the engine cannot find.
                if let Some(omp) = self.current_omp() {
                    crate::bots::project(self.store(), &omp);
                }
                // A project's own bot is created with it, so it is a new bot and
                // gets its picture the same way any other new bot does.
                self.draw_avatar_in_background(project.default_bot().clone());
                let mut result = self.project_json(&project)?;
                result["folder"] = json!(folder);
                Ok(Response::json(201, &result))
            }
            ("GET", ["projects", id]) => {
                let project = use_cases::project(self.store(), id)?;
                Ok(Response::ok(&self.project_json(&project)?))
            }
            ("GET", ["projects", id, "threads", thread]) => {
                let bot = self.owner_in(id, thread)?;
                let found = use_cases::thread(self.store(), bot.as_str(), thread)?;
                let asks = use_cases::asks(self.store(), bot.as_str(), thread)?;
                Ok(Response::ok(&json!({
                    "entries": found.entries().iter().map(entry_json).collect::<Vec<_>>(),
                    "session": found.session_id().as_str(),
                    "unread": found.is_unread(),
                    "unread_count": found.unread_count(),
                    "cost": use_cases::cost(self.store(), bot.as_str(), thread)?.map(cost_json),
                    "asks": asks.iter().map(ask_json).collect::<Vec<_>>(),
                })))
            }
            ("POST", ["projects", id, "threads", thread, "seen"]) => {
                let bot = self.owner_in(id, thread)?;
                let entry = seen_entry(&request.body)?;
                let found = use_cases::mark_thread_seen(
                    self.store(),
                    bot.as_str(),
                    thread,
                    entry.as_deref(),
                )?;
                Ok(Response::ok(&seen_json(&found)))
            }
            ("POST", ["projects", id, "threads", thread, "messages"]) => {
                let input = message_input(&request.body)?;
                let bot = self.owner_in(id, thread)?;
                let routing = self.dispatches.session_routing();
                let options = self.turn_options()?;
                let turn = use_cases::take_turn_live_routed_with_options(
                    self.store(),
                    &*self.engine,
                    &*self.clock,
                    &self.live,
                    &routing,
                    bot.as_str(),
                    thread,
                    &input,
                    options,
                )?;
                Ok(Response::json(201, &turn_json(&turn)))
            }
            ("GET", ["projects", id, "threads", thread, "tools", call]) => {
                let bot = self.owner_in(id, thread)?;
                let bot_id = bot.clone();
                let thread_id = Id::parse(*thread)?;
                if let Some(output) = self.live.tool_output(&bot_id, &thread_id, call) {
                    return Ok(Response::text(200, output));
                }
                match use_cases::tool_entry(self.store(), bot.as_str(), thread, call)? {
                    Some(entry) => Ok(Response::json(
                        410,
                        &json!({
                            "error": "the turn settled: the store holds this call's output",
                            "settled": true,
                            "entry": entry.as_str(),
                            "transcript": format!("/projects/{id}/threads/{thread}"),
                        }),
                    )),
                    None => Err(StoreError::NotFound {
                        kind: "tool call",
                        id: call.to_string(),
                    }
                    .into()),
                }
            }
            ("GET", ["projects", id, "threads", thread, "asks"]) => {
                let bot = self.owner_in(id, thread)?;
                let asks = use_cases::asks(self.store(), bot.as_str(), thread)?;
                Ok(Response::ok(&json!({
                    "asks": asks.iter().map(ask_json).collect::<Vec<_>>(),
                })))
            }
            ("POST", ["projects", id, "threads", thread, "asks", ask]) => {
                let bot = self.owner_in(id, thread)?;
                self.answer_with(&request.body, bot.as_str(), thread, ask)
            }

            // --- asks -----------------------------------------------------
            ("GET", ["asks"]) => {
                let open = use_cases::open_asks(self.store())?;
                let mut proposals = std::collections::HashMap::new();
                for item in &open {
                    if !proposals.contains_key(&item.bot) {
                        proposals.insert(item.bot.clone(), self.store().proposals(&item.bot)?);
                    }
                }
                Ok(Response::ok(&json!({
                    "asks": open.iter().map(|item| {
                        open_ask_with_proposal(item, proposals.get(&item.bot).map(Vec::as_slice).unwrap_or(&[]))
                    }).collect::<Vec<_>>(),
                })))
            }
            // The ask names its own thread, so an answer needs no project in the
            // URL: home answers asks in place.
            ("POST", ["asks", ask, "answer"]) => {
                let owner = use_cases::ask_owner(self.store(), ask)?;
                self.answer_with(
                    &request.body,
                    owner.bot.as_str(),
                    owner.thread.as_str(),
                    ask,
                )
            }
            ("GET", ["projects", id, "asks"]) => {
                let asks = use_cases::project_asks(self.store(), id)?;
                Ok(Response::ok(&json!({
                    "open": asks.open.len(),
                    "asks": asks
                        .open
                        .iter()
                        .chain(&asks.resolved)
                        .map(project_ask_json)
                        .collect::<Vec<_>>(),
                })))
            }
            ("POST", ["projects", id, "asks", ask, "answer"]) => {
                let owner = use_cases::ask_thread(self.store(), id, ask)?;
                self.answer_with(
                    &request.body,
                    owner.bot.as_str(),
                    owner.thread.as_str(),
                    ask,
                )
            }

            // --- live -----------------------------------------------------
            ("GET", ["projects", id, "live"]) => {
                let live = use_cases::live_project(self.store(), &self.live, id)?;
                let dispatches = use_cases::dispatches(self.store())?;
                let mut value = live_project_json(&live);
                if let Some(threads) = value["threads"].as_array_mut() {
                    for row in threads {
                        let thread = row["id"].as_str().unwrap_or_default();
                        row["dispatches"] = json!(
                            dispatches
                                .iter()
                                .filter(|dispatch| dispatch
                                    .thread()
                                    .is_some_and(|id| id.as_str() == thread))
                                .map(|d| self.dispatch_json(d))
                                .collect::<Vec<_>>()
                        );
                    }
                }
                Ok(Response::ok(&value))
            }

            // --- issues ---------------------------------------------------
            ("GET", ["issues"]) => Ok(Response::ok(&all_issues_json(
                self.store(),
                &*self.github,
                None,
            )?)),
            ("GET", ["issues", project, issue]) => {
                let found = use_cases::issue(self.store(), project, issue)?;
                Ok(Response::ok(&one_issue_json(
                    self.store(),
                    &*self.github,
                    project,
                    &found,
                )?))
            }
            ("GET", ["bots", bot, "issues"]) => Ok(Response::ok(&all_issues_json(
                self.store(),
                &*self.github,
                Some(bot),
            )?)),
            ("GET", ["projects", id, "issues"]) => Ok(Response::ok(&issues_json(
                self.store(),
                &*self.github,
                id,
                None,
            )?)),
            ("POST", ["projects", id, "issues"]) => self.create_issue_response(id, &request.body),
            ("GET", ["projects", id, "captains", bot, "issues"]) => Ok(Response::ok(
                &issues_json(self.store(), &*self.github, id, Some(bot))?,
            )),
            ("GET", ["projects", id, "issues", issue]) => {
                let found = use_cases::issue(self.store(), id, issue)?;
                Ok(Response::ok(&one_issue_json(
                    self.store(),
                    &*self.github,
                    id,
                    &found,
                )?))
            }
            ("POST", ["projects", id, "issues", issue, "status"]) => {
                self.issue_status_response(id, issue, &request.body)
            }
            ("POST", ["issues", project, issue, "status"]) => {
                self.issue_status_response(project, issue, &request.body)
            }
            ("POST", ["projects", id, "issues", issue, "comments"]) => {
                self.issue_comment_response(id, issue, &request.body)
            }
            ("POST", ["issues", project, issue, "comments"]) => {
                self.issue_comment_response(project, issue, &request.body)
            }
            ("POST", ["projects", id, "issues", issue, "pull"]) => {
                self.issue_pull_response(id, issue, &request.body)
            }
            ("POST", ["issues", project, issue, "pull"]) => {
                self.issue_pull_response(project, issue, &request.body)
            }
            ("POST", ["projects", id, "issues", issue, "assign"]) => {
                self.issue_assign_response(id, issue, &request.body)
            }
            ("POST", ["issues", project, issue, "assign"]) => {
                self.issue_assign_response(project, issue, &request.body)
            }
            ("POST", ["projects", id, "issues", issue, "edit"]) => {
                self.issue_edit_response(id, issue, &request.body)
            }
            ("POST", ["issues", project, issue, "edit"]) => {
                self.issue_edit_response(project, issue, &request.body)
            }

            // --- pull requests --------------------------------------------
            ("GET", ["pulls"]) => {
                let include_closed = match query_param(query, "state")
                    .map(|state| state.trim().to_ascii_lowercase())
                    .filter(|state| !state.is_empty())
                {
                    None => false,
                    Some(state) if state == "open" => false,
                    Some(state) if state == "closed" => true,
                    Some(_) => return Err(invalid("state must be \"open\" or \"closed\"")),
                };
                let scoped = query_param(query, "project")
                    .map(|project| project.trim().to_string())
                    .filter(|project| !project.is_empty());
                let projects = match scoped.as_deref() {
                    Some(project) => vec![use_cases::project(self.store(), project)?],
                    None => use_cases::projects(self.store())?,
                };
                let listing = crate::pull_list::list(
                    self.store.root(),
                    &projects,
                    &*self.github,
                    include_closed,
                    self.clock.now().millis(),
                );
                Ok(Response::ok(&pull_list_json(&listing)))
            }
            ("POST", ["pulls", "get"]) => {
                let pull = pull_ref_of(&request.body)?;
                let overview = prs::overview(&*self.github, &pull)?;
                let mut out = pull_json(&overview);
                out["issues"] = linked_issues_json(self.store(), &overview.url)?;
                Ok(Response::ok(&out))
            }
            ("POST", ["pulls", "checks"]) => {
                let pull = pull_ref_of(&request.body)?;
                let found = prs::checks(&*self.github, &pull)?;
                let mut out = checks_json(&found);
                out["issues"] = linked_issues_json(self.store(), &pull_url_of(&pull))?;
                Ok(Response::ok(&out))
            }
            ("POST", ["pulls", "comments"]) => {
                let pull = pull_ref_of(&request.body)?;
                let found = prs::comments(&*self.github, &pull)?;
                let mut out = comments_json(&found);
                out["issues"] = linked_issues_json(self.store(), &pull_url_of(&pull))?;
                Ok(Response::ok(&out))
            }
            ("POST", ["pulls", "comment"]) => {
                let pull = pull_ref_of(&request.body)?;
                let body = field(&request.body, "body")?;
                let url = prs::comment(&*self.github, &pull, &body)?;
                Ok(Response::json(201, &json!({ "url": url })))
            }
            ("POST", ["pulls", "edit"]) => {
                let pull = pull_ref_of(&request.body)?;
                let value = json_body(&request.body)?;
                let title = value.get("title").and_then(Value::as_str);
                let body = value.get("body").and_then(Value::as_str);
                let updated = prs::edit(&*self.github, &pull, title, body)?;
                let mut out = pull_json(&updated);
                out["issues"] = linked_issues_json(self.store(), &pull_url_of(&pull))?;
                Ok(Response::ok(&out))
            }
            ("POST", ["pulls", "create"]) => {
                let value = json_body(&request.body)?;
                let required = |name: &str| -> Result<String, UseCaseError> {
                    value
                        .get(name)
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|text| !text.is_empty())
                        .map(str::to_string)
                        .ok_or_else(|| invalid(format!("body must include {name:?}")))
                };
                let repo = required("repo")?;
                let title = required("title")?;
                let base = required("base")?;
                let head = required("head")?;
                let body = value
                    .get("body")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let project = value
                    .get("project")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|text| !text.is_empty());
                let issue = value
                    .get("issue")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|text| !text.is_empty());
                let link = match (project, issue) {
                    (Some(project), Some(issue)) => Some(prs::IssueLink {
                        store: self.store(),
                        project,
                        issue,
                    }),
                    (None, None) => None,
                    _ => return Err(invalid("linking an issue needs both project and issue")),
                };
                let created = prs::create(&*self.github, &repo, &title, &body, &base, &head, link)?;
                let mut out = pull_json(&created.pull);
                out["linked_issue"] = json!(
                    created
                        .linked_issue
                        .as_ref()
                        .map(|issue| issue.id().as_str())
                );
                out["issues"] =
                    linked_issues_json(self.store(), &pull_url_for(&created.pull.repo, created.pull.number))?;
                Ok(Response::json(201, &out))
            }

            ("GET", ["config"]) => Ok(crate::onboarding::config(self)),

            // --- routines and plans --------------------------------------
            ("GET", ["projects", id, "routines"]) => {
                let routines = use_cases::routines(self.store(), id)?;
                Ok(Response::ok(&json!({
                    "routines": routines.iter().map(routine_json).collect::<Vec<_>>(),
                })))
            }
            ("POST", ["projects", id, "routines"]) => {
                let body: Value = serde_json::from_str(&request.body)
                    .map_err(|_| invalid("body must be a JSON routine"))?;
                let name = body
                    .get("name")
                    .and_then(Value::as_str)
                    .ok_or_else(|| invalid("body must include \"name\""))?;
                let every_secs = body
                    .get("every_secs")
                    .and_then(Value::as_u64)
                    .ok_or_else(|| invalid("body must include a numeric \"every_secs\""))?;
                let prompt = body
                    .get("prompt")
                    .and_then(Value::as_str)
                    .ok_or_else(|| invalid("body must include \"prompt\""))?;
                let routine = use_cases::add_routine(self.store(), id, name, every_secs, prompt)?;
                Ok(Response::json(201, &routine_json(&routine)))
            }
            ("GET", ["projects", id, "plans"]) => {
                let plans = use_cases::plans(self.store(), id)?;
                Ok(Response::ok(&json!({
                    "plans": plans.iter().map(plan_summary_json).collect::<Vec<_>>(),
                })))
            }
            ("POST", ["projects", id, "plans"]) => {
                let title = field(&request.body, "title")?;
                let markdown = field(&request.body, "markdown")?;
                let plan = use_cases::save_plan(self.store(), &*self.clock, id, &title, &markdown)?;
                Ok(Response::json(201, &plan_json(&plan)))
            }
            ("GET", ["projects", id, "plans", plan]) => {
                let plan = use_cases::plan(self.store(), id, plan)?;
                Ok(Response::ok(&plan_json(&plan)))
            }
            ("POST", ["projects", id, "plans", plan, "versions"]) => {
                let markdown = field(&request.body, "markdown")?;
                let plan = use_cases::revise_plan(self.store(), id, plan, &markdown)?;
                Ok(Response::json(201, &plan_json(&plan)))
            }
            ("POST", ["projects", id, "plans", plan, "approve"]) => {
                let plan = use_cases::approve_plan(self.store(), id, plan)?;
                Ok(Response::ok(&plan_json(&plan)))
            }
            ("GET", ["projects", id, "plans", plan, "annotations"]) => {
                let plan = use_cases::plan(self.store(), id, plan)?;
                Ok(Response::ok(&json!({
                    "annotations": plan.annotations().iter().map(annotation_json).collect::<Vec<_>>(),
                })))
            }
            ("POST", ["projects", id, "plans", plan, "annotations"]) => {
                let body: Value = serde_json::from_str(&request.body)
                    .map_err(|_| invalid("body must be a JSON annotation"))?;
                let anchor = body
                    .get("anchor")
                    .and_then(Value::as_str)
                    .ok_or_else(|| invalid("body must include \"anchor\""))?;
                let kind = kind_of(
                    body.get("kind")
                        .and_then(Value::as_str)
                        .ok_or_else(|| invalid("body must include \"kind\""))?,
                )?;
                let text = body
                    .get("body")
                    .and_then(Value::as_str)
                    .ok_or_else(|| invalid("body must include \"body\""))?;
                let replacement = body.get("replacement").and_then(Value::as_str);
                let annotation = use_cases::annotate_plan(
                    self.store(),
                    &*self.clock,
                    id,
                    plan,
                    anchor,
                    kind,
                    text,
                    replacement,
                )?;
                Ok(Response::json(201, &annotation_json(&annotation)))
            }
            // The rules a turn is built from, for the CLI and for a person who
            // wants to see exactly what the model reads.
            ("POST", ["bots", bot, "rules"]) => {
                let project = field_or_empty(&request.body, "project")?;
                let project = (!project.trim().is_empty()).then_some(project);
                let rules = use_cases::rules(self.store(), bot, project.as_deref())?;
                Ok(Response::ok(&rules_json(&rules)))
            }
            // The person's explicit write of this bot's AGENTS.md. Creating a
            // bot leaves an existing file alone; this route is how they set it.
            ("POST", ["bots", bot, "agents"]) => {
                let text = field(&request.body, "text")?;
                use_cases::set_bot_agents(self.store(), bot, &text)?;
                if let Some(omp) = self.current_omp() {
                    crate::bots::project(self.store(), &omp);
                }
                let rules = use_cases::rules(self.store(), bot, None)?;
                Ok(Response::ok(&rules_json(&rules)))
            }
            _ => Ok(Response::error(
                404,
                format!("{method} {} is not a route", request.path),
            )),
        }
    }

    fn create_issue_response(&self, project: &str, body: &str) -> Result<Response, UseCaseError> {
        let value = json_body(body)?;
        let title = required_text(&value, "title")?;
        let description = description_from_value(&value)?.unwrap_or_default();
        let stored = use_cases::project(self.store(), project)?;
        let bot = match optional_string(&value, "bot")? {
            Some(named) if !named.trim().is_empty() => named,
            _ => stored.default_bot().to_string(),
        };
        let mut new = use_cases::NewIssue::new(title, description);
        new.status = status_from_value(&value)?.unwrap_or(IssueStatus::Todo);
        new.external_ticket = match optional_string(&value, "external_ticket")? {
            Some(ticket) => Some(ticket),
            None => optional_string(&value, "external")?,
        };
        new.priority = priority_change(&value)?.flatten();
        new.labels = string_array(&value, "labels")?.unwrap_or_default();
        new.assignee = optional_string(&value, "assignee")?;
        new.pull_request = optional_string(&value, "pull_request")?;
        new.dispatch = optional_string(&value, "dispatch")?;
        new.thread = optional_string(&value, "thread")?;
        let issue = use_cases::file_issue_with(self.store(), &*self.clock, project, &bot, new)?;
        Ok(Response::json(
            201,
            &one_issue_json(self.store(), &*self.github, project, &issue)?,
        ))
    }

    fn issue_edit_response(
        &self,
        project: &str,
        issue: &str,
        body: &str,
    ) -> Result<Response, UseCaseError> {
        let value = json_body(body)?;
        let changes = issue_changes_from_value(&value)?;
        let found = use_cases::update_issue(self.store(), &*self.clock, project, issue, &changes)?;
        Ok(Response::ok(&one_issue_json(
            self.store(),
            &*self.github,
            project,
            &found,
        )?))
    }

    fn issue_status_response(
        &self,
        project: &str,
        issue: &str,
        body: &str,
    ) -> Result<Response, UseCaseError> {
        let value = json_body(body)?;
        let status =
            status_from_value(&value)?.ok_or_else(|| invalid("body must include \"status\""))?;
        let found = use_cases::set_issue_status(self.store(), &*self.clock, project, issue, status)?;
        Ok(Response::ok(&one_issue_json(
            self.store(),
            &*self.github,
            project,
            &found,
        )?))
    }

    fn issue_comment_response(
        &self,
        project: &str,
        issue: &str,
        body: &str,
    ) -> Result<Response, UseCaseError> {
        let value = json_body(body)?;
        let text = required_text(&value, "body")?;
        let bot = required_text(&value, "bot")?;
        let found = use_cases::comment_on_issue(
            self.store(),
            &*self.clock,
            project,
            issue,
            &bot,
            &text,
        )?;
        Ok(Response::json(
            201,
            &one_issue_json(self.store(), &*self.github, project, &found)?,
        ))
    }

    fn issue_pull_response(
        &self,
        project: &str,
        issue: &str,
        body: &str,
    ) -> Result<Response, UseCaseError> {
        let value = json_body(body)?;
        let url = required_text(&value, "url")?;
        let found = use_cases::link_issue_pull_request(self.store(), project, issue, &url)?;
        Ok(Response::ok(&one_issue_json(
            self.store(),
            &*self.github,
            project,
            &found,
        )?))
    }

    fn issue_assign_response(
        &self,
        project: &str,
        issue: &str,
        body: &str,
    ) -> Result<Response, UseCaseError> {
        let value = json_body(body)?;
        let bot = required_text(&value, "bot")?;
        let found = use_cases::assign_issue(self.store(), project, issue, &bot)?;
        Ok(Response::ok(&one_issue_json(
            self.store(),
            &*self.github,
            project,
            &found,
        )?))
    }

    /// Answers or declines an ask, the same path the command line takes.
    fn answer_with(
        &self,
        body: &str,
        bot: &str,
        thread: &str,
        ask: &str,
    ) -> Result<Response, UseCaseError> {
        let value: Value = serde_json::from_str(body).map_err(|_| invalid("body must be JSON"))?;
        let answered = if value
            .get("decline")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            use_cases::decline_ask(self.store(), &*self.engine, &*self.clock, bot, thread, ask)?
        } else {
            let answer = value
                .get("answer")
                .and_then(Value::as_str)
                .ok_or_else(|| invalid("body must include \"answer\" or \"decline\""))?;
            use_cases::answer_ask(
                self.store(),
                &*self.engine,
                &*self.clock,
                bot,
                thread,
                ask,
                answer,
            )?
        };
        let proposals = self.store().proposals(&Id::parse(bot)?)?;
        if let Some(proposal) = proposals.iter().find(|proposal| {
            proposal.ask() == answered.id()
                && proposal.state() == monkey_domain::ProposalState::Accepted
        }) {
            if let Some(omp) = self.current_omp() {
                crate::bots::project(self.store(), &omp);
            }
            if self.store().avatar(proposal.id())?.is_none() {
                self.draw_avatar_in_background(proposal.id().clone());
            }
        }
        Ok(Response::ok(&ask_with_proposal(&answered, &proposals)))
    }

    /// The bot that owns one thread of a project.
    fn owner_in(&self, project: &str, thread: &str) -> Result<Id, UseCaseError> {
        let id = Id::parse(project)?;
        let thread = Id::parse(thread)?;
        for entry in self.store.roster(&id)? {
            if entry.thread == thread {
                return Ok(entry.bot);
            }
        }
        Err(StoreError::NotFound {
            kind: "thread",
            id: thread.to_string(),
        }
        .into())
    }

    fn projects_json(&self, projects: &[Project]) -> Result<Vec<Value>, UseCaseError> {
        projects
            .iter()
            .map(|project| self.project_json(project))
            .collect()
    }

    /// A project as the window reads it: the keys it has always had, filled from
    /// the bots that act here now.
    fn project_json(&self, project: &Project) -> Result<Value, UseCaseError> {
        let first = self
            .store
            .roster(project.id())?
            .into_iter()
            .find(|entry| &entry.bot == project.default_bot())
            .map(|entry| entry.thread.to_string())
            .unwrap_or_default();
        let mut captains = Vec::new();
        for bot in project.bots() {
            let record = use_cases::bot(self.store(), bot.as_str())?;
            let mut threads = Vec::new();
            for entry in self.store.roster(project.id())? {
                if &entry.bot != bot {
                    continue;
                }
                let thread = use_cases::thread(self.store(), bot.as_str(), entry.thread.as_str())?;
                threads.push(thread_json(&thread));
            }
            captains.push(json!({
                "id": record.id().as_str(),
                "name": record.name(),
                "kind": record.kind().as_str(),
                "avatar": self.avatar_ref(record.id())?,
                "threads": threads,
            }));
        }
        Ok(json!({
            "id": project.id().as_str(),
            "name": project.name(),
            "roots": project.roots(),
            "created": stamp_to_string(project.created()),
            "thread": first,
            "captains": captains,
            "bots": project.bots().iter().map(|bot| bot.as_str()).collect::<Vec<_>>(),
        }))
    }

    /// The fact of an avatar, never its bytes: whether there is one and where to
    /// fetch it. One poll of every bot stays cheap.
    fn avatar_ref(&self, bot: &Id) -> Result<Value, UseCaseError> {
        Ok(match self.store.avatar(bot)? {
            Some(record) => avatar_json(bot.as_str(), &record),
            None => Value::Null,
        })
    }

    fn bot_summary_json(&self, bot: &Bot) -> Result<Value, UseCaseError> {
        let catch_up = self.store.catch_up(bot.id()).ok().flatten();
        Ok(json!({
            "id": bot.id().as_str(),
            "name": bot.name(),
            "kind": bot.kind().as_str(),
            "charter": bot.charter(),
            "avatar": self.avatar_ref(bot.id())?,
            "catch_up": catch_up.as_ref().map(|known| known.text.clone()),
            "updated_at": catch_up.and_then(|known| known.at).map(stamp_to_string),
        }))
    }

    fn bot_json(&self, bot: &Bot) -> Result<Value, UseCaseError> {
        let threads = self.threads_json(bot)?;
        let mut value = self.bot_summary_json(bot)?;
        value["threads"] = json!(
            threads
                .iter()
                .map(|(thread, _)| thread_json(thread))
                .collect::<Vec<_>>()
        );
        value["rules"] = json!(rules_json(&self.store.rules(bot, None)?));
        let dispatches = use_cases::dispatches(self.store())?;
        value["dispatches"] = json!(
            dispatches
                .iter()
                .filter(|dispatch| dispatch.bot() == bot.id())
                .map(|d| self.dispatch_json(d))
                .collect::<Vec<_>>()
        );
        Ok(value)
    }

    fn dispatch_json(&self, dispatch: &monkey_domain::Dispatch) -> Value {
        let mut value = dispatch_json(dispatch, self.store.root());
        let progress = if dispatch.state().is_terminal() {
            None
        } else {
            self.dispatches.progress(dispatch.id().as_str())
        };
        value["progress"] = match progress {
            Some(progress) => {
                json!({"text": progress.text, "tools": progress.tools.iter().map(|tool| json!({"call": tool.call, "name": tool.name})).collect::<Vec<_>>()})
            }
            None => Value::Null,
        };
        value
    }

    /// Every thread a bot owns, with the project it runs in.
    fn threads_json(&self, bot: &Bot) -> Result<Vec<(Thread, Option<Project>)>, UseCaseError> {
        let mut out = Vec::new();
        for named in self.store.threads()? {
            if &named.bot != bot.id() {
                continue;
            }
            let thread = self.store.thread(bot.id(), &named.thread)?;
            let project = match thread.project() {
                Some(project) => Some(self.store.project(project)?),
                None => None,
            };
            out.push((thread, project));
        }
        Ok(out)
    }

    /// Draws one avatar off the request's thread, when this install has an image
    /// endpoint at all. The bot is already created and readable without one.
    fn draw_avatar_in_background(&self, bot: Id) {
        if crate::config::ImageConfig::load(self.store.root())
            .ok()
            .flatten()
            .is_none()
        {
            return;
        }
        let Some(guard) = self.dispatches.drain().enter() else {
            eprintln!("monkeyd: avatar generation deferred while daemon is restarting");
            return;
        };
        let store = Arc::clone(&self.store);
        let clock = Arc::clone(&self.clock);
        let image = Arc::clone(&self.image);
        thread::spawn(move || {
            let _guard = guard;
            let store = &*store as &dyn ProjectStore;
            if let Err(error) = avatar::generate_avatar(store, &*clock, &*image, bot.as_str()) {
                eprintln!("monkeyd: the avatar for {bot} was not drawn: {error}");
            }
        });
    }
}

fn failure(error: UseCaseError) -> Response {
    let status = match &error {
        UseCaseError::Domain(_) => 400,
        UseCaseError::Store(store) => match store {
            StoreError::NotFound { .. } => 404,
            StoreError::AlreadyExists { .. } => 409,
            StoreError::Invalid { .. } => 500,
            StoreError::Failed(_) => 500,
        },
        UseCaseError::Model(model) => match model {
            ModelError::Unconfigured(_) => 503,
            _ => 502,
        },
        UseCaseError::Engine(engine) => match engine {
            EngineError::Unconfigured(_) | EngineError::Unavailable { .. } => 503,
            EngineError::Unsupported(_) => 501,
            _ => 502,
        },
        // An install with no image endpoint is not a broken service: the route
        // that asked for an avatar says so, plainly, and nothing else changes.
        UseCaseError::Image(image) => match image {
            ImageError::Unconfigured(_) => 409,
            _ => 502,
        },
        UseCaseError::Digest(digest) => match digest {
            monkey_app::DigestError::Model(ModelError::Unconfigured(_)) => 409,
            _ => 502,
        },
        UseCaseError::Landing(_) => 409,
        UseCaseError::GitHub(github) => match github {
            GitHubError::NotFound => 404,
            GitHubError::GhMissing | GitHubError::NotLoggedIn => 503,
            GitHubError::Refused(_) => 502,
        },
        UseCaseError::Attachment(attachment) => match attachment {
            AttachmentError::Store { .. } => 500,
            _ => 400,
        },
    };
    Response::error(status, error.to_string())
}

/// A request the daemon could not read: the caller's mistake, answered as 400,
/// not a fault in the store.
fn invalid(message: impl Into<String>) -> UseCaseError {
    UseCaseError::Domain(monkey_domain::DomainError::Invalid(message.into()))
}

fn json_body(body: &str) -> Result<Value, UseCaseError> {
    serde_json::from_str(body).map_err(|_| invalid("body must be JSON"))
}

fn pull_ref_of(body: &str) -> Result<prs::PullRef, UseCaseError> {
    let value = json_body(body)?;
    let text = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
    };
    let number = value.get("number").and_then(Value::as_u64);
    prs::pull_ref(text("repo"), number, text("url"))
}

pub(crate) fn pull_json(pull: &PullOverview) -> Value {
    json!({
        "repo": pull.repo,
        "number": pull.number,
        "title": pull.title,
        "state": pull.state,
        "draft": pull.draft,
        "url": pull.url,
        "base": pull.base,
        "head": pull.head,
        "mergeable": pull.mergeable,
        "review_decision": pull.review_decision,
        "approvals": pull.approvals,
        "additions": pull.additions,
        "deletions": pull.deletions,
        "body": pull.body,
    })
}

pub(crate) fn pull_list_json(listing: &crate::pull_list::Listing) -> Value {
    let pulls: Vec<Value> = listing
        .pulls
        .iter()
        .map(|(pull, projects)| {
            json!({
                "repo": pull.repo,
                "projects": projects,
                "number": pull.number,
                "title": pull.title,
                "state": pull.state,
                "draft": pull.draft,
                "url": pull.url,
                "author": pull.author,
                "base": pull.base,
                "head": pull.head,
                "additions": pull.additions,
                "deletions": pull.deletions,
                "created_at": pull.created_at,
                "updated_at": pull.updated_at,
                "verdict": pull.verdict,
                "checks_total": pull.total_checks,
                "readable": true,
                "error": Value::Null,
            })
        })
        .collect();
    let repos: Vec<Value> = listing
        .repos
        .iter()
        .map(|repo| {
            let (readable, error) = match &repo.rows {
                Ok(_) => (true, Value::Null),
                Err(error) => (false, json!(error)),
            };
            json!({
                "repo": repo.repo,
                "projects": repo.projects,
                "readable": readable,
                "error": error,
                "fetched_at": stamp_to_string(monkey_domain::Timestamp::from_millis(repo.fetched_ms)),
            })
        })
        .collect();
    json!({
        "pulls": pulls,
        "repos": repos,
        "cached": listing.cached,
        "fetched_at": stamp_to_string(monkey_domain::Timestamp::from_millis(listing.fetched_ms)),
        "ttl_secs": crate::pull_list::TTL.as_secs(),
        "bounds": {
            "open_per_repo": monkey_app::PULL_LIST_OPEN_LIMIT,
            "closed_per_repo": monkey_app::PULL_LIST_CLOSED_LIMIT,
        },
    })
}

fn inbox_wait_timeout(query: Option<&str>) -> Result<u64, UseCaseError> {
    match query_param(query, "timeout_ms") {
        None => Ok(monkey_app::INBOX_WAIT_DEFAULT_TIMEOUT_MS),
        Some(value) => value
            .parse::<u64>()
            .map(|value| value.min(monkey_app::INBOX_WAIT_MAX_TIMEOUT_MS))
            .map_err(|_| invalid("\"timeout_ms\" must be a non-negative integer")),
    }
}

fn query_param(query: Option<&str>, name: &str) -> Option<String> {
    let query = query?;
    for pair in query.split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        if percent_decode(key) == name {
            return Some(percent_decode(value));
        }
    }
    None
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let hex = |byte: u8| match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    };
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            b'%' if index + 2 < bytes.len() => {
                match (hex(bytes[index + 1]), hex(bytes[index + 2])) {
                    (Some(high), Some(low)) => {
                        out.push(high * 16 + low);
                        index += 3;
                    }
                    _ => {
                        out.push(bytes[index]);
                        index += 1;
                    }
                }
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

fn check_json(check: &CheckItem) -> Value {
    json!({
        "name": check.name,
        "status": check.status,
        "conclusion": check.conclusion,
        "url": check.url,
    })
}

pub(crate) fn checks_json(checks: &PullChecks) -> Value {
    json!({
        "repo": checks.repo,
        "number": checks.number,
        "verdict": checks.verdict,
        "total": checks.total,
        "failing": checks.failing.iter().map(check_json).collect::<Vec<_>>(),
        "pending": checks.pending.iter().map(check_json).collect::<Vec<_>>(),
    })
}

pub(crate) fn comments_json(comments: &PullComments) -> Value {
    json!({
        "repo": comments.repo,
        "number": comments.number,
        "comments": comments.comments.iter().map(|comment| json!({
            "id": comment.id,
            "kind": comment.kind,
            "author": comment.author,
            "body": comment.body,
            "created_at": comment.created_at,
            "path": comment.path,
            "line": comment.line,
            "resolved": comment.resolved,
        })).collect::<Vec<_>>(),
    })
}

/// One message body: the text, optional attachments, and an optional entry in
/// the same thread it replies to. Sending text with no new fields is the old
/// body unchanged.
fn message_input(body: &str) -> Result<use_cases::MessageInput, UseCaseError> {
    let value = json_body(body)?;
    let object = value
        .as_object()
        .ok_or_else(|| invalid("body must be a JSON object"))?;
    let attachments = match object.get("attachments") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                let fields = item
                    .as_object()
                    .ok_or_else(|| invalid("each attachment must be an object with a \"path\""))?;
                if let Some(key) = fields
                    .keys()
                    .find(|key| key.as_str() != "path" && key.as_str() != "name")
                {
                    return Err(invalid(format!(
                        "unknown attachment field {key:?}; attachments take path and name"
                    )));
                }
                let path = fields
                    .get("path")
                    .and_then(Value::as_str)
                    .filter(|path| !path.trim().is_empty())
                    .ok_or_else(|| invalid("each attachment must include a non-empty \"path\""))?
                    .to_string();
                let name = match fields.get("name") {
                    None | Some(Value::Null) => None,
                    Some(Value::String(name)) if name.trim().is_empty() => None,
                    Some(Value::String(name)) => Some(name.clone()),
                    Some(_) => return Err(invalid("attachment \"name\" must be a string")),
                };
                Ok(AttachmentRequest { path, name })
            })
            .collect::<Result<Vec<_>, UseCaseError>>()?,
        Some(_) => return Err(invalid("\"attachments\" must be an array")),
    };
    let text = match object.get("text") {
        Some(Value::String(text)) => text.clone(),
        None if !attachments.is_empty() => String::new(),
        _ => return Err(invalid("body must include \"text\"")),
    };
    let reply_to = match object.get("reply_to") {
        None | Some(Value::Null) => None,
        Some(Value::String(reply_to)) => Some(reply_to.clone()),
        Some(_) => return Err(invalid("\"reply_to\" must be a string")),
    };
    Ok(use_cases::MessageInput {
        text,
        attachments,
        reply_to,
    })
}

fn field(body: &str, name: &str) -> Result<String, UseCaseError> {
    let value: Value = serde_json::from_str(body).map_err(|_| invalid("body must be JSON"))?;
    value
        .get(name)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| invalid(format!("body must include {name:?}")))
}

fn field_or_empty(body: &str, name: &str) -> Result<String, UseCaseError> {
    let value: Value = serde_json::from_str(body).map_err(|_| invalid("body must be JSON"))?;
    Ok(value
        .get(name)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string())
}

fn kind_of(value: &str) -> Result<AnnotationKind, UseCaseError> {
    match value {
        "comment" => Ok(AnnotationKind::Comment),
        "delete" => Ok(AnnotationKind::Delete),
        "replace" => Ok(AnnotationKind::Replace),
        other => Err(invalid(format!(
            "annotation kind must be comment, delete or replace, not {other:?}"
        ))),
    }
}

fn rules_json(rules: &BotRules) -> Value {
    json!({
        "name": rules.name,
        "kind": rules.kind,
        "scene": monkey_app::prompt::scene(&rules.kind),
        "agents_md": rules.agents_md,
        "charter": rules.charter,
        "rules": rules.rules,
        "crew": rules.crew,
        "notes": rules.notes,
        "agents": rules
            .agents
            .iter()
            .map(|(path, text)| json!({ "path": path, "text": text }))
            .collect::<Vec<_>>(),
    })
}

/// A thread with its entries: the window draws whichever thread is chosen
/// without a second call.
fn thread_json(thread: &Thread) -> Value {
    json!({
        "id": thread.id().as_str(),
        "bot": thread.bot().as_str(),
        "project": thread.project().map(|project| project.as_str()),
        "session": thread.session_id().as_str(),
        "unread": thread.is_unread(),
        "unread_count": thread.unread_count(),
        "entries": thread.entries().iter().map(entry_json).collect::<Vec<_>>(),
    })
}

/// The body a seen mark accepts: empty, or an object naming the last entry the
/// window has shown.
fn seen_entry(body: &str) -> Result<Option<String>, UseCaseError> {
    if body.trim().is_empty() {
        return Ok(None);
    }
    let value: Value = serde_json::from_str(body).map_err(|_| invalid("body must be JSON"))?;
    match value {
        Value::Null => Ok(None),
        Value::Object(map) => match map.get("entry") {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(entry)) => Ok(Some(entry.clone())),
            Some(_) => Err(invalid("\"entry\" must be a string")),
        },
        _ => Err(invalid("body must be a JSON object")),
    }
}

fn seen_json(thread: &Thread) -> Value {
    json!({
        "id": thread.id().as_str(),
        "seen": thread.seen(),
        "unread": thread.is_unread(),
        "unread_count": thread.unread_count(),
    })
}

fn turn_json(turn: &use_cases::Turn) -> Value {
    json!({
        "entries": [entry_json(&turn.message), entry_json(&turn.answer)],
        "asks": turn.asks.iter().map(ask_json).collect::<Vec<_>>(),
        "cost": turn.cost.map(cost_json),
    })
}

fn cost_json(cost: monkey_app::Cost) -> Value {
    json!({
        "usd": cost.usd,
        "tokens": cost.tokens,
        "context_percent": cost.context_percent,
    })
}

fn ask_json(ask: &Ask) -> Value {
    json!({
        "id": ask.id().as_str(),
        "at": stamp_to_string(ask.at()),
        "title": ask.title(),
        "detail": ask.detail(),
        "options": ask.options(),
        "resolution": ask.resolution().as_str(),
        "answer": ask.resolution().answer(),
        "answered_at": ask.answered_at().map(stamp_to_string),
        "declined_at": ask.declined_at().map(stamp_to_string),
    })
}

fn inbox_ask_json(item: &use_cases::InboxAsk, proposals: &[monkey_domain::Proposal]) -> Value {
    json!({
        "bot": item.bot.as_str(),
        "thread": item.thread.as_str(),
        "project": item.project.as_ref().map(|project| project.as_str()),
        "ask": ask_with_proposal(&item.ask, proposals),
        "audience": item.audience.as_str(),
        "actionable": item.actionable,
    })
}

fn inbox_completion_json(
    item: &use_cases::InboxCompletion,
    state_root: &std::path::Path,
) -> Value {
    json!({
        "bot": item.bot.as_str(),
        "revision": item.revision,
        "dispatch": crate::briefing::dispatch_json(state_root, &item.dispatch),
    })
}

fn bot_inbox_json(
    inbox: &use_cases::BotInbox,
    proposals: &[monkey_domain::Proposal],
    state_root: &std::path::Path,
) -> Value {
    json!({
        "bot": inbox.bot.id().as_str(),
        "kind": inbox.bot.kind().as_str(),
        "asks": inbox
            .asks
            .iter()
            .map(|item| inbox_ask_json(item, proposals))
            .collect::<Vec<_>>(),
        "completions": inbox
            .completions
            .iter()
            .map(|item| inbox_completion_json(item, state_root))
            .collect::<Vec<_>>(),
    })
}

fn ack_revision(body: &str) -> Result<u64, UseCaseError> {
    let value = json_body(body)?;
    let object = value
        .as_object()
        .ok_or_else(|| invalid("body must be a JSON object"))?;
    let revision = object
        .get("revision")
        .ok_or_else(|| invalid("\"revision\" is required"))?;
    revision
        .as_u64()
        .ok_or_else(|| invalid("\"revision\" must be a non-negative integer"))
}

fn ack_json(ack: &DispatchAcknowledgement) -> Value {
    json!({
        "bot": ack.bot().as_str(),
        "dispatch": ack.dispatch().as_str(),
        "revision": ack.revision(),
        "acknowledged_at": stamp_to_string(ack.acknowledged_at()),
    })
}

fn ask_with_proposal(ask: &Ask, proposals: &[monkey_domain::Proposal]) -> Value {
    let mut value = ask_json(ask);
    if let Some(proposal) = proposals.iter().find(|proposal| proposal.ask() == ask.id()) {
        value["proposal"] = proposal_json(proposal);
    }
    value
}

/// An ask with where it lives: a person answers it without naming a thread.
fn open_ask_json(open: &use_cases::OpenAsk) -> Value {
    open_ask_with_proposal(open, &[])
}

pub(crate) fn open_ask_with_proposal(
    open: &use_cases::OpenAsk,
    proposals: &[monkey_domain::Proposal],
) -> Value {
    let mut ask = ask_with_proposal(&open.ask, proposals);
    ask["bot"] = json!(open.bot.as_str());
    ask["captain"] = json!(open.bot.as_str());
    ask["project"] = json!(open.project.as_ref().map(|project| project.as_str()));
    ask["thread"] = json!(open.thread.as_str());
    ask
}

fn project_ask_json(open: &use_cases::OpenAsk) -> Value {
    let mut ask = open_ask_json(open);
    ask["project"] = json!(open.project.as_ref().map(|project| project.as_str()));
    ask
}

pub(crate) fn proposal_json(proposal: &monkey_domain::Proposal) -> Value {
    json!({
        "id": proposal.id().as_str(),
        "pattern": proposal.pattern(),
        "name": proposal.name(),
        "charter_draft": proposal.charter(),
        "ask": proposal.ask().as_str(),
        "state": proposal.state().as_str(),
        "bot": proposal.proposer().map(|bot| bot.as_str()),
        "created_at": proposal.created().map(stamp_to_string),
        "evidence": proposal
            .evidence()
            .iter()
            .map(|evidence| json!({
                "at": stamp_to_string(evidence.at),
                "line": evidence.line,
                "thread": match &evidence.source {
                    monkey_domain::EvidenceSource::Thread { thread, .. } => Some(thread.as_str()),
                    _ => None,
                },
                "entry": match &evidence.source {
                    monkey_domain::EvidenceSource::Thread { entry, .. } => Some(entry.as_str()),
                    _ => None,
                },
                "dispatch": match &evidence.source {
                    monkey_domain::EvidenceSource::Dispatch(id) => Some(id.as_str()),
                    _ => None,
                },
                "routine": match &evidence.source {
                    monkey_domain::EvidenceSource::Routine { name, .. } => Some(name.as_str()),
                    _ => None,
                },
            }))
            .collect::<Vec<_>>(),
    })
}

/// One piece of dispatch evidence on the wire: kind, label and size, with
/// inline `content` or the state-relative `path` of the captured artifact.
pub(crate) fn evidence_json(
    state_root: &std::path::Path,
    dispatch_id: &str,
    item: &monkey_domain::DispatchEvidence,
) -> Value {
    match item.content() {
        monkey_domain::EvidenceContent::File(path) => {
            let prefix = format!("dispatches/{dispatch_id}/evidence/");
            let size = path.strip_prefix(&prefix)
                .and_then(|_| crate::evidence::captured_size(state_root, path));
            json!({
                "kind": item.kind().as_str(),
                "label": item.label(),
                "size": size,
                "path": path,
            })
        }
        monkey_domain::EvidenceContent::Text(text) => json!({
            "kind": item.kind().as_str(),
            "label": item.label(),
            "size": text.len(),
            "content": text,
        }),
    }
}

fn evidence_list_json(state_root: &std::path::Path, dispatch: &monkey_domain::Dispatch) -> Value {
    let evidence = dispatch
        .result()
        .map(|result| result.evidence())
        .unwrap_or(&[]);
    json!({
        "dispatch": dispatch.id().as_str(),
        "evidence": evidence
            .iter()
            .map(|item| evidence_json(state_root, dispatch.id().as_str(), item))
            .collect::<Vec<_>>(),
    })
}

fn evidence_index(segment: &str) -> Result<usize, UseCaseError> {
    segment
        .parse::<usize>()
        .map_err(|_| invalid(format!("evidence index must be a number, not {segment:?}")))
}

fn evidence_item_json(
    state_root: &std::path::Path,
    dispatch: &monkey_domain::Dispatch,
    index: usize,
) -> Result<Value, UseCaseError> {
    let evidence = dispatch
        .result()
        .map(|result| result.evidence())
        .unwrap_or(&[]);
    let item = evidence.get(index).ok_or_else(|| StoreError::NotFound {
        kind: "evidence",
        id: index.to_string(),
    })?;
    let mut value = evidence_json(state_root, dispatch.id().as_str(), item);
    if let monkey_domain::EvidenceContent::File(path) = item.content() {
        let (bytes, content_type) = read_evidence_file(state_root, dispatch.id().as_str(), path)?;
        value["size"] = json!(bytes.len());
        value["mime"] = json!(content_type);
        value["content_base64"] = json!(base64::engine::general_purpose::STANDARD.encode(bytes));
    }
    Ok(value)
}

fn evidence_raw(
    state_root: &std::path::Path,
    dispatch: &monkey_domain::Dispatch,
    index: usize,
) -> Result<(Vec<u8>, &'static str), UseCaseError> {
    let evidence = dispatch
        .result()
        .map(|result| result.evidence())
        .unwrap_or(&[]);
    let item = evidence.get(index).ok_or_else(|| StoreError::NotFound {
        kind: "evidence",
        id: index.to_string(),
    })?;
    match item.content() {
        monkey_domain::EvidenceContent::File(path) => {
            read_evidence_file(state_root, dispatch.id().as_str(), path)
        }
        monkey_domain::EvidenceContent::Text(_) => Err(invalid(format!(
            "evidence {index} is inline text, not a file artifact"
        ))),
    }
}

fn read_evidence_file(
    state_root: &std::path::Path,
    dispatch_id: &str,
    path: &str,
) -> Result<(Vec<u8>, &'static str), UseCaseError> {
    if path.is_empty()
        || path.starts_with('/')
        || path.contains('\\')
        || path.contains('\0')
        || path
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return Err(invalid(
            "evidence path must stay inside the dispatch's evidence directory",
        ));
    }
    let evidence_dir = state_root.join("dispatches").join(dispatch_id).join("evidence");
    let candidate = state_root.join(path);
    if !candidate.starts_with(&evidence_dir) {
        return Err(invalid(
            "evidence path must stay inside the dispatch's evidence directory",
        ));
    }
    let not_found = || StoreError::NotFound {
        kind: "evidence",
        id: path.to_string(),
    };
    let bytes = crate::evidence::read_captured(state_root, path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::InvalidData {
            invalid("evidence artifact is over the per-file evidence cap")
        } else {
            not_found().into()
        }
    })?;
    Ok((bytes, evidence_content_type(path)))
}

fn evidence_content_type(path: &str) -> &'static str {
    let extension = path
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase());
    match extension.as_deref() {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("svg") => "image/svg+xml",
        _ => "application/octet-stream",
    }
}

/// One dispatch on the wire: its state, one line of what it did, and the typed
/// result in full. `artifact` is where the engine wrote the agent's own report;
/// `result.report` is the path the agent named inside its worktree.
fn dispatch_json(dispatch: &monkey_domain::Dispatch, state_root: &std::path::Path) -> Value {
    json!({
        "id": dispatch.id().as_str(),
        "bot": dispatch.bot().as_str(),
        "thread": dispatch.thread().map(|thread| thread.as_str()),
        "project": dispatch.project().map(|project| project.as_str()),
        "assignment": dispatch.assignment(),
        "state": dispatch.state().as_str(),
        "at": stamp_to_string(dispatch.at()),
        "duration_ms": dispatch.duration_ms(),
        "cost": dispatch.cost(),
        "summary": dispatch.result().map(|result| result.summary_line()),
        "result": dispatch.result().map(|result| json!({
            "summary": result.summary(),
            "changed": result.changed(),
            "findings": result.findings(),
            "questions": result.questions(),
            "report": result.report(),
            "evidence": result.evidence().iter().map(|item| evidence_json(state_root, dispatch.id().as_str(), item)).collect::<Vec<_>>(),
        })),
        "branch": dispatch.branch(),
        "artifact": dispatch.artifact(),
        "reason": dispatch.reason(),
        "recovery": dispatch.timed_out().then(|| json!({
            "kind": "timeout",
            "branch": dispatch.branch(),
            "choices": dispatch.recovery_choices(),
        })),
        "session": dispatch.engine().map(|engine| engine.session()),
        "agent": dispatch.engine().and_then(|engine| engine.agent()),
        "applied": dispatch.applied(),
        "issue": dispatch.issue().map(|issue| issue.as_str()),
        "issue_qualified_id": dispatch
            .project()
            .zip(dispatch.issue())
            .map(|(project, issue)| format!("{project}/{issue}")),
        "pull": dispatch.pull().map(|pull| json!({
            "url": pull.url(),
            "number": pull.number(),
        })),
        "route": dispatch.route().map(route_json),
    })
}

/// One recently completed issue on home. `completed_at` is omitted for legacy
/// Done issues that never had a completion time.
pub(crate) fn recently_completed_json(issue: &Issue) -> Value {
    let mut value = json!({
        "id": issue.id().as_str(),
        "title": issue.title(),
        "status": issue.status().as_str(),
        "assignee": issue.assignee().map(|id| id.as_str()),
        "pull_request": issue.pull_request(),
    });
    if let Some(at) = issue.completed_at() {
        value["completed_at"] = json!(stamp_to_string(at));
    }
    value
}

/// Home: the three bands, as the window draws them.
fn home_json(home: &use_cases::Home, state_root: &std::path::Path) -> Value {
    json!({
        "projects": home.projects.iter().map(|project| json!({
            "id": project.project.id().as_str(),
            "name": project.project.name(),
            "roots": project.project.roots(),
            "issues": project.issues.iter().map(|row| json!({
                "id": row.issue.id().as_str(),
                "project": project.project.id().as_str(),
                "qualified_id": format!("{}/{}", project.project.id(), row.issue.id()),
                "title": row.issue.title(),
                "status": row.issue.status().as_str(),
                "assignee": row.issue.assignee().map(|id| id.as_str()),
                "dispatch_running": row.dispatch_running,
                "pull_request": row.issue.pull_request(),
                "priority": row.issue.priority().map(|priority| priority.as_str()),
                "labels": row.issue.labels(),
            })).collect::<Vec<_>>(),
            "recently_completed": project
                .recently_completed
                .iter()
                .map(recently_completed_json)
                .collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "suggestions": home.suggestions.iter().map(|suggestion| json!({
            "kind": suggestion.kind,
            "project": suggestion.project.as_str(),
            "issue": suggestion.issue.as_str(),
            "ask": open_ask_json(&suggestion.ask),
        })).collect::<Vec<_>>(),
        "root": home.root.as_ref().map(|root| json!({
            "bot": root.bot.as_str(),
            "catch_up": root.catch_up,
            "updated_at": root.updated_at.map(stamp_to_string),
        })),
        "needs": {
            "asks": home.needs.asks.iter().map(|ask| {
                open_ask_with_proposal(ask, &home.needs.proposals)
            }).collect::<Vec<_>>(),
            "proposals": home.needs.proposals.iter().map(proposal_json).collect::<Vec<_>>(),
        },
        "changed": {
            "bots": home
                .changed
                .bots
                .iter()
                .map(|bot| json!({
                    "bot": bot.bot.as_str(),
                    "name": bot.name,
                    "kind": bot.kind.as_str(),
                    "avatar": bot
                        .avatar
                        .as_ref()
                        .map(|record| avatar_json(bot.bot.as_str(), record))
                        .unwrap_or(Value::Null),
                    "catch_up": bot.catch_up,
                    "updated_at": bot.updated_at.map(stamp_to_string),
                }))
                .collect::<Vec<_>>(),
            "dispatches": home
                .changed
                .dispatches
                .iter()
                .map(|dispatch| dispatch_json(dispatch, state_root))
                .collect::<Vec<_>>(),
            "plans": home
                .changed
                .plans
                .iter()
                .map(|plan| json!({
                    "project": plan.project.as_str(),
                    "plan": plan.plan.as_str(),
                    "title": plan.title,
                    "gate": match plan.gate {
                        monkey_domain::Gate::Open => "open",
                        monkey_domain::Gate::Approved => "approved",
                    },
                }))
                .collect::<Vec<_>>(),
        },
        "threads": home
            .threads
            .iter()
            .map(|thread| json!({
                "id": thread.thread.as_str(),
                "bot": thread.bot.as_str(),
                "bot_kind": thread.bot_kind.as_str(),
                "project": thread.project.as_ref().map(|project| project.as_str()),
                "status": thread.status.as_str(),
                "open_asks": thread.open_asks,
                "unread": thread.unread.is_unread(),
                "unread_count": thread.unread.unread_count,
                "last": thread.last.as_ref().map(|(at, role, text)| json!({
                    "at": stamp_to_string(*at),
                    "role": match role {
                        monkey_domain::Role::Person => "person",
                        monkey_domain::Role::Captain => "captain",
                        monkey_domain::Role::Routine => "routine",
                        monkey_domain::Role::System => "system",
                    },
                    "text": text,
                })),
            }))
            .collect::<Vec<_>>(),
    })
}

/// What is happening right now, per thread and per bot: the live projection plus
/// the two durable facts it is read against. The `captains` keys stay for the
/// window in flight; the values are bots.
fn live_project_json(live: &use_cases::LiveProject) -> Value {
    json!({
        "project": live.project.as_str(),
        "captains": live
            .bots
            .iter()
            .map(|bot| json!({
                "id": bot.bot.as_str(),
                "status": bot.status.as_str(),
                "open_asks": bot.open_asks,
            }))
            .collect::<Vec<_>>(),
        "threads": live
            .threads
            .iter()
            .map(live_thread_json)
            .collect::<Vec<_>>(),
    })
}

fn live_thread_json(thread: &use_cases::LiveThread) -> Value {
    json!({
        "id": thread.thread.as_str(),
        "captain": thread.bot.as_str(),
        "bot": thread.bot.as_str(),
        "status": thread.status.as_str(),
        "open_asks": thread.open_asks,
        "unread": thread.unread.is_unread(),
        "unread_count": thread.unread.unread_count,
        "live": live_view_json(&thread.view),
        "works": thread.works.iter().map(live_view_json).collect::<Vec<_>>(),
    })
}

/// A bot's avatar as a reader finds it: the record's facts, and the route that
/// serves the bytes.
fn avatar_json(bot: &str, avatar: &monkey_domain::Avatar) -> Value {
    json!({
        "id": avatar.id().as_str(),
        "source": avatar.source().as_str(),
        "file": avatar.file(),
        "prompt": avatar.prompt(),
        "model": avatar.model(),
        "at": stamp_to_string(avatar.at()),
        "url": format!("/bots/{bot}/avatar"),
    })
}

/// The content type an avatar file is served as.
fn avatar_content_type(file: &str) -> &'static str {
    match file.rsplit_once('.').map(|(_, extension)| extension) {
        Some("png") => "image/png",
        _ => "application/octet-stream",
    }
}

/// One thread's live view. Always an object: a thread with no turn in flight
/// reads as settled and empty, so a 100 ms poll binds the same fields either way.
pub(crate) fn live_view_json(view: &monkey_app::LiveView) -> Value {
    json!({
        "work": view.work.as_ref().map(|id| id.as_str()),
        "message_id": view.message_id.as_ref().map(|id| id.as_str()),
        "streaming": view.streaming,
        "settled": view.settled,
        "has_pending_async_work": view.pending_async,
        "context_percent": view.context_percent,
        "queued": view.queued,
        "text": view.text,
        "thinking": view.thinking,
        "thinking_blocks": view
            .thinking_blocks
            .iter()
            .map(|block| json!({
                "id": block.id,
                "text": block.text,
                "started_at": block.started_at.map(stamp_to_string),
                "duration_ms": block.duration_ms,
            }))
            .collect::<Vec<_>>(),
        "progress": { "steps": view.steps, "last_tool": view.last_tool, "last_activity": view.last_activity.map(stamp_to_string) },
        "tools": view
            .tools
            .iter()
            .map(|tool| json!({
                "call": tool.call,
                "call_id": tool.call,
                "name": tool.name,
                "summary": tool.summary,
                "tail": tool.tail.text(),
                "lines": tool.tail.lines(),
                "done": tool.done,
                "at": stamp_to_string(tool.started_at),
                "duration_ms": tool.duration_ms,
                "exit_code": tool.exit_code,
                "status": tool.status.map(|status| status.as_str()),
            }))
            .collect::<Vec<_>>(),
        "started_at": view.started_at.map(stamp_to_string),
    })
}

fn route_json(route: &monkey_domain::RouteRecord) -> Value {
    json!({
        "engine": route.engine(),
        "model": route.model(),
        "reason": route.reason(),
        "backend": route.backend().as_str(),
        "degraded": route.degraded(),
        "confidence": route.confidence(),
        "jev": route.jev().map(|jev| json!({
            "model": jev.model(),
            "choice": jev.choice(),
            "top_probability": jev.top_probability(),
            "margin": jev.margin(),
            "fits_noul": jev.fits_noul(),
            "reported_confidence": jev.reported_confidence(),
            "probabilities": jev.probabilities(),
            "input_tokens": jev.input_tokens(),
            "output_tokens": jev.output_tokens(),
        })),
        "abilities_version": route.abilities_version(),
        "prices_version": route.prices_version(),
    })
}

fn entry_json(entry: &Entry) -> Value {
    let mut value = json!({
        "reply_to": entry.reply_to().map(|id| id.as_str()),
        "work": entry.work().map(|id| id.as_str()),
        "work_state": entry.work_state(),
        "dispatch_result": entry.dispatch_result().map(|result| json!({
            "summary": result.summary(), "changed": result.changed(), "findings": result.findings(),
            "questions": result.questions(), "report": result.report()
        })),
        "route": entry.route().map(route_json),
        "id": entry.id().as_str(),
        "at": stamp_to_string(entry.at()),
        "duration_ms": entry.duration_ms(),
        "role": match entry.role() {
            monkey_domain::Role::Person => "person",
            monkey_domain::Role::Captain => "captain",
            monkey_domain::Role::Routine => "routine",
            monkey_domain::Role::System => "system",
        },
        "parts": entry.parts().iter().map(part_json).collect::<Vec<_>>(),
    });
    if let Some(answer) = entry.root_answer()
        && let Some(object) = value.as_object_mut()
    {
        object.insert(
            "root_answer".to_string(),
            monkey_fs::dto::root_answer_to_value(answer),
        );
    }
    value
}

fn part_json(part: &monkey_domain::Part) -> Value {
    match part {
        monkey_domain::Part::Text { text } => json!({ "kind": "text", "text": text }),
        monkey_domain::Part::Table { columns, rows } => {
            json!({ "kind": "table", "columns": columns, "rows": rows })
        }
        monkey_domain::Part::Graph { title, series } => json!({
            "kind": "graph",
            "title": title,
            "series": series
                .iter()
                .map(|series| json!({
                    "label": series.label(),
                    "points": series.points().iter().map(|point| [point.x, point.y]).collect::<Vec<_>>(),
                }))
                .collect::<Vec<_>>(),
        }),
        monkey_domain::Part::Report { title, body } => {
            json!({ "kind": "report", "title": title, "body": body })
        }
        monkey_domain::Part::Tool {
            call,
            name,
            command,
            output,
            duration_ms,
            exit_code,
            status,
        } => json!({
            "kind": "tool",
            "call": call,
            "name": name,
            "command": command,
            "output": output,
            "done": true,
            "duration_ms": duration_ms,
            "exit_code": exit_code,
            "status": status.map(|status| status.as_str()),
        }),
        monkey_domain::Part::File { name, size, path } => json!({
            "kind": "file",
            "name": name,
            "size": size,
            "path": path,
        }),
    }
}

/// The per-request view that builds issue payloads: one read of dispatches,
/// threads and asks, and one GitHub read per linked pull request.
struct IssueView<'a> {
    store: &'a dyn ProjectStore,
    github: &'a dyn GitHub,
    dispatches: Vec<monkey_domain::Dispatch>,
    threads: Vec<monkey_app::ThreadRef>,
    asks: Vec<use_cases::OpenAsk>,
    pulls: HashMap<String, Value>,
}

impl<'a> IssueView<'a> {
    fn new(store: &'a dyn ProjectStore, github: &'a dyn GitHub) -> Result<IssueView<'a>, UseCaseError> {
        Ok(IssueView {
            store,
            github,
            dispatches: store.dispatches()?,
            threads: store.threads()?,
            asks: use_cases::open_asks(store)?,
            pulls: HashMap::new(),
        })
    }

    /// An issue on the wire: its own fields, the project that holds it, its
    /// comments and open asks, and the PR, dispatch and thread chips linked to
    /// it from both directions.
    fn issue_json(&mut self, project: &str, issue: &Issue) -> Value {
        let open = self
            .asks
            .iter()
            .filter(|ask| {
                issue
                    .notices()
                    .iter()
                    .any(|notice| notice.ask() == ask.ask.id())
            })
            .map(open_ask_json)
            .collect::<Vec<_>>();
        let dispatches = self.linked_dispatches(project, issue);
        let pull_urls = self.linked_pull_urls(issue, &dispatches);
        let pulls = pull_urls
            .iter()
            .map(|url| self.pull_chip(url))
            .collect::<Vec<_>>();
        let threads = self.linked_threads(issue, &dispatches);
        let dispatch_rows = dispatches
            .iter()
            .map(dispatch_chip_json)
            .collect::<Vec<_>>();
        json!({
            "id": issue.id().as_str(),
            "project": project,
            "qualified_id": format!("{project}/{}", issue.id()),
            "bot": issue.captain().as_str(),
            "captain": issue.captain().as_str(),
            "title": issue.title(),
            "status": issue.status().as_str(),
            "body": issue.body(),
            "description": issue.description(),
            "assignee": issue.assignee().map(|bot| bot.as_str()),
            "external": issue.external(),
            "external_ticket": issue.external_ticket(),
            "pull_request": issue.pull_request(),
            "priority": issue.priority().map(|priority| priority.as_str()),
            "labels": issue.labels(),
            "dispatch": issue.dispatch().map(|dispatch| dispatch.as_str()),
            "thread": issue.thread().map(|thread| thread.as_str()),
            "completed_at": issue.completed_at().map(stamp_to_string),
            "comments": issue.comments().iter().map(comment_json).collect::<Vec<_>>(),
            "asks": open,
            "pulls": pulls,
            "dispatches": dispatch_rows,
            "threads": threads,
        })
    }

    fn linked_dispatches(&self, project: &str, issue: &Issue) -> Vec<monkey_domain::Dispatch> {
        let mut out: Vec<monkey_domain::Dispatch> = Vec::new();
        if let Some(explicit) = issue.dispatch()
            && let Some(found) = self.dispatches.iter().find(|dispatch| dispatch.id() == explicit)
        {
            out.push(found.clone());
        }
        let mut tied: Vec<&monkey_domain::Dispatch> = self
            .dispatches
            .iter()
            .filter(|dispatch| {
                dispatch
                    .project()
                    .is_some_and(|owned| owned.as_str() == project)
                    && dispatch.issue() == Some(issue.id())
            })
            .collect();
        tied.sort_by(|left, right| {
            right
                .at()
                .cmp(&left.at())
                .then_with(|| left.id().cmp(right.id()))
        });
        for dispatch in tied {
            if !out.iter().any(|known| known.id() == dispatch.id()) {
                out.push(dispatch.clone());
            }
        }
        out
    }

    fn linked_pull_urls(
        &self,
        issue: &Issue,
        dispatches: &[monkey_domain::Dispatch],
    ) -> Vec<String> {
        let mut urls: Vec<String> = Vec::new();
        if let Some(url) = issue.pull_request() {
            let canonical = canonical_pull_url(url);
            if !urls.contains(&canonical) {
                urls.push(canonical);
            }
        }
        for dispatch in dispatches {
            if let Some(pull) = dispatch.pull() {
                let canonical = canonical_pull_url(pull.url());
                if !urls.contains(&canonical) {
                    urls.push(canonical);
                }
            }
        }
        urls
    }

    fn pull_chip(&mut self, url: &str) -> Value {
        if let Some(known) = self.pulls.get(url) {
            return known.clone();
        }
        let chip = self.read_pull_chip(url);
        self.pulls.insert(url.to_string(), chip.clone());
        chip
    }

    fn read_pull_chip(&self, url: &str) -> Value {
        let Ok(pull) = monkey_domain::pull_url(url) else {
            return json!({
                "url": url,
                "repo": null,
                "number": null,
                "title": null,
                "state": null,
                "draft": null,
                "verdict": null,
                "readable": false,
                "error": "not a GitHub pull request url",
            });
        };
        let repo = pull.name();
        let number = pull.number();
        let mut title: Option<String> = None;
        let mut state: Option<String> = None;
        let mut draft: Option<bool> = None;
        let mut verdict: Option<String> = None;
        let mut readable = false;
        let mut error: Option<String> = None;
        match self.github.pull(&repo, number) {
            Ok(overview) => {
                readable = true;
                title = Some(overview.title);
                state = Some(overview.state);
                draft = Some(overview.draft);
                match self.github.checks(&repo, number) {
                    Ok(checks) => verdict = Some(checks.verdict),
                    Err(failure) => {
                        error = Some(monkey_app::pulls::scrub(&failure.to_string()));
                    }
                }
            }
            Err(failure) => {
                error = Some(monkey_app::pulls::scrub(&failure.to_string()));
            }
        }
        json!({
            "url": pull.url(),
            "repo": repo,
            "number": number,
            "title": title,
            "state": state,
            "draft": draft,
            "verdict": verdict,
            "readable": readable,
            "error": error,
        })
    }

    fn linked_threads(
        &mut self,
        issue: &Issue,
        dispatches: &[monkey_domain::Dispatch],
    ) -> Vec<Value> {
        let mut ids: Vec<Id> = Vec::new();
        if let Some(thread) = issue.thread() {
            ids.push(thread.clone());
        }
        for dispatch in dispatches {
            if let Some(thread) = dispatch.thread()
                && !ids.contains(thread)
            {
                ids.push(thread.clone());
            }
            if let Ok(Some(thread)) = use_cases::issue_execution_thread_id(dispatch)
                && use_cases::dispatch_belongs_to_thread(self.store, dispatch, &thread)
                && !ids.contains(&thread)
            {
                ids.push(thread);
            }
        }
        for comment in issue.comments() {
            if let Some(dispatch_id) = comment.dispatch()
                && let Some(dispatch) = self
                    .dispatches
                    .iter()
                    .find(|dispatch| dispatch.id() == dispatch_id)
                && let Some(thread) = dispatch.thread()
                && !ids.contains(thread)
            {
                ids.push(thread.clone());
            }
        }
        ids.iter().map(|id| self.thread_chip(id)).collect()
    }

    fn thread_chip(&self, id: &Id) -> Value {
        let Some(named) = self.threads.iter().find(|named| named.thread == *id) else {
            return json!({
                "id": id.as_str(),
                "bot": null,
                "project": null,
                "session": null,
                "unread": false,
                "unread_count": 0,
            });
        };
        let (session, unread, unread_count) = match self.store.thread(&named.bot, id) {
            Ok(thread) => (
                Some(thread.session_id().to_string()),
                thread.is_unread(),
                thread.unread_count(),
            ),
            Err(_) => (None, false, 0),
        };
        json!({
            "id": id.as_str(),
            "bot": named.bot.as_str(),
            "project": named.project.as_ref().map(|project| project.as_str()),
            "session": session,
            "unread": unread,
            "unread_count": unread_count,
        })
    }
}

fn dispatch_chip_json(dispatch: &monkey_domain::Dispatch) -> Value {
    json!({
        "id": dispatch.id().as_str(),
        "issue": dispatch.issue().map(|issue| issue.as_str()),
        "project": dispatch.project().map(|project| project.as_str()),
        "bot": dispatch.bot().as_str(),
        "thread": dispatch.thread().map(|thread| thread.as_str()),
        "state": dispatch.state().as_str(),
        "summary": dispatch.result().map(|result| result.summary_line()),
        "pull": dispatch.pull().map(|pull| json!({
            "url": pull.url(),
            "number": pull.number(),
        })),
        "at": stamp_to_string(dispatch.at()),
    })
}

fn comment_json(comment: &monkey_domain::IssueComment) -> Value {
    json!({
        "id": comment.id().as_str(),
        "bot": comment.bot().as_str(),
        "at": stamp_to_string(comment.at()),
        "body": comment.body(),
        "dispatch": comment.dispatch().map(|id| id.as_str()),
    })
}

fn issues_json(
    store: &dyn monkey_app::ProjectStore,
    github: &dyn GitHub,
    project: &str,
    bot: Option<&str>,
) -> Result<Value, UseCaseError> {
    let mut view = IssueView::new(store, github)?;
    let issues = use_cases::issues(store, project)?;
    let issues: Vec<_> = issues
        .iter()
        .filter(|issue| bot.is_none_or(|bot| issue.captain().as_str() == bot))
        .map(|issue| view.issue_json(project, issue))
        .collect();
    Ok(json!({ "issues": issues }))
}

fn all_issues_json(
    store: &dyn monkey_app::ProjectStore,
    github: &dyn GitHub,
    bot: Option<&str>,
) -> Result<Value, UseCaseError> {
    let mut view = IssueView::new(store, github)?;
    let issues = match bot {
        Some(bot) => use_cases::issues_for_bot(store, bot)?,
        None => use_cases::all_issues(store)?,
    };
    let issues: Vec<_> = issues
        .iter()
        .map(|(project, issue)| view.issue_json(project.as_str(), issue))
        .collect();
    Ok(json!({ "issues": issues }))
}

fn one_issue_json(
    store: &dyn monkey_app::ProjectStore,
    github: &dyn GitHub,
    project: &str,
    issue: &Issue,
) -> Result<Value, UseCaseError> {
    let mut view = IssueView::new(store, github)?;
    Ok(view.issue_json(project, issue))
}

fn issue_ref_json(project: &str, issue: &Issue) -> Value {
    json!({
        "id": issue.id().as_str(),
        "project": project,
        "qualified_id": format!("{project}/{}", issue.id()),
        "title": issue.title(),
        "status": issue.status().as_str(),
    })
}

fn linked_issues_json(store: &dyn ProjectStore, url: &str) -> Result<Value, UseCaseError> {
    let canonical = canonical_pull_url(url);
    let dispatches = store.dispatches()?;
    let mut out = Vec::new();
    for project in store.projects()? {
        for issue in store.issues(project.id())? {
            let direct = issue
                .pull_request()
                .is_some_and(|linked| canonical_pull_url(linked) == canonical);
            let via_dispatch = dispatches.iter().any(|dispatch| {
                dispatch.project() == Some(project.id())
                    && dispatch.issue() == Some(issue.id())
                    && dispatch
                        .pull()
                        .is_some_and(|pull| canonical_pull_url(pull.url()) == canonical)
            });
            if direct || via_dispatch {
                out.push(issue_ref_json(project.id().as_str(), &issue));
            }
        }
    }
    Ok(json!(out))
}

fn canonical_pull_url(url: &str) -> String {
    monkey_domain::pull_url(url)
        .map(|pull| pull.url().to_string())
        .unwrap_or_else(|_| url.trim().to_string())
}

fn pull_url_of(pull: &prs::PullRef) -> String {
    pull_url_for(&pull.repo, pull.number)
}

fn pull_url_for(repo: &str, number: u64) -> String {
    format!("https://github.com/{repo}/pull/{number}")
}

fn json_string(value: &Value, name: &str) -> Result<String, UseCaseError> {
    value
        .get(name)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| invalid(format!("body must include {name:?}")))
}

fn required_text(value: &Value, name: &str) -> Result<String, UseCaseError> {
    json_string(value, name)
}

fn optional_string(value: &Value, name: &str) -> Result<Option<String>, UseCaseError> {
    match value.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(invalid(format!("\"{name}\" must be a string or null"))),
    }
}

fn nullable_change(value: &Value, name: &str) -> Result<Option<Option<String>>, UseCaseError> {
    match value.get(name) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::String(text)) if text.trim().is_empty() => Ok(Some(None)),
        Some(Value::String(text)) => Ok(Some(Some(text.clone()))),
        Some(_) => Err(invalid(format!("\"{name}\" must be a string or null"))),
    }
}

fn description_from_value(value: &Value) -> Result<Option<String>, UseCaseError> {
    for name in ["description", "body"] {
        match value.get(name) {
            None => continue,
            Some(Value::String(text)) => return Ok(Some(text.clone())),
            Some(Value::Null) => return Ok(Some(String::new())),
            Some(_) => return Err(invalid(format!("\"{name}\" must be a string"))),
        }
    }
    Ok(None)
}

fn status_from_value(value: &Value) -> Result<Option<IssueStatus>, UseCaseError> {
    for name in ["status", "state"] {
        match optional_string(value, name)? {
            Some(text) if !text.trim().is_empty() => {
                return Ok(Some(IssueStatus::parse(&text)?));
            }
            Some(_) => return Ok(None),
            None => continue,
        }
    }
    Ok(None)
}

fn priority_change(value: &Value) -> Result<Option<Option<IssuePriority>>, UseCaseError> {
    let Some(raw) = value.get("priority") else {
        return Ok(None);
    };
    match raw {
        Value::Null => Ok(Some(None)),
        Value::String(text) => {
            let text = text.trim();
            if text.is_empty() || text.eq_ignore_ascii_case("none") {
                Ok(Some(None))
            } else {
                Ok(Some(Some(IssuePriority::parse(text)?)))
            }
        }
        _ => Err(invalid("\"priority\" must be a string or null")),
    }
}

fn string_array(value: &Value, name: &str) -> Result<Option<Vec<String>>, UseCaseError> {
    let Some(raw) = value.get(name) else {
        return Ok(None);
    };
    match raw {
        Value::Null => Ok(Some(Vec::new())),
        Value::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                let Some(text) = item.as_str() else {
                    return Err(invalid(format!("\"{name}\" must be an array of strings")));
                };
                out.push(text.to_string());
            }
            Ok(Some(out))
        }
        _ => Err(invalid(format!(
            "\"{name}\" must be an array of strings or null"
        ))),
    }
}

fn issue_changes_from_value(value: &Value) -> Result<use_cases::IssueChanges, UseCaseError> {
    let mut changes = use_cases::IssueChanges::default();
    if let Some(raw) = value.get("title") {
        let Some(text) = raw.as_str() else {
            return Err(invalid("\"title\" must be a string"));
        };
        changes.title = Some(text.to_string());
    }
    changes.description = description_from_value(value)?;
    changes.status = status_from_value(value)?;
    changes.external_ticket = match nullable_change(value, "external_ticket")? {
        Some(ticket) => Some(ticket),
        None => nullable_change(value, "external")?,
    };
    changes.priority = priority_change(value)?;
    changes.labels = string_array(value, "labels")?;
    changes.assignee = nullable_change(value, "assignee")?;
    changes.pull_request = nullable_change(value, "pull_request")?;
    changes.dispatch = nullable_change(value, "dispatch")?;
    changes.thread = nullable_change(value, "thread")?;
    Ok(changes)
}

fn plan_summary_json(plan: &Plan) -> Value {
    json!({
        "id": plan.id().as_str(),
        "title": plan.title(),
        "gate": gate_str(plan),
        "versions": plan.versions().len(),
    })
}

fn plan_json(plan: &Plan) -> Value {
    json!({
        "id": plan.id().as_str(),
        "title": plan.title(),
        "gate": gate_str(plan),
        "versions": plan
            .versions()
            .iter()
            .map(|version| json!({
                "number": version.number(),
                "markdown": version.markdown(),
            }))
            .collect::<Vec<_>>(),
        "annotations": plan.annotations().iter().map(annotation_json).collect::<Vec<_>>(),
    })
}

fn annotation_json(annotation: &Annotation) -> Value {
    json!({
        "id": annotation.id().as_str(),
        "version": annotation.version(),
        "anchor": annotation.anchor(),
        "kind": match annotation.kind() {
            AnnotationKind::Comment => "comment",
            AnnotationKind::Delete => "delete",
            AnnotationKind::Replace => "replace",
        },
        "body": annotation.body(),
        "replacement": annotation.replacement(),
        "addressed": annotation.addressed(),
    })
}

fn routine_json(routine: &monkey_domain::Routine) -> Value {
    json!({
        "name": routine.name(),
        "prompt": routine.prompt(),
        "every_secs": routine.every().as_secs(),
        "last_run_ms": routine.last_run().map(|at| at.millis()),
        "enabled": routine.enabled(),
    })
}

fn gate_str(plan: &Plan) -> &'static str {
    match plan.gate() {
        monkey_domain::Gate::Open => "open",
        monkey_domain::Gate::Approved => "approved",
    }
}
