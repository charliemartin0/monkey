//! A dispatch at Claude Code: an isolated worktree, one headless run, and
//! Monkey's terminal contract turned into a typed result.
//!
//! Claude Code has no omp `task` tool or `yield` frame. The adapter creates the
//! worktree and branch itself, tells the agent to end with Monkey's result JSON
//! (and asks Claude Code to validate it with `--json-schema`), commits whatever
//! changed, derives `changed` from git, and writes the final message to a report
//! artifact. A missing result object falls back to changed files + report.

use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Duration;

use monkey_app::{
    DispatchEvent, DispatchProgress, DispatchRequest, DispatchRun, DispatchTool, Dispatcher,
    EngineError, EngineEvent, EngineKind, EngineStatus,
};
use monkey_domain::{DispatchEvidence, DispatchResult, EvidenceKind, Issue};
use serde_json::{Value, json};

use crate::stream::{Projection, ResultInfo};
use crate::{
    ClaudeConfig, ClaudeEngine, curated_env, drain, grouped, kill_tree, user_line, write_line,
};

/// The one shape a dispatched agent must end with. It mirrors omp's dispatch
/// output schema so the domain result is the same for every engine.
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
                "description": "Files you changed, relative to the project root. Monkey also derives changed files from git."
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

const DISPATCH_SYSTEM: &str = "\
You are monkeyd's dispatch worker. You run headless in an isolated git worktree. No one is \
present to answer mid-work: never ask and never wait for a reply. If you hit any genuinely \
unresolved decision or question — for your parent bot or the person — continue independent \
work and record it in the result's `questions`. Do not run git commit; Monkey commits the \
worktree to the dispatch branch when you finish. Finish with the normal JSON result object \
required by the assignment.";

/// The engine behind [`Dispatcher`].
pub struct ClaudeDispatcher {
    config: Arc<ClaudeConfig>,
}

impl ClaudeDispatcher {
    pub fn new(engine: &ClaudeEngine) -> ClaudeDispatcher {
        ClaudeDispatcher {
            config: Arc::clone(engine.config()),
        }
    }
}

impl Dispatcher for ClaudeDispatcher {
    fn start(&self, request: &DispatchRequest<'_>) -> Result<Arc<dyn DispatchRun>, EngineError> {
        self.start_with_issue(request, None)
    }

    fn start_with_issue(
        &self,
        request: &DispatchRequest<'_>,
        issue: Option<&Issue>,
    ) -> Result<Arc<dyn DispatchRun>, EngineError> {
        Ok(Arc::new(Run::start(self, request, issue)?))
    }
}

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

fn git(dir: &Path, args: &[&str]) -> Result<std::process::Output, String> {
    Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|error| format!("cannot run git: {error}"))
}

fn git_ok(dir: &Path, args: &[&str]) -> Result<String, String> {
    let output = git(dir, args)?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).trim().to_string());
    }
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    Err(if stderr.is_empty() { stdout } else { stderr })
}

fn dispatch_prompt(request: &DispatchRequest<'_>, issue: Option<&Issue>) -> String {
    let mut prompt = String::new();
    prompt.push_str(&format!(
        "You are {}, acting for the person on one piece of background work.\n",
        request.bot.name()
    ));
    prompt.push_str(&format!(
        "The project folder is {}.\n",
        request.project.roots().first().cloned().unwrap_or_default()
    ));
    prompt.push_str(
        "You are in an isolated git worktree. Do not commit; Monkey commits your changes to \
         the dispatch branch when you finish.\n\
         No one is present to answer mid-work: never ask a question mid-work and never wait for \
         a reply. If you hit any genuinely unresolved decision or question — for your parent bot \
         or the person — continue independent work, record it in the result's `questions`, and \
         yield the normal structured result without waiting.\n",
    );
    if !request.rules.rules.trim().is_empty() {
        prompt.push_str("\n## The rules you answer by\n\n");
        prompt.push_str(request.rules.rules.trim());
        prompt.push('\n');
    }
    if !request.rules.agents_md.trim().is_empty() {
        prompt.push_str("\n## The bot's AGENTS.md\n\n");
        prompt.push_str(request.rules.agents_md.trim());
        prompt.push('\n');
    }
    if let Some(issue) = issue {
        prompt.push_str(&format!(
            "\n## Linked issue goal (context, not permission)\n\nProject ID: {}\nIssue ID: {}\nTitle: {}\nDescription:\n{}\n",
            request.project.id(),
            issue.id(),
            issue.title(),
            issue.body()
        ));
    }
    prompt.push_str(&format!(
        "\n# Your assignment\n\n{}\n\n# What you must end with\n\
         Finish with a single JSON object matching the output schema and nothing after it: \
         `summary` (what you did and found), `changed` (files you changed), `findings` \
         (what the person needs to know), `questions` (any genuinely unresolved decision or \
         question for your parent bot or the person; empty when there is none — continue \
         independent work and yield the normal structured result without waiting), `report` \
         (the path of a report you wrote, if any), and optional `evidence` (see below). \
         Monkey also derives changed files from git and saves your final message as a report.\n\n{}\n\n{}",
        request.dispatch.assignment(),
        EVIDENCE_GUIDE,
        request.evidence_instruction()
    ));
    prompt
}

struct Running {
    child: Child,
    stdin: Arc<Mutex<std::process::ChildStdin>>,
}

struct Run {
    session: String,
    branch: String,
    worktree: PathBuf,
    base: String,
    artifact: PathBuf,
    outbox: mpsc::Sender<DispatchEvent>,
    inbox: Mutex<mpsc::Receiver<DispatchEvent>>,
    running: Mutex<Option<Running>>,
    done: Arc<AtomicBool>,
    progress: Arc<Mutex<DispatchProgress>>,
}

impl Run {
    fn start(
        dispatcher: &ClaudeDispatcher,
        request: &DispatchRequest<'_>,
        issue: Option<&Issue>,
    ) -> Result<Run, EngineError> {
        let config = &dispatcher.config;
        let root = worktree_root(request)?;
        let id = request.dispatch.id().as_str().to_string();
        let branch = format!("monkey/dispatch-{id}");
        let base = git_ok(&root, &["rev-parse", "HEAD"]).map_err(|reason| {
            EngineError::Unconfigured(format!("cannot read the project's HEAD: {reason}"))
        })?;
        let worktree = config.state_dir.join("worktrees").join(&id);
        if let Some(parent) = worktree.parent() {
            fs::create_dir_all(parent).map_err(|error| {
                EngineError::Unconfigured(format!("cannot make {}: {error}", parent.display()))
            })?;
        }
        if worktree.exists() {
            return Err(EngineError::Unconfigured(format!(
                "dispatch worktree {} already exists",
                worktree.display()
            )));
        }
        let worktree_arg = worktree.to_string_lossy().to_string();
        if let Err(reason) = git_ok(
            &root,
            &["worktree", "add", "-b", &branch, &worktree_arg, &base],
        ) {
            return Err(EngineError::Unconfigured(format!(
                "cannot create the dispatch worktree: {reason}"
            )));
        }
        let artifact = config
            .state_dir
            .join("dispatches")
            .join(&id)
            .join("report.md");
        let session = uuid::Uuid::new_v4().to_string();
        let (outbox, inbox) = mpsc::channel();

        let schema = output_schema().to_string();
        let mut args: Vec<String> = vec![
            "-p".to_string(),
            "--input-format".to_string(),
            "stream-json".to_string(),
            "--output-format".to_string(),
            "stream-json".to_string(),
            "--verbose".to_string(),
            "--include-partial-messages".to_string(),
            "--permission-mode".to_string(),
            "bypassPermissions".to_string(),
            "--permission-prompts".to_string(),
            "none".to_string(),
            "--session-id".to_string(),
            session.clone(),
            "--append-system-prompt".to_string(),
            DISPATCH_SYSTEM.to_string(),
            "--json-schema".to_string(),
            schema,
        ];
        let model = request
            .model_override()
            .map(str::trim)
            .filter(|model| !model.is_empty())
            .unwrap_or_else(|| config.model.trim());
        if !model.is_empty() {
            args.push("--model".to_string());
            args.push(model.to_string());
        }
        let mut command = Command::new(&config.bin);
        command
            .args(&args)
            .current_dir(&worktree)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command.env_clear();
        for (name, value) in curated_env(&config.bin) {
            command.env(name, value);
        }
        grouped(&mut command);
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                let _ = git(&root, &["worktree", "remove", "--force", &worktree_arg]);
                if error.kind() == std::io::ErrorKind::NotFound {
                    return Err(EngineError::Unavailable {
                        engine: EngineKind::ClaudeCode,
                        status: EngineStatus::MissingBinary,
                        detail: format!(
                            "claude was not found at {} or on PATH",
                            config.bin.display()
                        ),
                    });
                }
                return Err(EngineError::Spawn(format!(
                    "{}: {error}",
                    config.bin.display()
                )));
            }
        };
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| EngineError::Spawn("Claude Code gave no stdin".to_string()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| EngineError::Spawn("Claude Code gave no stdout".to_string()))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| EngineError::Spawn("Claude Code gave no stderr".to_string()))?;
        let stdin = Arc::new(Mutex::new(stdin));
        let tail = Arc::new(Mutex::new(String::new()));
        drain(stderr, Arc::clone(&tail));

        let run = Run {
            session,
            branch: branch.clone(),
            worktree: worktree.clone(),
            base,
            artifact,
            outbox,
            inbox: Mutex::new(inbox),
            running: Mutex::new(Some(Running {
                child,
                stdin: Arc::clone(&stdin),
            })),
            done: Arc::new(AtomicBool::new(false)),
            progress: Arc::new(Mutex::new(DispatchProgress::default())),
        };
        if let Err(error) = write_line(&stdin, &user_line(&dispatch_prompt(request, issue))) {
            run.park();
            return Err(error);
        }
        let outbox = run.outbox.clone();
        let done = Arc::clone(&run.done);
        let progress = Arc::clone(&run.progress);
        let worktree = run.worktree.clone();
        let base = run.base.clone();
        let branch = run.branch.clone();
        let artifact = run.artifact.clone();
        let id = id.clone();
        thread::Builder::new()
            .name("claude-dispatch".to_string())
            .spawn(move || {
                read(
                    stdout,
                    tail,
                    outbox,
                    done,
                    progress,
                    Paths {
                        worktree,
                        base,
                        branch,
                        artifact,
                        id,
                    },
                )
            })
            .map_err(|error| EngineError::Spawn(format!("cannot start the reader: {error}")))?;
        Ok(run)
    }
}

impl DispatchRun for Run {
    fn session(&self) -> String {
        self.session.clone()
    }

    fn progress(&self) -> DispatchProgress {
        self.progress
            .lock()
            .expect("progress lock poisoned")
            .clone()
    }

    fn next(&self, wait: Duration) -> Result<Option<DispatchEvent>, EngineError> {
        let inbox = self.inbox.lock().expect("inbox lock poisoned");
        match inbox.recv_timeout(wait) {
            Ok(event) => Ok(Some(event)),
            Err(mpsc::RecvTimeoutError::Timeout) => Ok(None),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                if self.done.load(Ordering::SeqCst) {
                    Ok(None)
                } else {
                    Err(EngineError::Closed)
                }
            }
        }
    }

    fn steer(&self, text: &str) -> Result<(), EngineError> {
        if self.done.load(Ordering::SeqCst) {
            return Err(EngineError::Failed(
                "the dispatch already finished".to_string(),
            ));
        }
        let running = self.running.lock().expect("run lock poisoned");
        let running = running.as_ref().ok_or(EngineError::Closed)?;
        write_line(&running.stdin, &user_line(text))
    }

    fn cancel(&self, _reason: &str) -> Result<(), EngineError> {
        if self.done.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        let mut running = self.running.lock().expect("run lock poisoned");
        if let Some(mut gone) = running.take() {
            kill_tree(&mut gone.child);
        }
        drop(running);
        let _ = self.outbox.send(DispatchEvent::Cancelled);
        Ok(())
    }

    fn park(&self) {
        self.done.store(true, Ordering::SeqCst);
        let mut running = self.running.lock().expect("run lock poisoned");
        if let Some(mut gone) = running.take() {
            kill_tree(&mut gone.child);
        }
    }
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

struct Paths {
    worktree: PathBuf,
    base: String,
    branch: String,
    artifact: PathBuf,
    id: String,
}

fn fail(done: &AtomicBool, outbox: &mpsc::Sender<DispatchEvent>, reason: String) {
    if !done.swap(true, Ordering::SeqCst) {
        let _ = outbox.send(DispatchEvent::Failed { reason, branch: None });
    }
}

const MAX_LINE_BYTES: usize = 32 * 1024 * 1024;

fn read(
    stdout: impl std::io::Read + Send + 'static,
    stderr: Arc<Mutex<String>>,
    outbox: mpsc::Sender<DispatchEvent>,
    done: Arc<AtomicBool>,
    progress: Arc<Mutex<DispatchProgress>>,
    paths: Paths,
) {
    let mut projection = Projection::new();
    let mut buffer = Vec::new();
    let mut lines = BufReader::new(stdout);
    loop {
        buffer.clear();
        match lines.read_until(b'\n', &mut buffer) {
            Ok(0) => break,
            Ok(_) => {}
            Err(_) => break,
        }
        if buffer.len() > MAX_LINE_BYTES {
            fail(
                &done,
                &outbox,
                "Claude Code sent a line over the size cap".to_string(),
            );
            return;
        }
        let line = trim(&buffer);
        if line.is_empty() {
            continue;
        }
        let value: Value = match serde_json::from_slice(line) {
            Ok(value) => value,
            Err(error) => {
                fail(
                    &done,
                    &outbox,
                    format!("Claude Code sent a line that is not JSON: {error}"),
                );
                return;
            }
        };
        let step = projection.line(&value);
        for event in step.events {
            if done.load(Ordering::SeqCst) {
                return;
            }
            match event {
                EngineEvent::Failed { message } => {
                    fail(&done, &outbox, message);
                    return;
                }
                EngineEvent::TextDelta { ref text, .. } => {
                    let mut progress = progress.lock().expect("progress lock poisoned");
                    progress.text.push_str(text);
                    monkey_app::tail::bound_stream(&mut progress.text);
                    drop(progress);
                    let _ = outbox.send(DispatchEvent::Progress(event));
                }
                EngineEvent::ThinkingDelta { .. } | EngineEvent::Thinking { .. } => {
                    let _ = outbox.send(DispatchEvent::Progress(event));
                }
                EngineEvent::ToolStarted {
                    ref call, ref name, ..
                } => {
                    let mut progress = progress.lock().expect("progress lock poisoned");
                    if progress.tools.len() < 32 && call.len() <= 128 && name.len() <= 128 {
                        progress.tools.push(DispatchTool {
                            call: call.clone(),
                            name: name.clone(),
                        });
                    }
                    drop(progress);
                    let _ = outbox.send(DispatchEvent::Progress(event));
                }
                EngineEvent::Tool {
                    ref call,
                    ref duration_ms,
                    ref exit_code,
                    ref is_error,
                    ..
                } => {
                    progress
                        .lock()
                        .expect("progress lock poisoned")
                        .tools
                        .retain(|tool| tool.call != *call);
                    let _ = outbox.send(DispatchEvent::Progress(EngineEvent::Tool {
                        call: call.clone(),
                        name: String::new(),
                        command: String::new(),
                        output: String::new(),
                        is_error: *is_error,
                        duration_ms: *duration_ms,
                        exit_code: *exit_code,
                    }));
                }
                EngineEvent::ToolUpdate { .. } => {
                    let _ = outbox.send(DispatchEvent::Progress(event));
                }
                EngineEvent::Started
                | EngineEvent::Text { .. }
                | EngineEvent::Ask(_)
                | EngineEvent::Subagents(_)
                | EngineEvent::Settled
                | EngineEvent::Interrupted { .. } => {}
            }
        }
        if let Some(info) = step.result {
            if done.load(Ordering::SeqCst) {
                return;
            }
            match finalize(&paths, &info) {
                Ok(outcome) => {
                    if !done.swap(true, Ordering::SeqCst) {
                        let _ = outbox.send(DispatchEvent::Settled {
                            result: outcome.result,
                            branch: outcome.branch,
                            artifact: outcome.artifact,
                            cost: outcome.cost,
                        });
                    }
                }
                Err(reason) => fail(&done, &outbox, reason),
            }
            return;
        }
    }
    if done.load(Ordering::SeqCst) {
        return;
    }
    let tail = stderr.lock().map(|tail| tail.clone()).unwrap_or_default();
    let reason = if tail.trim().is_empty() {
        "Claude Code exited before finishing the dispatch".to_string()
    } else {
        format!("Claude Code exited: {}", tail.trim())
    };
    fail(&done, &outbox, reason);
}

fn trim(line: &[u8]) -> &[u8] {
    let mut end = line.len();
    while end > 0 && (line[end - 1] == b'\n' || line[end - 1] == b'\r') {
        end -= 1;
    }
    &line[..end]
}

struct Outcome {
    result: DispatchResult,
    branch: Option<String>,
    artifact: Option<String>,
    cost: Option<f64>,
}

/// Turns one finished run into the typed result: writes the report artifact,
/// commits the worktree to the dispatch branch, derives changed files from git,
/// and parses the terminal JSON object with a changed+report fallback.
fn finalize(paths: &Paths, info: &ResultInfo) -> Result<Outcome, String> {
    let structured_text = info
        .structured
        .as_ref()
        .map(|value| serde_json::to_string_pretty(value).unwrap_or_default());
    let artifact_text = if !info.text.trim().is_empty() {
        info.text.clone()
    } else {
        structured_text.unwrap_or_default()
    };
    if artifact_text.trim().is_empty() {
        return Err("Claude Code finished without a final message or result object".to_string());
    }
    if let Some(parent) = paths.artifact.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("cannot make {}: {error}", parent.display()))?;
    }
    fs::write(&paths.artifact, &artifact_text)
        .map_err(|error| format!("cannot write {}: {error}", paths.artifact.display()))?;
    let artifact = paths.artifact.to_string_lossy().to_string();

    git_ok(&paths.worktree, &["add", "-A"])
        .map_err(|reason| format!("cannot stage the dispatch's changes: {reason}"))?;
    let staged = git(&paths.worktree, &["diff", "--cached", "--quiet"])
        .map_err(|reason| format!("cannot inspect the dispatch's changes: {reason}"))?;
    if !staged.status.success() {
        let message = format!("monkey dispatch {}", paths.id);
        git_ok(&paths.worktree, &["commit", "-m", &message])
            .map_err(|reason| format!("cannot commit the dispatch's changes: {reason}"))?;
    }
    let changed = git_ok(
        &paths.worktree,
        &["diff", "--name-only", &paths.base, "HEAD"],
    )
    .map_err(|reason| format!("cannot list the dispatch's changed files: {reason}"))?;
    let mut changed: Vec<String> = changed
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect();
    changed.sort();
    changed.dedup();

    let typed = typed_object(info);
    let (summary, findings, questions, report, evidence) = match typed {
        Some(object) => {
            let summary = object
                .get("summary")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|summary| !summary.is_empty())
                .ok_or_else(|| "the result object had no summary".to_string())?;
            (
                summary.to_string(),
                string_array(&object, "findings"),
                string_array(&object, "questions"),
                object
                    .get("report")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|report| !report.is_empty())
                    .map(str::to_string),
                parse_evidence(&object)?,
            )
        }
        None => {
            let summary = summary_from_text(&info.text).ok_or_else(|| {
                "Claude Code finished without a result object or a final summary".to_string()
            })?;
            (summary, Vec::new(), Vec::new(), None, Vec::new())
        }
    };
    let report = report.or_else(|| Some(artifact.clone()));
    let result = DispatchResult::new(summary, changed, findings, questions, report)
        .map(|result| result.with_evidence(evidence))
        .map_err(|error| error.to_string())?;
    Ok(Outcome {
        result,
        branch: Some(paths.branch.clone()),
        artifact: Some(artifact),
        cost: info.cost_usd,
    })
}

fn typed_object(info: &ResultInfo) -> Option<Value> {
    if let Some(object) = &info.structured
        && object.as_object().is_some()
        && object
            .get("summary")
            .and_then(Value::as_str)
            .is_some_and(|summary| !summary.trim().is_empty())
    {
        return Some(object.clone());
    }
    parse_terminal(&info.text)
}

/// The last JSON object in a final message that carries a non-empty `summary`.
/// Accepts a bare object, a fenced block, or an object embedded in prose.
pub fn parse_terminal(text: &str) -> Option<Value> {
    let trimmed = text.trim();
    if let Ok(value) = serde_json::from_str::<Value>(trimmed)
        && has_summary(&value)
    {
        return Some(value);
    }
    let mut fenced = Vec::new();
    let mut inside = false;
    let mut block = String::new();
    for line in text.lines() {
        if let Some(rest) = line.trim().strip_prefix("```") {
            if inside {
                fenced.push(std::mem::take(&mut block));
                inside = false;
            } else {
                let _ = rest;
                inside = true;
            }
        } else if inside {
            block.push_str(line);
            block.push('\n');
        }
    }
    if inside && !block.trim().is_empty() {
        fenced.push(block);
    }
    for candidate in fenced.into_iter().rev() {
        if let Ok(value) = serde_json::from_str::<Value>(candidate.trim())
            && has_summary(&value)
        {
            return Some(value);
        }
    }
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut tries = 0;
    for (index, (byte, ch)) in chars.iter().enumerate().rev() {
        if *ch != '{' {
            continue;
        }
        tries += 1;
        if tries > 64 {
            break;
        }
        if let Some(end) = matching_brace(&chars, index)
            && let Ok(value) = serde_json::from_str::<Value>(&text[*byte..=end])
            && has_summary(&value)
        {
            return Some(value);
        }
    }
    None
}

fn matching_brace(chars: &[(usize, char)], start: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for &(byte, ch) in chars.iter().skip(start) {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '{' => depth += 1,
            '}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(byte);
                }
            }
            _ => {}
        }
    }
    None
}

fn has_summary(value: &Value) -> bool {
    value.as_object().is_some()
        && value
            .get("summary")
            .and_then(Value::as_str)
            .is_some_and(|summary| !summary.trim().is_empty())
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

fn string_array(value: &Value, field: &str) -> Vec<String> {
    value
        .get(field)
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|row| !row.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn summary_from_text(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let paragraph = trimmed
        .split("\n\n")
        .map(str::trim)
        .find(|part| !part.is_empty())
        .unwrap_or(trimmed);
    let mut cut: String = paragraph.chars().take(4000).collect();
    if paragraph.chars().count() > 4000 {
        cut.push('…');
    }
    Some(cut)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_terminal_object_can_be_bare_fenced_or_embedded() {
        assert_eq!(
            parse_terminal(r#"{"summary":"did it","changed":["a"]}"#).unwrap()["summary"],
            "did it"
        );
        let fenced =
            "Some prose.\n\n```json\n{\"summary\":\"fenced\",\"questions\":[\"q\"]}\n```\n";
        assert_eq!(parse_terminal(fenced).unwrap()["summary"], "fenced");
        let embedded = "Done. MONKEY_RESULT: {\"summary\":\"embedded\"}";
        assert_eq!(parse_terminal(embedded).unwrap()["summary"], "embedded");
        assert!(parse_terminal("just prose").is_none());
        assert!(parse_terminal("{\"changed\":[]}").is_none());
    }

    #[test]
    fn the_schema_guides_parent_answerable_questions_and_independent_progress() {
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
    }

    #[test]
    fn the_summary_fallback_is_the_first_paragraph() {
        assert_eq!(
            summary_from_text("Done things.\n\nMore detail.").as_deref(),
            Some("Done things.")
        );
        assert!(summary_from_text("  \n ").is_none());
    }
}
