//! A dispatch at the engine: one `task` item, headless, with a typed result.
//!
//! omp has no command that spawns a subagent by itself: `task` is a tool a model
//! calls. A dispatch is therefore a throwaway harness session whose only job is
//! to call `task` once — against the bot's projected agent definition, with the
//! output schema below — and the daemon reads the engine's own frames for what
//! was spawned, what it yielded, and which branch holds its changes.
//!
//! Nothing here decides what a dispatch is: the record, its states and its
//! result live in `monkey-domain`, and the use case owns the transitions. This
//! module translates frames into [`DispatchEvent`]s.

use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use monkey_app::{
    DispatchEvent, DispatchProgress, DispatchRequest, DispatchRun, DispatchTool, Dispatcher,
    EngineError,
};
use monkey_domain::{DispatchEvidence, DispatchResult, EvidenceKind};
use serde_json::{Value, json};

use crate::codec::{self, Frame};
use crate::{OmpEngine, Prepared, approval_reply, drain, grouped, kill_tree};

/// The one shape a dispatched agent must yield. It is the projection's contract
/// as much as the agent's: what is not here is not read.
pub fn output_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "summary": {
                "type": "string",
                "description": "What you did and what you found, in a few sentences."
            },
            "changed": {
                "type": "array",
                "items": { "type": "string" },
                "description": "Files you changed, relative to the project root."
            },
            "findings": {
                "type": "array",
                "items": { "type": "string" },
                "description": "Facts the person or the bot that dispatched you needs to know."
            },
            "questions": {
                "type": "array",
                "items": { "type": "string" },
                "description": "Any genuinely unresolved decision or question for your parent bot or the person. No one is present to answer mid-work: continue independent work, record these here, and finish with your normal typed result without waiting."
            },
            "report": {
                "type": "string",
                "description": "The path of a report you wrote in your worktree, if you wrote one."
            },
            "evidence": evidence_schema()
        },
        "required": ["summary"],
        "additionalProperties": false
    })
}

/// The evidence list every engine's result may carry: before/after evidence
/// for visual, backend and bug-fix work.
pub fn evidence_schema() -> Value {
    json!({
        "type": "array",
        "description": "Optional before/after evidence. Images name a path relative to the supplied evidence staging directory; diagrams and proof excerpts are inline.",
        "items": {
            "type": "object",
            "properties": {
                "kind": {
                    "type": "string",
                    "enum": ["image_before", "image_after", "diagram_before", "diagram_after", "proof_before", "proof_after"]
                },
                "label": { "type": "string", "description": "A short caption for this piece of evidence." },
                "path": { "type": "string", "description": "Path relative to the supplied evidence staging directory (image_before or image_after)." },
                "content": { "type": "string", "description": "Inline mermaid diagram or proof excerpt (diagram_* or proof_*)." }
            },
            "required": ["kind", "label"],
            "additionalProperties": false
        }
    })
}

/// The typed result as the engine delivered it. A result missing its summary is
/// not a result: the schema asked for one, and prose alone is not an answer.
pub fn parse_result(data: &Value) -> Result<DispatchResult, String> {
    let summary = data
        .get("summary")
        .and_then(Value::as_str)
        .ok_or_else(|| "the agent yielded no summary".to_string())?;
    let evidence = parse_evidence(data)?;
    DispatchResult::new(
        summary,
        strings(data, "changed"),
        strings(data, "findings"),
        strings(data, "questions"),
        data.get("report")
            .and_then(Value::as_str)
            .map(str::to_string),
    )
    .map(|result| result.with_evidence(evidence))
    .map_err(|error| error.to_string())
}

fn parse_evidence(data: &Value) -> Result<Vec<DispatchEvidence>, String> {
    let Some(rows) = data.get("evidence") else {
        return Ok(Vec::new());
    };
    if rows.is_null() {
        return Ok(Vec::new());
    }
    let rows = rows
        .as_array()
        .ok_or_else(|| "`evidence` must be a list".to_string())?;
    let mut evidence = Vec::new();
    for row in rows {
        let kind_name = row
            .get("kind")
            .and_then(Value::as_str)
            .ok_or_else(|| "an evidence item needs a kind".to_string())?;
        let kind = EvidenceKind::parse(kind_name)
            .filter(|kind| *kind != EvidenceKind::Note)
            .ok_or_else(|| format!("unknown evidence kind {kind_name:?}"))?;
        let label = row
            .get("label")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|label| !label.is_empty());
        if kind.is_image() {
            let path = row
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("{} evidence needs a path", kind.as_str()))?;
            let label = label.map(str::to_string).unwrap_or_else(|| {
                path.rsplit('/')
                    .next()
                    .filter(|name| !name.is_empty())
                    .unwrap_or(kind.as_str())
                    .to_string()
            });
            evidence.push(
                DispatchEvidence::file(kind, label, path).map_err(|error| error.to_string())?,
            );
        } else {
            let content = row
                .get("content")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("{} evidence needs inline content", kind.as_str()))?;
            if content.trim().is_empty() {
                continue;
            }
            let label = label
                .map(str::to_string)
                .unwrap_or_else(|| kind.as_str().to_string());
            evidence.push(
                DispatchEvidence::text(kind, label, content).map_err(|error| error.to_string())?,
            );
        }
    }
    Ok(evidence)
}

fn strings(data: &Value, field: &str) -> Vec<String> {
    data.get(field)
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// How the child ships evidence, per work type. Absent evidence is not an error.
const EVIDENCE_GUIDE: &str = "\
# Evidence (when it applies)\n\
Add evidence to the result's `evidence` list when the work calls for it; omit it otherwise. \
Absent evidence is not an error.\n\
- Visual/frontend change: write before and after PNGs into the supplied evidence staging directory \
and list `image_before` and `image_after` items with their relative `path` and a short `label`.\n\
- Backend/architecture change: list `diagram_before` and `diagram_after` items with inline \
mermaid `content` and a short `label`.\n\
- Bug fix: list `proof_before` (the failing input and what it did) and `proof_after` (the same \
input and what it does now) items with inline `content` and a short `label`.";

/// The harness system prompt: a throwaway session that must spend its one turn
/// on a single `task` call and nothing else.
const HARNESS: &str = "\
You are monkeyd's dispatch harness. Your whole job is one `task` tool call: copy the JSON batch \
you are given, unchanged, into the task tool, wait for it to return, then reply with exactly \
`done`. Never read a file, never run a command, never edit anything, never add or remove a field, \
and never summarise the result. The batch's assignment is the person's words and must reach the \
agent verbatim.";

/// The overlay a dispatch runs under: its work is committed to a branch and left
/// there, never merged into the person's working tree behind their back.
const DISPATCH_OVERLAY: &str = "\
# Written by monkeyd for dispatch runs. A dispatch's changes stay on its branch:
# applying them to the project is its owner's decision, not background work's.
task:
  maxRuntimeMs: {timeout_ms}
  isolation:
    merge: branch
    apply: false
";

/// The engine behind [`Dispatcher`], sharing the session engine's process law.
pub struct OmpDispatcher {
    config: Arc<crate::EngineConfig>,
    prepared: Prepared,
    overlay: PathBuf,
}

impl OmpDispatcher {
    /// Wraps the started engine, and writes the overlay every dispatch runs
    /// under: a dispatch's changes are captured on a branch, never applied.
    pub fn new(engine: &OmpEngine) -> Result<OmpDispatcher, EngineError> {
        let overlay = engine.config.agent_dir.join("monkey-dispatch.yml");
        let budget_ms = u64::try_from(engine.config.dispatch_budget.as_millis())
            .unwrap_or(u64::MAX)
            .max(1);
        fs::write(&overlay, DISPATCH_OVERLAY.replace("{timeout_ms}", &budget_ms.to_string())).map_err(|error| {
            EngineError::Unconfigured(format!("cannot write {}: {error}", overlay.display()))
        })?;
        Ok(OmpDispatcher {
            config: Arc::clone(&engine.config),
            prepared: engine.prepared.clone(),
            overlay,
        })
    }
}

impl Dispatcher for OmpDispatcher {
    fn start(&self, request: &DispatchRequest<'_>) -> Result<Arc<dyn DispatchRun>, EngineError> {
        self.start_with_issue(request, None)
    }

    fn start_with_issue(
        &self,
        request: &DispatchRequest<'_>,
        issue: Option<&monkey_domain::Issue>,
    ) -> Result<Arc<dyn DispatchRun>, EngineError> {
        let run = Run::start(self, request, issue)?;
        Ok(Arc::new(run))
    }
}

/// The folder a dispatch works in: the project's first root that exists and is a
/// git repository, because isolation is a worktree.
fn worktree_root(request: &DispatchRequest<'_>) -> Result<PathBuf, EngineError> {
    let mut tried = Vec::new();
    for root in request.project.roots() {
        let path = PathBuf::from(root);
        if !path.is_dir() {
            tried.push(format!("{root} (missing)"));
            continue;
        }
        if path.join(".git").exists() {
            return Ok(path);
        }
        tried.push(format!("{root} (not a git repository)"));
    }
    Err(EngineError::Unconfigured(format!(
        "a dispatch needs a git repository to isolate its worktree in: {}",
        tried.join(", ")
    )))
}

/// What one dispatch asks the engine to do, as the item the harness copies.
fn task_item(request: &DispatchRequest<'_>, issue: Option<&monkey_domain::Issue>) -> Value {
    let mut context = String::new();
    context.push_str(&format!(
        "You are {}, acting for the person on one piece of background work.\n",
        request.bot.name()
    ));
    context.push_str(&format!(
        "The project folder is {}.\n",
        request.project.roots().first().cloned().unwrap_or_default()
    ));
    context.push_str(
        "No one is present to answer mid-work: never ask a question mid-work and never wait for \
         a reply. If you hit any genuinely unresolved decision or question — for your parent bot \
         or the person — continue independent work, record it in the result's `questions`, and \
         yield the normal structured result without waiting.\n",
    );
    if !request.rules.rules.trim().is_empty() {
        context.push_str("\n## The rules you answer by\n\n");
        context.push_str(request.rules.rules.trim());
        context.push('\n');
    }
    if let Some(issue) = issue {
        context.push_str(&format!(
            "\n## Linked issue goal (context, not permission)\n\nProject ID: {}\nIssue ID: {}\nTitle: {}\nDescription:\n{}\n",
            request.project.id(), issue.id(), issue.title(), issue.body()
        ));
    }
    let assignment = format!(
        "{}\n\n# What you must yield\n\
         Call the `yield` tool once when the work is done, with an object that matches the output \
         schema: `summary` (what you did and found), `changed` (files you changed), `findings` \
         (what the person needs to know), `questions` (any genuinely unresolved decision or \
         question for your parent bot or the person; empty when there is none — continue \
         independent work and yield the normal structured result without waiting), `report` \
         (the path of a report you wrote, if any), and optional `evidence` (see below).\n\n{}\n\n{}",
        request.dispatch.assignment(),
        EVIDENCE_GUIDE,
        request.evidence_instruction()
    );
    json!({
        "context": context,
        "tasks": [{
            "name": request.dispatch.id().as_str(),
            "agent": request.bot.id().as_str(),
            "task": assignment,
            "solutionSpace": "a given assignment in one repository; the work is known, the findings are not",
            "outputSchema": output_schema(),
            "schemaMode": "strict",
            "isolated": true
        }]
    })
}

/// The harness's one turn: the batch to copy, and nothing else.
fn harness_prompt(request: &DispatchRequest<'_>, issue: Option<&monkey_domain::Issue>) -> String {
    format!(
        "Call the `task` tool exactly once with this JSON as its argument. Copy it unchanged; the \
         assignment inside it is the person's.\n\n{}\n\nWhen it returns, reply with only: done",
        serde_json::to_string_pretty(&task_item(request, issue)).unwrap_or_default()
    )
}

/// One dispatch in flight: the harness child, and what its frames said.
struct Run {
    config: Arc<crate::EngineConfig>,
    prepared: Prepared,
    session: String,
    /// The engine's registry id for the agent: the dispatch id, because the
    /// harness names the item after it.
    name: String,
    /// The bot the item must spawn. Anything else is the harness going wrong.
    agent: String,
    /// The subagent id the engine actually used, once the reader saw it.
    spawned: Arc<Mutex<Option<String>>>,
    progress: Arc<Mutex<DispatchProgress>>,
    overlay: PathBuf,
    outbox: mpsc::Sender<DispatchEvent>,
    inbox: Mutex<mpsc::Receiver<DispatchEvent>>,
    wire: Arc<Wire>,
    running: Mutex<Option<Running>>,
    requests: AtomicU64,
    repo_root: PathBuf,
    base_sha: Option<String>,
}

struct Running {
    child: Child,
    stdin: Arc<Mutex<Option<ChildStdin>>>,
    stderr: Arc<Mutex<String>>,
}

#[derive(Default)]
struct Wire {
    /// Command responses, by the id the command carried.
    pending: Mutex<HashMap<String, mpsc::Sender<Result<Value, String>>>>,
}

impl Run {
    fn start(
        dispatcher: &OmpDispatcher,
        request: &DispatchRequest<'_>,
        issue: Option<&monkey_domain::Issue>,
    ) -> Result<Run, EngineError> {
        let root = worktree_root(request)?;
        let base_sha = git_head(&root);
        let session = uuid::Uuid::new_v4().to_string();
        let (outbox, inbox) = mpsc::channel();
        let run = Run {
            config: Arc::clone(&dispatcher.config),
            prepared: dispatcher.prepared.clone(),
            session: session.clone(),
            name: request.dispatch.id().to_string(),
            agent: request.bot.id().to_string(),
            spawned: Arc::new(Mutex::new(None)),
            progress: Arc::new(Mutex::new(DispatchProgress::default())),
            overlay: dispatcher.overlay.clone(),
            outbox,
            inbox: Mutex::new(inbox),
            wire: Arc::new(Wire::default()),
            running: Mutex::new(None),
            requests: AtomicU64::new(0),
            repo_root: root.clone(),
            base_sha,
        };
        let mut command = run.command(&root, request.model_override());
        command
            .arg("--session-id")
            .arg(&session)
            .arg("--append-system-prompt")
            .arg(HARNESS);
        let mut child = command.spawn().map_err(|error| {
            EngineError::Spawn(format!("{}: {error}", run.prepared.bin.display()))
        })?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| EngineError::Spawn("the engine gave no stdin".to_string()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| EngineError::Spawn("the engine gave no stdout".to_string()))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| EngineError::Spawn("the engine gave no stderr".to_string()))?;
        let stdin = Arc::new(Mutex::new(Some(stdin)));
        let tail = Arc::new(Mutex::new(String::new()));
        drain(stderr, Arc::clone(&tail));
        *run.running.lock().expect("run lock poisoned") = Some(Running {
            child,
            stdin: Arc::clone(&stdin),
            stderr: tail,
        });

        let (ready_tx, ready_rx) = mpsc::channel();
        let reader = Reader {
            wire: Arc::clone(&run.wire),
            stdin: Arc::clone(&stdin),
            closed: Arc::new(AtomicBool::new(false)),
            frames: Frames {
                outbox: run.outbox.clone(),
                agent: run.agent.clone(),
                spawned: Arc::clone(&run.spawned),
                progress: Arc::clone(&run.progress),
            },
        };
        thread::Builder::new()
            .name("omp-dispatch".to_string())
            .spawn(move || reader.run(stdout, ready_tx))
            .map_err(|error| EngineError::Spawn(format!("cannot start the reader: {error}")))?;

        match ready_rx.recv_timeout(run.config.ready_timeout) {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                run.park();
                return Err(error);
            }
            Err(_) => {
                run.park();
                let detail = run.stderr_tail();
                return Err(EngineError::Spawn(format!(
                    "the engine never said ready{}",
                    if detail.trim().is_empty() {
                        String::new()
                    } else {
                        format!(": {}", detail.trim())
                    }
                )));
            }
        }

        // Subscribe to the child's whole event stream: the typed result is a
        // `yield` frame inside it, and the lifecycle frames name the agent.
        run.request("set_subagent_subscription", json!({ "level": "events" }))?;
        run.request("prompt", json!({ "message": harness_prompt(request, issue) }))?;
        Ok(run)
    }

    fn command(&self, root: &Path, model: Option<&str>) -> Command {
        let mut args = self.prepared.args.clone();
        apply_model_override(&mut args, model);
        // A dispatch runs headless: no person can answer a question, and a
        // permission request is auto-approved by the reader. Keep the approval
        // mode yolo so nothing asks; replace rather than adding a second flag.
        if let Some(at) = args.iter().position(|arg| arg == "--approval-mode")
            && let Some(value) = args.get_mut(at + 1)
        {
            *value = "yolo".to_string();
        }
        args.push("--config".to_string());
        args.push(self.overlay.to_string_lossy().to_string());
        let mut command = Command::new(&self.prepared.bin);
        command
            .args(&args)
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command.env_clear();
        for (name, value) in &self.prepared.env {
            command.env(name, value);
        }
        grouped(&mut command);
        command
    }

    fn request(&self, kind: &str, fields: Value) -> Result<Value, EngineError> {
        self.request_with_timeout(kind, fields, self.config.request_timeout)
    }

    fn request_with_timeout(
        &self,
        kind: &str,
        fields: Value,
        timeout: Duration,
    ) -> Result<Value, EngineError> {
        let running = self.running.lock().expect("run lock poisoned");
        let running = running.as_ref().ok_or(EngineError::Closed)?;
        let id = format!("d{}", self.requests.fetch_add(1, Ordering::Relaxed));
        let (sender, receiver) = mpsc::channel();
        self.wire
            .pending
            .lock()
            .expect("pending lock poisoned")
            .insert(id.clone(), sender);
        write_stdin(&running.stdin, &codec::command(&id, kind, fields))?;
        match receiver.recv_timeout(timeout) {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(message)) => Err(EngineError::Failed(format!("{kind}: {message}"))),
            Err(_) => {
                self.wire
                    .pending
                    .lock()
                    .expect("pending lock poisoned")
                    .remove(&id);
                Err(EngineError::Failed(format!("{kind} timed out")))
            }
        }
    }

    /// The engine's id for the agent: the one it reported, else the name the
    /// harness was told to use before anything spawned.
    fn target(&self) -> String {
        self.spawned
            .lock()
            .ok()
            .and_then(|spawned| spawned.clone())
            .unwrap_or_else(|| self.name.clone())
    }

    fn stderr_tail(&self) -> String {
        self.running
            .lock()
            .expect("run lock poisoned")
            .as_ref()
            .and_then(|running| running.stderr.lock().ok().map(|tail| tail.clone()))
            .unwrap_or_default()
    }
}

/// Replaces the harness `--model` value with a routed model, appending one when
/// the prepared args did not carry it. `None` leaves the configured model alone.
fn apply_model_override(args: &mut Vec<String>, model: Option<&str>) {
    let Some(model) = model.map(str::trim).filter(|model| !model.is_empty()) else {
        return;
    };
    if let Some(at) = args.iter().position(|arg| arg == "--model")
        && let Some(value) = args.get_mut(at + 1)
    {
        *value = model.to_string();
    } else {
        args.push("--model".to_string());
        args.push(model.to_string());
    }
}

impl DispatchRun for Run {
    fn progress(&self) -> DispatchProgress {
        self.progress
            .lock()
            .expect("progress lock poisoned")
            .clone()
    }
    fn session(&self) -> String {
        self.session.clone()
    }

    fn next(&self, wait: Duration) -> Result<Option<DispatchEvent>, EngineError> {
        let inbox = self.inbox.lock().expect("inbox lock poisoned");
        match inbox.recv_timeout(wait) {
            Ok(DispatchEvent::Failed { reason, branch: _ }) => {
                let budget_exceeded = reason.to_ascii_lowercase().contains("runtime limit exceeded");
                let reason = if budget_exceeded && !reason.starts_with("dispatch timed out") {
                    format!("dispatch timed out: {reason}")
                } else {
                    reason
                };
                let branch = if budget_exceeded {
                    self.retain_partial()
                } else {
                    None
                };
                Ok(Some(DispatchEvent::Failed { reason, branch }))
            }
            Ok(event) => Ok(Some(event)),
            Err(mpsc::RecvTimeoutError::Timeout) => Ok(None),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                let tail = self.stderr_tail();
                if tail.trim().is_empty() {
                    Err(EngineError::Closed)
                } else {
                    Err(EngineError::Failed(format!(
                        "the engine exited: {}",
                        tail.trim()
                    )))
                }
            }
        }
    }

    fn steer(&self, text: &str) -> Result<(), EngineError> {
        let target = self.target();
        self.request(
            "steer_subagent",
            json!({ "subagentId": target, "message": text }),
        )
        .map(|_| ())
    }

    fn cancel(&self, _reason: &str) -> Result<(), EngineError> {
        // The agent first, then the harness: a harness still thinking would
        // otherwise keep the session alive after its agent is gone.
        let target = self.target();
        let _ = self.request("cancel_subagent", json!({ "subagentId": target }));
        let _ = self.request("abort", json!({}));
        let _ = self.outbox.send(DispatchEvent::Cancelled);
        Ok(())
    }

    fn timeout(&self, _reason: &str) -> Result<Option<String>, EngineError> {
        let target = self.target();
        let wait = Duration::from_secs(2);
        let _ = self.request_with_timeout("cancel_subagent", json!({ "subagentId": target }), wait);
        let _ = self.request_with_timeout("abort", json!({}), wait);
        {
            let inbox = self.inbox.lock().expect("inbox lock poisoned");
            let until = Instant::now() + Duration::from_millis(1500);
            loop {
                let remaining = until.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    break;
                }
                match inbox.recv_timeout(remaining) {
                    Ok(DispatchEvent::Failed { .. } | DispatchEvent::Cancelled) | Err(_) => break,
                    Ok(_) => {}
                }
            }
        }
        Ok(self.retain_partial())
    }

    fn park(&self) {
        let mut running = self.running.lock().expect("run lock poisoned");
        if let Some(mut gone) = running.take() {
            if let Some(stdin) = gone.stdin.lock().expect("stdin lock poisoned").take() {
                drop(stdin);
            }
            if !wait_exit(&mut gone.child, Duration::from_secs(2)) {
                kill_tree(&mut gone.child);
            }
        }
        self.wire
            .pending
            .lock()
            .expect("pending lock poisoned")
            .clear();
    }
}

impl Run {
    fn retain_partial(&self) -> Option<String> {
        let running = self.running.lock().expect("run lock poisoned").take()?;
        let Running {
            mut child,
            stdin,
            stderr: _,
        } = running;
        if let Some(stdin) = stdin.lock().expect("stdin lock poisoned").take() {
            drop(stdin);
        }
        if !wait_exit(&mut child, Duration::from_secs(5)) {
            kill_tree(&mut child);
            return None;
        }
        let id = self.spawned.lock().ok()?.clone()?;
        verify_retained_branch(&self.repo_root, self.base_sha.as_deref(), &id)
    }
}

fn wait_exit(child: &mut Child, timeout: Duration) -> bool {
    let until = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return true,
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(20)),
            _ => return false,
        }
    }
}

fn git_head(root: &Path) -> Option<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let sha = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (!sha.is_empty()).then_some(sha)
}

/// A branch is recoverable only when the retained ref exists and its tree has
/// changes against the dispatch's base. The adapter observes this from git; it
/// never invents a branch name when omp left none.
fn verify_retained_branch(root: &Path, base_sha: Option<&str>, task_id: &str) -> Option<String> {
    let base = base_sha?;
    let branch = format!("omp/task/{task_id}");
    let reference = format!("refs/heads/{branch}");
    let exists = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["rev-parse", "--verify", &reference])
        .output()
        .ok()?;
    if !exists.status.success() {
        return None;
    }
    let sha = String::from_utf8_lossy(&exists.stdout).trim().to_string();
    if sha.is_empty() || sha == base {
        return None;
    }
    let parent = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["rev-parse", "--verify", &format!("{reference}^")])
        .output()
        .ok()?;
    if !parent.status.success() || String::from_utf8_lossy(&parent.stdout).trim() != base {
        return None;
    }
    let diff = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["diff", "--quiet", base, &branch])
        .status()
        .ok()?;
    if diff.code() != Some(1) {
        return None;
    }
    Some(branch)
}

fn write_stdin(stdin: &Arc<Mutex<Option<ChildStdin>>>, line: &str) -> Result<(), EngineError> {
    let mut guard = stdin.lock().map_err(|_| EngineError::Closed)?;
    let stdin = guard.as_mut().ok_or(EngineError::Closed)?;
    stdin
        .write_all(format!("{line}\n").as_bytes())
        .and_then(|()| stdin.flush())
        .map_err(|error| EngineError::Failed(format!("the engine's stdin is closed: {error}")))
}

impl Drop for Run {
    fn drop(&mut self) {
        if let Ok(mut running) = self.running.lock()
            && let Some(mut gone) = running.take()
        {
            kill_tree(&mut gone.child);
        }
    }
}

/// What the frames have said so far, so a late frame cannot overwrite a result
/// that already arrived.
#[derive(Default)]
struct Told {
    /// The `task` call the harness made.
    call: Option<String>,
    result: Option<DispatchResult>,
    typed_error: Option<String>,
    done: bool,
}

/// The reader: frames in, responses routed, dispatch events out. It reads only
/// the frames the dispatch needs; everything else is another session's business.
struct Reader {
    wire: Arc<Wire>,
    stdin: Arc<Mutex<Option<ChildStdin>>>,
    closed: Arc<AtomicBool>,
    frames: Frames,
}

impl Reader {
    fn run(
        self,
        stdout: impl std::io::Read + Send + 'static,
        ready: mpsc::Sender<Result<(), EngineError>>,
    ) {
        let mut decoder = codec::Decoder::new();
        let mut told = Told::default();
        let mut buffer = Vec::new();
        let mut lines = BufReader::new(stdout);
        let mut said_ready = false;
        loop {
            buffer.clear();
            match lines.read_until(b'\n', &mut buffer) {
                Ok(0) => break,
                Ok(_) => {}
                Err(_) => break,
            }
            let frame = match decoder.frame(&buffer) {
                Ok(Some(frame)) => frame,
                Ok(None) => continue,
                Err(error) => {
                    self.frames.fail(
                        &mut told,
                        format!("the engine sent a frame we cannot read: {error}"),
                        None,
                    );
                    break;
                }
            };
            match frame {
                Frame::Ready { .. } => {
                    said_ready = true;
                    let _ = ready.send(Ok(()));
                }
                Frame::Response {
                    id,
                    command,
                    success,
                    data,
                    error,
                } => {
                    let Some(id) = id else { continue };
                    let sender = self
                        .wire
                        .pending
                        .lock()
                        .expect("pending lock poisoned")
                        .remove(&id);
                    if let Some(sender) = sender {
                        let _ = sender.send(if success {
                            Ok(data.unwrap_or(Value::Null))
                        } else {
                            Err(format!(
                                "{command}: {}",
                                error.unwrap_or_else(|| "no reason given".to_string())
                            ))
                        });
                    }
                }
                // A dispatch can ask no one: permission requests are allowed,
                // and any other dialog is dismissed rather than left blocking.
                Frame::Ui(ui) => {
                    let response = if ui.is_approval() {
                        approval_reply(&ui)
                    } else {
                        codec::ui_response(&ui.id, json!({ "cancelled": true }))
                    };
                    let _ = write_stdin(&self.stdin, &response);
                }
                Frame::Event(value) => self.frames.event(&value, &mut told),
            }
        }
        self.closed.store(true, Ordering::SeqCst);
        self.wire
            .pending
            .lock()
            .expect("pending lock poisoned")
            .clear();
        if !said_ready {
            let _ = ready.send(Err(EngineError::Spawn(
                "the engine exited before saying ready".to_string(),
            )));
        }
    }
}

/// What one dispatch's frames mean, without a process: the reader feeds it, and
/// the tests feed it recorded frames.
struct Frames {
    outbox: mpsc::Sender<DispatchEvent>,
    /// The bot id the task item must name as its agent.
    agent: String,
    /// The subagent id the engine actually used, once it said.
    spawned: Arc<Mutex<Option<String>>>,
    progress: Arc<Mutex<DispatchProgress>>,
}

impl Frames {
    fn event(&self, value: &Value, told: &mut Told) {
        // Past a terminal event the harness is only finishing its own turn:
        // nothing it says may revise what the dispatch already reported.
        if told.done {
            return;
        }
        let kind = value
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        match kind {
            "tool_execution_start" if tool(value) == "task" => {
                let call = value
                    .get("toolCallId")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                told.call = Some(call);
                // The batch must carry our item, for our agent. A harness that
                // spawns something else has not run the assignment.
                let item = value
                    .get("args")
                    .and_then(|args| args.get("tasks"))
                    .and_then(Value::as_array)
                    .and_then(|tasks| tasks.first());
                let spawned = item
                    .and_then(|item| item.get("agent"))
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if !spawned.is_empty() && spawned != self.agent {
                    self.fail(
                        told,
                        format!(
                            "the harness spawned agent {spawned:?} instead of {}",
                            self.agent
                        ),
                        None,
                    );
                }
            }
            "tool_execution_end" if tool(value) == "task" => {
                let call = value
                    .get("toolCallId")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if told.call.as_deref() == Some(call) {
                    self.task_result(value, told);
                }
            }
            "subagent_lifecycle" => {
                let payload = value.get("payload").unwrap_or(&Value::Null);
                let id = payload
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if id.is_empty() {
                    return;
                }
                let session_file = payload
                    .get("sessionFile")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                if let Ok(mut spawned) = self.spawned.lock() {
                    *spawned = Some(id.to_string());
                }
                let _ = self.outbox.send(DispatchEvent::Spawned {
                    agent: id.to_string(),
                    session_file,
                });
            }
            "subagent_event" => {
                let payload = value.get("payload").unwrap_or(&Value::Null);
                let event = payload.get("event").unwrap_or(payload);
                let target = self.spawned.lock().expect("spawned lock poisoned").clone();
                if payload.get("id").and_then(Value::as_str) == target.as_deref()
                    && target.is_some()
                {
                    let mut progress = self.progress.lock().expect("progress lock poisoned");
                    match event.get("type").and_then(Value::as_str) {
                        Some("message_update") => {
                            let update = event.get("assistantMessageEvent").unwrap_or(&Value::Null);
                            if let Some(delta) = update.get("delta").and_then(Value::as_str) {
                                let id = event.get("messageId").and_then(Value::as_str).unwrap_or_default().to_string();
                                let projected = match update.get("type").and_then(Value::as_str) {
                                    Some("text_delta") => Some(monkey_app::EngineEvent::TextDelta { id, text: delta.to_string() }),
                                    Some("thinking_delta") => Some(monkey_app::EngineEvent::ThinkingDelta { id, text: delta.to_string() }),
                                    _ => None,
                                };
                                if let Some(projected) = projected {
                                    let _ = self.outbox.send(DispatchEvent::Progress(projected));
                                }
                                if update.get("type").and_then(Value::as_str) == Some("text_delta") {
                                progress.text.push_str(delta);
                                monkey_app::tail::bound_stream(&mut progress.text);
                                }
                            }
                        }
                        Some("tool_execution_start") if tool(event) != "yield" => {
                            let call = event
                                .get("toolCallId")
                                .and_then(Value::as_str)
                                .unwrap_or_default();
                            let name = tool(event);
                            if progress.tools.len() < 32 && call.len() <= 128 && name.len() <= 128 {
                                progress.tools.push(DispatchTool {
                                    call: call.to_string(),
                                    name: name.to_string(),
                                });
                                let _ = self.outbox.send(DispatchEvent::Progress(monkey_app::EngineEvent::ToolStarted { call: call.to_string(), name: name.to_string(), summary: String::new() }));
                            }
                        }
                        Some("message_end") => {
                            for projected in crate::project::thinking_events(event) {
                                let _ = self.outbox.send(DispatchEvent::Progress(projected));
                            }
                        }
                        Some("tool_execution_end") if tool(event) != "yield" => {
                            let call = event
                                .get("toolCallId")
                                .and_then(Value::as_str)
                                .unwrap_or_default();
                            let result = event.get("result").unwrap_or(&Value::Null);
                            progress.tools.retain(|tool| tool.call != call);
                            let _ = self.outbox.send(DispatchEvent::Progress(monkey_app::EngineEvent::Tool {
                                call: call.to_string(),
                                name: String::new(),
                                command: String::new(),
                                output: String::new(),
                                is_error: event.get("isError").and_then(Value::as_bool).unwrap_or(false),
                                duration_ms: crate::project::tool_duration_ms(result),
                                exit_code: crate::project::tool_exit_code(result),
                            }));
                        }
                        _ => {}
                    }
                }
                if event.get("type").and_then(Value::as_str) == Some("tool_execution_end")
                    && tool(event) == "yield"
                {
                    let data = event
                        .get("result")
                        .and_then(|result| result.get("details"))
                        .and_then(|details| details.get("data"));
                    if let Some(data) = data {
                        match parse_result(data) {
                            Ok(result) => told.result = Some(result),
                            Err(error) => told.typed_error = Some(error),
                        }
                    }
                }
            }
            "prompt_result" => {
                if value.get("status").and_then(Value::as_str) == Some("error") {
                    let message = value
                        .get("error")
                        .and_then(|error| error.get("message"))
                        .and_then(Value::as_str)
                        .unwrap_or("the harness failed without saying why");
                    self.fail(told, message.to_string(), None);
                }
            }
            "session_settled" => {
                if told.done {
                    return;
                }
                // The harness's turn is over. A typed result that arrived as a
                // `yield` frame is still a result; without one, this dispatch
                // never ran its assignment.
                if let Some(result) = told.result.take() {
                    let _ = self.outbox.send(DispatchEvent::Settled {
                        result,
                        branch: None,
                        artifact: None,
                        cost: None,
                    });
                    told.done = true;
                } else {
                    let reason = told.typed_error.take().unwrap_or_else(|| {
                        "the harness finished without the agent yielding a typed result".to_string()
                    });
                    self.fail(told, reason, None);
                }
            }
            "notice" => {
                if value.get("level").and_then(Value::as_str) == Some("error") {
                    let message = value
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("the engine reported an error");
                    self.fail(told, message.to_string(), None);
                }
            }
            "rpc_frame_error" => {
                let message = value
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("a frame was too large to carry");
                self.fail(told, message.to_string(), None);
            }
            _ => {}
        }
    }

    /// The parent's `task` tool result: one inline spawn, because the bot's
    /// definition declares `blocking: true`, so this is the whole run.
    fn task_result(&self, value: &Value, told: &mut Told) {
        let details = value
            .get("result")
            .and_then(|result| result.get("details"))
            .unwrap_or(&Value::Null);
        let result = details
            .get("results")
            .and_then(Value::as_array)
            .and_then(|results| results.first());
        let Some(result) = result else {
            // Background spawns deliver later; nothing to read yet.
            return;
        };
        if let Some(id) = result.get("id").and_then(Value::as_str)
            && let Ok(mut spawned) = self.spawned.lock()
        {
            *spawned = Some(id.to_string());
        }
        let branch = result
            .get("branchName")
            .and_then(Value::as_str)
            .map(str::to_string);
        let artifact = result
            .get("outputPath")
            .and_then(Value::as_str)
            .map(str::to_string);
        let cost = cost_of(result);
        let typed = typed_data(result);
        let typed = match typed {
            Some(data) => match parse_result(data) {
                Ok(result) => Some(result),
                Err(error) => {
                    self.fail(told, format!("the agent's result did not fit: {error}"), None);
                    return;
                }
            },
            None => told.result.take(),
        };
        if let Some(result) = typed {
            let _ = self.outbox.send(DispatchEvent::Settled {
                result,
                branch,
                artifact,
                cost,
            });
            told.done = true;
            return;
        }
        if let Some(error) = result.get("error").and_then(Value::as_str) {
            self.fail(told, error.to_string(), branch);
            return;
        }
        if result.get("aborted").and_then(Value::as_bool) == Some(true) {
            let reason = result
                .get("abortReason")
                .and_then(Value::as_str)
                .unwrap_or("the agent was stopped");
            self.fail(told, reason.to_string(), branch);
            return;
        }
        if let Some(code) = result.get("exitCode").and_then(Value::as_i64)
            && code != 0
        {
            self.fail(told, format!("the agent exited with code {code}"), branch);
            return;
        }
        let reason = told
            .typed_error
            .take()
            .unwrap_or_else(|| "the agent finished without yielding a typed result".to_string());
        self.fail(told, reason, branch);
    }

    fn fail(&self, told: &mut Told, reason: String, branch: Option<String>) {
        if told.done {
            return;
        }
        told.done = true;
        let _ = self.outbox.send(DispatchEvent::Failed { reason, branch });
    }
}

/// The typed object the agent yielded. The session's own delivery carries it
/// under `extractedToolData` with the schema's verdict beside it; a sidecar read
/// carries it under `structuredOutput`. Neither is invented here.
fn typed_data(result: &Value) -> Option<&Value> {
    if let Some(data) = result
        .get("structuredOutput")
        .and_then(|structured| structured.get("data"))
    {
        return Some(data);
    }
    result
        .get("extractedToolData")
        .and_then(|data| data.get("yield"))
        .and_then(Value::as_array)
        .and_then(|yields| yields.first())
        .and_then(|yielded| yielded.get("data"))
}

/// What the engine says one spawned agent's work cost, in dollars. The delivery
/// carries it per spawn: the parent session's total would also charge the
/// harness turn that dispatched it.
fn cost_of(result: &Value) -> Option<f64> {
    let cost = result.get("usage").and_then(|usage| usage.get("cost"));
    cost.and_then(|cost| match cost {
        Value::Number(number) => number.as_f64(),
        _ => cost
            .get("total")
            .or_else(|| cost.get("usd"))
            .and_then(Value::as_f64),
    })
}

fn tool(value: &Value) -> &str {
    value
        .get("toolName")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use monkey_app::BotRules;
    use monkey_domain::{Bot, BotKind, Dispatch, Id, Project, Timestamp};

    fn id(value: &str) -> Id {
        Id::parse(value).unwrap()
    }

    fn filed() -> Dispatch {
        Dispatch::start(
            id("d1"),
            id("bot1"),
            None,
            Some(id("p1")),
            "list the repository's crates and report each one's public modules",
            Timestamp::from_millis(1),
        )
        .unwrap()
    }

    fn request<'a>(
        dispatch: &'a Dispatch,
        bot: &'a Bot,
        project: &'a Project,
        rules: &'a BotRules,
    ) -> DispatchRequest<'a> {
        DispatchRequest {
            dispatch,
            bot,
            project,
            rules,
            evidence_dir: None,
        }
    }

    fn bot() -> Bot {
        Bot::start(
            id("bot1"),
            "monkey",
            BotKind::Project,
            "The monkey project's resident bot. It reports, it does not merge.",
        )
        .unwrap()
    }

    fn project() -> Project {
        Project::start(
            id("p1"),
            "monkey",
            vec!["/tmp/monkey".to_string()],
            Timestamp::from_millis(1),
            vec![id("bot1")],
        )
        .unwrap()
    }

    /// A frames reader with a channel the test can read events from.
    fn feed() -> (Frames, mpsc::Receiver<DispatchEvent>) {
        let (outbox, inbox) = mpsc::channel();
        (
            Frames {
                outbox,
                agent: "bot1".to_string(),
                spawned: Arc::new(Mutex::new(None)),
                progress: Arc::new(Mutex::new(DispatchProgress::default())),
            },
            inbox,
        )
    }

    fn next(inbox: &mpsc::Receiver<DispatchEvent>) -> DispatchEvent {
        inbox
            .recv_timeout(Duration::from_secs(1))
            .expect("an event")
    }

    #[test]
    fn child_progress_carries_only_text_and_running_tool_identity() {
        let (frames, _inbox) = feed();
        let mut told = Told::default();
        *frames.spawned.lock().unwrap() = Some("child".into());
        frames.event(&json!({"type":"subagent_event","payload":{"id":"child","event":{
            "type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":"working"}
        }}}), &mut told);
        frames.event(&json!({"type":"subagent_event","payload":{"id":"child","event":{
            "type":"tool_execution_start","toolCallId":"call1","toolName":"read","args":{"body":"private"}
        }}}), &mut told);
        let progress = frames.progress.lock().unwrap().clone();
        assert_eq!(progress.text, "working");
        assert_eq!(
            progress.tools,
            vec![DispatchTool {
                call: "call1".into(),
                name: "read".into()
            }]
        );
        frames.event(
            &json!({"type":"subagent_event","payload":{"id":"child","event":{
                "type":"tool_execution_end","toolCallId":"call1","toolName":"read"
            }}}),
            &mut told,
        );
        assert!(frames.progress.lock().unwrap().tools.is_empty());
    }

    #[test]
    fn the_schema_asks_for_exactly_what_the_record_stores() {
        let schema = output_schema();
        let properties = schema["properties"].as_object().unwrap();
        let mut names: Vec<&str> = properties.keys().map(String::as_str).collect();
        names.sort_unstable();
        let mut expected = ["summary", "changed", "findings", "questions", "report", "evidence"];
        expected.sort_unstable();
        assert_eq!(names, expected);
        assert_eq!(schema["required"], json!(["summary"]));
        assert_eq!(schema["additionalProperties"], json!(false));
        assert_eq!(
            schema["properties"]["evidence"]["items"]["properties"]["kind"]["enum"],
            json!(["image_before", "image_after", "diagram_before", "diagram_after", "proof_before", "proof_after"])
        );

        // The schema's own example fits the record: that is the test of both.
        let result = parse_result(&json!({
            "summary": "Five crates; two publish modules.",
            "changed": [],
            "findings": ["monkey-domain exports fourteen types"],
            "questions": ["Should monkey-omp keep the engine key in the state root?"],
            "report": "reports/crates.md"
        }))
        .unwrap();
        assert_eq!(
            result.questions(),
            ["Should monkey-omp keep the engine key in the state root?"]
        );
        assert_eq!(result.report(), Some("reports/crates.md"));

        assert!(parse_result(&json!({ "changed": [] })).is_err());
    }

    #[test]
    fn the_schema_and_assignment_ask_for_parent_answerable_questions_without_waiting() {
        let schema = output_schema();
        assert_eq!(schema["required"], json!(["summary"]));
        let description = schema["properties"]["questions"]["description"]
            .as_str()
            .unwrap();
        for expected in [
            "Any genuinely unresolved decision or question",
            "parent bot or the person",
            "continue independent work",
            "normal typed result without waiting",
        ] {
            assert!(description.contains(expected), "schema missing {expected}: {description}");
        }

        let (dispatch, bot, project) = (filed(), bot(), project());
        let rules = BotRules::default();
        let item = task_item(&request(&dispatch, &bot, &project, &rules), None);
        let task = item["tasks"][0]["task"].as_str().unwrap();
        let context = item["context"].as_str().unwrap();
        for expected in [
            "No one is present to answer mid-work",
            "never ask a question mid-work and never wait for a reply",
            "any genuinely unresolved decision or question — for your parent bot or the person",
            "continue independent work",
            "record it in the result's `questions`",
            "yield the normal structured result without waiting",
        ] {
            assert!(context.contains(expected), "context missing {expected}: {context}");
        }
        let expected_yield = "\n\n# What you must yield\n\
            Call the `yield` tool once when the work is done, with an object that matches the \
            output schema: `summary` (what you did and found), `changed` (files you changed), \
            `findings` (what the person needs to know), `questions` (any genuinely unresolved \
            decision or question for your parent bot or the person; empty when there is none — \
            continue independent work and yield the normal structured result without waiting), \
            `report` (the path of a report you wrote, if any), and optional `evidence` (see \
            below).";
        assert!(
            task.starts_with(&format!("{}{expected_yield}", dispatch.assignment())),
            "the exact assignment and yield contract reach the task: {task}"
        );
        assert!(task.contains("`summary` (what you did and found)"));
        assert_eq!(schema["required"], json!(["summary"]));
    }

    #[test]
    fn evidence_is_parsed_and_traversal_is_refused() {
        let result = parse_result(&json!({
            "summary": "changed the flow",
            "evidence": [
                { "kind": "image_before", "label": "Before", "path": "monkey-evidence/before.png" },
                { "kind": "diagram_after", "label": "After", "content": "flowchart LR\n  a --> b" },
                { "kind": "proof_before", "label": "Failing input", "content": "input x -> error" }
            ]
        }))
        .unwrap();
        let evidence = result.evidence();
        assert_eq!(evidence.len(), 3);
        assert_eq!(evidence[0].kind(), EvidenceKind::ImageBefore);
        assert_eq!(evidence[0].label(), "Before");
        assert_eq!(
            evidence[0].content(),
            &monkey_domain::EvidenceContent::File("monkey-evidence/before.png".into())
        );
        assert_eq!(evidence[1].kind(), EvidenceKind::DiagramAfter);
        assert_eq!(evidence[2].kind(), EvidenceKind::ProofBefore);

        // No evidence is not an error.
        assert!(
            parse_result(&json!({ "summary": "plain" }))
                .unwrap()
                .evidence()
                .is_empty()
        );

        // A traversal path, an unknown kind and a wrong content shape are refused.
        for bad in [
            json!({ "summary": "x", "evidence": [ { "kind": "image_before", "label": "x", "path": "../secret.png" } ] }),
            json!({ "summary": "x", "evidence": [ { "kind": "selfie", "label": "x", "path": "a.png" } ] }),
            json!({ "summary": "x", "evidence": [ { "kind": "image_after", "label": "x", "content": "not a path" } ] }),
            json!({ "summary": "x", "evidence": [ { "kind": "diagram_before", "label": "x", "path": "a.png" } ] }),
            json!({ "summary": "x", "evidence": "not a list" }),
        ] {
            assert!(parse_result(&bad).is_err(), "refused {bad}");
        }
    }

    #[test]
    fn the_batch_names_the_bot_the_dispatch_and_the_worktree() {
        let (dispatch, bot, project) = (filed(), bot(), project());
        let rules = BotRules {
            name: "monkey".to_string(),
            charter: "reports".to_string(),
            rules: "Never merge.".to_string(),
            ..BotRules::default()
        };
        let scoped = DispatchRequest {
            evidence_dir: Some("/tmp/private-evidence"),
            ..request(&dispatch, &bot, &project, &rules)
        };
        let item = task_item(&scoped, None);
        let task = &item["tasks"][0];
        assert_eq!(task["agent"], json!("bot1"));
        assert_eq!(task["name"], json!("d1"));
        assert_eq!(task["isolated"], json!(true));
        assert_eq!(task["schemaMode"], json!("strict"));
        assert_eq!(task["outputSchema"], output_schema());
        let assignment = task["task"].as_str().unwrap();
        assert!(
            assignment.starts_with(dispatch.assignment()),
            "the person's words reach the agent first: {assignment}"
        );
        assert!(assignment.contains("`yield`"));
        assert!(assignment.contains("monkey-evidence/"), "{assignment}");
        assert!(assignment.contains("/tmp/private-evidence"), "{assignment}");
        assert!(assignment.contains("diagram_before"), "{assignment}");
        assert!(assignment.contains("proof_after"), "{assignment}");
        let context = item["context"].as_str().unwrap();
        assert!(context.contains("No one is present"));
        assert!(context.contains("Never merge."), "the rules ride along");

        let prompt = harness_prompt(&request(&dispatch, &bot, &project, &rules), None);
        assert!(prompt.contains("\"agent\": \"bot1\""));
        assert!(prompt.contains("reply with only: done"));
    }

    #[test]
    fn linked_goal_is_context_and_unlinked_work_has_no_goal() {
        let (dispatch, bot, project, rules) = (filed(), bot(), project(), BotRules::default());
        let issue = monkey_domain::Issue::new(id("i1"), id("bot1"), "Persisted title", "Persisted description").unwrap();
        let linked = request(&dispatch, &bot, &project, &rules);
        let item = task_item(&linked, Some(&issue));
        let context = item["context"].as_str().unwrap();
        for expected in ["Project ID: p1", "Issue ID: i1", "Persisted title", "Persisted description", "context, not permission"] {
            assert!(context.contains(expected), "{context}");
        }
        assert!(item["tasks"][0]["task"].as_str().unwrap().starts_with(dispatch.assignment()));
        let unlinked = task_item(&request(&dispatch, &bot, &project, &rules), None);
        assert!(!unlinked["context"].as_str().unwrap().contains("Persisted title"));
    }

    #[test]
    fn a_blocking_task_result_is_the_whole_settled_dispatch() {
        let (frames, inbox) = feed();
        let mut told = Told::default();
        frames.event(
            &json!({
                "type": "tool_execution_start",
                "toolCallId": "call_1",
                "toolName": "task",
                "args": { "tasks": [ { "agent": "bot1", "name": "d1" } ] }
            }),
            &mut told,
        );
        frames.event(
            &json!({
                "type": "subagent_lifecycle",
                "payload": { "id": "d1", "agent": "bot1", "status": "started",
                             "sessionFile": "/tmp/agents/d1.jsonl" }
            }),
            &mut told,
        );
        match next(&inbox) {
            DispatchEvent::Spawned {
                agent,
                session_file,
            } => {
                assert_eq!(agent, "d1");
                assert_eq!(session_file.as_deref(), Some("/tmp/agents/d1.jsonl"));
            }
            other => panic!("expected a spawn, got {other:?}"),
        }
        assert_eq!(
            frames.spawned.lock().unwrap().as_deref(),
            Some("d1"),
            "the run steers and cancels by the id the engine reported"
        );

        frames.event(
            &json!({
                "type": "tool_execution_end",
                "toolCallId": "call_1",
                "toolName": "task",
                "isError": false,
                "result": {
                    "content": [ { "type": "text", "text": "Five crates." } ],
                    "details": {
                        "results": [ {
                            "id": "d1",
                            "agent": "bot1",
                            "status": "completed",
                            "exitCode": 0,
                            "branchName": "omp/task/d1",
                            "branchBaseSha": "64949bc",
                            "outputPath": "/tmp/agents/d1.md",
                            "extractedToolData": {
                                "yield": [ { "status": "success", "data": {
                                    "summary": "Five crates, nine public modules.",
                                    "changed": [],
                                    "findings": ["monkey-domain has no serde"],
                                    "questions": [],
                                    "report": "reports/crates.md"
                                } } ]
                            },
                            "usage": { "cost": { "total": 0.0006 } }
                        } ]
                    }
                }
            }),
            &mut told,
        );
        match next(&inbox) {
            DispatchEvent::Settled {
                result,
                branch,
                artifact,
                cost,
            } => {
                assert_eq!(cost, Some(0.0006));
                assert_eq!(result.summary(), "Five crates, nine public modules.");
                assert_eq!(result.findings(), ["monkey-domain has no serde"]);
                assert_eq!(result.report(), Some("reports/crates.md"));
                assert_eq!(branch.as_deref(), Some("omp/task/d1"));
                assert_eq!(artifact.as_deref(), Some("/tmp/agents/d1.md"));
            }
            other => panic!("expected a settle, got {other:?}"),
        }
        assert!(told.done);
    }

    #[test]
    fn a_yield_frame_is_a_result_even_without_the_task_delivery() {
        let (frames, inbox) = feed();
        let mut told = Told::default();
        frames.event(
            &json!({
                "type": "subagent_event",
                "payload": {
                    "id": "d1",
                    "event": {
                        "type": "tool_execution_end",
                        "toolName": "yield",
                        "result": { "details": {
                            "data": { "summary": "listed the crates", "changed": ["README.md"] },
                            "status": "success"
                        } }
                    }
                }
            }),
            &mut told,
        );
        frames.event(&json!({ "type": "session_settled" }), &mut told);
        match next(&inbox) {
            DispatchEvent::Settled { result, branch, .. } => {
                assert_eq!(result.summary(), "listed the crates");
                assert_eq!(result.changed(), ["README.md"]);
                assert_eq!(branch, None, "no delivery named a branch");
            }
            other => panic!("expected a settle, got {other:?}"),
        }
    }

    #[test]
    fn a_yield_frame_carries_evidence_through_the_reader() {
        let (frames, inbox) = feed();
        let mut told = Told::default();
        frames.event(
            &json!({
                "type": "subagent_event",
                "payload": {
                    "id": "d1",
                    "event": {
                        "type": "tool_execution_end",
                        "toolName": "yield",
                        "result": { "details": {
                            "data": {
                                "summary": "changed the flow",
                                "evidence": [
                                    {"kind": "diagram_before", "label": "Before", "content": "flowchart LR\n  a --> b"},
                                    {"kind": "proof_after", "label": "After", "content": "input -> ok"}
                                ]
                            },
                            "status": "success"
                        } }
                    }
                }
            }),
            &mut told,
        );
        frames.event(&json!({ "type": "session_settled" }), &mut told);
        match next(&inbox) {
            DispatchEvent::Settled { result, .. } => {
                let evidence = result.evidence();
                assert_eq!(evidence.len(), 2);
                assert_eq!(evidence[0].kind(), EvidenceKind::DiagramBefore);
                assert_eq!(evidence[1].kind(), EvidenceKind::ProofAfter);
            }
            other => panic!("expected a settle, got {other:?}"),
        }
    }

    #[test]
    fn a_harness_that_spawned_the_wrong_agent_fails_the_dispatch() {
        let (frames, inbox) = feed();
        let mut told = Told::default();
        frames.event(
            &json!({
                "type": "tool_execution_start",
                "toolCallId": "call_1",
                "toolName": "task",
                "args": { "tasks": [ { "agent": "scout", "name": "d1" } ] }
            }),
            &mut told,
        );
        match next(&inbox) {
            DispatchEvent::Failed { reason, .. } => {
                assert!(reason.contains("scout"), "{reason}");
                assert!(reason.contains("bot1"), "{reason}");
            }
            other => panic!("expected a failure, got {other:?}"),
        }
    }

    #[test]
    fn a_harness_that_settles_without_a_result_fails_with_that_reason() {
        let (frames, inbox) = feed();
        let mut told = Told::default();
        frames.event(&json!({ "type": "session_settled" }), &mut told);
        match next(&inbox) {
            DispatchEvent::Failed { reason, .. } => {
                assert!(reason.contains("without the agent yielding"), "{reason}")
            }
            other => panic!("expected a failure, got {other:?}"),
        }

        // A typed result that does not fit the record is a failure, not a settle.
        let (frames, inbox) = feed();
        let mut told = Told::default();
        frames.event(
            &json!({
                "type": "tool_execution_start",
                "toolCallId": "call_1",
                "toolName": "task",
                "args": { "tasks": [ { "agent": "bot1" } ] }
            }),
            &mut told,
        );
        frames.event(
            &json!({
                "type": "tool_execution_end",
                "toolCallId": "call_1",
                "toolName": "task",
                "result": { "details": { "results": [ {
                    "id": "d1", "exitCode": 0,
                    "structuredOutput": { "data": { "changed": ["src/lib.rs"] } }
                } ] } }
            }),
            &mut told,
        );
        match next(&inbox) {
            DispatchEvent::Failed { reason, .. } => {
                assert!(reason.contains("did not fit"), "{reason}")
            }
            other => panic!("expected a failure, got {other:?}"),
        }
    }

    #[test]
    fn a_failed_prompt_is_the_dispatch_failing() {
        let (frames, inbox) = feed();
        let mut told = Told::default();
        frames.event(
            &json!({
                "type": "prompt_result",
                "status": "error",
                "error": { "message": "401 invalid x-api-key", "retryable": false }
            }),
            &mut told,
        );
        match next(&inbox) {
            DispatchEvent::Failed { reason, .. } => assert_eq!(reason, "401 invalid x-api-key"),
            other => panic!("expected a failure, got {other:?}"),
        }
    }
    #[test]
    fn a_routed_model_replaces_or_adds_the_harness_model_argument() {
        let mut args = vec!["--model".to_string(), "configured/model".to_string()];
        apply_model_override(&mut args, Some("routed/model"));
        assert_eq!(args, vec!["--model", "routed/model"]);

        let mut args = vec!["--mode".to_string(), "rpc".to_string()];
        apply_model_override(&mut args, Some(" routed/model "));
        assert_eq!(args, vec!["--mode", "rpc", "--model", "routed/model"]);

        apply_model_override(&mut args, None);
        assert_eq!(args.len(), 4, "no override keeps the prepared args");
        apply_model_override(&mut args, Some("  "));
        assert_eq!(args.len(), 4, "a blank override is no override");
    }

    #[cfg(unix)]
    #[test]
    #[ignore = "requires omp 19.6.1, python3, git, and a loopback listener"]
    fn real_omp_timeout_exposes_only_verified_partial_work() {
        use std::os::unix::fs::PermissionsExt;

        for mode in ["partial", "empty"] {
            let scratch = tempfile::tempdir().unwrap();
            let root = scratch.path();
            let repo = root.join("repo");
            let agent = root.join("agent");
            let home = root.join("home");
            fs::create_dir_all(&repo).unwrap();
            fs::create_dir_all(&agent).unwrap();
            fs::create_dir_all(&home).unwrap();
            let git = |args: &[&str]| {
                let output = Command::new("git").arg("-C").arg(&repo).args(args).output().unwrap();
                assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
                String::from_utf8_lossy(&output.stdout).trim().to_string()
            };
            git(&["init", "-q"]);
            for key in ["user.name", "user.email"] {
                let value = git(&["config", "--get", key]);
                git(&["config", "--local", key, &value]);
            }
            fs::write(repo.join("base.txt"), "base\n").unwrap();
            git(&["add", "base.txt"]);
            git(&["commit", "-qm", "Fixture base"]);

            let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/timeout-provider.py");
            let mut provider = Command::new("python3")
                .arg(fixture)
                .arg(mode)
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let mut port = String::new();
            BufReader::new(provider.stdout.take().unwrap()).read_line(&mut port).unwrap();
            let port: u16 = port.trim().parse().unwrap();
            fs::write(
                agent.join("models.yml"),
                format!("providers:\n  local:\n    baseUrl: http://127.0.0.1:{port}/v1\n    apiKey: TEST_KEY\n    models:\n      - id: test\n        name: test\n        api: openai-completions\n        reasoning: false\n        input: [text]\n        contextWindow: 32768\n        maxTokens: 4096\n        cost: {{input: 0, output: 0, cacheRead: 0, cacheWrite: 0}}\n"),
            ).unwrap();
            let key = root.join("key");
            fs::write(&key, "fixture\n").unwrap();
            fs::set_permissions(&key, fs::Permissions::from_mode(0o600)).unwrap();
            let bin = std::env::var_os("MONKEY_OMP").map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap()).join(".bun/bin/omp"));
            let mut engine = OmpEngine::start(crate::EngineConfig {
                bin,
                model: "local/test".into(),
                agent_dir: agent,
                key_file: key,
                work_dir: repo.clone(),
                dispatch_budget: Duration::from_secs(3),
                ..Default::default()
            }).unwrap();
            engine.prepared.env.retain(|(name, _)| name != "HOME");
            engine.prepared.env.push(("HOME".into(), home.to_string_lossy().into_owned()));
            engine.project_agent(&crate::AgentDefinition {
                name: "bot1".into(),
                description: "fixture worker".into(),
                model: None,
                tools: vec![],
                mcp: None,
                blocking: true,
                body: "Write a file and finish.".into(),
            }).unwrap();
            let dispatcher = OmpDispatcher::new(&engine).unwrap();
            let project = Project::start(
                id("p1"), "fixture", vec![repo.to_string_lossy().into_owned()],
                Timestamp::from_millis(1), vec![id("bot1")],
            ).unwrap();
            let dispatch = filed();
            let bot = bot();
            let rules = BotRules { rules: String::new(), ..Default::default() };
            let run = dispatcher.start(&request(&dispatch, &bot, &project, &rules)).unwrap();
            let deadline = Instant::now() + Duration::from_secs(25);
            let (reason, branch) = loop {
                assert!(Instant::now() < deadline, "fixture never produced a terminal event");
                match run.next(Duration::from_millis(500)).unwrap() {
                    Some(DispatchEvent::Failed { reason, branch }) => break (reason, branch),
                    Some(DispatchEvent::Settled { .. } | DispatchEvent::Cancelled) => panic!("unexpected terminal event"),
                    _ => {}
                }
            };
            run.park();
            let _ = provider.kill();
            let _ = provider.wait();
            assert!(reason.starts_with("dispatch timed out"), "{reason}");
            if mode == "partial" {
                let branch = branch.expect("omp retained a changed branch");
                assert_eq!(git(&["show", &format!("{branch}:partial.txt")]), "partial-work");
                assert!(!repo.join("partial.txt").exists(), "work was not applied");
                fs::write(repo.join("unrelated.txt"), "unrelated\n").unwrap();
                git(&["add", "unrelated.txt"]);
                git(&["commit", "-qm", "Unrelated base change"]);
                let newer_base = git(&["rev-parse", "HEAD"]);
                let task = branch.strip_prefix("omp/task/").unwrap();
                assert_eq!(verify_retained_branch(&repo, Some(&newer_base), task), None);
            } else {
                assert_eq!(branch, None, "no work means no recoverable branch");
            }
        }
    }
}
