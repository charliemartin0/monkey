//! What the window shows: the project, its captain's transcript, and the plan.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::state::{Backend, Snapshot};

/// How long after a conversation comes to rest the daemon may still be filing the dispatch
/// that turn asked for. The record is not in the list when the store first says the turn is
/// done, so the window keeps asking for a moment rather than waiting for the quiet full read.
/// Six seconds covers the slowest filing a real run showed (4.8 s) and then closes.
const DISPATCH_WATCH: Duration = Duration::from_secs(6);
/// How much longer than the requested wait timeout the socket read stays open, so the
/// daemon's bounded timeout response arrives normally instead of looking like a dead socket.
const INBOX_WAIT_SOCKET_BUFFER: Duration = Duration::from_secs(5);

/// Whether a dispatch is still moving: `queued` and `running` are, and a terminal state is
/// the last word on it.
fn filing(state: &str) -> bool {
    !matches!(state, "settled" | "failed" | "cancelled")
}
type AvatarCache = std::collections::BTreeMap<String, (String, Option<std::sync::Arc<[u8]>>)>;
type BotSurface = (
    Vec<crate::state::BotView>,
    Vec<crate::state::CaptainView>,
    Vec<(String, crate::attention::Unread)>,
);

/// The live routes the last `GET /home` read named: one read per project, and one per
/// conversation that belongs to no project. Each poll asks them all so Home's active work
/// mirrors every thread's `works[]`.
#[derive(Debug, Clone, Default)]
struct HomeLiveTargets {
    projects: Vec<String>,
    threads: Vec<(String, String)>,
}

/// The window talks to a local `monkeyd` over its unix socket.
pub struct UnixBackend {
    socket: PathBuf,
    project: Option<String>,
    resolved: Mutex<Option<(String, String)>>,
    /// Every project's id and the name the person reads, read once with the target.
    names: Mutex<Vec<(String, String)>>,
    avatars: Mutex<AvatarCache>,
    bot_send: Mutex<()>,
    root_target: Mutex<Option<(String, Option<String>)>>,
    home_live: Mutex<HomeLiveTargets>,
    /// The dispatches the daemon holds outside any conversation. A thread read filters to
    /// the handing thread, and `monkeyd dispatch new` without `--thread` has none, so these
    /// are read from the daemon's own list and kept here for the root conversation.
    threadless: Mutex<Vec<crate::state::ConversationDispatch>>,
    /// When the conversation was last seen at rest. A turn hands its dispatch to the daemon
    /// on its way out, so for a moment after the store says the turn is done the list can
    /// still gain a record: the window keeps reading it inside this window.
    rested_at: Mutex<Option<Instant>>,
    /// Whether the last reading had the conversation writing, so one settle is seen once.
    writing: Mutex<bool>,
}

fn query_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(*byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// The `GET /pulls` path for one read: no query for the default all-projects open view,
/// `?project=` for a scope, `?state=closed` for recently closed rows, both joined when asked.
fn pull_list_path(project: Option<&str>, state: Option<&str>) -> String {
    let mut query: Vec<String> = Vec::new();
    if let Some(project) = project.map(str::trim).filter(|project| !project.is_empty()) {
        query.push(format!("project={project}"));
    }
    if let Some(state) = state.map(str::trim).filter(|state| !state.is_empty()) {
        query.push(format!("state={state}"));
    }
    if query.is_empty() {
        "/pulls".to_string()
    } else {
        format!("/pulls?{}", query.join("&"))
    }
}

impl UnixBackend {
    pub fn new(socket: impl Into<PathBuf>, project: Option<String>) -> UnixBackend {
        UnixBackend {
            socket: socket.into(),
            project,
            resolved: Mutex::new(None),
            names: Mutex::new(Vec::new()),
            avatars: Mutex::new(std::collections::BTreeMap::new()),
            bot_send: Mutex::new(()),
            root_target: Mutex::new(None),
            home_live: Mutex::new(HomeLiveTargets::default()),
            threadless: Mutex::new(Vec::new()),
            // The window opens watching: a dispatch filed from a terminal a second before it
            // started is exactly as easy to miss as one filed by a turn.
            rested_at: Mutex::new(Some(Instant::now())),
            writing: Mutex::new(false),
        }
    }

    /// The dispatches filed with no handing thread, for the project this window shows. They
    /// belong to a project, so they read in the conversation about that project and not in
    /// another one's.
    fn read_threadless(&self, project: Option<&str>) -> Result<Vec<crate::state::ConversationDispatch>, String> {
        let list = self.get("/dispatches")?;
        Ok(list["dispatches"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|item| item["thread"].is_null())
            .filter(|item| item["project"].as_str() == project)
            .map(conversation_dispatch)
            .collect())
    }

    /// Puts those dispatches where the person will see them: the end of the root
    /// conversation. Everything else in the thread arrives from the thread's own read.
    fn attach_threadless(&self, snapshot: &mut Snapshot, project: Option<&str>) {
        let Ok(list) = self.read_threadless(project) else { return };
        *self.threadless.lock().expect("threadless lock") = list.clone();
        let Some(root) = snapshot
            .bots
            .iter()
            .find(|bot| bot.kind == crate::state::BotKind::Root)
        else {
            return;
        };
        // The thread Home shows: the root bot's own, the one the rail opens.
        let shown = root.thread.clone();
        let Some(captain) = snapshot
            .captains
            .iter_mut()
            .find(|captain| captain.id == root.id)
        else {
            return;
        };
        let at = shown
            .and_then(|id| captain.threads.iter().position(|thread| thread.id == id))
            .or_else(|| (!captain.threads.is_empty()).then_some(0));
        let Some(thread) = at.and_then(|at| captain.threads.get_mut(at)) else {
            return;
        };
        for dispatch in list {
            thread.live.dispatches.insert(dispatch.id.clone(), dispatch);
        }
    }

    /// What a poll carries for those dispatches: the last list read, refreshed while one of
    /// them is still moving and for [`DISPATCH_WATCH`] after the conversation comes to rest.
    /// A dispatch the turn filed reaches the daemon a moment after the turn's words settle,
    /// so the window asks again inside that window instead of waiting for the quiet read.
    fn threadless_for_poll(
        &self,
        project: Option<&str>,
        writing: bool,
    ) -> Vec<crate::state::ConversationDispatch> {
        if std::mem::replace(&mut *self.writing.lock().expect("writing lock"), writing) && !writing {
            *self.rested_at.lock().expect("rested lock") = Some(Instant::now());
        }
        let held = self.threadless.lock().expect("threadless lock").clone();
        let watching = self.watching();
        if !watching && !held.iter().any(|dispatch| filing(&dispatch.state)) {
            return held;
        }
        let Ok(fresh) = self.read_threadless(project) else { return held };
        // A record seen moving keeps the window open until it settles, so the state it lands
        // in is never skipped by a quiet tick.
        if fresh.iter().any(|dispatch| filing(&dispatch.state)) {
            *self.rested_at.lock().expect("rested lock") = Some(Instant::now());
        }
        *self.threadless.lock().expect("threadless lock") = fresh.clone();
        fresh
    }

    /// Whether a dispatch may still be filed or is still moving: the window keeps the fast
    /// cadence while this holds, so a newly filed record surfaces in a beat, not a quiet tick.
    fn awaiting_dispatch(&self) -> bool {
        self.watching()
            || self
                .threadless
                .lock()
                .expect("threadless lock")
                .iter()
                .any(|dispatch| filing(&dispatch.state))
    }

    /// Inside the window after a settle.
    fn watching(&self) -> bool {
        self.rested_at
            .lock()
            .expect("rested lock")
            .is_some_and(|at| at.elapsed() < DISPATCH_WATCH)
    }

    /// Remembers the live routes that cover `GET /home`'s threads: one project read per
    /// project, one thread read per conversation with no project.
    fn note_home_targets(&self, threads: &[crate::state::ThreadBrief]) {
        let mut targets = HomeLiveTargets::default();
        for brief in threads {
            match brief.project.as_deref().filter(|project| !project.is_empty()) {
                Some(project) => {
                    if !targets.projects.iter().any(|known| known == project) {
                        targets.projects.push(project.to_string());
                    }
                }
                None if !brief.bot.is_empty() && !brief.id.is_empty() => {
                    let pair = (brief.bot.clone(), brief.id.clone());
                    if !targets.threads.contains(&pair) {
                        targets.threads.push(pair);
                    }
                }
                None => {}
            }
        }
        *self.home_live.lock().expect("home live lock") = targets;
    }

    /// The live readings Home's active work mirrors, excluding a project or conversation the
    /// caller already read. Each route answers its own shape; a failed read is skipped rather
    /// than failing the whole poll.
    fn home_live_reply(
        &self,
        skip_project: Option<&str>,
        skip_thread: Option<(&str, &str)>,
    ) -> crate::state::LiveReply {
        let targets = self.home_live.lock().expect("home live lock").clone();
        let mut reply = crate::state::LiveReply::default();
        for project in targets.projects {
            if skip_project == Some(project.as_str()) {
                continue;
            }
            if let Ok(value) = self.get(&format!("/projects/{project}/live")) {
                merge_live(&mut reply, live_reply(&value));
            }
        }
        for (bot, thread) in targets.threads {
            if skip_thread.is_some_and(|(known_bot, known_thread)| known_bot == bot && known_thread == thread) {
                continue;
            }
            let Ok(row) = self.get(&format!("/bots/{bot}/threads/{thread}/live")) else {
                continue;
            };
            let mut one = live_reply(&json!({ "threads": [row] }));
            if let Some(reading) = one.threads.first() {
                one.captains = vec![(bot.clone(), reading.status)];
            }
            merge_live(&mut reply, one);
        }
        reply
    }

    /// The project and thread to show, from `--project` or the only project there is.
    fn target(&self) -> Result<(String, String), String> {
        if let Some((project, thread)) = self.resolved.lock().expect("target lock").clone() {
            return Ok((project, thread));
        }
        let projects = self.get("/projects")?;
        let projects = projects["projects"].as_array().cloned().unwrap_or_default();
        let chosen = match &self.project {
            Some(id) => projects
                .iter()
                .find(|project| project["id"].as_str() == Some(id.as_str()))
                .cloned()
                .ok_or_else(|| format!("no project {id}"))?,
            None => match projects.as_slice() {
                [only] => only.clone(),
                [] => return Err(no_project()),
                _ => projects
                    .last()
                    .cloned()
                    .ok_or_else(|| "no projects".to_string())?,
            },
        };
        *self.names.lock().expect("names lock") = projects
            .iter()
            .map(|project| {
                (
                    project["id"].as_str().unwrap_or_default().to_string(),
                    project["name"].as_str().unwrap_or_default().to_string(),
                )
            })
            .collect();
        let project = chosen["id"].as_str().unwrap_or_default().to_string();
        let thread = chosen["thread"].as_str().unwrap_or_default().to_string();
        *self.resolved.lock().expect("target lock") = Some((project.clone(), thread.clone()));
        Ok((project, thread))
    }

    fn get(&self, path: &str) -> Result<Value, String> {
        self.call("GET", path, None)
    }

    fn post(&self, path: &str, body: &Value) -> Result<Value, String> {
        self.call("POST", path, Some(body.to_string()))
    }

    /// `POST` with no body. Apply and open-draft take none; a JSON object would be a body.
    fn land(&self, path: &str) -> Result<crate::state::ConversationDispatch, crate::state::LandingRefusal> {
        let request = format!(
            "POST {path} HTTP/1.1\r\nHost: monkeyd\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        let raw = unix_request(&self.socket, &request).map_err(|error| crate::state::LandingRefusal {
            status: 0,
            error,
        })?;
        let (status, text) = split_response(&raw).map_err(|error| crate::state::LandingRefusal {
            status: 0,
            error,
        })?;
        let value: Value = if text.is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&text).map_err(|error| crate::state::LandingRefusal {
                status,
                error: format!("monkeyd answered with something odd: {error}"),
            })?
        };
        if status == 200 {
            return Ok(conversation_dispatch(&value));
        }
        let error = value.get("error").and_then(Value::as_str).unwrap_or("no reason given").to_string();
        Err(crate::state::LandingRefusal { status, error })
    }

    fn avatar(&self, id: &str, summary: &Value) -> Option<crate::state::AvatarView> {
        let at = summary["avatar"]["at"].as_str()?;
        let mut cache = self.avatars.lock().expect("avatar cache lock");
        if let Some((cached_at, bytes)) = cache.get(id)
            && cached_at == at
        {
            return bytes.clone().map(|bytes| crate::state::AvatarView { at: at.into(), bytes });
        }
        let request = format!("GET /bots/{id}/avatar HTTP/1.1\r\nHost: monkeyd\r\nConnection: close\r\n\r\n");
        let bytes = unix_request(&self.socket, &request).ok().and_then(|raw| {
            let end = raw.windows(4).position(|window| window == b"\r\n\r\n")?;
            let status = String::from_utf8_lossy(&raw[..end]).split_whitespace().nth(1)?.parse::<u16>().ok()?;
            (status == 200).then(|| std::sync::Arc::<[u8]>::from(&raw[end + 4..]))
        });
        cache.insert(id.to_string(), (at.to_string(), bytes.clone()));
        bytes.map(|bytes| crate::state::AvatarView { at: at.into(), bytes })
    }

    fn call(&self, method: &str, path: &str, body: Option<String>) -> Result<Value, String> {
        let body = body.unwrap_or_default();
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: monkeyd\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let raw = unix_request(&self.socket, &request)?;
        let (status, text) = split_response(&raw)?;
        let value: Value = serde_json::from_str(&text)
            .map_err(|error| format!("monkeyd answered with something odd: {error}"))?;
        if status != 200 && status != 201 {
            let message = value
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("no reason given");
            return Err(message.to_string());
        }
        Ok(value)
    }

    /// The bots, and the owner rows the rest of the window already speaks: one per bot, in
    /// `/bots`'s order, each with the threads its own record carries. `None` when the daemon
    /// has no such route — a window against an older daemon keeps the conversations it can
    /// read and draws no rail of bots.
    fn bot_surface(&self) -> Option<BotSurface> {
        let listed = self.get("/bots").ok()?;
        let summaries = listed["bots"].as_array()?.clone();
        let mut bots = Vec::new();
        let mut owners = Vec::new();
        let mut unread = Vec::new();
        for summary in &summaries {
            let id = summary["id"].as_str().unwrap_or_default().to_string();
            if id.is_empty() {
                continue;
            }
            let detail = self.get(&format!("/bots/{id}")).ok();
            let threads: Vec<crate::state::ThreadView> = detail
                .as_ref()
                .and_then(|detail| detail["threads"].as_array().cloned())
                .map(|threads| threads.iter().map(|thread| {
                    let thread_id = thread["id"].as_str().unwrap_or_default();
                    if let Ok(full) = self.get(&format!("/bots/{id}/threads/{thread_id}")) {
                        unread.extend(crate::attention::parse_unread_rows(&full));
                        return thread_view(&full);
                    }
                    unread.extend(crate::attention::parse_unread_rows(thread));
                    thread_view(thread)
                }).collect())
                .unwrap_or_default();
            let project = detail
                .as_ref()
                .and_then(|detail| detail["threads"].as_array())
                .and_then(|threads| threads.first())
                .and_then(|thread| thread["project"].as_str().map(str::to_string));
            let name = summary["name"].as_str().unwrap_or("bot").to_string();
            bots.push(crate::state::BotView {
                id: id.clone(),
                name: name.clone(),
                kind: crate::state::BotKind::parse(
                    summary["kind"].as_str().unwrap_or("specialist"),
                ),
                charter: summary["charter"].as_str().unwrap_or_default().to_string(),
                project,
                thread: threads.first().map(|thread| thread.id.clone()),
                catch_up: summary["catch_up"].as_str().unwrap_or_default().to_string(),
                updated_at: summary["updated_at"].as_str().unwrap_or_default().to_string(),
                avatar: self.avatar(&id, summary),
            });
            owners.push(crate::state::CaptainView {
                id,
                name,
                threads,
                turn: crate::state::TurnState::Idle,
            });
        }
        *self.root_target.lock().expect("root target lock") = bots.iter()
            .find(|bot| bot.kind == crate::state::BotKind::Root)
            .map(|bot| (bot.id.clone(), bot.thread.clone()));
        Some((bots, owners, unread))
    }
}

impl Backend for UnixBackend {
    fn setup_bootstrap(&self) -> Result<(Value, Value), crate::onboarding::Failure> {
        let client = crate::onboarding::Client::new(&self.socket);
        // `/bootstrap` carries only `{state, step}`; `/config` is where the engine choices and
        // capabilities live. Read both, even on a configured launch, so the window can gate
        // controls on the selected engine's declared capabilities.
        let bootstrap = client.bootstrap()?;
        let config = client.config()?;
        Ok((bootstrap, config))
    }

    fn setup_restart(&self) -> Result<Value, crate::onboarding::Failure> {
        crate::onboarding::Client::new(&self.socket).restart()
    }

    fn setup_action(&self, action: &crate::onboarding::Action) -> Result<Value, crate::onboarding::Failure> {
        crate::onboarding::Client::new(&self.socket).execute(action)
    }

    fn doctor(&self) -> Result<Value, String> {
        self.get("/doctor")
    }
    fn route_view(&self) -> Result<Value, String> {
        self.get("/config/route")
    }

    fn generate_avatar(&self, bot: &str) -> Result<(), String> {
        self.post(&format!("/bots/{bot}/avatar"), &json!({})).map(|_| ())
    }

    fn awaiting_dispatch(&self) -> bool {
        UnixBackend::awaiting_dispatch(self)
    }

    fn bot_inbox(&self, bot: &str) -> Result<crate::state::BotInboxView, String> {
        let value = self.get(&format!("/bots/{bot}/inbox"))?;
        bot_inbox_view(bot, &value)
    }

    fn wait_bot_inbox(
        &self,
        bot: &str,
        since: Option<&str>,
        timeout_ms: u64,
    ) -> Result<crate::state::BotInboxWait, crate::state::BotInboxWaitError> {
        let mut query = format!("timeout_ms={timeout_ms}");
        if let Some(since) = since {
            query.push_str("&since=");
            query.push_str(&query_value(since));
        }
        let request = format!(
            "GET /bots/{bot}/inbox/wait?{query} HTTP/1.1\r\nHost: monkeyd\r\nConnection: close\r\n\r\n"
        );
        let read_timeout =
            Duration::from_millis(timeout_ms).saturating_add(INBOX_WAIT_SOCKET_BUFFER);
        let raw = unix_request_with_timeout(&self.socket, &request, Some(read_timeout))
            .map_err(crate::state::BotInboxWaitError::Failed)?;
        let (status, text) = split_response(&raw).map_err(crate::state::BotInboxWaitError::Failed)?;
        let value: Value = serde_json::from_str(&text).map_err(|error| {
            crate::state::BotInboxWaitError::Failed(format!("monkeyd answered with something odd: {error}"))
        })?;
        if status == 200 {
            return bot_inbox_wait_view(bot, &value);
        }
        let message = value
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("no reason given")
            .to_string();
        if status == 404 && message.contains("is not a route") {
            return Err(crate::state::BotInboxWaitError::Unsupported);
        }
        Err(crate::state::BotInboxWaitError::Refused { status, message })
    }

    fn bot_digest(
        &self,
        bot: &str,
    ) -> Result<crate::state::BotDigestView, crate::state::BotDigestReadError> {
        let request = format!("GET /bots/{bot}/digest HTTP/1.1\r\nHost: monkeyd\r\nConnection: close\r\n\r\n");
        let raw = unix_request(&self.socket, &request)
            .map_err(crate::state::BotDigestReadError::Failed)?;
        let (status, text) = split_response(&raw)
            .map_err(crate::state::BotDigestReadError::Failed)?;
        let value: Value = serde_json::from_str(&text).map_err(|error| {
            crate::state::BotDigestReadError::Failed(format!("monkeyd answered with something odd: {error}"))
        })?;
        if status == 200 {
            return bot_digest_view(bot, &value).map_err(crate::state::BotDigestReadError::Failed);
        }
        let message = value
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("no reason given")
            .to_string();
        if status == 404 && message.contains("is not a route") {
            return Err(crate::state::BotDigestReadError::Unsupported);
        }
        Err(crate::state::BotDigestReadError::Refused { status, message })
    }

    fn generate_bot_digest(
        &self,
        bot: &str,
    ) -> Result<crate::state::BotDigestGenerateOutcome, crate::state::BotDigestGenerateError> {
        let request = format!(
            "POST /bots/{bot}/digest HTTP/1.1\r\nHost: monkeyd\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
        );
        let raw = unix_request_with_timeout(
            &self.socket,
            &request,
            Some(Duration::from_secs(70)),
        )
        .map_err(crate::state::BotDigestGenerateError::Failed)?;
        let (status, text) = split_response(&raw)
            .map_err(crate::state::BotDigestGenerateError::Failed)?;
        let value: Value = serde_json::from_str(&text).map_err(|error| {
            crate::state::BotDigestGenerateError::Failed(format!("monkeyd answered with something odd: {error}"))
        })?;
        if status == 200 {
            return bot_digest_generate_view(bot, &value)
                .map_err(crate::state::BotDigestGenerateError::Failed);
        }
        let message = value
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("no reason given")
            .to_string();
        if status == 404 && message.contains("is not a route") {
            return Err(crate::state::BotDigestGenerateError::Unsupported);
        }
        Err(crate::state::BotDigestGenerateError::Refused { status, message })
    }

    fn briefing(&self) -> Result<crate::state::GroundedBriefing, String> {
        briefing_view(&self.get("/briefing")?)
    }

    fn acknowledge_completion(&self, bot: &str, dispatch: &str, revision: u64) -> Result<(), String> {
        let value = self.post(
            &format!("/bots/{bot}/inbox/completions/{dispatch}/ack"),
            &json!({ "revision": revision }),
        )?;
        if value["bot"].as_str() != Some(bot)
            || value["dispatch"].as_str() != Some(dispatch)
            || value["revision"].as_u64() != Some(revision)
            || value["acknowledged_at"].as_str().is_none()
        {
            return Err("The daemon returned an invalid completion acknowledgment.".into());
        }
        Ok(())
    }

    fn snapshot(&self) -> Result<Snapshot, String> {
        let (project, _) = match self.target() {
            Ok(target) => target,
            Err(error) => {
                let projects = self.get("/projects")?;
                if projects["projects"].as_array().is_some_and(|projects| projects.is_empty()) && self.project.is_none() {
                    let (bots, captains, unread) = self.bot_surface().ok_or(error)?;
                    let mut snapshot = Snapshot { bots, captains, ..Snapshot::default() };
                    crate::attention::merge_unread_rows(&mut snapshot.unread, unread);
                    if let Ok(home) = self.get("/home") {
                        let (bands, asks) = home_view(&home);
                        self.note_home_targets(&bands.threads);
                        crate::attention::merge_unread_rows(
                            &mut snapshot.unread,
                            crate::attention::parse_unread_rows(&home),
                        );
                        snapshot.home = bands;
                        snapshot.take_asks(asks);
                        let live = self.home_live_reply(None, None);
                        snapshot.apply_live(&live);
                    }
                    self.attach_threadless(&mut snapshot, None);
                    return Ok(snapshot);
                }
                return Err(error);
            }
        };
        let detail = self.get(&format!("/projects/{project}"))?;
        let captains: Vec<crate::state::CaptainView> = detail["captains"]
            .as_array()
            .map(|captains| captains.iter().map(captain_view).collect())
            .unwrap_or_default();

        let plans = self.get(&format!("/projects/{project}/plans"))?;
        let plan = plans["plans"]
            .as_array()
            .and_then(|plans| plans.last())
            .map(|summary| {
                let id = summary["id"].as_str().unwrap_or_default();
                self.get(&format!("/projects/{project}/plans/{id}"))
                    .map(|plan| {
                        let latest = plan["versions"]
                            .as_array()
                            .and_then(|versions| versions.last())
                            .cloned()
                            .unwrap_or(Value::Null);
                        crate::state::PlanView {
                            id: id.to_string(),
                            title: plan["title"].as_str().unwrap_or("Plan").to_string(),
                            gate: plan["gate"].as_str().unwrap_or("open").to_string(),
                            markdown: latest["markdown"].as_str().unwrap_or_default().to_string(),
                        }
                    })
            })
            .transpose()?;

        // The canonical cross-project list carries every project's issues, each with
        // `project` and `qualified_id`. A daemon that predates `GET /issues` falls back to
        // the project-scoped read and stamps its project onto those rows.
        let issues = match self.get("/issues") {
            Ok(all) => all["issues"]
                .as_array()
                .map(|issues| issues.iter().map(issue_view).collect())
                .unwrap_or_default(),
            Err(_) => {
                let legacy = self.get(&format!("/projects/{project}/issues"))?;
                legacy["issues"]
                    .as_array()
                    .map(|issues| {
                        issues
                            .iter()
                            .map(|row| {
                                let mut row = row.clone();
                                if row.get("project").is_none_or(Value::is_null) {
                                    row["project"] = json!(project);
                                }
                                if row.get("qualified_id").is_none_or(Value::is_null) {
                                    let id = row["id"].as_str().unwrap_or_default();
                                    row["qualified_id"] = json!(format!("{project}/{id}"));
                                }
                                issue_view(&row)
                            })
                            .collect()
                    })
                    .unwrap_or_default()
            }
        };

        let mut snapshot = Snapshot {
            project: Some(crate::state::ProjectView {
                id: project.clone(),
                name: detail["name"].as_str().unwrap_or("project").to_string(),
                roots: detail["roots"]
                    .as_array()
                    .map(|roots| {
                        roots
                            .iter()
                            .filter_map(|root| root.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default(),
            }),
            bots: Vec::new(),
            home: Default::default(),
            home_works: Vec::new(),
            project_names: self.names.lock().expect("names lock").clone(),
            captains,
            plan,
            issues,
            asks: Vec::new(),
            unread: std::collections::BTreeMap::new(),
        };
        crate::attention::merge_unread_rows(
            &mut snapshot.unread,
            crate::attention::parse_captain_unread_rows(&detail),
        );

        // The bots are the window's owners now: one row per bot, in the route's order, and
        // each bot's threads read from its own record. The project JSON's `captains` is the
        // same list under its old name and is not read twice.
        if let Some((bots, owners, unread)) = self.bot_surface() {
            snapshot.bots = bots;
            snapshot.captains = owners;
            crate::attention::merge_unread_rows(&mut snapshot.unread, unread);
        }
        // Home's three bands, in the order the route sequences them.
        if let Ok(home) = self.get("/home") {
            let (bands, asks) = home_view(&home);
            self.note_home_targets(&bands.threads);
            crate::attention::merge_unread_rows(
                &mut snapshot.unread,
                crate::attention::parse_unread_rows(&home),
            );
            snapshot.home = bands;
            if !asks.is_empty() {
                snapshot.take_asks(asks);
            }
        }

        // The engine's turn state and its asks. Both routes are newer than the daemon this
        // window first learned from, so a route that does not exist yet is a quiet default
        // — settled, nothing waiting — never a failed window.
        let mut live = crate::state::LiveReply::default();
        if let Ok(value) = self.get(&format!("/projects/{project}/live")) {
            merge_live(&mut live, live_reply(&value));
        }
        let home_live = self.home_live_reply(Some(&project), None);
        merge_live(&mut live, home_live);
        snapshot.apply_live(&live);
        if let Ok(asks) = self.get(&format!("/projects/{project}/asks")) {
            let project_asks: Vec<crate::state::AskView> = asks["asks"]
                .as_array()
                .map(|asks| asks.iter().map(ask_view).collect())
                .unwrap_or_default();
            for ask in project_asks {
                if let Some(existing) = snapshot.asks.iter_mut().find(|known| known.id == ask.id) {
                    *existing = ask;
                } else {
                    snapshot.asks.push(ask);
                }
            }
        }
        self.attach_threadless(&mut snapshot, Some(&project));
        Ok(snapshot)
    }

    fn poll_live(&self, fetch_asks: bool) -> Result<crate::state::LiveReply, String> {
        let project = self.target().ok().map(|(project, _)| project);
        let mut reply = match &project {
            Some(project) => live_reply(&self.get(&format!("/projects/{project}/live"))?),
            None => crate::state::LiveReply::default(),
        };
        let root = self.root_target.lock().expect("root target lock").clone();
        if let Some((bot, Some(thread))) = root.clone() {
            let row = self.get(&format!("/bots/{bot}/threads/{thread}/live"))?;
            let root_live = live_reply(&json!({ "threads": [row] }));
            if let Some(mut reading) = root_live.threads.into_iter().next() {
                // A dispatch filed outside a conversation has no row of its own in any
                // thread read, so the root conversation's reading carries it here.
                let threadless = self.threadless_for_poll(project.as_deref(), reading.streaming);
                if !threadless.is_empty() {
                    let mut rows = reading.dispatches.take().unwrap_or_default();
                    for dispatch in threadless {
                        if !rows.iter().any(|known| known.id == dispatch.id) {
                            rows.push(dispatch);
                        }
                    }
                    reading.dispatches = Some(rows);
                }
                reply.threads.retain(|known| known.thread != reading.thread);
                reply.captains.retain(|(id, _)| id != &bot);
                reply.captains.push((bot, reading.status));
                reply.threads.push(reading);
            }
        }
        let skip_thread = root.as_ref().and_then(|(bot, thread)| {
            thread.as_ref().map(|thread| (bot.as_str(), thread.as_str()))
        });
        let extra = self.home_live_reply(project.as_deref(), skip_thread);
        merge_live(&mut reply, extra);
        if fetch_asks {
            let mut rows: Vec<crate::state::AskView> = match project {
                Some(project) => self.get(&format!("/projects/{project}/asks"))?["asks"]
                    .as_array().map(|asks| asks.iter().map(ask_view).collect()).unwrap_or_default(),
                None => Vec::new(),
            };
            if let Ok(global) = self.get("/asks") {
                for ask in global["asks"].as_array().into_iter().flatten().map(ask_view) {
                    if !rows.iter().any(|known| known.id == ask.id) {
                        rows.push(ask);
                    }
                }
            }
            reply.asks = Some(rows);
        }
        attach_work_dispatches(&mut reply.threads);
        Ok(reply)
    }

    fn send(&self, text: &str) -> Result<(), String> {
        self.send_message(&crate::state::OutgoingMessage {
            text: text.to_string(),
            ..Default::default()
        })
    }

    fn send_to_bot(&self, bot: &str, thread: Option<&str>, text: &str) -> Result<(), String> {
        self.send_message_to_bot(
            bot,
            thread,
            &crate::state::OutgoingMessage {
                text: text.to_string(),
                ..Default::default()
            },
        )
    }

    fn send_message(&self, message: &crate::state::OutgoingMessage) -> Result<(), String> {
        let (project, thread) = self.target()?;
        self.post(
            &format!("/projects/{project}/threads/{thread}/messages"),
            &message_body(message),
        )?;
        Ok(())
    }

    fn send_message_to_bot(
        &self,
        bot: &str,
        thread: Option<&str>,
        message: &crate::state::OutgoingMessage,
    ) -> Result<(), String> {
        let thread = match thread {
            Some(thread) => thread.to_string(),
            None => {
                let _guard = self.bot_send.lock().expect("bot send lock");
                let detail = self.get(&format!("/bots/{bot}"))?;
                match detail["threads"].as_array().and_then(|threads| threads.first())
                    .and_then(|thread| thread["id"].as_str()) {
                    Some(thread) => thread.to_string(),
                    None => self.post(&format!("/bots/{bot}/threads"), &json!({}))?["id"]
                        .as_str().ok_or("daemon did not return a thread id")?.to_string(),
                }
            }
        };
        {
            let mut root = self.root_target.lock().expect("root target lock");
            if let Some((id, known_thread)) = root.as_mut() && id == bot {
                *known_thread = Some(thread.clone());
            }
        }
        self.post(
            &format!("/bots/{bot}/threads/{thread}/messages"),
            &message_body(message),
        )?;
        Ok(())
    }

    fn create_project(&self, repo: Option<&str>, folder: Option<&str>) -> Result<String, String> {
        let body = match (repo, folder) {
            (Some(repo), None) => json!({"repo": repo}),
            (None, Some(folder)) => json!({"folder": folder}),
            _ => return Err("Enter either a GitHub repository or a folder.".into()),
        };
        let response = self.post("/projects", &body).map_err(|error| {
            if error.contains("overlap") {
                "This folder overlaps an existing project."
            } else if error.contains("destination already exists") {
                "The project destination already exists."
            } else if error.contains("repo must") {
                "Enter a repository as owner/name."
            } else {
                "The project could not be added."
            }.to_string()
        })?;
        response["folder"].as_str().map(str::to_string)
            .ok_or_else(|| "The daemon did not return the project folder.".to_string())
    }

    fn dispatch(
        &self,
        bot: &str,
        project: &str,
        instruction: &str,
        thread: Option<&str>,
    ) -> Result<(), String> {
        let mut body = json!({
            "bot": bot,
            "project": project,
            "instruction": instruction,
        });
        if let Some(thread) = thread.filter(|thread| !thread.is_empty()) {
            body["thread"] = json!(thread);
        }
        self.post("/dispatches", &body)?;
        Ok(())
    }

    fn retry_dispatch_fresh(&self, dispatch: &crate::state::ConversationDispatch) -> Result<(), String> {
        let mut body = json!({
            "bot": dispatch.bot,
            "project": dispatch.project,
            "instruction": dispatch.assignment,
            "retry": "fresh",
        });
        if let Some(thread) = &dispatch.thread {
            body["thread"] = json!(thread);
        }
        if let Some(issue) = &dispatch.issue {
            body["issue"] = json!(issue);
        }
        self.post("/dispatches", &body)?;
        Ok(())
    }

    fn file_issue(
        &self,
        project: &str,
        bot: Option<&str>,
        fields: &crate::state::IssueCreate,
    ) -> Result<crate::state::IssueView, String> {
        let mut body = json!({
            "title": fields.title,
            "description": fields.description,
        });
        if let Some(bot) = bot.filter(|bot| !bot.is_empty()) {
            body["bot"] = json!(bot);
        }
        if let Some(status) = fields.status {
            body["status"] = json!(status.as_str());
        }
        if let Some(priority) = fields.priority {
            body["priority"] = json!(priority.as_str());
        }
        if !fields.labels.is_empty() {
            body["labels"] = json!(fields.labels);
        }
        if let Some(assignee) = fields.assignee.as_deref().filter(|value| !value.trim().is_empty()) {
            body["assignee"] = json!(assignee);
        }
        if let Some(url) = fields.pull_request.as_deref().map(str::trim).filter(|url| !url.is_empty()) {
            body["pull_request"] = json!(url);
        }
        if let Some(dispatch) = fields.dispatch.as_deref().filter(|value| !value.trim().is_empty()) {
            body["dispatch"] = json!(dispatch);
        }
        if let Some(thread) = fields.thread.as_deref().filter(|value| !value.trim().is_empty()) {
            body["thread"] = json!(thread);
        }
        let value = self.post(&format!("/projects/{project}/issues"), &body)?;
        Ok(issue_view(&value))
    }

    fn issue_detail(&self, project: &str, issue: &str) -> Result<crate::state::IssueView, String> {
        let value = self.get_issue(&format!("/issues/{project}/{issue}"), &format!("/projects/{project}/issues/{issue}"))?;
        Ok(issue_view(&value))
    }

    fn set_issue_status(&self, project: &str, issue: &str, status: &str) -> Result<(), String> {
        self.post_issue(
            &format!("/issues/{project}/{issue}/status"),
            &format!("/projects/{project}/issues/{issue}/status"),
            &json!({ "status": status }),
        )?;
        Ok(())
    }

    fn edit_issue(
        &self,
        project: &str,
        issue: &str,
        changes: &crate::state::IssueChanges,
    ) -> Result<crate::state::IssueView, String> {
        let mut body = serde_json::Map::new();
        if let Some(title) = &changes.title {
            body.insert("title".into(), json!(title));
        }
        if let Some(description) = &changes.description {
            body.insert("description".into(), json!(description));
        }
        if let Some(status) = &changes.status {
            body.insert("status".into(), json!(status));
        }
        if let Some(assignee) = &changes.assignee {
            body.insert("assignee".into(), json!(assignee));
        }
        if let Some(priority) = &changes.priority {
            body.insert(
                "priority".into(),
                match priority {
                    Some(priority) => json!(priority.as_str()),
                    None => Value::Null,
                },
            );
        }
        if let Some(labels) = &changes.labels {
            body.insert("labels".into(), json!(labels));
        }
        if let Some(pull_request) = &changes.pull_request {
            body.insert("pull_request".into(), json!(pull_request));
        }
        if let Some(dispatch) = &changes.dispatch {
            body.insert("dispatch".into(), json!(dispatch));
        }
        if let Some(thread) = &changes.thread {
            body.insert("thread".into(), json!(thread));
        }
        if let Some(ticket) = &changes.external_ticket {
            body.insert("external_ticket".into(), json!(ticket));
        }
        let value = self.post_issue(
            &format!("/issues/{project}/{issue}/edit"),
            &format!("/projects/{project}/issues/{issue}/edit"),
            &Value::Object(body),
        )?;
        Ok(issue_view(&value))
    }

    fn comment_issue(
        &self,
        project: &str,
        issue: &str,
        bot: &str,
        body: &str,
    ) -> Result<crate::state::IssueView, String> {
        let value = self.post_issue(
            &format!("/issues/{project}/{issue}/comments"),
            &format!("/projects/{project}/issues/{issue}/comments"),
            &json!({ "bot": bot, "body": body }),
        )?;
        Ok(issue_view(&value))
    }

    fn link_issue_pull(
        &self,
        project: &str,
        issue: &str,
        url: &str,
    ) -> Result<crate::state::IssueView, String> {
        let value = self.post_issue(
            &format!("/issues/{project}/{issue}/pull"),
            &format!("/projects/{project}/issues/{issue}/pull"),
            &json!({ "url": url }),
        )?;
        Ok(issue_view(&value))
    }

    fn assign_issue(
        &self,
        project: &str,
        issue: &str,
        bot: &str,
    ) -> Result<crate::state::IssueView, String> {
        let value = self.post_issue(
            &format!("/issues/{project}/{issue}/assign"),
            &format!("/projects/{project}/issues/{issue}/assign"),
            &json!({ "bot": bot }),
        )?;
        Ok(issue_view(&value))
    }

    /// One live call's whole output. The route answers plain text while the turn is live and
    /// a JSON 410 once it settled, so it is read here rather than through `get`, which only
    /// speaks JSON and treats a 410 as a failure.
    fn tool_output(&self, call: &str) -> Result<crate::state::ToolOutput, String> {
        let (project, thread) = self.target()?;
        self.read_tool(&format!("/projects/{project}/threads/{thread}/tools/{call}"), call)
    }

    fn bot_tool_output(&self, bot: &str, thread: &str, call: &str) -> Result<crate::state::ToolOutput, String> {
        self.read_tool(&format!("/bots/{bot}/threads/{thread}/tools/{call}"), call)
    }

    fn answer_ask(&self, ask: &str, answer: Option<&str>, decline: bool) -> Result<(), String> {
        let body = match answer {
            Some(answer) if !decline => json!({ "answer": answer }),
            _ => json!({ "decline": true }),
        };
        self.post(&format!("/asks/{ask}/answer"), &body)?;
        Ok(())
    }

    /// `POST /bots/{bot}/threads/{thread}/seen`: marks through the entry the window last
    /// displayed, or through the latest entry when the thread has none on the wire yet.
    fn mark_thread_seen(
        &self,
        bot: &str,
        thread: &str,
        entry: Option<&str>,
    ) -> Result<crate::attention::SeenReply, String> {
        let body = match entry.filter(|entry| !entry.trim().is_empty()) {
            Some(entry) => json!({ "entry": entry }),
            None => json!({}),
        };
        let value = self.post(&format!("/bots/{bot}/threads/{thread}/seen"), &body)?;
        Ok(crate::attention::parse_seen_reply(&value))
    }

    fn apply_dispatch(&self, id: &str) -> Result<crate::state::ConversationDispatch, crate::state::LandingRefusal> {
        self.land(&format!("/dispatches/{id}/apply"))
    }

    fn open_dispatch_draft(&self, id: &str) -> Result<crate::state::ConversationDispatch, crate::state::LandingRefusal> {
        self.land(&format!("/dispatches/{id}/pull"))
    }

    fn dispatch_files(&self, id: &str) -> Result<crate::dispatch_diff::DispatchFiles, String> {
        let value = self.get(&format!("/dispatches/{id}/files"))?;
        crate::dispatch_diff::parse_files(&value)
    }

    fn dispatch_diff(&self, id: &str) -> Result<crate::dispatch_diff::DispatchDiff, String> {
        let value = self.get(&format!("/dispatches/{id}/diff"))?;
        crate::dispatch_diff::parse_diff(&value)
    }

    /// One evidence artifact's raw bytes by array index. The route answers the image itself
    /// with its `Content-Type`, or a JSON `{error}` refusal for a bad index, an inline item
    /// or a file the daemon will not read; that refusal text is what the pane shows.
    fn dispatch_evidence_raw(&self, id: &str, index: usize) -> Result<std::sync::Arc<[u8]>, String> {
        let request = format!(
            "GET /dispatches/{id}/evidence/{index}/raw HTTP/1.1\r\nHost: monkeyd\r\nConnection: close\r\n\r\n"
        );
        let raw = unix_request(&self.socket, &request)?;
        let (status, body) = split_bytes_response(&raw)?;
        if status == 200 {
            return Ok(std::sync::Arc::from(body));
        }
        let text = String::from_utf8_lossy(body);
        let message = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|value| value.get("error").and_then(Value::as_str).map(str::to_string))
            .unwrap_or_else(|| format!("monkeyd answered {status} for evidence {index}"));
        Err(message)
    }

    fn pull_list(
        &self,
        project: Option<&str>,
        state: Option<&str>,
    ) -> Result<crate::state::PullListView, String> {
        let value = self.get(&pull_list_path(project, state))?;
        crate::state::parse_pull_list(&value)
    }

    fn pull_overview(&self, url: &str) -> Result<crate::state::PullOverviewView, String> {
        let value = self.post("/pulls/get", &json!({ "url": url }))?;
        crate::state::parse_pull_overview(&value)
    }

    fn pull_checks(&self, url: &str) -> Result<crate::state::PullChecksView, String> {
        let value = self.post("/pulls/checks", &json!({ "url": url }))?;
        crate::state::parse_pull_checks(&value)
    }

    fn pull_comments(&self, url: &str) -> Result<crate::state::PullCommentsView, String> {
        let value = self.post("/pulls/comments", &json!({ "url": url }))?;
        crate::state::parse_pull_comments(&value)
    }

    fn post_pull_comment(&self, url: &str, body: &str) -> Result<(), String> {
        self.post("/pulls/comment", &json!({ "url": url, "body": body }))?;
        Ok(())
    }

    fn edit_pull(
        &self,
        url: &str,
        title: Option<&str>,
        body: Option<&str>,
    ) -> Result<crate::state::PullOverviewView, String> {
        let mut payload = json!({ "url": url });
        if let Some(title) = title {
            payload["title"] = json!(title);
        }
        if let Some(body) = body {
            payload["body"] = json!(body);
        }
        let value = self.post("/pulls/edit", &payload)?;
        crate::state::parse_pull_overview(&value)
    }
}

impl UnixBackend {
    /// A canonical issue read, with a fallback to the project-scoped alias for an older
    /// daemon that answers 404 "is not a route" to the cross-project path.
    fn get_issue(&self, canonical: &str, legacy: &str) -> Result<Value, String> {
        match self.get(canonical) {
            Ok(value) => Ok(value),
            Err(error) if error.contains("is not a route") => self.get(legacy),
            Err(error) => Err(error),
        }
    }

    /// A canonical issue mutation, with the same old-daemon fallback.
    fn post_issue(&self, canonical: &str, legacy: &str, body: &Value) -> Result<Value, String> {
        match self.post(canonical, body) {
            Ok(value) => Ok(value),
            Err(error) if error.contains("is not a route") => self.post(legacy, body),
            Err(error) => Err(error),
        }
    }

    fn read_tool(&self, path: &str, call: &str) -> Result<crate::state::ToolOutput, String> {
        let request = format!(
            "GET {path} HTTP/1.1\r\nHost: monkeyd\r\nConnection: close\r\n\r\n"
        );
        let raw = unix_request(&self.socket, &request)?;
        let (status, text) = split_response(&raw)?;
        match status {
            200 => Ok(crate::state::ToolOutput::Lines(lines_of(&text))),
            410 => Ok(crate::state::ToolOutput::Settled),
            _ => Err(serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|value| value["error"].as_str().map(str::to_string))
                .unwrap_or_else(|| format!("monkeyd answered {status} for call {call}"))),
        }
    }

}

/// `GET /projects/:id/live` answers one poll: per thread, the `status` the wire names and
/// the `live` object (context, queue, and the stream itself); per captain, the rollup the
/// rail reads. The window copies it and decides nothing.
fn live_reply(live: &Value) -> crate::state::LiveReply {
    let mut threads: Vec<crate::state::ThreadLive> = live["threads"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|thread| {
            let id = thread
                .get("thread")
                .and_then(Value::as_str)
                .or_else(|| thread.get("id").and_then(Value::as_str))?;
            let view = &thread["live"];
            Some(crate::state::ThreadLive {
                thread: id.to_string(),
                status: crate::state::TurnState::parse(
                    thread["status"].as_str().unwrap_or("idle"),
                ),
                open_asks: thread["open_asks"].as_u64().unwrap_or(0) as usize,
                entry: view["message_id"].as_str().unwrap_or_default().to_string(),
                streaming: view["streaming"].as_bool().unwrap_or(false),
                settled: view["settled"].as_bool().unwrap_or(false),
                started_at: view["started_at"].as_str().and_then(crate::state::parse_epoch_ms),
                text: view["text"].as_str().unwrap_or_default().to_string(),
                thinking: view["thinking"].as_str().unwrap_or_default().to_string(),
                thinking_blocks: thinking_blocks_of(&view["thinking_blocks"]),
                tools: tools_of(&view["tools"]),
                context_percent: view["context_percent"].as_u64().map(|p| p as u8),
                queued: view["queued"].as_u64().unwrap_or(0) as usize,
                works: thread["works"]
                    .as_array()
                    .map(|works| works.iter().map(work_view).collect())
                    .unwrap_or_default(),
                dispatches: thread["dispatches"].as_array()
                    .map(|items| items.iter().map(conversation_dispatch).collect()),
                unread: (thread.get("unread").is_some()
                    || thread.get("unread_count").is_some())
                .then(|| crate::attention::parse_unread(thread)),
            })
        })
        .collect();
    attach_work_dispatches(&mut threads);
    let captains = live["captains"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|rollup| {
            let id = rollup
                .get("captain")
                .and_then(Value::as_str)
                .or_else(|| rollup.get("id").and_then(Value::as_str))?;
            Some((
                id.to_string(),
                crate::state::TurnState::parse(rollup["status"].as_str().unwrap_or("idle")),
            ))
        })
        .collect();
    crate::state::LiveReply {
        threads,
        captains,
        asks: None,
    }
}

/// Combines live readings from several routes into one reply: threads and captain rollups
/// are kept once each, the first read winning a duplicate thread.
fn merge_live(base: &mut crate::state::LiveReply, extra: crate::state::LiveReply) {
    for reading in extra.threads {
        if !base.threads.iter().any(|known| known.thread == reading.thread) {
            base.threads.push(reading);
        }
    }
    for (id, status) in extra.captains {
        if let Some((_, known)) = base.captains.iter_mut().find(|(known, _)| *known == id) {
            *known = status;
        } else {
            base.captains.push((id, status));
        }
    }
}

fn attach_work_dispatches(threads: &mut [crate::state::ThreadLive]) {
    let records: Vec<crate::state::ConversationDispatch> = threads.iter()
        .flat_map(|thread| thread.dispatches.iter().flatten().cloned())
        .collect();
    for thread in threads {
        for work in &thread.works {
            if let Some(id) = &work.work
                && let Some(record) = records.iter().find(|record| &record.id == id)
            {
                let dispatches = thread.dispatches.get_or_insert_with(Vec::new);
                if !dispatches.iter().any(|known| known.id == *id) {
                    dispatches.push(record.clone());
                }
            }
        }
    }
}



/// One work item of `works[]`: the live fields, plus the work's identity, thinking, and the
/// daemon's progress snapshot. Absent fields read as nothing, never as a value the window
/// makes up.
fn work_view(value: &Value) -> crate::state::WorkLive {
    crate::state::WorkLive {
        work: value["work"].as_str().map(str::to_string),
        entry: value["message_id"].as_str().unwrap_or_default().to_string(),
        text: value["text"].as_str().unwrap_or_default().to_string(),
        thinking: value["thinking"].as_str().unwrap_or_default().to_string(),
        thinking_blocks: thinking_blocks_of(&value["thinking_blocks"]),
        tools: tools_of(&value["tools"]),
        streaming: value["streaming"].as_bool().unwrap_or(false),
        settled: value["settled"].as_bool().unwrap_or(false),
        steps: value["progress"]["steps"].as_u64(),
        last_tool: value["progress"]["last_tool"].as_str().map(str::to_string),
        last_activity: value["progress"]["last_activity"].as_str().map(str::to_string),
        started_at: value["started_at"].as_str().and_then(crate::state::parse_epoch_ms),
    }
}

/// The live tool rows, from `/live`'s own shape.
fn tools_of(value: &Value) -> Vec<crate::state::LiveToolView> {
    value
        .as_array()
        .map(|tools| {
            tools
                .iter()
                .map(|tool| crate::state::LiveToolView {
                    call: tool["call_id"]
                        .as_str()
                        .or_else(|| tool["call"].as_str())
                        .unwrap_or_default()
                        .to_string(),
                    name: tool["name"].as_str().unwrap_or_default().to_string(),
                    summary: tool["summary"].as_str().unwrap_or_default().to_string(),
                    tail: lines_of(tool["tail"].as_str().unwrap_or_default()),
                    lines: tool["lines"].as_u64().unwrap_or(0) as usize,
                    done: tool["done"].as_bool().unwrap_or(false),
                    duration_ms: tool["duration_ms"].as_u64(),
                    exit_code: tool["exit_code"].as_i64().and_then(|code| i32::try_from(code).ok()),
                    status: tool_status(&tool["status"]),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The engine's completion state for one tool call: `ok` or `failed`, else absent. Any other
/// value is left out rather than guessed at.
fn tool_status(value: &Value) -> Option<String> {
    match value.as_str() {
        Some("ok") => Some("ok".to_string()),
        Some("failed") => Some("failed".to_string()),
        _ => None,
    }
}

/// The live payload's `thinking_blocks[]`, in stream order. A missing or malformed entry reads
/// as an empty list; each block keeps only the fields the wire actually carried.
fn thinking_blocks_of(value: &Value) -> Vec<crate::state::ThinkingBlockView> {
    value
        .as_array()
        .map(|blocks| {
            blocks
                .iter()
                .map(|block| crate::state::ThinkingBlockView {
                    id: block["id"].as_str().unwrap_or_default().to_string(),
                    text: block["text"].as_str().unwrap_or_default().to_string(),
                    started_at: block["started_at"]
                        .as_str()
                        .and_then(crate::state::parse_epoch_ms),
                    duration_ms: block["duration_ms"].as_u64(),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn optional_text(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

fn issue_view(issue: &Value) -> crate::state::IssueView {
    use crate::state::{
        IssuePriority, IssueView,
    };
    let id = issue["id"].as_str().unwrap_or_default().to_string();
    let project = issue["project"].as_str().unwrap_or_default().to_string();
    let qualified_id = issue["qualified_id"]
        .as_str()
        .filter(|key| !key.trim().is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| {
            if project.is_empty() {
                id.clone()
            } else {
                format!("{project}/{id}")
            }
        });
    let captain = issue["captain"]
        .as_str()
        .or_else(|| issue["bot"].as_str())
        .unwrap_or_default()
        .to_string();
    let labels = issue["labels"]
        .as_array()
        .map(|labels| {
            labels
                .iter()
                .filter_map(|label| label.as_str().map(str::trim))
                .filter(|label| !label.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let pulls = issue["pulls"]
        .as_array()
        .map(|pulls| pulls.iter().map(issue_pull_chip).collect())
        .unwrap_or_default();
    let dispatches = issue["dispatches"]
        .as_array()
        .map(|dispatches| dispatches.iter().map(issue_dispatch_chip).collect())
        .unwrap_or_default();
    let threads = issue["threads"]
        .as_array()
        .map(|threads| threads.iter().map(issue_thread_chip).collect())
        .unwrap_or_default();
    let comments = issue["comments"]
        .as_array()
        .map(|comments| comments.iter().map(issue_comment_view).collect())
        .unwrap_or_default();
    IssueView {
        id,
        project,
        qualified_id,
        captain,
        title: issue["title"].as_str().unwrap_or_default().to_string(),
        status: crate::state::Status::parse(issue["status"].as_str().unwrap_or("todo")),
        body: issue["body"]
            .as_str()
            .or_else(|| issue["description"].as_str())
            .unwrap_or_default()
            .to_string(),
        pull_request: issue["pull_request"].as_str().map(str::to_string),
        priority: issue["priority"]
            .as_str()
            .and_then(IssuePriority::parse),
        labels,
        assignee: optional_text(&issue["assignee"]),
        dispatch: optional_text(&issue["dispatch"]),
        thread: optional_text(&issue["thread"]),
        pulls,
        dispatches,
        threads,
        comments,
    }
}

fn issue_comment_view(value: &Value) -> crate::state::IssueCommentView {
    use crate::state::IssueCommentView;
    IssueCommentView {
        id: value["id"].as_str().unwrap_or_default().to_string(),
        bot: value["bot"].as_str().unwrap_or_default().to_string(),
        at: value["at"].as_str().unwrap_or_default().to_string(),
        body: value["body"].as_str().unwrap_or_default().to_string(),
        dispatch: optional_text(&value["dispatch"]),
    }
}

fn issue_pull_chip(value: &Value) -> crate::state::IssuePullChip {
    use crate::state::{IssuePullChip, PullVerdict};
    IssuePullChip {
        url: value["url"].as_str().unwrap_or_default().to_string(),
        repo: optional_text(&value["repo"]),
        number: value["number"].as_u64(),
        title: optional_text(&value["title"]),
        state: optional_text(&value["state"]),
        draft: value["draft"].as_bool(),
        verdict: value["verdict"].as_str().and_then(PullVerdict::parse),
        readable: value["readable"].as_bool().unwrap_or(true),
        error: optional_text(&value["error"]),
    }
}

fn issue_dispatch_chip(value: &Value) -> crate::state::IssueDispatchChip {
    use crate::state::{ConversationPull, IssueDispatchChip};
    let pull = value["pull"].as_object().and_then(|_| {
        let url = value["pull"]["url"].as_str().filter(|url| !url.is_empty())?;
        let number = value["pull"]["number"].as_u64().filter(|number| *number > 0)?;
        Some(ConversationPull {
            url: url.to_string(),
            number,
        })
    });
    IssueDispatchChip {
        id: value["id"].as_str().unwrap_or_default().to_string(),
        issue: optional_text(&value["issue"]),
        project: optional_text(&value["project"]),
        bot: value["bot"].as_str().unwrap_or_default().to_string(),
        thread: optional_text(&value["thread"]),
        state: value["state"].as_str().unwrap_or_default().to_string(),
        summary: optional_text(&value["summary"]),
        pull,
        at: value["at"].as_str().map(clock_of).unwrap_or_default(),
        duration_ms: value["duration_ms"].as_u64(),
    }
}

fn issue_thread_chip(value: &Value) -> crate::state::IssueThreadChip {
    use crate::state::IssueThreadChip;
    IssueThreadChip {
        id: value["id"].as_str().unwrap_or_default().to_string(),
        bot: optional_text(&value["bot"]),
        project: optional_text(&value["project"]),
        session: optional_text(&value["session"]),
        unread: value["unread"].as_bool().unwrap_or(false),
        unread_count: value["unread_count"].as_u64().unwrap_or(0) as usize,
    }
}

/// A captain and its threads, each thread carrying the entries it holds.
fn captain_view(captain: &Value) -> crate::state::CaptainView {
    let threads = captain["threads"]
        .as_array()
        .map(|threads| threads.iter().map(thread_view).collect())
        .unwrap_or_default();
    crate::state::CaptainView {
        id: captain["id"].as_str().unwrap_or_default().to_string(),
        name: captain["name"].as_str().unwrap_or("captain").to_string(),
        threads,
        turn: crate::state::TurnState::Idle,
    }
}

fn thread_view(thread: &Value) -> crate::state::ThreadView {
    let entries: Vec<crate::state::EntryView> = thread["entries"]
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .map(|entry| {
                    let mut parts: Vec<_> = entry["parts"]
                        .as_array()
                        .map(|parts| parts.iter().map(part_view).collect())
                        .unwrap_or_default();
                    if entry["role"].as_str() == Some("captain")
                        && parts.len() == 1
                        && matches!(parts.first(), Some(crate::state::PartView::Text(_)))
                        && let Some(answer) = crate::root_answer::parse(&entry["root_answer"])
                    {
                        parts.push(crate::state::PartView::RootAnswer(Box::new(answer)));
                    }
                    if let Some(work) = entry["work"].as_str() {
                        parts.push(crate::state::PartView::WorkJournal {
                            work: work.to_string(),
                            state: entry["work_state"].as_str().map(str::to_string),
                            result: result_view(&entry["dispatch_result"]),
                        });
                    }
                    crate::state::EntryView {
                        id: entry["id"].as_str().unwrap_or_default().to_string(),
                        role: entry["role"].as_str().unwrap_or("system").to_string(),
                        parts,
                        route: crate::route::WorkRoute::from_json(&entry["route"]),
                        reply_to: entry["reply_to"]
                            .as_str()
                            .filter(|id| !id.is_empty())
                            .map(str::to_string),
                        duration_ms: entry["duration_ms"].as_u64(),
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    crate::state::ThreadView {
        id: thread["id"].as_str().unwrap_or_default().to_string(),
        title: crate::state::ThreadView::title_of(&entries),
        entries,
        // Settled, nothing waiting, nothing queued: the `/live` route says otherwise when
        // the engine runs, and a thread the route never names is a resting one.
        live: crate::state::LiveView {
            dispatches: thread["dispatches"].as_array().into_iter().flatten()
                .map(conversation_dispatch).map(|dispatch| (dispatch.id.clone(), dispatch)).collect(),
            ..Default::default()
        },
    }
}

#[cfg(test)]
mod briefing_wire_tests {
    use super::briefing_view;
    use serde_json::json;

    #[test]
    fn briefing_keeps_recorded_results_and_evidence_availability() {
        let mut value = json!({
            "briefing_version": 1, "generated_at": "2026-12-21T10:00:00Z",
            "active_dispatches": [{"id": "running", "state": "running", "assignment": "Investigate"}],
            "completed": [{"dispatch": {
                "id": "settled", "state": "settled", "assignment": "Fix",
                "result": {"summary": "Fixed", "evidence": [
                    {"label": "Log", "available": true}, {"label": "Screenshot", "available": false}
                ]},
                "pull": {"url": "https://github.com/a/b/pull/1", "number": 1}
            }, "issue": {"title": "Repair"}}]
        });
        let briefing = briefing_view(&value).unwrap();
        assert_eq!(briefing.active[0].state, "running");
        assert_eq!(briefing.completed[0].issue_title.as_deref(), Some("Repair"));
        assert_eq!(briefing.completed[0].evidence.iter().map(|item| item.available).collect::<Vec<_>>(), [true, false]);
        assert_eq!(briefing.completed[0].dispatch.pull.as_ref().unwrap().number, 1);
        value["completed"][0]["dispatch"]["result"] = serde_json::Value::Null;
        assert!(briefing_view(&value).unwrap().completed[0].dispatch.result.is_none());
        value["active_dispatches"][0]["state"] = json!("mystery");
        assert!(briefing_view(&value).is_err());
    }
}

fn briefing_view(value: &Value) -> Result<crate::state::GroundedBriefing, String> {
    use crate::state::{BriefingCompletion, BriefingEvidence, GroundedBriefing};
    let invalid = || "The daemon returned an invalid briefing.".to_string();
    if value["briefing_version"].as_u64() != Some(1) {
        return Err(invalid());
    }
    let generated_at = value["generated_at"].as_str().filter(|value| !value.is_empty()).ok_or_else(invalid)?.to_string();
    let active = value["active_dispatches"].as_array().ok_or_else(invalid)?.iter().map(|row| {
        if row["id"].as_str().is_none_or(str::is_empty)
            || !matches!(row["state"].as_str(), Some("queued" | "running"))
            || row["assignment"].as_str().is_none()
        {
            return Err(invalid());
        }
        Ok(conversation_dispatch(row))
    }).collect::<Result<Vec<_>, _>>()?;
    let completed = value["completed"].as_array().ok_or_else(invalid)?.iter().map(|row| {
        let dispatch = &row["dispatch"];
        if dispatch["id"].as_str().is_none_or(str::is_empty)
            || dispatch["state"].as_str() != Some("settled")
        {
            return Err(invalid());
        }
        let evidence = if dispatch["result"].is_null() {
            Vec::new()
        } else {
            if dispatch["result"]["summary"].as_str().is_none() {
                return Err(invalid());
            }
            dispatch["result"]["evidence"].as_array().ok_or_else(invalid)?.iter().map(|item| {
                Ok(BriefingEvidence {
                    label: item["label"].as_str().filter(|label| !label.is_empty()).ok_or_else(invalid)?.to_string(),
                    available: item["available"].as_bool().ok_or_else(invalid)?,
                })
            }).collect::<Result<Vec<_>, String>>()?
        };
        let issue_title = match &row["issue"] {
            Value::Null => None,
            issue => Some(issue["title"].as_str().ok_or_else(invalid)?.to_string()),
        };
        Ok(BriefingCompletion { dispatch: conversation_dispatch(dispatch), issue_title, evidence })
    }).collect::<Result<Vec<_>, String>>()?;
    Ok(GroundedBriefing { generated_at, active, completed })
}

fn conversation_dispatch(value: &Value) -> crate::state::ConversationDispatch {
    use crate::state::ConversationDispatch;
    ConversationDispatch {
        id: value["id"].as_str().unwrap_or_default().to_string(),
        bot: value["bot"].as_str().unwrap_or_default().to_string(),
        thread: value["thread"].as_str().filter(|thread| !thread.is_empty()).map(str::to_string),
        project: value["project"].as_str().unwrap_or_default().to_string(),
        assignment: value["assignment"].as_str().unwrap_or_default().to_string(),
        state: value["state"].as_str().unwrap_or_default().to_string(),
        branch: value["branch"].as_str().filter(|branch| !branch.is_empty()).map(str::to_string),
        at: value["at"].as_str().map(clock_of).unwrap_or_default(),
        cost: dispatch_cost(&value["cost"]),
        reason: value["reason"].as_str().map(str::to_string),
        timeout_recovery: value["recovery"]["kind"].as_str() == Some("timeout"),
        recovery_choices: strings(&value["recovery"]["choices"]),
        result: result_view(&value["result"]),
        // An old record without these reads as not applied, with no issue and no draft.
        applied: value["applied"].as_bool().unwrap_or(false),
        issue: value["issue"].as_str().filter(|issue| !issue.is_empty()).map(str::to_string),
        issue_qualified_id: value["issue_qualified_id"]
            .as_str()
            .filter(|key| !key.trim().is_empty())
            .map(str::to_string)
            .or_else(|| {
                let issue = value["issue"].as_str().filter(|issue| !issue.is_empty())?;
                let project = value["project"].as_str().filter(|project| !project.is_empty())?;
                Some(format!("{project}/{issue}"))
            }),
        pull: conversation_pull(&value["pull"]),
        progress: value["progress"].as_object().map(|_| crate::state::DispatchProgress {
            text: value["progress"]["text"].as_str().unwrap_or_default().to_string(),
            tools: value["progress"]["tools"]
                .as_array()
                .map(|tools| {
                    tools
                        .iter()
                        .filter_map(|tool| tool["name"].as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default(),
        }),
        route: crate::route::WorkRoute::from_json(&value["route"]),
        duration_ms: value["duration_ms"].as_u64(),
    }
}

fn result_view(value: &Value) -> Option<crate::state::ConversationResult> {
    value.as_object().map(|_| crate::state::ConversationResult {
        summary: value["summary"].as_str().unwrap_or_default().to_string(),
        changed: strings(&value["changed"]),
        findings: strings(&value["findings"]),
        questions: strings(&value["questions"]),
        report: value["report"].as_str().map(str::to_string),
        evidence: crate::evidence::parse_result_evidence(&value["evidence"]),
    })
}

fn conversation_pull(value: &Value) -> Option<crate::state::ConversationPull> {
    let url = value["url"].as_str().filter(|url| !url.is_empty())?;
    let number = value["number"].as_u64().filter(|number| *number > 0)?;
    Some(crate::state::ConversationPull { url: url.to_string(), number })
}

/// `GET /home` as the window's dashboard: projects with their open issues, the suggestions
/// that point at one, and the conversations the route names. Its asks are the same rows the
/// project route answers with — this route has the bot's name on each — and an ask is drawn
/// in its own bot's conversation, never in a band of its own.
fn home_view(home: &Value) -> (crate::state::HomeView, Vec<crate::state::AskView>) {
    let mut asks: Vec<crate::state::AskView> = home["needs"]["asks"]
        .as_array()
        .map(|asks| asks.iter().map(ask_view).collect())
        .unwrap_or_default();
    for suggestion in home["suggestions"].as_array().into_iter().flatten() {
        if matches!(suggestion["kind"].as_str(), Some("unworked_issue" | "failing_check")) {
            let ask = ask_view(&suggestion["ask"]);
            if !ask.id.is_empty() && !asks.iter().any(|known| known.id == ask.id) {
                asks.push(ask);
            }
        }
    }
    let bands = crate::state::HomeView {
        root_bot: home["root"]["bot"].as_str().unwrap_or_default().to_string(),
        root_catch_up: home["root"]["catch_up"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        root_updated: home["root"]["updated_at"]
            .as_str()
            .map(clock_of)
            .unwrap_or_default(),
        needs_asks: asks.iter().map(|ask| ask.id.clone()).collect(),
        proposals: home["needs"]["proposals"]
            .as_array()
            .map(|proposals| proposals.iter().filter_map(proposal_view).collect())
            .unwrap_or_default(),
        changed_bots: home["changed"]["bots"]
            .as_array()
            .map(|bots| bots.iter().map(catch_up_view).collect())
            .unwrap_or_default(),
        changed_dispatches: home["changed"]["dispatches"]
            .as_array()
            .map(|dispatches| dispatches.iter().map(conversation_dispatch).collect())
            .unwrap_or_default(),
        changed_plans: home["changed"]["plans"]
            .as_array()
            .map(|plans| plans.iter().map(plan_gate_view).collect())
            .unwrap_or_default(),
        threads: home["threads"]
            .as_array()
            .map(|threads| threads.iter().map(thread_brief).collect())
            .unwrap_or_default(),
        projects: home["projects"].as_array().into_iter().flatten().filter_map(|project| {
            Some(crate::state::HomeProject {
                id: project["id"].as_str()?.to_string(),
                name: project["name"].as_str()?.to_string(),
                issues: project["issues"].as_array()?.iter().filter_map(|issue| {
                    let id = issue["id"].as_str()?.to_string();
                    let project_id = issue["project"]
                        .as_str()
                        .or_else(|| project["id"].as_str())
                        .unwrap_or_default()
                        .to_string();
                    let qualified_id = issue["qualified_id"]
                        .as_str()
                        .filter(|key| !key.trim().is_empty())
                        .map(str::to_string)
                        .unwrap_or_else(|| {
                            if project_id.is_empty() {
                                id.clone()
                            } else {
                                format!("{project_id}/{id}")
                            }
                        });
                    Some(crate::state::HomeIssue {
                        id,
                        project: project_id,
                        qualified_id,
                        title: issue["title"].as_str()?.to_string(),
                        status: issue["status"].as_str()?.to_string(),
                        assignee: issue["assignee"].as_str().map(str::to_string),
                        dispatch_running: issue["dispatch_running"].as_bool().unwrap_or(false),
                        pull_request: issue["pull_request"].as_str().map(str::to_string),
                        priority: issue["priority"]
                            .as_str()
                            .and_then(crate::state::IssuePriority::parse),
                        labels: issue["labels"]
                            .as_array()
                            .map(|labels| {
                                labels
                                    .iter()
                                    .filter_map(|label| label.as_str().map(str::trim))
                                    .filter(|label| !label.is_empty())
                                    .map(str::to_string)
                                    .collect()
                            })
                            .unwrap_or_default(),
                    })
                }).collect(),
                recently_completed: project["recently_completed"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|issue| Some(crate::state::RecentlyCompletedIssue {
                        id: issue["id"].as_str()?.to_string(),
                        title: issue["title"].as_str()?.to_string(),
                        status: issue["status"].as_str()?.to_string(),
                        completed_at: issue["completed_at"].as_str().unwrap_or_default().to_string(),
                        assignee: issue["assignee"].as_str().map(str::to_string),
                        pull_request: issue["pull_request"].as_str().map(str::to_string),
                    }))
                    .collect(),
            })
        }).collect(),
        suggestions: home["suggestions"].as_array().into_iter().flatten().filter_map(|suggestion| {
            let kind = suggestion["kind"].as_str()?;
            if !matches!(kind, "unworked_issue" | "failing_check") { return None; }
            Some(crate::state::HomeSuggestion {
                kind: kind.to_string(),
                project: suggestion["project"].as_str()?.to_string(),
                issue: suggestion["issue"].as_str()?.to_string(),
                ask: suggestion["ask"]["id"].as_str()?.to_string(),
            })
        }).collect(),
    };
    (bands, asks)
}

fn catch_up_view(value: &Value) -> crate::state::BotCatchUp {
    crate::state::BotCatchUp {
        bot: value["bot"].as_str().unwrap_or_default().to_string(),
        name: value["name"].as_str().unwrap_or("bot").to_string(),
        kind: crate::state::BotKind::parse(value["kind"].as_str().unwrap_or("specialist")),
        catch_up: value["catch_up"].as_str().unwrap_or_default().to_string(),
        updated_at: value["updated_at"].as_str().map(clock_of).unwrap_or_default(),
    }
}

/// A dispatch's spend as the person reads it: a fixed two-decimal dollar string for the
/// daemon's numeric cost, and the daemon's own words when it sends one.
fn dispatch_cost(value: &Value) -> String {
    value.as_str().map(str::to_string)
        .or_else(|| value.as_f64().map(|cost| format!("${cost:.2}")))
        .unwrap_or_default()
}

fn plan_gate_view(value: &Value) -> crate::state::PlanGateView {
    crate::state::PlanGateView {
        project: value["project"].as_str().unwrap_or_default().to_string(),
        plan: value["plan"].as_str().unwrap_or_default().to_string(),
        title: value["title"].as_str().unwrap_or("Plan").to_string(),
        gate: value["gate"].as_str().unwrap_or("open").to_string(),
        bot: value["bot"].as_str().filter(|id| !id.is_empty()).map(str::to_string),
        thread: value["thread"].as_str().filter(|id| !id.is_empty()).map(str::to_string),
    }
}

fn thread_brief(value: &Value) -> crate::state::ThreadBrief {
    crate::state::ThreadBrief {
        id: value["id"].as_str().unwrap_or_default().to_string(),
        bot: value["bot"].as_str().unwrap_or_default().to_string(),
        bot_kind: crate::state::BotKind::parse(value["bot_kind"].as_str().unwrap_or("specialist")),
        project: value["project"].as_str().map(str::to_string),
        status: crate::state::TurnState::parse(value["status"].as_str().unwrap_or("idle")),
        open_asks: value["open_asks"].as_u64().unwrap_or(0) as usize,
        last_at: value["last"]["at"].as_str().map(clock_of).unwrap_or_default(),
        last_text: value["last"]["text"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
    }
}

/// An ISO stamp as the clock a person reads: "14:41".
fn clock_of(stamp: &str) -> String {
    stamp
        .split('T')
        .nth(1)
        .map(|rest| rest.chars().take(5).collect())
        .unwrap_or_else(|| stamp.to_string())
}

/// Text as lines: what a tool route answers with, kept whole.
fn lines_of(text: &str) -> Vec<String> {
    let body = text.strip_suffix('\n').unwrap_or(text);
    if body.is_empty() {
        return Vec::new();
    }
    body.split('\n').map(str::to_string).collect()
}

/// One message body for either message route: text, optional attachments with their paths
/// and display names, and the reply target when one is set. An attachment-only message
/// omits the text field; the daemon accepts either an empty string or an omitted text.
fn message_body(message: &crate::state::OutgoingMessage) -> Value {
    let mut body = serde_json::Map::new();
    if !message.text.trim().is_empty() || message.attachments.is_empty() {
        body.insert("text".into(), Value::String(message.text.clone()));
    }
    if !message.attachments.is_empty() {
        let items: Vec<Value> = message
            .attachments
            .iter()
            .map(|file| {
                let mut item = serde_json::Map::new();
                item.insert("path".into(), Value::String(file.path.clone()));
                if !file.name.trim().is_empty() {
                    item.insert("name".into(), Value::String(file.name.clone()));
                }
                Value::Object(item)
            })
            .collect();
        body.insert("attachments".into(), Value::Array(items));
    }
    if let Some(reply_to) = message.reply_to.as_deref().filter(|id| !id.trim().is_empty()) {
        body.insert("reply_to".into(), Value::String(reply_to.to_string()));
    }
    Value::Object(body)
}

fn part_view(part: &Value) -> crate::state::PartView {
    match part["kind"].as_str().unwrap_or("text") {
        "table" => crate::state::PartView::Table {
            columns: strings(&part["columns"]),
            rows: part["rows"]
                .as_array()
                .map(|rows| rows.iter().map(strings).collect())
                .unwrap_or_default(),
        },
        "graph" => crate::state::PartView::Graph {
            title: part["title"].as_str().unwrap_or("graph").to_string(),
            series: part["series"]
                .as_array()
                .map(|series| series.iter().map(series_view).collect())
                .unwrap_or_default(),
        },
        "report" => crate::state::PartView::Report {
            title: part["title"].as_str().unwrap_or("report").to_string(),
            body: part["body"].as_str().unwrap_or_default().to_string(),
        },
        "tool" => crate::state::PartView::Tool {
            call: part["call"].as_str().unwrap_or_default().to_string(),
            name: part["name"].as_str().unwrap_or_default().to_string(),
            command: part["command"].as_str().unwrap_or_default().to_string(),
            output: strings(&part["output"]),
            done: part["done"].as_bool().unwrap_or(false),
            exit_code: part["exit_code"].as_i64().and_then(|code| i32::try_from(code).ok()),
            duration_ms: part["duration_ms"].as_u64(),
            status: tool_status(&part["status"]),
        },
        "crew" => crate::state::PartView::Crew {
            name: part["name"].as_str().unwrap_or_default().to_string(),
            line: part["line"].as_str().unwrap_or_default().to_string(),
        },
        "file" => crate::state::PartView::File {
            name: part["name"].as_str().unwrap_or("file").to_string(),
            size: part["size"].as_u64().unwrap_or(0),
            path: part["path"].as_str().unwrap_or_default().to_string(),
        },
        _ => crate::state::PartView::Text(
            part["text"].as_str().unwrap_or_default().to_string(),
        ),
    }
}

fn series_view(series: &Value) -> crate::state::SeriesView {
    crate::state::SeriesView {
        label: series["label"].as_str().unwrap_or("series").to_string(),
        points: series["points"]
            .as_array()
            .map(|points| {
                points
                    .iter()
                    .filter_map(|point| match point.as_array().map(Vec::as_slice) {
                        Some([x, y]) => Some((x.as_f64()?, y.as_f64()?)),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default(),
    }
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .map(|item| item.as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

fn no_project() -> String {
    "no project yet: create one with `monkeyd project new <folder>`".to_string()
}


pub(crate) fn unix_request(socket: &Path, request: &str) -> Result<Vec<u8>, String> {
    unix_request_with_timeout(socket, request, None)
}

pub(crate) fn unix_request_with_timeout(
    socket: &Path,
    request: &str,
    read_timeout: Option<Duration>,
) -> Result<Vec<u8>, String> {
    use std::io::{Read, Write};
    let mut stream = std::os::unix::net::UnixStream::connect(socket).map_err(|_| {
        format!(
            "monkeyd is not running at {}: start it with `monkeyd serve`",
            socket.display()
        )
    })?;
    if let Some(timeout) = read_timeout {
        stream
            .set_read_timeout(Some(timeout))
            .map_err(|error| format!("could not set a read timeout on monkeyd: {error}"))?;
    }
    stream
        .write_all(request.as_bytes())
        .map_err(|error| format!("could not talk to monkeyd: {error}"))?;
    stream
        .shutdown(std::net::Shutdown::Write)
        .map_err(|error| format!("could not talk to monkeyd: {error}"))?;
    let mut raw = Vec::new();
    stream
        .read_to_end(&mut raw)
        .map_err(|error| format!("could not read monkeyd's answer: {error}"))?;
    Ok(raw)
}

pub(crate) fn split_response(raw: &[u8]) -> Result<(u16, String), String> {
    let (status, body) = split_bytes_response(raw)?;
    Ok((status, String::from_utf8_lossy(body).to_string()))
}

/// Splits an HTTP answer without decoding its body, so binary artifacts keep every byte.
pub(crate) fn split_bytes_response(raw: &[u8]) -> Result<(u16, &[u8]), String> {
    let end = raw
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or_else(|| "monkeyd answered without headers".to_string())?;
    let head = String::from_utf8_lossy(&raw[..end]);
    let status = head
        .split_whitespace()
        .nth(1)
        .and_then(|status| status.parse().ok())
        .ok_or_else(|| "monkeyd answered without a status".to_string())?;
    Ok((status, &raw[end + 4..]))
}

fn bot_inbox_wait_view(
    bot: &str,
    value: &Value,
) -> Result<crate::state::BotInboxWait, crate::state::BotInboxWaitError> {
    let invalid = || {
        crate::state::BotInboxWaitError::Failed("The daemon returned an invalid inbox wait response.".into())
    };
    if value["bot"].as_str() != Some(bot) {
        return Err(invalid());
    }
    let cursor = value["cursor"]
        .as_str()
        .filter(|cursor| !cursor.is_empty())
        .ok_or_else(invalid)?;
    let reason = match value["reason"].as_str() {
        Some("handshake") => crate::state::BotInboxWaitReason::Handshake,
        Some("changed") => crate::state::BotInboxWaitReason::Changed,
        Some("timeout") => crate::state::BotInboxWaitReason::Timeout,
        Some("reset") => crate::state::BotInboxWaitReason::Reset,
        _ => return Err(invalid()),
    };
    let timeout_ms = value["timeout_ms"].as_u64().ok_or_else(invalid)?;
    Ok(crate::state::BotInboxWait {
        bot: bot.to_string(),
        cursor: cursor.to_string(),
        reason,
        timeout_ms,
    })
}

/// One ask from `GET /projects/:id/asks`: open first, then the settled record. Each carries
/// thread, captain, question, detail, options, resolution and answer. Today's route carries
/// no clock reading, so an answered ask's line shows how it went without a time rather than
/// invent one — the spec flags the gap.
fn bot_inbox_view(bot: &str, value: &Value) -> Result<crate::state::BotInboxView, String> {
    let invalid = || "The daemon returned an invalid bot inbox.".to_string();
    let kind = value["kind"].as_str().filter(|kind| matches!(*kind, "root" | "project" | "specialist")).ok_or_else(invalid)?;
    if value["bot"].as_str() != Some(bot) {
        return Err(invalid());
    }
    let rows = value["asks"].as_array().ok_or_else(invalid)?;
    let mut asks = Vec::with_capacity(rows.len());
    for row in rows {
        let owner = row["bot"].as_str().filter(|owner| *owner == bot).ok_or_else(invalid)?;
        let thread = row["thread"].as_str().filter(|thread| !thread.is_empty()).ok_or_else(invalid)?;
        let project = match row.get("project") {
            Some(Value::Null) => None,
            Some(Value::String(project)) if !project.is_empty() => Some(project.clone()),
            _ => return Err(invalid()),
        };
        let audience = row["audience"].as_str().ok_or_else(invalid)?;
        let actionable = row["actionable"].as_bool().ok_or_else(invalid)?;
        if !matches!((kind, audience, actionable), ("root", "person", true) | ("project" | "specialist", "parent", false)) {
            return Err(invalid());
        }
        let raw_ask = &row["ask"];
        if raw_ask["id"].as_str().is_none_or(str::is_empty)
            || raw_ask["title"].as_str().is_none_or(str::is_empty)
            || raw_ask["resolution"].as_str() != Some("open")
            || raw_ask["at"].as_str().is_none()
            || !matches!(raw_ask.get("detail"), Some(Value::Null | Value::String(_)))
            || raw_ask["options"].as_array().is_none_or(|options| options.iter().any(|option| !option.is_string()))
        {
            return Err(invalid());
        }
        let mut ask = ask_view(raw_ask);
        ask.captain = owner.to_string();
        ask.thread = thread.to_string();
        asks.push(crate::state::BotInboxRow {
            bot: owner.to_string(),
            thread: thread.to_string(),
            project,
            audience: audience.to_string(),
            actionable,
            ask,
        });
    }
    let mut completions = Vec::new();
    let rows = match value.get("completions") {
        None => &[][..],
        Some(Value::Array(rows)) => rows.as_slice(),
        _ => return Err(invalid()),
    };
    for row in rows {
        let raw = &row["dispatch"];
        if row["bot"].as_str() != Some(bot)
            || raw["bot"].as_str() != Some(bot)
            || raw["id"].as_str().is_none_or(str::is_empty)
            || raw["state"].as_str() != Some("settled")
        {
            return Err(invalid());
        }
        let revision = row["revision"].as_u64().ok_or_else(invalid)?;
        let evidence = if raw["result"].is_null() {
            Vec::new()
        } else {
            if raw["result"]["summary"].as_str().is_none() {
                return Err(invalid());
            }
            raw["result"]["evidence"].as_array().ok_or_else(invalid)?.iter().map(|item| {
                Ok(crate::state::BriefingEvidence {
                    label: item["label"].as_str().filter(|label| !label.is_empty()).ok_or_else(invalid)?.to_string(),
                    available: item["available"].as_bool().ok_or_else(invalid)?,
                })
            }).collect::<Result<Vec<_>, String>>()?
        };
        completions.push(crate::state::BotInboxCompletion {
            revision, dispatch: conversation_dispatch(raw), evidence,
        });
    }
    Ok(crate::state::BotInboxView { bot: bot.to_string(), kind: kind.to_string(), asks, completions })
}

#[cfg(test)]
mod inbox_wire_tests {
    use super::{UnixBackend, bot_inbox_view, bot_inbox_wait_view};
    use crate::state::{Backend, BotInboxWaitError, BotInboxWaitReason};
    use serde_json::json;
    use std::io::{Read, Write};
    use std::os::unix::net::UnixListener;

    #[test]
    fn inbox_preserves_ownership_order_and_actionability() {
        let value = json!({
            "bot": "root", "kind": "root", "asks": [
                {"bot": "root", "thread": "first", "project": null, "audience": "person", "actionable": true,
                 "ask": {"id": "a", "at": "2026-12-20T12:00:00Z", "title": "Choose", "detail": null,
                         "options": ["Yes", "No"], "resolution": "open"}},
                {"bot": "root", "thread": "second", "project": "p", "audience": "person", "actionable": true,
                 "ask": {"id": "b", "at": "2026-12-20T12:01:00Z", "title": "Another", "detail": "Details",
                         "options": [], "resolution": "open"}}
            ]
        });
        let inbox = bot_inbox_view("root", &value).unwrap();
        assert_eq!(inbox.asks.iter().map(|row| row.ask.id.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(inbox.asks[0].ask.captain, "root");
        assert_eq!(inbox.asks[0].ask.thread, "first");
        assert_eq!(inbox.asks[1].project.as_deref(), Some("p"));
        assert!(inbox.asks.iter().all(|row| row.actionable));
    }

    #[test]
    fn child_rows_are_read_only_and_malformed_rows_are_errors() {
        let value = json!({
            "bot": "child", "kind": "specialist", "asks": [
                {"bot": "child", "thread": "t", "project": null, "audience": "parent", "actionable": false,
                 "ask": {"id": "a", "at": "2026-12-20T12:00:00Z", "title": "Question", "detail": null,
                         "options": [], "resolution": "open"}}
            ]
        });
        assert!(!bot_inbox_view("child", &value).unwrap().asks[0].actionable);
        let mut malformed = value.clone();
        malformed["asks"][0]["actionable"] = json!(true);
        assert!(bot_inbox_view("child", &malformed).is_err());
        malformed["asks"][0]["actionable"] = json!(false);
        malformed["asks"][0]["ask"]["resolution"] = json!("answered");
        assert!(bot_inbox_view("child", &malformed).is_err());
        assert!(bot_inbox_view("other", &value).is_err());
    }

    #[test]
    fn completion_rows_preserve_revision_and_reject_wrong_owner() {
        let mut value = json!({
            "bot": "child", "kind": "specialist", "asks": [], "completions": [{
                "bot": "child", "revision": 0,
                "dispatch": {"id": "work", "bot": "child", "state": "settled", "assignment": "Fix",
                    "result": {"summary": "Fixed", "evidence": [{"label": "Log", "available": true}]}}
            }]
        });
        let inbox = bot_inbox_view("child", &value).unwrap();
        assert_eq!(inbox.completions[0].revision, 0);
        assert_eq!(inbox.completions[0].dispatch.id, "work");
        assert!(inbox.completions[0].evidence[0].available);
        value["completions"][0]["dispatch"]["bot"] = json!("other");
        assert!(bot_inbox_view("child", &value).is_err());
    }

    #[test]
    fn acknowledgment_posts_observed_revision_and_surfaces_refusal() {
        let path = std::env::temp_dir().join(format!("monkey-ack-{}.sock", std::process::id()));
        let listener = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            for status in [200, 409] {
                let (mut socket, _) = listener.accept().unwrap();
                let mut request = String::new();
                socket.read_to_string(&mut request).unwrap();
                assert!(request.starts_with("POST /bots/b/inbox/completions/d/ack "), "{request}");
                assert_eq!(serde_json::from_str::<serde_json::Value>(request.split_once("\r\n\r\n").unwrap().1).unwrap(), json!({"revision":7}));
                let body = if status == 200 {
                    r#"{"bot":"b","dispatch":"d","revision":7,"acknowledged_at":"2026-12-21T10:00:00Z"}"#
                } else {
                    r#"{"error":"stale revision"}"#
                };
                write!(socket, "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        let backend = UnixBackend::new(&path, None);
        assert!(backend.acknowledge_completion("b", "d", 7).is_ok());
        assert!(backend.acknowledge_completion("b", "d", 7).unwrap_err().contains("stale revision"));
        server.join().unwrap();
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn inbox_wait_parses_cursor_reason_and_timeout_and_rejects_bad_rows() {
        let value = json!({"bot":"b","cursor":"i1:epoch:b:2","reason":"changed","timeout_ms":8000});
        let reply = bot_inbox_wait_view("b", &value).unwrap();
        assert_eq!(reply.bot, "b");
        assert_eq!(reply.cursor, "i1:epoch:b:2");
        assert_eq!(reply.reason, BotInboxWaitReason::Changed);
        assert_eq!(reply.timeout_ms, 8000);
        for (field, wrong) in [
            ("bot", json!("other")),
            ("cursor", json!("")),
            ("reason", json!("unknown")),
            ("timeout_ms", json!("8000")),
        ] {
            let mut bad = value.clone();
            bad[field] = wrong;
            assert!(bot_inbox_wait_view("b", &bad).is_err(), "{field} must be validated");
        }
    }

    #[test]
    fn inbox_wait_encodes_the_cursor_and_keeps_the_socket_open_past_the_requested_timeout() {
        use std::time::Duration;
        let path = std::env::temp_dir().join(format!("monkey-wait-{}.sock", std::process::id()));
        let listener = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let replies = [
                (200, r#"{"bot":"b","cursor":"i1:epoch:b:3","reason":"changed","timeout_ms":50}"#),
                (503, r#"{"error":"inbox wait capacity reached; retry shortly"}"#),
                (404, r#"{"error":"GET /bots/b/inbox/wait is not a route"}"#),
            ];
            for (index, (status, body)) in replies.into_iter().enumerate() {
                let (mut socket, _) = listener.accept().unwrap();
                let mut request = String::new();
                socket.read_to_string(&mut request).unwrap();
                if index == 0 {
                    assert!(
                        request.starts_with("GET /bots/b/inbox/wait?timeout_ms=50&since=i1%3Aepoch%3Ab%3A2 HTTP/1.1"),
                        "{request}"
                    );
                    std::thread::sleep(Duration::from_millis(120));
                } else {
                    assert!(request.starts_with("GET /bots/b/inbox/wait?timeout_ms=0 HTTP/1.1"), "{request}");
                }
                write!(socket, "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        let backend = UnixBackend::new(&path, None);
        let reply = backend.wait_bot_inbox("b", Some("i1:epoch:b:2"), 50).unwrap();
        assert_eq!(reply.reason, BotInboxWaitReason::Changed);
        assert_eq!(reply.cursor, "i1:epoch:b:3");
        assert_eq!(
            backend.wait_bot_inbox("b", None, 0).unwrap_err(),
            BotInboxWaitError::Refused {
                status: 503,
                message: "inbox wait capacity reached; retry shortly".into()
            }
        );
        assert_eq!(
            backend.wait_bot_inbox("b", None, 0).unwrap_err(),
            BotInboxWaitError::Unsupported
        );
        server.join().unwrap();
        std::fs::remove_file(path).unwrap();
    }
}

fn digest_invalid() -> String {
    "The daemon returned an invalid digest.".into()
}

fn digest_refs(value: &Value) -> Result<Vec<String>, String> {
    let refs = value.as_array().ok_or_else(digest_invalid)?;
    if refs.is_empty() || refs.len() > 6 {
        return Err(digest_invalid());
    }
    refs.iter()
        .map(|item| {
            item.as_str()
                .filter(|text| !text.trim().is_empty())
                .map(str::to_string)
                .ok_or_else(digest_invalid)
        })
        .collect()
}

fn digest_generated_view(value: &Value) -> Result<crate::state::DigestGeneration, String> {
    let object = value.as_object().ok_or_else(digest_invalid)?;
    let available = object
        .get("available")
        .and_then(Value::as_bool)
        .ok_or_else(digest_invalid)?;
    let note = match object.get("note") {
        None | Some(Value::Null) => None,
        Some(Value::String(note)) if note.trim().is_empty() => None,
        Some(Value::String(note)) => Some(note.clone()),
        Some(_) => return Err(digest_invalid()),
    };
    Ok(crate::state::DigestGeneration { available, note })
}

fn digest_record(bot: &str, value: &Value) -> Result<crate::state::DigestRecord, String> {
    use crate::state::{
        DigestCoverage, DigestDropped, DigestLine, DigestLineKind, DigestModelCoverage,
        DigestPullCoverage, DigestRecord, DigestSuggestion, DigestSuggestionKind,
        DigestSuggestionTarget,
    };
    let object = value.as_object().ok_or_else(digest_invalid)?;
    if object.get("digest_version").and_then(Value::as_u64) != Some(1) {
        return Err(digest_invalid());
    }
    let text_field = |key: &str| {
        object
            .get(key)
            .and_then(Value::as_str)
            .filter(|text| !text.trim().is_empty())
            .map(str::to_string)
            .ok_or_else(digest_invalid)
    };
    if text_field("bot")? != bot {
        return Err(digest_invalid());
    }
    let kind = text_field("kind")?;
    let scope = text_field("scope")?;
    if !matches!(scope.as_str(), "root" | "bot") {
        return Err(digest_invalid());
    }
    let generated_at = text_field("generated_at")?;
    let input_at = text_field("input_at")?;
    let input_fingerprint = text_field("input_fingerprint")?;
    let regenerated = match object.get("regenerated") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(value)) => Some(*value),
        Some(_) => return Err(digest_invalid()),
    };
    let line_rows = object
        .get("lines")
        .and_then(Value::as_array)
        .ok_or_else(digest_invalid)?;
    if line_rows.len() > 8 {
        return Err(digest_invalid());
    }
    let mut lines = Vec::with_capacity(line_rows.len());
    for row in line_rows {
        let row = row.as_object().ok_or_else(digest_invalid)?;
        let kind = match row.get("kind").and_then(Value::as_str) {
            Some("attention") => DigestLineKind::Attention,
            Some("fact") => DigestLineKind::Fact,
            _ => return Err(digest_invalid()),
        };
        let text = row
            .get("text")
            .and_then(Value::as_str)
            .filter(|text| !text.trim().is_empty())
            .ok_or_else(digest_invalid)?;
        if text.chars().count() > 240 {
            return Err(digest_invalid());
        }
        let refs = digest_refs(row.get("refs").ok_or_else(digest_invalid)?)?;
        lines.push(DigestLine {
            kind,
            text: text.to_string(),
            refs,
        });
    }
    let suggestion_rows = object
        .get("suggestions")
        .and_then(Value::as_array)
        .ok_or_else(digest_invalid)?;
    if suggestion_rows.len() > 5 {
        return Err(digest_invalid());
    }
    let mut suggestions = Vec::with_capacity(suggestion_rows.len());
    for row in suggestion_rows {
        let row = row.as_object().ok_or_else(digest_invalid)?;
        let kind = match row.get("kind").and_then(Value::as_str) {
            Some("answer_ask") => DigestSuggestionKind::AnswerAsk,
            Some("decline_ask") => DigestSuggestionKind::DeclineAsk,
            Some("ack_completion") => DigestSuggestionKind::AckCompletion,
            Some("read_result") => DigestSuggestionKind::ReadResult,
            Some("check_pull") => DigestSuggestionKind::CheckPull,
            Some("open_thread") => DigestSuggestionKind::OpenThread,
            _ => return Err(digest_invalid()),
        };
        let title = row
            .get("title")
            .and_then(Value::as_str)
            .filter(|title| !title.trim().is_empty())
            .ok_or_else(digest_invalid)?;
        if title.chars().count() > 80 {
            return Err(digest_invalid());
        }
        let detail = match row.get("detail") {
            None | Some(Value::Null) => None,
            Some(Value::String(detail)) if detail.chars().count() <= 240 => Some(detail.clone()),
            Some(_) => return Err(digest_invalid()),
        };
        let target = row
            .get("target")
            .and_then(Value::as_object)
            .ok_or_else(digest_invalid)?;
        let target_text = |key: &str| {
            target
                .get(key)
                .and_then(Value::as_str)
                .filter(|text| !text.trim().is_empty())
                .map(str::to_string)
                .ok_or_else(digest_invalid)
        };
        let target = match kind {
            DigestSuggestionKind::AnswerAsk | DigestSuggestionKind::DeclineAsk => {
                DigestSuggestionTarget::Ask(target_text("ask")?)
            }
            DigestSuggestionKind::AckCompletion | DigestSuggestionKind::ReadResult => {
                DigestSuggestionTarget::Dispatch(target_text("dispatch")?)
            }
            DigestSuggestionKind::CheckPull => {
                DigestSuggestionTarget::Pull(target_text("pull")?)
            }
            DigestSuggestionKind::OpenThread => {
                DigestSuggestionTarget::Thread(target_text("thread")?)
            }
        };
        let refs = digest_refs(row.get("refs").ok_or_else(digest_invalid)?)?;
        suggestions.push(DigestSuggestion {
            kind,
            target,
            title: title.to_string(),
            detail,
            refs,
        });
    }
    if lines.is_empty() && suggestions.is_empty() {
        return Err(digest_invalid());
    }
    let coverage = object
        .get("coverage")
        .and_then(Value::as_object)
        .ok_or_else(digest_invalid)?;
    let (state_status, state_read_at) = match coverage.get("state") {
        None | Some(Value::Null) => (None, None),
        Some(Value::Object(state)) => {
            let status = state
                .get("status")
                .and_then(Value::as_str)
                .filter(|text| !text.trim().is_empty())
                .map(str::to_string)
                .ok_or_else(digest_invalid)?;
            let read_at = state
                .get("read_at")
                .and_then(Value::as_str)
                .filter(|text| !text.trim().is_empty())
                .map(str::to_string)
                .ok_or_else(digest_invalid)?;
            (Some(status), Some(read_at))
        }
        Some(_) => return Err(digest_invalid()),
    };
    let model = match coverage.get("model") {
        None | Some(Value::Null) => None,
        Some(Value::Object(model)) => Some(DigestModelCoverage {
            model: model
                .get("model")
                .and_then(Value::as_str)
                .filter(|text| !text.trim().is_empty())
                .map(str::to_string)
                .ok_or_else(digest_invalid)?,
            generated_ms: model
                .get("generated_ms")
                .and_then(Value::as_u64)
                .ok_or_else(digest_invalid)?,
        }),
        Some(_) => return Err(digest_invalid()),
    };
    let github_pulls = match coverage.get("github_pulls") {
        None | Some(Value::Null) => None,
        Some(Value::Object(pulls)) => Some(DigestPullCoverage {
            read: pulls
                .get("read")
                .and_then(Value::as_str)
                .filter(|text| !text.trim().is_empty())
                .map(str::to_string)
                .ok_or_else(digest_invalid)?,
            cached_rows: pulls
                .get("cached_rows")
                .and_then(Value::as_u64)
                .ok_or_else(digest_invalid)?,
            unknown_refs: pulls
                .get("unknown_refs")
                .and_then(Value::as_u64)
                .ok_or_else(digest_invalid)?,
        }),
        Some(_) => return Err(digest_invalid()),
    };
    let dropped = match coverage.get("dropped") {
        None | Some(Value::Null) => DigestDropped::default(),
        Some(Value::Object(dropped)) => {
            let kinds = match dropped.get("kinds") {
                None | Some(Value::Null) => Vec::new(),
                Some(Value::Array(kinds)) => kinds
                    .iter()
                    .map(|kind| kind.as_str().map(str::to_string).ok_or_else(digest_invalid))
                    .collect::<Result<Vec<_>, String>>()?,
                Some(_) => return Err(digest_invalid()),
            };
            DigestDropped {
                lines: dropped
                    .get("lines")
                    .and_then(Value::as_u64)
                    .ok_or_else(digest_invalid)?,
                suggestions: dropped
                    .get("suggestions")
                    .and_then(Value::as_u64)
                    .ok_or_else(digest_invalid)?,
                unresolved_refs: dropped
                    .get("unresolved_refs")
                    .and_then(Value::as_u64)
                    .ok_or_else(digest_invalid)?,
                kinds,
            }
        }
        Some(_) => return Err(digest_invalid()),
    };
    let limitations = coverage
        .get("limitations")
        .and_then(Value::as_array)
        .ok_or_else(digest_invalid)?
        .iter()
        .map(|item| item.as_str().map(str::to_string).ok_or_else(digest_invalid))
        .collect::<Result<Vec<_>, String>>()?;
    Ok(DigestRecord {
        digest_version: 1,
        bot: bot.to_string(),
        kind,
        scope,
        generated_at,
        input_at,
        input_fingerprint,
        regenerated,
        lines,
        suggestions,
        coverage: DigestCoverage {
            state_status,
            state_read_at,
            model,
            github_pulls,
            dropped,
            limitations,
        },
    })
}

fn bot_digest_view(bot: &str, value: &Value) -> Result<crate::state::BotDigestView, String> {
    use crate::state::{BotDigestView, DigestStaleness};
    let object = value.as_object().ok_or_else(digest_invalid)?;
    let digest = if let Some(record) = object.get("digest") {
        if record.is_null() {
            None
        } else {
            Some(digest_record(bot, record)?)
        }
    } else if object.contains_key("digest_version") {
        Some(digest_record(bot, value)?)
    } else {
        return Err(digest_invalid());
    };
    let stale = match object.get("stale") {
        None | Some(Value::Null) => None,
        Some(Value::String(value)) if value.as_str() == "unchanged" => Some(DigestStaleness::Unchanged),
        Some(Value::String(value)) if value.as_str() == "changed" => Some(DigestStaleness::Changed),
        Some(_) => return Err(digest_invalid()),
    };
    if digest.is_some() && stale.is_none() {
        return Err(digest_invalid());
    }
    let generated = digest_generated_view(object.get("generated").ok_or_else(digest_invalid)?)?;
    Ok(BotDigestView {
        digest,
        stale,
        generated,
    })
}

fn bot_digest_generate_view(
    bot: &str,
    value: &Value,
) -> Result<crate::state::BotDigestGenerateOutcome, String> {
    use crate::state::BotDigestGenerateOutcome;
    let object = value.as_object().ok_or_else(digest_invalid)?;
    if let Some(status) = object.get("status") {
        if status.as_str() == Some("empty") {
            return Ok(BotDigestGenerateOutcome::Empty);
        }
        if !status.is_null() {
            return Err(digest_invalid());
        }
    }
    let regenerated = object
        .get("regenerated")
        .and_then(Value::as_bool)
        .ok_or_else(digest_invalid)?;
    let record = if let Some(record) = object.get("digest") {
        if record.is_null() {
            return Err(digest_invalid());
        }
        record
    } else if object.contains_key("digest_version") {
        value
    } else {
        return Err(digest_invalid());
    };
    Ok(BotDigestGenerateOutcome::Stored {
        digest: Box::new(digest_record(bot, record)?),
        regenerated,
    })
}

#[cfg(test)]
mod digest_wire_tests {
    use super::{bot_digest_generate_view, bot_digest_view};
    use crate::state::{
        BotDigestGenerateOutcome, DigestLineKind, DigestStaleness, DigestSuggestionKind,
        DigestSuggestionTarget,
    };
    use serde_json::{Value, json};

    fn record() -> Value {
        json!({
            "digest_version": 1,
            "bot": "monkey",
            "kind": "root",
            "scope": "root",
            "generated_at": "2026-12-21T09:00:00Z",
            "input_at": "2026-12-21T08:59:57Z",
            "input_fingerprint": "sha256-test",
            "regenerated": null,
            "lines": [
                {"kind": "attention", "text": "A question is waiting.", "refs": ["ask:a1"]},
                {"kind": "fact", "text": "A dispatch settled.", "refs": ["dispatch:d1", "pull:https://github.com/a/b/pull/1"]}
            ],
            "suggestions": [
                {"kind": "answer_ask", "target": {"ask": "a1"}, "title": "Answer the question", "detail": null, "refs": ["ask:a1"]},
                {"kind": "ack_completion", "target": {"dispatch": "d1"}, "title": "Acknowledge the result", "detail": "Confirm you saw it.", "refs": ["dispatch:d1"]},
                {"kind": "read_result", "target": {"dispatch": "d1"}, "title": "Read the result", "detail": null, "refs": ["dispatch:d1"]},
                {"kind": "check_pull", "target": {"pull": "https://github.com/a/b/pull/1"}, "title": "Check the draft", "detail": null, "refs": ["pull:https://github.com/a/b/pull/1"]},
                {"kind": "open_thread", "target": {"thread": "t1"}, "title": "Open the thread", "detail": null, "refs": ["thread:t1"]}
            ],
            "coverage": {
                "state": {"status": "ok", "read_at": "2026-12-21T08:59:57Z"},
                "model": {"model": "test-model", "generated_ms": 4210},
                "github_pulls": {"read": "cache_only", "cached_rows": 2, "unknown_refs": 3},
                "dropped": {"lines": 1, "suggestions": 0, "unresolved_refs": 2, "kinds": ["fact"]},
                "limitations": ["Pull state is cache only."]
            }
        })
    }

    #[test]
    fn digest_reads_typed_lines_suggestions_staleness_and_coverage() {
        let value = json!({
            "digest": record(),
            "stale": "changed",
            "generated": {"available": true, "note": null}
        });
        let view = bot_digest_view("monkey", &value).unwrap();
        assert_eq!(view.stale, Some(DigestStaleness::Changed));
        assert!(view.generated.available);
        let digest = view.digest.unwrap();
        assert_eq!(digest.lines[0].kind, DigestLineKind::Attention);
        assert_eq!(digest.lines[1].refs.len(), 2);
        assert_eq!(digest.suggestions.len(), 5);
        assert_eq!(digest.suggestions[0].kind, DigestSuggestionKind::AnswerAsk);
        assert_eq!(digest.suggestions[0].target, DigestSuggestionTarget::Ask("a1".into()));
        assert_eq!(digest.suggestions[1].target, DigestSuggestionTarget::Dispatch("d1".into()));
        assert_eq!(digest.suggestions[3].target, DigestSuggestionTarget::Pull("https://github.com/a/b/pull/1".into()));
        assert_eq!(digest.suggestions[4].target, DigestSuggestionTarget::Thread("t1".into()));
        assert_eq!(digest.coverage.model.as_ref().unwrap().generated_ms, 4210);
        assert_eq!(digest.coverage.github_pulls.as_ref().unwrap().cached_rows, 2);
        assert_eq!(digest.coverage.dropped.unresolved_refs, 2);
        assert_eq!(digest.coverage.limitations, ["Pull state is cache only."]);
    }

    #[test]
    fn digest_reads_no_record_unavailable_and_flattened_record() {
        let null_value = json!({
            "digest": null,
            "stale": null,
            "generated": {"available": false, "note": "no model endpoint configured"}
        });
        let view = bot_digest_view("monkey", &null_value).unwrap();
        assert!(view.digest.is_none());
        assert!(!view.generated.available);
        assert_eq!(view.generated.note.as_deref(), Some("no model endpoint configured"));

        let mut flat = record();
        flat["stale"] = json!("unchanged");
        flat["generated"] = json!({"available": true});
        let view = bot_digest_view("monkey", &flat).unwrap();
        assert_eq!(view.stale, Some(DigestStaleness::Unchanged));
        assert_eq!(view.digest.unwrap().input_fingerprint, "sha256-test");
    }

    #[test]
    fn digest_rejects_malformed_or_unbounded_rows() {
        let mut wrong_bot = record();
        assert!(bot_digest_view("monkey", &json!({"digest": wrong_bot.clone(), "stale": "changed", "generated": {"available": true}})).is_ok());
        assert!(bot_digest_view("other", &json!({"digest": wrong_bot.clone(), "stale": "changed", "generated": {"available": true}})).is_err());

        wrong_bot["lines"][0]["kind"] = json!("guess");
        assert!(bot_digest_view("monkey", &json!({"digest": wrong_bot, "stale": "changed", "generated": {"available": true}})).is_err());

        let mut overlong = record();
        overlong["lines"][0]["text"] = json!("x".repeat(241));
        assert!(bot_digest_view("monkey", &json!({"digest": overlong, "stale": "changed", "generated": {"available": true}})).is_err());

        let mut too_many = record();
        let line = too_many["lines"][0].clone();
        too_many["lines"] = Value::Array(vec![line; 9]);
        assert!(bot_digest_view("monkey", &json!({"digest": too_many, "stale": "changed", "generated": {"available": true}})).is_err());

        let mut missing_refs = record();
        missing_refs["lines"][0]["refs"] = json!([]);
        assert!(bot_digest_view("monkey", &json!({"digest": missing_refs, "stale": "changed", "generated": {"available": true}})).is_err());

        let mut bad_suggestion = record();
        bad_suggestion["suggestions"][0]["kind"] = json!("merge_pr");
        assert!(bot_digest_view("monkey", &json!({"digest": bad_suggestion, "stale": "changed", "generated": {"available": true}})).is_err());

        let mut missing_target = record();
        missing_target["suggestions"][0]["target"] = json!({"dispatch": "a1"});
        assert!(bot_digest_view("monkey", &json!({"digest": missing_target, "stale": "changed", "generated": {"available": true}})).is_err());

        let mut no_stale = json!({"digest": record(), "generated": {"available": true}});
        assert!(bot_digest_view("monkey", &no_stale).is_err());
        no_stale["stale"] = json!("soon");
        assert!(bot_digest_view("monkey", &no_stale).is_err());

        let mut bad_coverage = record();
        bad_coverage["coverage"]["github_pulls"]["cached_rows"] = json!("two");
        assert!(bot_digest_view("monkey", &json!({"digest": bad_coverage, "stale": "changed", "generated": {"available": true}})).is_err());

        let mut empty = record();
        empty["lines"] = json!([]);
        empty["suggestions"] = json!([]);
        assert!(bot_digest_view("monkey", &json!({"digest": empty, "stale": "changed", "generated": {"available": true}})).is_err());
    }

    #[test]
    fn digest_generation_reads_stored_unchanged_empty_and_rejects_bad_rows() {
        let mut stored = record();
        stored["regenerated"] = json!(true);
        let outcome = bot_digest_generate_view("monkey", &json!({"digest": stored, "regenerated": true})).unwrap();
        match outcome {
            BotDigestGenerateOutcome::Stored { digest, regenerated } => {
                assert!(regenerated);
                assert_eq!(digest.bot, "monkey");
            }
            BotDigestGenerateOutcome::Empty => panic!("stored digest read as empty"),
        }
        let mut flat = record();
        flat["regenerated"] = json!(false);
        let outcome = bot_digest_generate_view("monkey", &flat).unwrap();
        assert!(matches!(outcome, BotDigestGenerateOutcome::Stored { regenerated: false, .. }));
        assert!(matches!(bot_digest_generate_view("monkey", &json!({"status": "empty"})).unwrap(), BotDigestGenerateOutcome::Empty));
        assert!(bot_digest_generate_view("monkey", &json!({"digest": record()})).is_err());
        assert!(bot_digest_generate_view("monkey", &json!({"status": "queued"})).is_err());
        assert!(bot_digest_generate_view("other", &json!({"digest": record(), "regenerated": true})).is_err());
    }

    #[test]
    fn digest_routes_read_and_post_and_map_missing_route_to_unsupported() {
        use super::UnixBackend;
        use crate::state::{Backend, BotDigestGenerateError, BotDigestReadError};
        use std::io::{Read, Write};
        use std::os::unix::net::UnixListener;
        use std::time::Duration;

        let path = std::env::temp_dir().join(format!("monkey-digest-{}.sock", std::process::id()));
        let listener = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let mut stored = record();
            stored["regenerated"] = json!(true);
            let replies = [
                (
                    200,
                    json!({"digest": record(), "stale": "unchanged", "generated": {"available": true}}).to_string(),
                ),
                (200, json!({"digest": stored, "regenerated": true}).to_string()),
                (409, json!({"error": "a digest generation is already in flight"}).to_string()),
                (404, json!({"error": "GET /bots/monkey/digest is not a route"}).to_string()),
                (404, json!({"error": "unknown bot"}).to_string()),
            ];
            for (index, (status, body)) in replies.into_iter().enumerate() {
                let (mut socket, _) = listener.accept().unwrap();
                let mut request = String::new();
                socket.read_to_string(&mut request).unwrap();
                match index {
                    0 => assert!(request.starts_with("GET /bots/monkey/digest HTTP/1.1"), "{request}"),
                    1 => {
                        assert!(request.starts_with("POST /bots/monkey/digest HTTP/1.1"), "{request}");
                        assert_eq!(request.split_once("\r\n\r\n").unwrap().1, "{}");
                    }
                    2 => assert!(request.starts_with("POST /bots/monkey/digest HTTP/1.1"), "{request}"),
                    3 => assert!(request.starts_with("GET /bots/monkey/digest HTTP/1.1"), "{request}"),
                    _ => assert!(request.starts_with("GET /bots/other/digest HTTP/1.1"), "{request}"),
                }
                write!(socket, "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
            }
            std::thread::sleep(Duration::from_millis(20));
        });
        let backend = UnixBackend::new(&path, None);
        let view = backend.bot_digest("monkey").unwrap();
        assert_eq!(view.digest.unwrap().bot, "monkey");
        assert!(matches!(
            backend.generate_bot_digest("monkey").unwrap(),
            BotDigestGenerateOutcome::Stored { regenerated: true, .. }
        ));
        assert_eq!(
            backend.generate_bot_digest("monkey").unwrap_err(),
            BotDigestGenerateError::Refused {
                status: 409,
                message: "a digest generation is already in flight".into()
            }
        );
        assert_eq!(
            backend.bot_digest("monkey").unwrap_err(),
            BotDigestReadError::Unsupported
        );
        assert_eq!(
            backend.bot_digest("other").unwrap_err(),
            BotDigestReadError::Refused {
                status: 404,
                message: "unknown bot".into()
            }
        );
        server.join().unwrap();
        std::fs::remove_file(path).unwrap();
    }
}

fn ask_view(ask: &Value) -> crate::state::AskView {
    // The route's word for the question is `title` (MONK-15's ask record); `question` is
    // accepted so the shape the spec names and the shape the wire ships stay one.
    let question = ask
        .get("question")
        .and_then(Value::as_str)
        .or_else(|| ask.get("title").and_then(Value::as_str))
        .unwrap_or_default()
        .to_string();
    let resolution = match ask["resolution"].as_str() {
        // The window holds no rule about which words mean no: the wire says `declined`.
        Some("declined") => crate::state::AskResolution::Declined {
            at: crate::attention::parse_ask_decision(ask, true),
        },
        Some("answered") => crate::state::AskResolution::Answered {
            answer: ask["answer"].as_str().unwrap_or_default().to_string(),
            at: crate::attention::parse_ask_decision(ask, false),
        },
        _ => crate::state::AskResolution::Open,
    };
    crate::state::AskView {
        id: ask["id"].as_str().unwrap_or_default().to_string(),
        captain: ask["captain"].as_str().unwrap_or_default().to_string(),
        thread: ask["thread"].as_str().unwrap_or_default().to_string(),
        detail: ask["detail"].as_str().map(str::to_string),
        options: strings(&ask["options"]),
        approval: ask["approval"].as_bool().unwrap_or(false),
        opened_at: asked_at(ask),
        resolution,
        proposal: proposal_view(&ask["proposal"]),
        question,
    }
}

/// The proposal an ask carries, when it carries one. The name is the draft's own; an older
/// file without one still reads, and the pattern stands in for it.
fn proposal_view(value: &Value) -> Option<crate::state::ProposalView> {
    if !value.is_object() {
        return None;
    }
    let pattern = value["pattern"].as_str().unwrap_or_default().to_string();
    let name = value["name"]
        .as_str()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or(&pattern)
        .to_string();
    Some(crate::state::ProposalView {
        id: value["id"].as_str().unwrap_or_default().to_string(),
        ask: value["ask"].as_str().unwrap_or_default().to_string(),
        bot: crate::attention::parse_proposal_bot(value),
        created_at: crate::attention::parse_proposal_created_at(value),
        name,
        charter: value["charter_draft"].as_str().unwrap_or_default().to_string(),
        evidence: value["evidence"]
            .as_array()
            .map(|evidence| {
                evidence
                    .iter()
                    .filter_map(|row| {
                        let line = row["line"].as_str().unwrap_or_default().trim();
                        if line.is_empty() {
                            return None;
                        }
                        Some(crate::state::CitationView {
                            line: line.to_string(),
                            thread: row["thread"].as_str().unwrap_or_default().to_string(),
                            at: row["at"]
                                .as_str()
                                .map(crate::state::hhmm)
                                .unwrap_or_default(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default(),
        state: crate::state::ProposalState::parse(
            value["state"].as_str().unwrap_or("open"),
        ),
        pattern,
    })
}

/// The clock reading a person says: "10:14" out of the wire's ISO moment, when the ask was
/// put. A decided ask's moment lives beside its resolution (`asked_at` is only the opening
/// clock).
fn asked_at(ask: &Value) -> String {
    ask.get("at")
        .or_else(|| ask.get("opened_at"))
        .and_then(Value::as_str)
        .map(crate::attention::short_time)
        .unwrap_or_default()
}

#[cfg(test)]
mod avatar_tests {
    use super::*;
    use crate::state::Backend;
    use std::io::{Read, Write};
    use std::os::unix::net::UnixListener;

    #[test]
    fn home_reads_projects_and_only_published_suggestions() {
        let (home, asks) = home_view(&json!({
            "projects":[{"id":"p","name":"Project","issues":[{"id":"i","title":"Build","status":"in_review"}]}],
            "suggestions":[
                {"kind":"unworked_issue","project":"p","issue":"i","ask":{"id":"a","title":"Who?","options":["Leave it"]}},
                {"kind":"failing_check","project":"p","issue":"i","ask":{"id":"b","title":"Check","options":["Investigate"]}},
                {"kind":"other","project":"p","issue":"i","ask":{"id":"c"}}
            ]
        }));
        assert_eq!(home.projects[0].issues[0].status, "in_review");
        assert_eq!(home.suggestions.len(), 2);
        assert_eq!(asks.len(), 2);
        assert_eq!(asks[0].options, ["Leave it"]);
    }

    #[test]
    fn create_project_posts_exactly_one_source() {
        let path = std::env::temp_dir().join(format!("monkey-project-create-{}.sock", std::process::id()));
        let listener = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            for expected in [json!({"repo":"charliemartin0/monkey"}), json!({"folder":"/tmp/project"})] {
                let (mut socket, _) = listener.accept().unwrap();
                let mut request = String::new();
                socket.read_to_string(&mut request).unwrap();
                assert!(request.starts_with("POST /projects "), "{request}");
                let body = request.split_once("\r\n\r\n").unwrap().1;
                assert_eq!(serde_json::from_str::<Value>(body).unwrap(), expected);
                let body = r#"{"folder":"/returned/path"}"#;
                write!(socket, "HTTP/1.1 201 Created\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        let backend = UnixBackend::new(&path, None);
        assert_eq!(backend.create_project(Some("charliemartin0/monkey"), None).unwrap(), "/returned/path");
        assert_eq!(backend.create_project(None, Some("/tmp/project")).unwrap(), "/returned/path");
        assert!(backend.create_project(None, None).is_err());
        assert!(backend.create_project(Some("owner/repo"), Some("/tmp/project")).is_err());
        server.join().unwrap();
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn fresh_retry_posts_the_original_scope_and_explicit_choice() {
        let path = std::env::temp_dir().join(format!(
            "monkey-dispatch-retry-{}.sock", std::process::id()
        ));
        let listener = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = String::new();
            socket.read_to_string(&mut request).unwrap();
            assert!(request.starts_with("POST /dispatches "), "{request}");
            let body = request.split_once("\r\n\r\n").unwrap().1;
            assert_eq!(serde_json::from_str::<Value>(body).unwrap(), json!({
                "bot":"b1", "project":"p1", "instruction":"fix it",
                "thread":"t1", "issue":"i1", "retry":"fresh"
            }));
            let body = r#"{"id":"d2"}"#;
            write!(socket, "HTTP/1.1 201 Created\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        });
        let backend = UnixBackend::new(&path, None);
        let dispatch = conversation_dispatch(&json!({
            "id":"d1", "bot":"b1", "project":"p1", "assignment":"fix it",
            "thread":"t1", "issue":"i1", "state":"failed",
            "recovery":{"kind":"timeout", "branch":null, "choices":["retry_fresh"]}
        }));
        assert!(dispatch.timeout_recovery);
        backend.retry_dispatch_fresh(&dispatch).unwrap();
        server.join().unwrap();
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn dispatch_and_issue_file_post_the_existing_routes_with_their_fields() {
        let path = std::env::temp_dir().join(format!(
            "monkey-dispatch-issue-{}.sock",
            std::process::id()
        ));
        let listener = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let dispatch = r#"{"id":"d1","bot":"b1","project":"p1","state":"queued","assignment":"tighten the loop"}"#;
            let issue = r#"{"id":"i-new","captain":"b1","title":"Bound the backoff","status":"todo","body":"from the thread"}"#;
            for (path, expected, response) in [
                (
                    "POST /dispatches ",
                    json!({"bot":"b1","project":"p1","instruction":"tighten the loop","thread":"t1"}),
                    dispatch,
                ),
                (
                    "POST /projects/p1/issues ",
                    json!({"title":"Bound the backoff","description":"from the thread","bot":"b1"}),
                    issue,
                ),
            ] {
                let (mut socket, _) = listener.accept().unwrap();
                let mut request = String::new();
                socket.read_to_string(&mut request).unwrap();
                assert!(request.starts_with(path), "{request}");
                let body = request.split_once("\r\n\r\n").unwrap().1;
                assert_eq!(serde_json::from_str::<Value>(body).unwrap(), expected);
                write!(
                    socket,
                    "HTTP/1.1 201 Created\r\nContent-Length: {}\r\n\r\n{response}",
                    response.len()
                )
                .unwrap();
            }
        });
        let backend = UnixBackend::new(&path, None);
        backend
            .dispatch("b1", "p1", "tighten the loop", Some("t1"))
            .unwrap();
        let issue = backend
            .file_issue(
                "p1",
                Some("b1"),
                &crate::state::IssueCreate {
                    title: "Bound the backoff".into(),
                    description: "from the thread".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(issue.id, "i-new");
        assert_eq!(issue.title, "Bound the backoff");
        assert_eq!(issue.body, "from the thread");
        server.join().unwrap();
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn apply_and_draft_post_with_no_body_and_do_not_poll() {
        let path = std::env::temp_dir().join(format!("monkey-land-{}.sock", std::process::id()));
        let listener = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let applied = r#"{"id":"d1","bot":"b1","state":"settled","applied":true,"issue":null,"pull":null,"result":{"summary":"Done","changed":[],"findings":[],"questions":[]}}"#;
            let refused = r#"{"error":"cannot push feat/queue: permission denied"}"#;
            for (expected, status, body) in [
                ("POST /dispatches/d1/apply ", 200, applied),
                ("POST /dispatches/d1/pull ", 409, refused),
            ] {
                let (mut socket, _) = listener.accept().unwrap();
                let mut request = String::new();
                socket.read_to_string(&mut request).unwrap();
                assert!(request.starts_with(expected), "{request}");
                assert!(request.contains("Content-Length: 0\r\n"), "no body: {request}");
                assert!(!request.contains("Content-Type"), "no json body: {request}");
                let head_end = request.find("\r\n\r\n").unwrap();
                assert!(request[head_end + 4..].is_empty(), "the post carries no body: {request}");
                assert!(!request.contains("GET "), "a landing does not poll: {request}");
                write!(socket, "HTTP/1.1 {status} OK\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        let backend = UnixBackend::new(&path, None);
        let applied = backend.apply_dispatch("d1").unwrap();
        assert!(applied.applied);
        assert!(applied.pull.is_none(), "apply does not open a draft");
        let refused = backend.open_dispatch_draft("d1").unwrap_err();
        assert_eq!(refused.status, 409);
        assert_eq!(refused.error, "cannot push feat/queue: permission denied");
        server.join().unwrap();
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn dispatch_files_and_diff_routes_are_read_typed_and_errors_show_the_daemons_text() {
        let path = std::env::temp_dir().join(format!("monkey-dispatch-read-{}.sock", std::process::id()));
        let listener = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let files = r#"{"dispatch":"d1","branch":"feat/queue-retry","base":"9d293ab4","changes":[{"status":"modified","path":"a.rs","from":null},{"status":"renamed","path":"b.rs","from":"a.rs"},{"status":"type-changed","path":"run","from":null}]}"#;
            let diff = r#"{"dispatch":"d1","branch":"feat/queue-retry","base":"9d293ab4","diff":"diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1 +1 @@\n-a\n+b\n","truncated":true}"#;
            let refused = r#"{"error":"dispatch d2 has no branch to read: it has not settled, or the engine recorded none"}"#;
            for (expected, status, body) in [
                ("GET /dispatches/d1/files ", 200, files),
                ("GET /dispatches/d1/diff ", 200, diff),
                ("GET /dispatches/d2/files ", 400, refused),
                ("GET /dispatches/d2/diff ", 400, refused),
            ] {
                let (mut socket, _) = listener.accept().unwrap();
                let mut request = String::new();
                socket.read_to_string(&mut request).unwrap();
                assert!(request.starts_with(expected), "{request}");
                write!(socket, "HTTP/1.1 {status} OK\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        let backend = UnixBackend::new(&path, None);
        let files = backend.dispatch_files("d1").unwrap();
        assert_eq!(files.dispatch, "d1");
        assert_eq!(files.branch, "feat/queue-retry");
        assert_eq!(files.base, "9d293ab4");
        assert_eq!(files.changes.len(), 3);
        assert_eq!(files.changes[0].status.word(), "modified");
        assert_eq!(files.changes[1].from.as_deref(), Some("a.rs"));
        assert_eq!(files.changes[2].status.glyph(), "T");
        let diff = backend.dispatch_diff("d1").unwrap();
        assert!(diff.truncated);
        assert!(diff.text.contains("+++ b/a.rs"));
        assert_eq!(diff.branch, "feat/queue-retry");
        let refused = "dispatch d2 has no branch to read: it has not settled, or the engine recorded none";
        assert_eq!(backend.dispatch_files("d2").unwrap_err(), refused);
        assert_eq!(backend.dispatch_diff("d2").unwrap_err(), refused);
        server.join().unwrap();
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn old_dispatch_results_without_evidence_load_unchanged_and_evidence_parses_typed() {
        let old = conversation_dispatch(&json!({"id":"d1","bot":"b1","project":"p1","state":"settled",
            "result":{"summary":"Done","changed":[],"findings":[],"questions":[],"report":null}}));
        assert!(old.result.as_ref().unwrap().evidence.is_empty(),
            "an old record without evidence loads with an empty list");

        let fresh = conversation_dispatch(&json!({"id":"d2","bot":"b1","project":"p1","state":"settled",
            "result":{"summary":"Done","changed":[],"findings":[],"questions":[],"report":null,
                "evidence":[
                    {"kind":"image_before","label":"Before","size":3,
                     "path":"dispatches/d2/evidence/monkey-evidence/a.png"},
                    {"kind":"diagram_after","label":"After","size":20,
                     "content":"flowchart TD\n  A --> B"},
                    {"kind":"proof_before","label":"Failing input","size":6,"content":"x -> 1"},
                    {"kind":"note","label":"After","size":10,"content":"missing: a"},
                    {"kind":"future_kind","label":"Ignored","content":"never drawn"}
                ]}}));
        let evidence = &fresh.result.as_ref().unwrap().evidence;
        assert_eq!(evidence.len(), 4, "unknown kinds are skipped without failing the record");
        assert_eq!(evidence.iter().map(|item| item.index).collect::<Vec<_>>(), vec![0, 1, 2, 3]);
        assert_eq!(evidence[0].kind, crate::evidence::EvidenceKind::ImageBefore);
        assert_eq!(evidence[1].kind, crate::evidence::EvidenceKind::DiagramAfter);
        assert_eq!(evidence[2].kind, crate::evidence::EvidenceKind::ProofBefore);
        assert_eq!(evidence[3].kind, crate::evidence::EvidenceKind::Note);
    }

    #[test]
    fn dispatches_and_tool_identity_survive_transcript_and_live_projection() {
        let record = json!({"id":"d1","bot":"b1","project":"p1","state":"settled",
            "reason":null,"result":{"summary":"Finished","changed":["a.rs"],"findings":["Found"],
            "questions":["Question"],"report":"Long report"}});
        let thread = thread_view(&json!({"id":"t1","entries":[{"id":"e1","role":"captain",
            "parts":[{"kind":"tool","call":"c1","name":"monkey.dispatch","command":"",
            "output":["{\"id\":\"d1\",\"state\":\"queued\"}"]}]}],"dispatches":[record.clone()]}));
        assert!(matches!(&thread.entries[0].parts[0], crate::state::PartView::Tool { name, .. } if name == "monkey.dispatch"));
        assert_eq!(thread.live.dispatches["d1"].result.as_ref().unwrap().summary, "Finished");
        assert!(!thread.live.dispatches["d1"].applied, "an old record reads as not applied");
        assert!(thread.live.dispatches["d1"].issue.is_none());
        assert!(thread.live.dispatches["d1"].pull.is_none());
        let landed = conversation_dispatch(&json!({"id":"d2","bot":"b1","state":"settled",
            "applied":true,"issue":"01m9issue","pull":{"url":"https://github.com/acme/repo/pull/7","number":7},
            "result":{"summary":"Landed","changed":[],"findings":[],"questions":[]}}));
        assert!(landed.applied);
        assert_eq!(landed.issue.as_deref(), Some("01m9issue"));
        assert_eq!(landed.pull.as_ref().map(|pull| pull.number), Some(7));
        assert_eq!(landed.draft_line().as_deref(), Some("01m9issue · #7"));
        let live = live_reply(&json!({"threads":[{"id":"t1","live":{},"dispatches":[record]}]}));
        assert_eq!(live.threads[0].dispatches.as_ref().unwrap()[0].result.as_ref().unwrap().report.as_deref(), Some("Long report"));
    }

    /// The published `works[]` shape, read field for field: the work identity, thinking,
    /// tools and the small progress snapshot, and the dispatch record's own `progress`.
    /// Absent fields read as nothing, never as a value the window makes up.
    #[test]
    fn the_works_wire_is_read_with_its_own_fields() {
        let live = live_reply(&json!({"threads":[{
            "id":"t1",
            "live":{"message_id":"m2","text":"Checking","streaming":true,"settled":false},
            "works":[
                {"work":null,"message_id":"m1","text":"The answer","thinking":"Weighing it",
                 "streaming":true,"settled":false,
                 "progress":{"steps":2,"last_tool":"read"},
                 "tools":[{"call_id":"c1","name":"read","summary":"retry.rs","tail":"one","lines":1,"done":false}]},
                {"work":"d1","message_id":"m2","text":"Checking the files","thinking":"",
                 "streaming":true,"settled":false}
            ]
        }]}));
        let works = &live.threads[0].works;
        assert_eq!(works.len(), 2, "start order, both items");
        assert!(works[0].work.is_none(), "the conversation turn has no work id");
        assert_eq!(works[0].entry, "m1");
        assert_eq!(works[0].text, "The answer");
        assert_eq!(works[0].thinking, "Weighing it");
        assert_eq!(works[0].steps, Some(2));
        assert_eq!(works[0].last_tool.as_deref(), Some("read"));
        assert_eq!(works[0].tools[0].call, "c1");
        assert_eq!(works[0].tools[0].tail, ["one"]);
        assert_eq!(works[1].work.as_deref(), Some("d1"), "a dispatch names its id");
        assert!(works[1].thinking.is_empty());

        let with_progress = conversation_dispatch(&json!({"id":"d1","bot":"b1","state":"running",
            "progress":{"text":"Checking the files","tools":[{"call":"c1","name":"read"},{"call":"c2","name":"grep"}]}}));
        let progress = with_progress.progress.expect("the record's progress");
        assert_eq!(progress.text, "Checking the files");
        assert_eq!(progress.tools, ["read", "grep"], "identity, never arguments");

        let settled = conversation_dispatch(&json!({"id":"d2","state":"settled","progress":null}));
        assert!(settled.progress.is_none(), "a settled record holds no progress");
        let absent = live_reply(&json!({"threads":[{"id":"t1","live":{}}]}));
        assert!(absent.threads[0].works.is_empty(), "a daemon without works reads as none");
    }

    /// MONK-104's trace duration fields, read from the published shapes with null honesty:
    /// live thinking blocks and tool metrics, entry and tool-part durations, dispatch and
    /// chip durations, and the per-engine nulls (Claude/Grok status-only, Codex exit too,
    /// omp all). Absent fields stay absent.
    #[test]
    fn trace_duration_wire_fields_are_read_with_per_engine_nulls() {
        let live = live_reply(&json!({"threads":[{
            "id":"t1",
            "live":{
                "thinking":"weighing the retry path",
                "thinking_blocks":[
                    {"id":"msg-3","text":"weighing the retry path","started_at":"2026-12-14T09:59:59.600Z","duration_ms":860},
                    {"id":"msg-3","text":"second block","started_at":null,"duration_ms":null}
                ],
                "tools":[
                    {"call":"toolu_1","call_id":"toolu_1","name":"bash","summary":"false","tail":"boom","lines":1,"done":true,"at":"2026-12-14T10:00:00.000Z","duration_ms":700,"exit_code":3,"status":"failed"},
                    {"call":"toolu_2","name":"read","summary":"retry.rs","tail":"","lines":0,"done":true,"duration_ms":null,"exit_code":null,"status":"ok"},
                    {"call":"toolu_3","name":"bash","summary":"true","tail":"","lines":0,"done":false,"duration_ms":null,"exit_code":null,"status":null}
                ]
            },
            "works":[{
                "work":null,"message_id":"m1","thinking":"weighing the retry path",
                "thinking_blocks":[{"id":"msg-3","text":"weighing the retry path","started_at":null,"duration_ms":null}],
                "streaming":true,"settled":false,
                "tools":[{"call_id":"c1","name":"bash","summary":"false","tail":"boom","lines":1,"done":true,"duration_ms":700,"exit_code":3,"status":"failed"}]
            }]
        }]}));
        let thread = &live.threads[0];
        assert_eq!(thread.thinking_blocks.len(), 2);
        assert_eq!(thread.thinking_blocks[0].id, "msg-3");
        assert_eq!(thread.thinking_blocks[0].duration_ms, Some(860));
        assert!(thread.thinking_blocks[0].started_at.is_some());
        assert_eq!(thread.thinking_blocks[1].started_at, None);
        assert_eq!(thread.thinking_blocks[1].duration_ms, None, "no measured duration stays null");
        assert_eq!(thread.tools[0].duration_ms, Some(700));
        assert_eq!(thread.tools[0].exit_code, Some(3));
        assert_eq!(thread.tools[0].status.as_deref(), Some("failed"));
        assert_eq!(thread.tools[1].duration_ms, None);
        assert_eq!(thread.tools[1].exit_code, None);
        assert_eq!(thread.tools[1].status.as_deref(), Some("ok"));
        assert_eq!(thread.tools[2].status, None, "still running: no status yet");
        assert_eq!(thread.works[0].thinking_blocks[0].duration_ms, None);
        assert_eq!(thread.works[0].tools[0].exit_code, Some(3));
        assert_eq!(thread.works[0].tools[0].status.as_deref(), Some("failed"));

        let parsed = thread_view(&json!({"id":"t1","entries":[
            {"id":"e1","role":"captain","duration_ms":134000,"parts":[
                {"kind":"tool","call":"c1","name":"bash","command":"seq 1 40","output":["1"],"done":true,"duration_ms":700,"exit_code":3,"status":"failed"},
                {"kind":"tool","call":"c2","name":"read","command":"retry.rs","output":[],"done":true,"duration_ms":null,"exit_code":null,"status":"ok"}
            ]},
            {"id":"e2","role":"captain","duration_ms":null,"parts":[{"kind":"text","text":"plain"}]},
            {"id":"e3","role":"system","parts":[{"kind":"text","text":"legacy row"}]}
        ]}));
        assert_eq!(parsed.entries[0].duration_ms, Some(134_000));
        assert_eq!(parsed.entries[1].duration_ms, None);
        assert_eq!(parsed.entries[2].duration_ms, None, "legacy row without the field reads as none");
        match &parsed.entries[0].parts[0] {
            crate::state::PartView::Tool { duration_ms, exit_code, status, .. } => {
                assert_eq!(*duration_ms, Some(700));
                assert_eq!(*exit_code, Some(3));
                assert_eq!(status.as_deref(), Some("failed"));
            }
            other => panic!("expected a tool part, got {other:?}"),
        }
        match &parsed.entries[0].parts[1] {
            crate::state::PartView::Tool { duration_ms, exit_code, status, .. } => {
                assert_eq!(*duration_ms, None);
                assert_eq!(*exit_code, None);
                assert_eq!(status.as_deref(), Some("ok"));
            }
            other => panic!("expected a tool part, got {other:?}"),
        }

        let settled = conversation_dispatch(&json!({"id":"d1","state":"settled","duration_ms":8400}));
        assert_eq!(settled.duration_ms, Some(8400));
        let running = conversation_dispatch(&json!({"id":"d2","state":"running","duration_ms":null}));
        assert_eq!(running.duration_ms, None);
        let legacy = conversation_dispatch(&json!({"id":"d3","state":"failed"}));
        assert_eq!(legacy.duration_ms, None, "legacy and reconciled records carry no duration");

        let chip = issue_dispatch_chip(&json!({"id":"d1","bot":"b1","state":"settled","duration_ms":123000}));
        assert_eq!(chip.duration_ms, Some(123_000));
        let chip_old = issue_dispatch_chip(&json!({"id":"d1","bot":"b1","state":"settled","duration_ms":null}));
        assert_eq!(chip_old.duration_ms, None);
    }

    #[test]
    fn work_receives_dispatch_progress_from_its_handing_thread() {
        let mut project = live_reply(&json!({"threads":[{"id":"child","live":{},
            "works":[{"work":"d1","streaming":true,"settled":false}],"dispatches":[]}]}));
        let root = live_reply(&json!({"threads":[{"id":"root","live":{},
            "dispatches":[{"id":"d1","state":"running","progress":{
                "text":"Checking","tools":[{"call":"c1","name":"read"}]}}]}]}));
        project.threads.extend(root.threads);
        attach_work_dispatches(&mut project.threads);
        let record = project.threads[0].dispatches.as_ref().unwrap().first().unwrap();
        assert_eq!(record.progress.as_ref().unwrap().text, "Checking");
        assert_eq!(record.progress.as_ref().unwrap().tools, ["read"]);
    }

    #[test]
    fn dispatch_journal_preserves_work_state_and_result() {
        let journal = json!({"id":"thread", "entries":[
            {"id":"assignment","role":"person","work":"dispatch","work_state":null,
                "dispatch_result":null,"parts":[{"kind":"text","text":"[assignment redacted]"}]},
            {"id":"queued","role":"system","work":"dispatch","work_state":"queued",
                "dispatch_result":null,"parts":[{"kind":"text","text":"Dispatch queued"}]},
            {"id":"running","role":"system","work":"dispatch","work_state":"running",
                "dispatch_result":null,"parts":[{"kind":"text","text":"Dispatch running"}]},
            {"id":"failed","role":"system","work":"dispatch","work_state":"failed",
                "dispatch_result":null,"parts":[{"kind":"text","text":"Dispatch failed"}]}
        ]});
        let parsed = thread_view(&journal);
        let states: Vec<_> = parsed.entries.iter().filter_map(|entry| entry.parts.iter()
            .find_map(|part| match part {
                crate::state::PartView::WorkJournal { work, state, .. } =>
                    Some((work.as_str(), state.as_deref())),
                _ => None,
            })).collect();
        assert_eq!(states, [("dispatch", None), ("dispatch", Some("queued")),
            ("dispatch", Some("running")), ("dispatch", Some("failed"))]);
        let settled = thread_view(&json!({"id":"thread","entries":[{
            "id":"done","role":"captain","work":"dispatch","work_state":"settled",
            "dispatch_result":{"summary":"Done","changed":["a.rs"],"findings":["Finding"],
                "questions":["Question"],"report":"Report"}, "parts":[]
        }]}));
        assert!(matches!(&settled.entries[0].parts[0],
            crate::state::PartView::WorkJournal { result: Some(result), .. }
                if result.summary == "Done" && result.changed == ["a.rs"]
                    && result.findings == ["Finding"] && result.questions == ["Question"]
                    && result.report.as_deref() == Some("Report")));
    }

    #[test]
    fn route_on_dispatch_and_entry_is_typed_and_absent_routes_read_none() {
        let route = json!({
            "model": "synthetic/hf:deepseek-ai/DeepSeek-V4.1-Flash-1017",
            "reason": "prefer_subscription: chose the strongest subscription-eligible model",
            "backend": "rules",
            "degraded": null,
            "abilities_version": "aa-coding-agents-2026-12-18",
            "prices_version": "prices-2026-12-18"
        });
        let dispatch = conversation_dispatch(&json!({"id":"d1","state":"settled","route":route}));
        let parsed = dispatch.route.expect("the dispatch route is parsed");
        assert_eq!(parsed.model.as_deref(), Some("synthetic/hf:deepseek-ai/DeepSeek-V4.1-Flash-1017"));
        assert_eq!(parsed.reason, "prefer_subscription: chose the strongest subscription-eligible model");
        assert_eq!(parsed.backend, "rules");
        assert_eq!(parsed.degraded, None);
        assert_eq!(parsed.abilities_version.as_deref(), Some("aa-coding-agents-2026-12-18"));
        assert_eq!(parsed.prices_version.as_deref(), Some("prices-2026-12-18"));

        let degraded = conversation_dispatch(&json!({"id":"d2","state":"settled","route":{
            "model": null,
            "reason": "quota_unknown: no budget snapshot; left to the engine default",
            "backend": "rules",
            "degraded": "quota_unknown"
        }}));
        let parsed = degraded.route.expect("the degraded route is parsed");
        assert_eq!(parsed.model, None);
        assert_eq!(parsed.degraded.as_deref(), Some("quota_unknown"));

        let old = conversation_dispatch(&json!({"id":"d3","state":"settled"}));
        assert_eq!(old.route, None, "a record from before routing loads with no route");
        let null = conversation_dispatch(&json!({"id":"d4","state":"settled","route":null}));
        assert_eq!(null.route, None);
        let malformed = conversation_dispatch(&json!({"id":"d5","state":"settled","route":{"model":"m"}}));
        assert_eq!(malformed.route, None, "a route without a reason draws nothing");

        let thread = thread_view(&json!({"id":"t1","entries":[
            {"id":"e1","role":"captain","route":route,"parts":[{"kind":"text","text":"done"}]},
            {"id":"e2","role":"person","parts":[{"kind":"text","text":"hello"}]}
        ]}));
        let entry = thread.entries[0].route.as_ref().expect("the entry route is parsed");
        assert_eq!(entry.model.as_deref(), Some("synthetic/hf:deepseek-ai/DeepSeek-V4.1-Flash-1017"));
        assert_eq!(entry.reason, "prefer_subscription: chose the strongest subscription-eligible model");
        assert_eq!(thread.entries[1].route, None, "no route on the record reads as none");
    }

    #[test]
    fn changed_dispatch_preserves_numeric_cost() {
        let dispatch = conversation_dispatch(&json!({"id":"d1","cost":0.41}));
        assert_eq!(dispatch.cost, "$0.41");
        let absent = conversation_dispatch(&json!({"id":"d2","cost":null}));
        assert!(absent.cost.is_empty());
        let written = conversation_dispatch(&json!({"id":"d3","cost":"$1.25"}));
        assert_eq!(written.cost, "$1.25", "a string cost is drawn as the daemon sent it");
        let sub_cent = conversation_dispatch(&json!({"id":"d4","cost":0.004}));
        assert_eq!(sub_cent.cost, "$0.00", "a numeric cost keeps two decimals");
        let large = conversation_dispatch(&json!({"id":"d5","cost":2.5}));
        assert_eq!(large.cost, "$2.50");
    }

    #[test]
    fn projectless_root_live_uses_the_same_thread_row_parser() {
        let path = std::env::temp_dir().join(format!("monkey-root-live-{}.sock", std::process::id()));
        let listener = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            for (expected, body) in [
                ("GET /projects ", r#"{"projects":[]}"#),
                ("GET /bots/root/threads/t1/live ", r#"{"id":"t1","bot":"root","captain":"root","status":"working","open_asks":0,"live":{"message_id":"e2","text":"streaming","streaming":true,"settled":false,"context_percent":42,"queued":1,"tools":[{"call_id":"call1","name":"bash","summary":"ls","tail":"one","lines":1,"done":false}]}}"#),
                // A window just opened is inside the dispatch window, so the list is asked.
                ("GET /dispatches ", r#"{"dispatches":[]}"#),
                ("GET /asks ", r#"{"asks":[]}"#),
            ] {
                let (mut socket, _) = listener.accept().unwrap();
                let mut request = String::new();
                socket.read_to_string(&mut request).unwrap();
                assert!(request.starts_with(expected), "{request}");
                write!(socket, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        let backend = UnixBackend::new(&path, None);
        *backend.root_target.lock().unwrap() = Some(("root".into(), Some("t1".into())));
        let live = backend.poll_live(true).unwrap();
        assert_eq!(live.threads[0].thread, "t1");
        assert_eq!(live.threads[0].entry, "e2");
        assert_eq!(live.threads[0].text, "streaming");
        assert_eq!(live.threads[0].tools[0].call, "call1");
        assert_eq!(live.threads[0].context_percent, Some(42));
        assert_eq!(live.threads[0].queued, 1);
        assert_eq!(live.captains, [("root".into(), crate::state::TurnState::Working)]);
        server.join().unwrap();
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn empty_root_creates_and_sends_to_the_same_bot_thread_without_a_project() {
        let path = std::env::temp_dir().join(format!("monkey-root-test-{}.sock", std::process::id()));
        let listener = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            for (expected, body) in [
                ("GET /bots/root ", r#"{"threads":[]}"#),
                ("POST /bots/root/threads ", r#"{"id":"root-thread"}"#),
                ("POST /bots/root/threads/root-thread/messages ", r#"{}"#),
            ] {
                let (mut socket, _) = listener.accept().unwrap();
                let mut request = String::new();
                socket.read_to_string(&mut request).unwrap();
                assert!(request.starts_with(expected), "{request}");
                write!(socket, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        let backend = UnixBackend::new(&path, None);
        backend.send_to_bot("root", None, "hello").unwrap();
        server.join().unwrap();
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_poll_carries_threadless_dispatches_until_they_settle() {
        let path = std::env::temp_dir().join(format!("monkey-threadless-{}.sock", std::process::id()));
        let listener = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let live = r#"{"id":"t1","bot":"root","status":"idle","open_asks":0,"live":{},"dispatches":[]}"#;
            let running = r#"{"dispatches":[{"id":"d-cli","bot":"b1","thread":null,"project":null,"state":"running","result":null}]}"#;
            let failed = r#"{"dispatches":[{"id":"d-cli","bot":"b1","thread":null,"project":null,"state":"failed","reason":"the engine exited","result":null}]}"#;
            for (expected, body) in [
                ("GET /projects ", r#"{"projects":[]}"#),
                ("GET /bots/root/threads/t1/live ", live),
                ("GET /dispatches ", running),
                ("GET /projects ", r#"{"projects":[]}"#),
                ("GET /bots/root/threads/t1/live ", live),
                ("GET /dispatches ", failed),
                // The watch closed and nothing held is moving: the poll stops asking.
                ("GET /projects ", r#"{"projects":[]}"#),
                ("GET /bots/root/threads/t1/live ", live),
            ] {
                let (mut socket, _) = listener.accept().unwrap();
                let mut request = String::new();
                socket.read_to_string(&mut request).unwrap();
                assert!(request.starts_with(expected), "{request}");
                write!(socket, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        let backend = UnixBackend::new(&path, None);
        *backend.root_target.lock().unwrap() = Some(("root".into(), Some("t1".into())));
        *backend.threadless.lock().unwrap() = vec![crate::state::ConversationDispatch {
            id: "d-cli".into(), bot: "b1".into(), state: "queued".into(), ..Default::default()
        }];
        let first = backend.poll_live(false).unwrap();
        assert_eq!(first.threads[0].dispatches.as_ref().unwrap()[0].state, "running");
        let second = backend.poll_live(false).unwrap();
        let settled = &second.threads[0].dispatches.as_ref().unwrap()[0];
        assert_eq!(settled.state, "failed");
        assert_eq!(settled.reason.as_deref(), Some("the engine exited"));
        // The window after a settle is bounded: with it behind us and nothing held still
        // moving, the next poll asks the daemon nothing about the list.
        *backend.rested_at.lock().unwrap() = Some(Instant::now() - DISPATCH_WATCH);
        backend.poll_live(false).unwrap();
        assert!(!backend.awaiting_dispatch());
        server.join().unwrap();
        std::fs::remove_file(path).unwrap();
    }

    /// A dispatch the turn filed reaches the daemon a moment after the turn's words settle,
    /// so the record is not in the list the store read at that settle. Nothing is held to
    /// poll for it yet: the settle itself has to open the window that asks again.
    #[test]
    fn a_dispatch_filed_after_its_turn_lands_without_one_being_held() {
        let path = std::env::temp_dir().join(format!("monkey-settled-dispatch-{}.sock", std::process::id()));
        let listener = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let writing = r#"{"id":"t1","bot":"root","status":"working","open_asks":0,"live":{"message_id":"e2","text":"Reviewing.","streaming":true,"settled":false},"dispatches":[]}"#;
            let idle = r#"{"id":"t1","bot":"root","status":"idle","open_asks":0,"live":{},"dispatches":[]}"#;
            let queued = r#"{"dispatches":[{"id":"d-cli","bot":"b1","thread":null,"project":null,"state":"queued","result":null}]}"#;
            for (expected, body) in [
                ("GET /projects ", r#"{"projects":[]}"#),
                ("GET /bots/root/threads/t1/live ", writing),
                // The turn comes to rest: the list is asked at once and does not have it yet.
                ("GET /projects ", r#"{"projects":[]}"#),
                ("GET /bots/root/threads/t1/live ", idle),
                ("GET /dispatches ", r#"{"dispatches":[]}"#),
                // Still inside the window, the record has been filed.
                ("GET /projects ", r#"{"projects":[]}"#),
                ("GET /bots/root/threads/t1/live ", idle),
                ("GET /dispatches ", queued),
            ] {
                let (mut socket, _) = listener.accept().unwrap();
                let mut request = String::new();
                socket.read_to_string(&mut request).unwrap();
                assert!(request.starts_with(expected), "{request}");
                write!(socket, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        let backend = UnixBackend::new(&path, None);
        *backend.root_target.lock().unwrap() = Some(("root".into(), Some("t1".into())));
        // Nothing held, and the window a settle opens is what this proves: start with it shut.
        *backend.rested_at.lock().unwrap() = Some(Instant::now() - DISPATCH_WATCH);

        let writing = backend.poll_live(false).unwrap();
        assert!(writing.threads[0].dispatches.as_ref().is_none_or(Vec::is_empty));
        assert!(!backend.awaiting_dispatch(), "a writing turn has filed nothing yet");

        let settled = backend.poll_live(false).unwrap();
        assert!(settled.threads[0].dispatches.as_ref().is_none_or(Vec::is_empty));

        let landed = backend.poll_live(false).unwrap();
        let shown = &landed.threads[0].dispatches.as_ref().unwrap()[0];
        assert_eq!(shown.id, "d-cli", "a dispatch filed after its turn is polled for, not waited on");
        assert_eq!(shown.state, "queued");
        assert!(backend.awaiting_dispatch(), "and a record still moving keeps the window open");
        server.join().unwrap();
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn snapshot_reads_root_thread_when_there_are_no_projects() {
        let path = std::env::temp_dir().join(format!("monkey-root-snapshot-{}.sock", std::process::id()));
        let listener = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            for (expected, body) in [
                ("GET /projects ", r#"{"projects":[]}"#),
                ("GET /projects ", r#"{"projects":[]}"#),
                ("GET /bots ", r#"{"bots":[{"id":"root","name":"Renamed","kind":"root"}]}"#),
                ("GET /bots/root ", r#"{"threads":[{"id":"t1","entries":[{"id":"e1","role":"person","parts":[{"kind":"text","text":"hello"}]}]}]}"#),
                ("GET /bots/root/threads/t1 ", r#"{"id":"t1","entries":[{"id":"e1","role":"person","parts":[{"kind":"text","text":"hello"}]}],"dispatches":[]}"#),
                ("GET /home ", r#"{"root":{"bot":"root"}}"#),
                ("GET /dispatches ", r#"{"dispatches":[
                    {"id":"d-cli","bot":"b1","thread":null,"project":null,"state":"failed","reason":"the engine exited","result":null},
                    {"id":"d-handed","bot":"b1","thread":"t9","project":null,"state":"running","result":null}
                ]}"#),
            ] {
                let (mut socket, _) = listener.accept().unwrap();
                let mut request = String::new();
                socket.read_to_string(&mut request).unwrap();
                assert!(request.starts_with(expected), "{request}");
                write!(socket, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        let snapshot = UnixBackend::new(&path, None).snapshot().unwrap();
        assert!(snapshot.project.is_none());
        assert_eq!(snapshot.bots[0].thread.as_deref(), Some("t1"));
        assert_eq!(snapshot.captains[0].threads[0].entries[0].id, "e1");
        // A dispatch with no handing thread has no row in any thread read: the daemon's own
        // list is where the root conversation finds it. One handed to another thread stays
        // with that thread.
        let dispatches = &snapshot.captains[0].threads[0].live.dispatches;
        assert_eq!(dispatches["d-cli"].reason.as_deref(), Some("the engine exited"));
        assert!(!dispatches.contains_key("d-handed"));
        server.join().unwrap();
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn avatar_bytes_are_fetched_once_per_bot_and_timestamp() {
        let path = std::env::temp_dir().join(format!("monkey-avatar-test-{}.sock", std::process::id()));
        let listener = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            for body in [b"first".as_slice(), b"second".as_slice()] {
                let (mut socket, _) = listener.accept().unwrap();
                let mut request = String::new();
                socket.read_to_string(&mut request).unwrap();
                assert!(request.starts_with("GET /bots/b1/avatar "));
                write!(socket, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len()).unwrap();
                socket.write_all(body).unwrap();
            }
        });
        let backend = UnixBackend::new(&path, None);
        let first = json!({"avatar": {"at": "one"}});
        let second = json!({"avatar": {"at": "two"}});
        assert_eq!(&*backend.avatar("b1", &first).unwrap().bytes, b"first");
        assert_eq!(&*backend.avatar("b1", &first).unwrap().bytes, b"first");
        assert_eq!(&*backend.avatar("b1", &second).unwrap().bytes, b"second");
        server.join().unwrap();
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn home_payload_is_typed_for_inbox_dispatches_and_proposals() {
        let (home, asks) = home_view(&json!({
            "root": {
                "bot": "root",
                "catch_up": "Two asks are waiting.",
                "updated_at": "2026-12-17T14:31:00Z"
            },
            "needs": {
                "asks": [
                    {
                        "id": "a1",
                        "title": "Investigate the failed check?",
                        "detail": "checks / release",
                        "options": ["Investigate", "Leave it"],
                        "resolution": "open",
                        "at": "2026-12-17T14:28:00Z",
                        "bot": "root",
                        "thread": "t1"
                    },
                    {
                        "id": "a2",
                        "title": "Create a bot: helper",
                        "options": ["Accept"],
                        "resolution": "open",
                        "at": "2026-12-17T14:29:00Z",
                        "bot": "root",
                        "thread": "t1",
                        "proposal": {
                            "id": "p2",
                            "ask": "a2",
                            "pattern": "helper",
                            "name": "Helper",
                            "charter_draft": "Writes notes from what landed.",
                            "state": "open",
                            "evidence": [{
                                "at": "2026-12-17T14:02:00Z",
                                "line": "Wrote Friday's note by hand.",
                                "thread": "t1"
                            }]
                        }
                    }
                ],
                "proposals": [{
                    "id": "p2",
                    "ask": "a2",
                    "pattern": "helper",
                    "name": "Helper",
                    "charter_draft": "Writes notes from what landed.",
                    "state": "open",
                    "evidence": [{
                        "at": "2026-12-17T14:02:00Z",
                        "line": "Wrote Friday's note by hand.",
                        "thread": "t1"
                    }]
                }]
            },
            "changed": {
                "bots": [],
                "dispatches": [
                    {
                        "id": "d1",
                        "bot": "b1",
                        "thread": "t1",
                        "project": "p1",
                        "assignment": "Review the worker",
                        "state": "settled",
                        "at": "2026-12-17T14:26:00Z",
                        "cost": 0.41,
                        "result": {
                            "summary": "Reviewed the worker.",
                            "changed": ["a.rs"],
                            "findings": ["No loss observed."],
                            "questions": [],
                            "report": null
                        },
                        "reason": null,
                        "applied": true,
                        "issue": "i1",
                        "pull": {"url": "https://github.com/example/monkey/pull/7", "number": 7},
                        "progress": null
                    },
                    {
                        "id": "d2",
                        "bot": "b2",
                        "thread": null,
                        "project": "p1",
                        "assignment": "Count the diff",
                        "state": "failed",
                        "at": "2026-12-17T13:58:00Z",
                        "cost": 0.08,
                        "result": null,
                        "reason": "The engine exited.",
                        "applied": false,
                        "issue": null,
                        "pull": null,
                        "progress": null
                    },
                    {
                        "id": "d3",
                        "bot": "b2",
                        "thread": "t1",
                        "project": "p1",
                        "assignment": "Read the file",
                        "state": "running",
                        "at": "2026-12-17T14:30:00Z",
                        "cost": null,
                        "result": null,
                        "reason": null,
                        "applied": false,
                        "issue": null,
                        "pull": null,
                        "progress": {
                            "text": "Reading retry.rs",
                            "tools": [{"call": "c1", "name": "read"}]
                        }
                    }
                ],
                "plans": []
            },
            "threads": [{
                "id": "t1",
                "bot": "root",
                "bot_kind": "root",
                "project": null,
                "status": "working",
                "open_asks": 2,
                "last": {
                    "at": "2026-12-17T14:31:00Z",
                    "role": "captain",
                    "text": "Two asks are waiting."
                }
            }],
            "projects": [{
                "id": "p1",
                "name": "monkey",
                "roots": ["/tmp/monkey"],
                "issues": [{
                    "id": "i1",
                    "title": "Fix the build",
                    "status": "in_review",
                    "assignee": "b1",
                    "dispatch_running": true,
                    "pull_request": "https://github.com/example/monkey/pull/42"
                }],
                "recently_completed": [{
                    "id": "i0",
                    "title": "Bound the retry backoff",
                    "status": "done",
                    "completed_at": "2026-12-18T12:05:00Z",
                    "assignee": "b1",
                    "pull_request": "https://github.com/example/monkey/pull/41"
                }, {
                    "id": "i00",
                    "title": "Retire the queue flag",
                    "status": "done",
                    "completed_at": "2026-12-18T11:40:00Z",
                    "assignee": null,
                    "pull_request": null
                }, {
                    "id": "i000",
                    "title": "Legacy done row",
                    "status": "done",
                    "assignee": null,
                    "pull_request": null
                }]
            }],
            "suggestions": []
        }));
        assert_eq!(home.root_bot, "root");
        assert_eq!(home.root_updated, "14:31");
        assert_eq!(home.needs_asks, ["a1", "a2"]);
        assert_eq!(asks.len(), 2);
        assert_eq!(asks[0].options, ["Investigate", "Leave it"]);
        assert_eq!(asks[0].opened_at, "14:28");
        let proposal = asks[1].proposal.as_ref().expect("the ask carries its proposal");
        assert_eq!(proposal.ask, "a2");
        assert_eq!(proposal.name, "Helper");
        assert_eq!(proposal.charter, "Writes notes from what landed.");
        assert_eq!(proposal.evidence[0].line, "Wrote Friday's note by hand.");
        assert_eq!(proposal.evidence[0].at, "14:02");
        assert_eq!(home.proposals.len(), 1);
        assert_eq!(home.proposals[0].ask, "a2", "needs.proposals is typed too");

        assert_eq!(home.changed_dispatches.len(), 3);
        let settled = &home.changed_dispatches[0];
        assert_eq!(settled.state, "settled");
        assert_eq!(settled.thread.as_deref(), Some("t1"));
        assert_eq!(settled.assignment, "Review the worker");
        assert_eq!(settled.at, "14:26");
        assert_eq!(settled.cost, "$0.41");
        assert!(settled.result.as_ref().is_some_and(|result| result.summary == "Reviewed the worker."));
        assert!(settled.applied);
        assert_eq!(settled.issue.as_deref(), Some("i1"));
        assert_eq!(settled.pull.as_ref().map(|pull| pull.number), Some(7));
        assert!(settled.offers_landing());
        let failed = &home.changed_dispatches[1];
        assert_eq!(failed.state, "failed");
        assert_eq!(failed.reason.as_deref(), Some("The engine exited."));
        assert!(failed.failed());
        assert!(!failed.offers_landing());
        let running = &home.changed_dispatches[2];
        assert_eq!(running.state, "running");
        assert!(running.progress.as_ref().is_some_and(|progress| progress.text == "Reading retry.rs"));
        assert_eq!(running.progress.as_ref().unwrap().tools, ["read"]);
        assert!(!running.terminal());

        assert_eq!(home.threads[0].status, crate::state::TurnState::Working);
        assert_eq!(home.threads[0].last_text, "Two asks are waiting.");
        assert_eq!(home.projects[0].issues[0].status, "in_review");
        assert_eq!(home.projects[0].issues[0].assignee.as_deref(), Some("b1"));
        assert!(home.projects[0].issues[0].dispatch_running);
        assert_eq!(home.projects[0].recently_completed.len(), 3);
        let first = &home.projects[0].recently_completed[0];
        assert_eq!(first.id, "i0");
        assert_eq!(first.title, "Bound the retry backoff");
        assert_eq!(first.status, "done");
        assert_eq!(first.completed_at, "2026-12-18T12:05:00Z");
        assert_eq!(first.assignee.as_deref(), Some("b1"));
        assert_eq!(first.pull_request.as_deref(), Some("https://github.com/example/monkey/pull/41"));
        let second = &home.projects[0].recently_completed[1];
        assert_eq!(second.assignee, None);
        assert_eq!(second.pull_request, None);
        let third = &home.projects[0].recently_completed[2];
        assert_eq!(third.id, "i000");
        assert_eq!(
            third.completed_at, "",
            "a legacy Done row omits completed_at and is still listed"
        );
        assert_eq!(
            home.projects[0].recently_completed[0].completed_at,
            "2026-12-18T12:05:00Z",
            "the daemon's newest-first order is kept as given"
        );
    }

    /// Home's active work mirrors every live route the /home threads name: project live
    /// reads for project threads and bot-thread live reads for the rest.
    #[test]
    fn home_live_poll_reads_works_from_every_home_route() {
        let path = std::env::temp_dir().join(format!("monkey-home-live-{}.sock", std::process::id()));
        let listener = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let project_live = r#"{"project":"p1","captains":[],"threads":[{"id":"t1","bot":"b1","captain":"b1","status":"working","open_asks":0,"live":{"streaming":true,"settled":false},"works":[{"work":null,"message_id":"m1","text":"Checking","thinking":"Weighing it","streaming":true,"settled":false,"progress":{"steps":2,"last_tool":"read","last_activity":"14:31"},"tools":[{"call_id":"c1","name":"read","summary":"retry.rs","tail":"one","lines":1,"done":false}]}]}]}"#;
            let thread_live = r#"{"id":"t2","bot":"b2","captain":"b2","status":"working","open_asks":0,"live":{"streaming":true,"settled":false},"works":[{"work":"d1","message_id":"m2","text":"Reading","thinking":"","streaming":true,"settled":false}],"dispatches":[{"id":"d1","bot":"b2","project":"p1","state":"running","result":null,"progress":{"text":"Reading","tools":[{"call":"c1","name":"read"}]}}]}"#;
            for (expected, body) in [
                ("GET /projects ", r#"{"projects":[]}"#),
                ("GET /projects/p1/live ", project_live),
                ("GET /bots/b2/threads/t2/live ", thread_live),
            ] {
                let (mut socket, _) = listener.accept().unwrap();
                let mut request = String::new();
                socket.read_to_string(&mut request).unwrap();
                assert!(request.starts_with(expected), "{request}");
                write!(socket, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        let backend = UnixBackend::new(&path, None);
        *backend.home_live.lock().unwrap() = HomeLiveTargets {
            projects: vec!["p1".into()],
            threads: vec![("b2".into(), "t2".into())],
        };
        let reply = backend.poll_live(false).unwrap();
        assert_eq!(reply.threads.len(), 2);
        let project = reply.threads.iter().find(|thread| thread.thread == "t1").expect("project thread");
        assert_eq!(project.works[0].thinking, "Weighing it");
        assert_eq!(project.works[0].text, "Checking");
        assert_eq!(project.works[0].tools[0].name, "read");
        assert_eq!(project.works[0].steps, Some(2));
        let other = reply.threads.iter().find(|thread| thread.thread == "t2").expect("bot thread");
        assert_eq!(other.works[0].work.as_deref(), Some("d1"));
        assert_eq!(
            other.dispatches.as_ref().unwrap()[0].progress.as_ref().unwrap().text,
            "Reading"
        );
        assert!(reply.streaming());
        server.join().unwrap();
        std::fs::remove_file(path).unwrap();
    }
}


#[cfg(test)]
mod pull_wire_tests {
    use super::*;
    use crate::state::Backend;
    use std::io::{Read, Write};
    use std::os::unix::net::UnixListener;

    const URL: &str = "https://github.com/acme/demo/pull/12";

    fn overview(title: &str) -> String {
        json!({
            "repo": "acme/demo",
            "number": 12,
            "title": title,
            "state": "open",
            "draft": true,
            "url": URL,
            "base": "main",
            "head": "feat/demo",
            "mergeable": "mergeable",
            "review_decision": null,
            "approvals": 0,
            "additions": 10,
            "deletions": 2,
            "body": "hello"
        }).to_string()
    }

    #[test]
    fn pull_routes_post_the_url_and_keep_the_daemons_error_text() {
        let path = std::env::temp_dir().join(format!("monkey-pulls-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let checks = json!({
            "repo": "acme/demo",
            "number": 12,
            "verdict": "passing",
            "total": 1,
            "failing": [],
            "pending": []
        }).to_string();
        let comments = json!({
            "repo": "acme/demo",
            "number": 12,
            "comments": [
                {"id": "1", "kind": "issue", "author": "ada", "body": "first", "created_at": "2026-12-17T12:00:00Z", "path": null, "line": null, "resolved": null}
            ]
        }).to_string();
        let not_logged_in = "gh is not logged in; run `gh auth login` on this machine";
        let refused = "gh refused: HTTP 502: upstream unavailable";
        let expected = vec![
            ("/pulls/get", json!({"url": URL}), 200, overview("Original title")),
            ("/pulls/checks", json!({"url": URL}), 200, checks),
            ("/pulls/comments", json!({"url": URL}), 200, comments),
            ("/pulls/get", json!({"url": URL}), 503, json!({"error": not_logged_in}).to_string()),
            ("/pulls/comment", json!({"url": URL, "body": "Thanks, fixing now."}), 201, json!({"url": format!("{URL}#issuecomment-1")}).to_string()),
            ("/pulls/comment", json!({"url": URL, "body": "again"}), 502, json!({"error": refused}).to_string()),
            ("/pulls/edit", json!({"url": URL, "title": "New title", "body": "New body"}), 200, overview("New title").replace("\"hello\"", "\"New body\"")),
        ];
        let server = std::thread::spawn(move || {
            for (route, want_body, status, reply) in expected {
                let (mut socket, _) = listener.accept().unwrap();
                let mut request = String::new();
                socket.read_to_string(&mut request).unwrap();
                assert!(request.starts_with(&format!("POST {route} HTTP/1.1\r\n")), "{request}");
                assert!(request.contains("Content-Type: application/json\r\n"), "{request}");
                let (_, body) = request.split_once("\r\n\r\n").unwrap();
                let body: Value = serde_json::from_str(body).unwrap();
                assert_eq!(body, want_body, "POST {route} body");
                write!(
                    socket,
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{reply}",
                    reply.len()
                ).unwrap();
            }
        });
        let backend = UnixBackend::new(&path, None);
        let pull = backend.pull_overview(URL).unwrap();
        assert_eq!(pull.title, "Original title");
        assert_eq!(pull.repo, "acme/demo");
        assert_eq!(pull.number, 12);
        let rollup = backend.pull_checks(URL).unwrap();
        assert_eq!(rollup.total, 1);
        assert_eq!(rollup.verdict, crate::state::PullVerdict::Passing);
        let thread = backend.pull_comments(URL).unwrap();
        assert_eq!(thread.comments.len(), 1);
        assert_eq!(thread.comments[0].author, "ada");
        let error = backend.pull_overview(URL).unwrap_err();
        assert_eq!(error, not_logged_in, "the daemon's own error text survives the client");
        backend.post_pull_comment(URL, "Thanks, fixing now.").unwrap();
        let error = backend.post_pull_comment(URL, "again").unwrap_err();
        assert_eq!(error, refused, "a refused comment keeps its reason");
        let edited = backend.edit_pull(URL, Some("New title"), Some("New body")).unwrap();
        assert_eq!(edited.title, "New title");
        assert_eq!(edited.body, "New body");
        server.join().unwrap();
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn pull_list_gets_the_exact_query_and_parses_the_response() {
        let path = std::env::temp_dir().join(format!(
            "monkey-pulls-list-{}.sock",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let body = json!({
            "pulls": [{
                "repo": "acme/demo",
                "projects": ["p1"],
                "number": 12,
                "title": "List pulls",
                "state": "open",
                "draft": false,
                "url": URL,
                "author": "ada",
                "base": "main",
                "head": "feat/list",
                "additions": 5,
                "deletions": 1,
                "created_at": "2026-12-19T09:00:00Z",
                "updated_at": "2026-12-19T10:00:00Z",
                "verdict": "passing",
                "checks_total": 2,
                "readable": true,
                "error": null
            }],
            "repos": [{
                "repo": "acme/demo",
                "projects": ["p1"],
                "readable": true,
                "error": null,
                "fetched_at": "2026-12-19T10:00:00.000Z"
            }],
            "cached": false,
            "fetched_at": "2026-12-19T10:00:00.000Z",
            "ttl_secs": 30,
            "bounds": { "open_per_repo": 100, "closed_per_repo": 25 }
        })
        .to_string();
        let expected = [
            "GET /pulls HTTP/1.1",
            "GET /pulls?project=p1 HTTP/1.1",
            "GET /pulls?state=closed HTTP/1.1",
            "GET /pulls?project=p1&state=closed HTTP/1.1",
            "GET /pulls HTTP/1.1",
        ];
        let server = std::thread::spawn(move || {
            for start in expected {
                let (mut socket, _) = listener.accept().unwrap();
                let mut request = String::new();
                socket.read_to_string(&mut request).unwrap();
                assert!(request.starts_with(start), "{request}");
                write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = String::new();
            socket.read_to_string(&mut request).unwrap();
            assert!(request.starts_with("GET /pulls?project=nope HTTP/1.1"), "{request}");
            let refusal = json!({ "error": "project nope not found" }).to_string();
            write!(
                socket,
                "HTTP/1.1 404 Not Found\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{refusal}",
                refusal.len()
            )
            .unwrap();
        });
        let backend = UnixBackend::new(&path, None);
        let list = backend.pull_list(None, None).unwrap();
        assert_eq!(list.pulls.len(), 1);
        assert_eq!(list.pulls[0].number, 12);
        assert_eq!(list.pulls[0].checks_total, 2);
        assert_eq!(list.repos[0].repo, "acme/demo");
        assert_eq!(list.ttl_secs, 30);
        assert_eq!(list.closed_per_repo, 25);
        for (project, state) in [
            (Some("p1"), None),
            (None, Some("closed")),
            (Some("p1"), Some("closed")),
            (Some(" "), Some("")),
        ] {
            let list = backend.pull_list(project, state).unwrap();
            assert_eq!(list.pulls[0].title, "List pulls");
        }
        let error = backend.pull_list(Some("nope"), None).unwrap_err();
        assert_eq!(error, "project nope not found");
        server.join().unwrap();
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn an_issue_keeps_its_linked_pull_request_url() {
        let issue = issue_view(&json!({
            "id": "01m9brk0001",
            "captain": "c1",
            "title": "Fix it",
            "status": "in_progress",
            "body": "Body",
            "pull_request": URL
        }));
        assert_eq!(issue.pull_request.as_deref(), Some(URL));
        let unlinked = issue_view(&json!({
            "id": "01m9brk0002",
            "captain": "c1",
            "title": "Other",
            "status": "todo",
            "body": "",
            "pull_request": null
        }));
        assert!(unlinked.pull_request.is_none());
    }

    #[test]
    fn a_declined_ask_reads_as_declined_not_as_an_answer_word() {
        let ask = ask_view(&json!({
            "id": "a3",
            "title": "Ship it?",
            "options": ["Ship"],
            "resolution": "declined",
            "at": "2026-12-17T14:30:00Z",
            "bot": "root",
            "thread": "t1"
        }));
        assert_eq!(
            ask.resolution,
            crate::state::AskResolution::Declined {
                at: "14:30".into()
            }
        );
        assert_eq!(ask.resolution_line().as_deref(), Some("Declined · 14:30"));
    }

    #[test]
    fn attention_fields_parse_from_home_asks_proposals_and_live_rows() {
        let (home, asks) = home_view(&json!({
            "needs": {
                "asks": [
                    {
                        "id": "a1",
                        "title": "Ship it?",
                        "options": ["Ship"],
                        "resolution": "answered",
                        "answer": "Ship",
                        "at": "2026-12-18T15:40:00Z",
                        "answered_at": "2026-12-18T15:50:00.123Z",
                        "declined_at": null,
                        "bot": "root",
                        "thread": "t1"
                    },
                    {
                        "id": "a2",
                        "title": "Drop it?",
                        "options": ["Drop"],
                        "resolution": "declined",
                        "at": "2026-12-18T15:41:00Z",
                        "answered_at": null,
                        "declined_at": "2026-12-18T15:52:00.456Z",
                        "bot": "root",
                        "thread": "t1"
                    }
                ],
                "proposals": [{
                    "id": "p1",
                    "ask": "a1",
                    "pattern": "release",
                    "name": "Release helper",
                    "charter_draft": "Prepare releases.",
                    "state": "open",
                    "bot": "root",
                    "created_at": "2026-12-18T15:49:00.789Z",
                    "evidence": []
                }]
            }
        }));
        assert_eq!(asks[0].opened_at, "15:40");
        assert_eq!(
            asks[0].resolution_line().as_deref(),
            Some("“Ship” · 15:50"),
            "the decision clock comes from answered_at, not the opening clock"
        );
        assert_eq!(
            asks[0].decision_full().as_deref(),
            Some("18 Dec 2026, 15:50 UTC")
        );
        assert_eq!(
            asks[1].resolution_line().as_deref(),
            Some("Declined · 15:52"),
            "the decision clock comes from declined_at"
        );
        assert_eq!(
            asks[1].decision_full().as_deref(),
            Some("18 Dec 2026, 15:52 UTC")
        );
        assert_eq!(home.proposals[0].bot.as_deref(), Some("root"));
        assert_eq!(home.proposals[0].created_at, "2026-12-18T15:49:00.789Z");
        let embedded = ask_view(&json!({
            "id": "a4",
            "title": "Add a helper?",
            "options": ["Add"],
            "proposal": {
                "id": "p2",
                "pattern": "release",
                "name": "Release helper",
                "state": "open",
                "bot": "jo",
                "created_at": "2026-12-18T15:51:00.321Z"
            }
        }));
        let proposal = embedded.proposal.as_ref().expect("the ask carries its proposal");
        assert_eq!(proposal.bot.as_deref(), Some("jo"));
        assert_eq!(proposal.created_at, "2026-12-18T15:51:00.321Z");

        let undated = ask_view(&json!({
            "id": "a3",
            "title": "Old decided?",
            "resolution": "answered",
            "answer": "Yes",
            "at": "2026-12-18T15:40:00Z",
            "answered_at": null,
            "declined_at": null
        }));
        assert_eq!(undated.resolution_line().as_deref(), Some("“Yes”"));
        assert_eq!(undated.decision_full(), None, "old decided rows carry no time");

        let live = live_reply(&json!({"threads": [{
            "id": "t1",
            "status": "idle",
            "live": {},
            "unread": true,
            "unread_count": 3
        }]}));
        assert_eq!(
            live.threads[0].unread,
            Some(crate::attention::Unread::new(true, 3))
        );
        let old = live_reply(&json!({"threads": [{"id": "t2", "live": {}}]}));
        assert_eq!(old.threads[0].unread, None, "an old live row does not clear unread");
    }

    #[test]
    fn mark_seen_posts_the_exact_route_and_last_displayed_entry() {
        let path = std::env::temp_dir().join(format!("monkey-seen-test-{}.sock", std::process::id()));
        let listener = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            for (want_body, reply) in [
                (
                    json!({"entry": "e2"}),
                    json!({"id": "t1", "seen": 2, "unread": false, "unread_count": 0}),
                ),
                (
                    json!({}),
                    json!({"id": "t1", "seen": 2, "unread": true, "unread_count": 1}),
                ),
            ] {
                let (mut socket, _) = listener.accept().unwrap();
                let mut request = String::new();
                socket.read_to_string(&mut request).unwrap();
                assert!(
                    request.starts_with("POST /bots/root/threads/t1/seen HTTP/1.1\r\n"),
                    "{request}"
                );
                let (_, body) = request.split_once("\r\n\r\n").unwrap();
                assert_eq!(serde_json::from_str::<Value>(body).unwrap(), want_body);
                let body = reply.to_string();
                write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                ).unwrap();
            }
        });
        let backend = UnixBackend::new(&path, None);
        let marked = backend.mark_thread_seen("root", "t1", Some("e2")).unwrap();
        assert_eq!(
            marked,
            crate::attention::SeenReply { seen: 2, unread: false, unread_count: 0 }
        );
        let partial = backend.mark_thread_seen("root", "t1", None).unwrap();
        assert_eq!(partial.unread().count, 1);
        server.join().unwrap();
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn snapshot_reads_unread_from_threads_and_home() {
        let path = std::env::temp_dir().join(format!("monkey-unread-snapshot-{}.sock", std::process::id()));
        let listener = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            for (expected, body) in [
                ("GET /projects ", r#"{"projects":[]}"#),
                ("GET /projects ", r#"{"projects":[]}"#),
                ("GET /bots ", r#"{"bots":[{"id":"root","name":"Monkey","kind":"root"}]}"#),
                (
                    "GET /bots/root ",
                    r#"{"threads":[{"id":"t1","entries":[{"id":"e1","role":"person","parts":[{"kind":"text","text":"hello"}]}],"unread":true,"unread_count":1}]}"#,
                ),
                (
                    "GET /bots/root/threads/t1 ",
                    r#"{"id":"t1","entries":[{"id":"e1","role":"person","parts":[{"kind":"text","text":"hello"}]}],"dispatches":[],"unread":true,"unread_count":1}"#,
                ),
                (
                    "GET /home ",
                    r#"{"root":{"bot":"root"},"threads":[{"id":"t1","bot":"root","bot_kind":"root","status":"idle","open_asks":0,"unread":true,"unread_count":1,"last":null}]}"#,
                ),
                (
                    "GET /bots/root/threads/t1/live ",
                    r#"{"id":"t1","bot":"root","status":"idle","open_asks":0,"live":{},"works":[],"unread":true,"unread_count":1}"#,
                ),
                ("GET /dispatches ", r#"{"dispatches":[]}"#),
            ] {
                let (mut socket, _) = listener.accept().unwrap();
                let mut request = String::new();
                socket.read_to_string(&mut request).unwrap();
                assert!(request.starts_with(expected), "{request}");
                write!(socket, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        let snapshot = UnixBackend::new(&path, None).snapshot().unwrap();
        assert_eq!(
            snapshot.unread.get("t1"),
            Some(&crate::attention::Unread::new(true, 1))
        );
        server.join().unwrap();
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn issue_view_parses_enriched_payload_and_legacy_defaults() {
        let full = issue_view(&json!({
            "id": "i1",
            "project": "alpha",
            "qualified_id": "alpha/i1",
            "bot": "b1",
            "title": "Bound the backoff",
            "status": "in_progress",
            "body": "Body",
            "pull_request": "https://github.com/acme/demo/pull/12",
            "priority": "high",
            "labels": ["bug", " ui ", ""],
            "assignee": "b2",
            "dispatch": "d1",
            "thread": "t1",
            "pulls": [
                {
                    "url": "https://github.com/acme/demo/pull/12",
                    "repo": "acme/demo",
                    "number": 12,
                    "title": "Add PR tools",
                    "state": "open",
                    "draft": true,
                    "verdict": "failing",
                    "readable": true,
                    "error": null
                },
                {
                    "url": "https://github.com/acme/private/pull/9",
                    "repo": "acme/private",
                    "number": 9,
                    "title": null,
                    "state": null,
                    "draft": null,
                    "verdict": null,
                    "readable": false,
                    "error": "gh is not logged in"
                }
            ],
            "dispatches": [{
                "id": "d1",
                "issue": "i1",
                "project": "alpha",
                "bot": "b1",
                "thread": "t1",
                "state": "settled",
                "summary": "Done it",
                "pull": {"url": "https://github.com/acme/demo/pull/12", "number": 12},
                "at": "2026-12-18T14:26:00Z"
            }],
            "threads": [{
                "id": "t1",
                "bot": "b1",
                "project": "alpha",
                "session": "s1",
                "unread": true,
                "unread_count": 2
            }]
        }));
        assert_eq!(full.project, "alpha");
        assert_eq!(full.qualified(), "alpha/i1");
        assert_eq!(full.captain, "b1");
        assert_eq!(full.priority, Some(crate::state::IssuePriority::High));
        assert_eq!(full.labels, ["bug", "ui"]);
        assert_eq!(full.assignee.as_deref(), Some("b2"));
        assert_eq!(full.dispatch.as_deref(), Some("d1"));
        assert_eq!(full.thread.as_deref(), Some("t1"));
        assert_eq!(full.pulls.len(), 2);
        assert_eq!(full.pulls[0].label(), "acme/demo#12");
        assert_eq!(full.pulls[0].state_label().as_deref(), Some("Draft"));
        assert_eq!(full.pulls[0].verdict_label(), Some("Checks failing"));
        assert!(full.pulls[0].readable);
        assert_eq!(full.pulls[1].label(), "acme/private#9");
        assert!(!full.pulls[1].readable);
        assert_eq!(full.pulls[1].title, None);
        assert_eq!(full.pulls[1].state_label(), None);
        assert_eq!(full.pulls[1].verdict_label(), None);
        assert_eq!(full.pulls[1].error.as_deref(), Some("gh is not logged in"));
        assert_eq!(full.dispatches[0].id, "d1");
        assert_eq!(full.dispatches[0].state, "settled");
        assert_eq!(full.dispatches[0].summary.as_deref(), Some("Done it"));
        assert!(full.dispatches[0].at.contains("14:26"));
        assert_eq!(full.dispatches[0].pull.as_ref().map(|pull| pull.number), Some(12));
        assert_eq!(full.threads[0].id, "t1");
        assert!(full.threads[0].unread);
        assert_eq!(full.threads[0].unread_count, 2);
        assert_eq!(full.threads[0].session.as_deref(), Some("s1"));

        let legacy = issue_view(&json!({
            "id": "old",
            "captain": "c1",
            "title": "Old row",
            "status": "todo",
            "body": "Legacy body"
        }));
        assert_eq!(legacy.project, "");
        assert_eq!(legacy.qualified(), "old");
        assert_eq!(legacy.priority, None);
        assert!(legacy.labels.is_empty());
        assert_eq!(legacy.assignee, None);
        assert_eq!(legacy.dispatch, None);
        assert_eq!(legacy.thread, None);
        assert!(legacy.pulls.is_empty());
        assert!(legacy.dispatches.is_empty());
        assert!(legacy.threads.is_empty());
    }

    #[test]
    fn file_issue_posts_only_the_fields_the_person_set() {
        let path = std::env::temp_dir().join(format!(
            "monkey-issue-file-{}.sock",
            std::process::id()
        ));
        let listener = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let response = r#"{"id":"i-new","project":"p1","qualified_id":"p1/i-new","captain":"b1","title":"T","status":"todo","body":"D"}"#;
            for expected in [
                json!({
                    "title": "T",
                    "description": "D",
                    "bot": "b1",
                    "priority": "high",
                    "labels": ["bug", "ui"],
                    "assignee": "b1",
                    "pull_request": "https://github.com/acme/demo/pull/12",
                    "dispatch": "d1",
                    "thread": "t1"
                }),
                json!({"title": "T", "description": "D"}),
            ] {
                let (mut socket, _) = listener.accept().unwrap();
                let mut request = String::new();
                socket.read_to_string(&mut request).unwrap();
                assert!(request.starts_with("POST /projects/p1/issues "), "{request}");
                let body = request.split_once("\r\n\r\n").unwrap().1;
                assert_eq!(serde_json::from_str::<Value>(body).unwrap(), expected);
                write!(
                    socket,
                    "HTTP/1.1 201 Created\r\nContent-Length: {}\r\n\r\n{response}",
                    response.len()
                )
                .unwrap();
            }
        });
        let backend = UnixBackend::new(&path, None);
        let enriched = backend
            .file_issue(
                "p1",
                Some("b1"),
                &crate::state::IssueCreate {
                    title: "T".into(),
                    description: "D".into(),
                    status: None,
                    priority: Some(crate::state::IssuePriority::High),
                    labels: vec!["bug".into(), "ui".into()],
                    assignee: Some("b1".into()),
                    pull_request: Some("https://github.com/acme/demo/pull/12".into()),
                    dispatch: Some("d1".into()),
                    thread: Some("t1".into()),
                },
            )
            .unwrap();
        assert_eq!(enriched.project, "p1");
        assert_eq!(enriched.qualified(), "p1/i-new");
        let plain = backend
            .file_issue(
                "p1",
                None,
                &crate::state::IssueCreate {
                    title: "T".into(),
                    description: "D".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(plain.title, "T");
        server.join().unwrap();
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn canonical_issue_routes_post_partial_bodies_and_fall_back_to_the_project_alias() {
        let path = std::env::temp_dir().join(format!(
            "monkey-issue-routes-{}.sock",
            std::process::id()
        ));
        let listener = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let payload = r#"{"id":"i1","project":"p1","qualified_id":"p1/i1","captain":"b1","title":"Bound","status":"in_review","body":"D","priority":"high","labels":["bug"],"pulls":[],"dispatches":[],"threads":[]}"#;
            let serve = |expected: &str, status: &str, sent_body: &str, response: &str| {
                let (mut socket, _) = listener.accept().unwrap();
                let mut request = String::new();
                socket.read_to_string(&mut request).unwrap();
                let (head, sent) = request.split_once("\r\n\r\n").unwrap();
                assert!(head.starts_with(expected), "{head} expected {expected}");
                if !expected.starts_with("GET ") {
                    assert_eq!(
                        serde_json::from_str::<Value>(sent).unwrap(),
                        serde_json::from_str::<Value>(sent_body).unwrap(),
                        "body for {expected}"
                    );
                }
                write!(
                    socket,
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n{response}",
                    response.len()
                )
                .unwrap();
            };
            serve("GET /issues/p1/i1 ", "200 OK", "", payload);
            serve(
                "POST /issues/p1/i1/status ",
                "200 OK",
                r#"{"status":"in_review"}"#,
                payload,
            );
            serve(
                "POST /issues/p1/i1/edit ",
                "200 OK",
                r#"{"priority":null,"labels":[]}"#,
                payload,
            );
            serve(
                "POST /issues/p1/i1/comments ",
                "200 OK",
                r#"{"bot":"b1","body":"note"}"#,
                payload,
            );
            serve(
                "POST /issues/p1/i1/pull ",
                "200 OK",
                r#"{"url":"https://github.com/acme/demo/pull/12"}"#,
                payload,
            );
            serve(
                "POST /issues/p1/i1/assign ",
                "200 OK",
                r#"{"bot":"b2"}"#,
                payload,
            );
            serve(
                "GET /issues/p1/i1 ",
                "404 Not Found",
                "",
                r#"{"error":"GET /issues/p1/i1 is not a route"}"#,
            );
            serve("GET /projects/p1/issues/i1 ", "200 OK", "", payload);
        });
        let backend = UnixBackend::new(&path, None);
        let detail = backend.issue_detail("p1", "i1").unwrap();
        assert_eq!(detail.qualified(), "p1/i1");
        assert_eq!(detail.priority, Some(crate::state::IssuePriority::High));
        backend.set_issue_status("p1", "i1", "in_review").unwrap();
        let edited = backend
            .edit_issue(
                "p1",
                "i1",
                &crate::state::IssueChanges {
                    priority: Some(None),
                    labels: Some(Vec::new()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(edited.title, "Bound");
        let commented = backend.comment_issue("p1", "i1", "b1", "note").unwrap();
        assert_eq!(commented.qualified(), "p1/i1");
        let linked = backend
            .link_issue_pull("p1", "i1", "https://github.com/acme/demo/pull/12")
            .unwrap();
        assert_eq!(linked.qualified(), "p1/i1");
        let assigned = backend.assign_issue("p1", "i1", "b2").unwrap();
        assert_eq!(assigned.qualified(), "p1/i1");
        let fallback = backend.issue_detail("p1", "i1").unwrap();
        assert_eq!(fallback.qualified(), "p1/i1");
        server.join().unwrap();
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn conversation_dispatch_and_home_view_read_the_enriched_links() {
        let dispatch = conversation_dispatch(&json!({
            "id": "d1",
            "bot": "q",
            "project": "billing",
            "issue": "i2",
            "issue_qualified_id": "billing/i2",
            "state": "running"
        }));
        assert_eq!(dispatch.issue_qualified_id.as_deref(), Some("billing/i2"));
        assert_eq!(dispatch.issue_link_key().as_deref(), Some("billing/i2"));
        let fallback = conversation_dispatch(&json!({
            "id": "d2",
            "bot": "q",
            "project": "billing",
            "issue": "i2",
            "state": "running"
        }));
        assert_eq!(fallback.issue_qualified_id.as_deref(), Some("billing/i2"));
        let none = conversation_dispatch(&json!({
            "id": "d3",
            "bot": "q",
            "project": "billing",
            "issue": null,
            "state": "running"
        }));
        assert_eq!(none.issue_qualified_id, None);
        assert_eq!(none.issue_link_key(), None);

        let (home, _) = home_view(&json!({
            "projects": [{
                "id": "alpha",
                "name": "Alpha",
                "issues": [
                    {
                        "id": "i1",
                        "project": "alpha",
                        "qualified_id": "alpha/i1",
                        "title": "Enriched",
                        "status": "todo",
                        "assignee": null,
                        "dispatch_running": false,
                        "pull_request": null,
                        "priority": "urgent",
                        "labels": ["bug", " ui "]
                    },
                    {"id": "i2", "title": "Old", "status": "done"}
                ]
            }]
        }));
        let issue = &home.projects[0].issues[0];
        assert_eq!(issue.project, "alpha");
        assert_eq!(issue.qualified(), "alpha/i1");
        assert_eq!(issue.priority, Some(crate::state::IssuePriority::Urgent));
        assert_eq!(issue.labels, ["bug", "ui"]);
        let old = &home.projects[0].issues[1];
        assert_eq!(old.project, "alpha");
        assert_eq!(old.qualified(), "alpha/i2");
        assert_eq!(old.priority, None);
        assert!(old.labels.is_empty());
    }

    #[test]
    fn thread_view_parses_file_parts_and_reply_to_keeping_legacy_entries() {
        let thread = thread_view(&json!({"id":"t1","entries":[
            {"id":"e1","role":"person","reply_to":null,"parts":[{"kind":"text","text":"hello"}]},
            {"id":"e2","role":"person","reply_to":"e1","parts":[
                {"kind":"file","name":"Spec.txt","size":1234,"path":"/state/threads/t1/attachments/e2/0-Spec.txt"}
            ]},
            {"id":"e3","role":"captain","parts":[{"kind":"text","text":"legacy"}]}
        ]}));
        assert_eq!(thread.entries[0].reply_to, None);
        assert_eq!(thread.entries[1].reply_to.as_deref(), Some("e1"));
        assert_eq!(
            thread.entries[1].parts,
            vec![crate::state::PartView::File {
                name: "Spec.txt".into(),
                size: 1234,
                path: "/state/threads/t1/attachments/e2/0-Spec.txt".into(),
            }]
        );
        assert_eq!(thread.entries[2].reply_to, None, "a legacy entry without reply_to reads as null");
        assert!(matches!(thread.entries[2].parts[0], crate::state::PartView::Text(_)));
    }

    #[test]
    fn thread_view_keeps_fallback_and_reads_supported_root_answer() {
        let thread = thread_view(&json!({"id":"t1","entries":[
            {"id":"e1","role":"person","parts":[{"kind":"text","text":"status?"}]},
            {"id":"e2","role":"captain","parts":[{"kind":"text","text":"Two issues need attention."}],
             "root_answer": {
                "version": 1,
                "person_entry_id": "e1",
                "status": "complete",
                "observed_at": "2026-12-21T18:00:00Z",
                "coverage": [],
                "sections": [{"kind": "status", "title": "Now", "items": [
                    {"text": "An issue is in review.", "refs": ["issue:p1:i1"]}]}],
                "sources": [{"ref": "issue:p1:i1", "kind": "issue", "label": "Recorded issue",
                    "observed_at": "2026-12-21T18:00:00Z",
                    "target": {"kind": "issue", "project": "p1", "issue": "i1"}}],
                "actions": []
             }},
            {"id":"e3","role":"captain","parts":[{"kind":"text","text":"Future-version fallback."}],
             "root_answer": {"version": 99, "sections": "unknown shape"}}
        ]}));
        assert_eq!(thread.entries.len(), 3);
        assert_eq!(
            thread.entries[1].parts[0],
            crate::state::PartView::Text(
                "Two issues need attention.".into()
            )
        );
        assert!(matches!(&thread.entries[1].parts[1], crate::state::PartView::RootAnswer(_)));
        assert_eq!(
            thread.entries[2].parts,
            vec![crate::state::PartView::Text(
                "Future-version fallback.".into()
            )]
        );
    }

    #[test]
    fn message_body_encodes_attachments_reply_and_attachment_only_messages() {
        let plain = message_body(&crate::state::OutgoingMessage {
            text: "hello".into(),
            ..Default::default()
        });
        assert_eq!(plain, json!({ "text": "hello" }));

        let only_file = message_body(&crate::state::OutgoingMessage {
            text: String::new(),
            attachments: vec![crate::state::PendingAttachment {
                path: "/tmp/spec.txt".into(),
                name: "spec.txt".into(),
            }],
            reply_to: Some("e1".into()),
        });
        assert_eq!(
            only_file,
            json!({
                "attachments": [{ "path": "/tmp/spec.txt", "name": "spec.txt" }],
                "reply_to": "e1"
            }),
            "an attachment-only message omits text and carries the reply target"
        );

        let relative = message_body(&crate::state::OutgoingMessage {
            text: "see attached".into(),
            attachments: vec![crate::state::PendingAttachment {
                path: "docs/report.csv".into(),
                name: "report.csv".into(),
            }],
            reply_to: None,
        });
        assert_eq!(
            relative,
            json!({
                "text": "see attached",
                "attachments": [{ "path": "docs/report.csv", "name": "report.csv" }]
            })
        );
    }

    #[test]
    fn a_refused_attachment_send_keeps_the_daemons_own_error_text() {
        let path = std::env::temp_dir().join(format!("monkey-attach-refusal-{}.sock", std::process::id()));
        let listener = UnixListener::bind(&path).unwrap();
        let refusal = "attachment \"/tmp/missing.txt\" was not found";
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = String::new();
            socket.read_to_string(&mut request).unwrap();
            assert!(request.starts_with("POST /projects/p1/threads/t1/messages "), "{request}");
            assert!(request.contains("\"attachments\""), "{request}");
            let body = json!({ "error": refusal }).to_string();
            write!(
                socket,
                "HTTP/1.1 400 Bad Request\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        });
        let backend = UnixBackend::new(&path, Some("p1".into()));
        *backend.resolved.lock().unwrap() = Some(("p1".into(), "t1".into()));
        let error = backend
            .send_message(&crate::state::OutgoingMessage {
                text: "see attached".into(),
                attachments: vec![crate::state::PendingAttachment {
                    path: "/tmp/missing.txt".into(),
                    name: "missing.txt".into(),
                }],
                reply_to: None,
            })
            .unwrap_err();
        assert_eq!(error, refusal, "the daemon's message names the offending path");
        server.join().unwrap();
        std::fs::remove_file(path).unwrap();
    }
}
