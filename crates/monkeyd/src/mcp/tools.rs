//! The tool table: one tool per thing the daemon can be asked to do.
//!
//! Each tool validates its arguments against the schema it declares, then sends
//! exactly one request to the daemon socket and returns its answer. No tool
//! decides anything the daemon does not already decide.

use monkey_domain::{DispatchState, IssuePriority, IssueStatus};
use serde_json::{Map, Value, json};

use crate::client::{Client, ClientError};

/// One tool on the wire: its name, what it does, its input schema and the
/// request it sends.
pub struct Tool {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: fn() -> Value,
    pub call: fn(&mut Client, &Args) -> Result<Value, ToolFailure>,
}

/// Why a tool call did not produce a value.
pub enum ToolFailure {
    /// The arguments do not fit the schema: refused before the daemon is asked.
    Invalid(String),
    /// The daemon has nothing by that name.
    Missing { kind: &'static str, message: String },
    /// The daemon refused, was not running, or answered something unreadable.
    Daemon(ClientError),
}

pub fn definitions() -> Vec<Value> {
    TOOLS
        .iter()
        .map(|tool| {
            json!({
                "name": tool.name,
                "description": tool.description,
                "inputSchema": (tool.schema)(),
            })
        })
        .collect()
}

pub fn find(name: &str) -> Option<&'static Tool> {
    TOOLS.iter().find(|tool| tool.name == name)
}

/// The arguments of one call, checked field by field.
pub struct Args {
    value: Map<String, Value>,
}

impl Args {
    pub fn parse(value: Option<&Value>) -> Result<Args, ToolFailure> {
        match value {
            None | Some(Value::Null) => Ok(Args {
                value: Map::new(),
            }),
            Some(Value::Object(map)) => Ok(Args { value: map.clone() }),
            Some(_) => Err(ToolFailure::Invalid(
                "arguments must be a JSON object".to_string(),
            )),
        }
    }

    /// Refuses any argument the schema does not name, so a typo is never
    /// silently ignored.
    fn check(&self, allowed: &[&str]) -> Result<(), ToolFailure> {
        if let Some(unknown) = self
            .value
            .keys()
            .find(|key| !allowed.contains(&key.as_str()))
        {
            let expected = if allowed.is_empty() {
                "no arguments".to_string()
            } else {
                allowed.join(", ")
            };
            return Err(ToolFailure::Invalid(format!(
                "unknown argument {unknown:?}; this tool takes {expected}"
            )));
        }
        Ok(())
    }

    /// A required, non-empty string.
    fn text(&self, name: &str) -> Result<&str, ToolFailure> {
        self.value
            .get(name)
            .and_then(Value::as_str)
            .filter(|text| !text.trim().is_empty())
            .ok_or_else(|| {
                ToolFailure::Invalid(format!(
                    "{name:?} is required and must be a non-empty string"
                ))
            })
    }

    /// An optional string; an empty or absent one reads as `None`.
    fn maybe(&self, name: &str) -> Result<Option<&str>, ToolFailure> {
        match self.value.get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(text)) if text.trim().is_empty() => Ok(None),
            Some(Value::String(text)) => Ok(Some(text)),
            Some(_) => Err(ToolFailure::Invalid(format!(
                "{name:?} must be a string"
            ))),
        }
    }

    /// A required string that is used as one path segment: it may not hold a
    /// slash, a query, a fragment or whitespace.
    fn id(&self, name: &str) -> Result<String, ToolFailure> {
        let value = self.text(name)?;
        if value.chars().any(|c| {
            c == '/' || c == '?' || c == '#' || c == '%' || c.is_whitespace() || c.is_control()
        }) {
            return Err(ToolFailure::Invalid(format!(
                "{name:?} is not an id: {value:?}"
            )));
        }
        Ok(value.to_string())
    }

    /// An optional non-negative integer (an index into a list).
    fn maybe_index(&self, name: &str) -> Result<Option<usize>, ToolFailure> {
        match self.value.get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::Number(number)) => number.as_u64().map(|value| Some(value as usize)).ok_or_else(|| {
                ToolFailure::Invalid(format!("\"{name}\" must be a non-negative integer"))
            }),
            Some(_) => Err(ToolFailure::Invalid(format!(
                "\"{name}\" must be a non-negative integer"
            ))),
        }
    }

    /// Whether the argument was supplied at all, including as `null`.
    fn given(&self, name: &str) -> bool {
        self.value.contains_key(name)
    }

    /// An optional non-empty string: absent or null is `None`, a blank or
    /// non-string value is refused rather than silently dropped.
    fn optional_text(&self, name: &str) -> Result<Option<String>, ToolFailure> {
        match self.value.get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(text)) if !text.trim().is_empty() => Ok(Some(text.clone())),
            Some(Value::String(_)) => Err(ToolFailure::Invalid(format!(
                "{name:?} must be a non-empty string"
            ))),
            Some(_) => Err(ToolFailure::Invalid(format!("{name:?} must be a string"))),
        }
    }

    /// An optional array of `{ path, name? }` attachment arguments, returned in
    /// the daemon's request shape. Each item's shape is checked here so a typo
    /// never reaches the daemon.
    fn attachments(&self, name: &str) -> Result<Vec<Value>, ToolFailure> {
        match self.value.get(name) {
            None | Some(Value::Null) => Ok(Vec::new()),
            Some(Value::Array(items)) => {
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    let Some(object) = item.as_object() else {
                        return Err(ToolFailure::Invalid(format!(
                            "each item in {name:?} must be an object with a \"path\""
                        )));
                    };
                    if let Some(unknown) = object
                        .keys()
                        .find(|key| key.as_str() != "path" && key.as_str() != "name")
                    {
                        return Err(ToolFailure::Invalid(format!(
                            "unknown attachment field {unknown:?}; attachments take path and name"
                        )));
                    }
                    let path = object
                        .get("path")
                        .and_then(Value::as_str)
                        .filter(|path| !path.trim().is_empty())
                        .ok_or_else(|| {
                            ToolFailure::Invalid(format!(
                                "each item in {name:?} needs a non-empty \"path\""
                            ))
                        })?;
                    let mut entry = Map::new();
                    entry.insert("path".to_string(), Value::String(path.to_string()));
                    match object.get("name") {
                        None | Some(Value::Null) => {}
                        Some(Value::String(display)) if display.trim().is_empty() => {}
                        Some(Value::String(display)) => {
                            entry.insert("name".to_string(), Value::String(display.clone()));
                        }
                        Some(_) => {
                            return Err(ToolFailure::Invalid(format!(
                                "attachment \"name\" in {name:?} must be a string"
                            )));
                        }
                    }
                    out.push(Value::Object(entry));
                }
                Ok(out)
            }
            Some(_) => Err(ToolFailure::Invalid(format!(
                "{name:?} must be an array of objects"
            ))),
        }
    }

    /// An optional array of strings; absent is `None`, null is an empty list.
    fn strings(&self, name: &str) -> Result<Option<Vec<String>>, ToolFailure> {
        match self.value.get(name) {
            None => Ok(None),
            Some(Value::Null) => Ok(Some(Vec::new())),
            Some(Value::Array(items)) => {
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    let Some(text) = item.as_str() else {
                        return Err(ToolFailure::Invalid(format!(
                            "\"{name}\" must be an array of strings"
                        )));
                    };
                    out.push(text.to_string());
                }
                Ok(Some(out))
            }
            Some(_) => Err(ToolFailure::Invalid(format!(
                "\"{name}\" must be an array of strings or null"
            ))),
        }
    }

    /// A nullable string for an edit: absent is `None`, null or empty is
    /// `Some(None)` (clear), a string is `Some(Some(text))`.
    fn nullable(&self, name: &str) -> Result<Option<Option<&str>>, ToolFailure> {
        match self.value.get(name) {
            None => Ok(None),
            Some(Value::Null) => Ok(Some(None)),
            Some(Value::String(text)) if text.trim().is_empty() => Ok(Some(None)),
            Some(Value::String(text)) => Ok(Some(Some(text.as_str()))),
            Some(_) => Err(ToolFailure::Invalid(format!(
                "\"{name}\" must be a string or null"
            ))),
        }
    }

    /// A required positive integer.
    fn uint(&self, name: &str) -> Result<u64, ToolFailure> {
        self.value
            .get(name)
            .and_then(Value::as_u64)
            .filter(|value| *value > 0)
            .ok_or_else(|| {
                ToolFailure::Invalid(format!("{name:?} is required and must be a positive integer"))
            })
    }
}

fn get(client: &mut Client, path: &str) -> Result<Value, ToolFailure> {
    client.get(path).map_err(ToolFailure::Daemon)
}

fn post(client: &mut Client, path: &str, body: Value) -> Result<Value, ToolFailure> {
    client.post(path, &body).map_err(ToolFailure::Daemon)
}

fn object(properties: Value, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false,
    })
}

fn string(description: &str) -> Value {
    json!({ "type": "string", "description": description })
}

fn positive(description: &str) -> Value {
    json!({ "type": "integer", "minimum": 1, "description": description })
}

fn choice(description: &str, values: &[&str]) -> Value {
    json!({ "type": "string", "enum": values, "description": description })
}

const PROJECT: &str = "Project id.";
const ISSUE: &str = "Issue id.";
const BOT: &str = "Bot id.";
const THREAD: &str = "Thread id, owned by the named bot.";
const DISPATCH: &str = "Dispatch id.";

// --- projects ---------------------------------------------------------------

fn projects_list_schema() -> Value {
    object(json!({}), &[])
}

fn projects_list(client: &mut Client, args: &Args) -> Result<Value, ToolFailure> {
    args.check(&[])?;
    get(client, "/projects")
}

fn projects_create_schema() -> Value {
    object(
        json!({
            "folder": string("Absolute path of a local folder to adopt as a project. Give exactly one of \"folder\" or \"repo\"."),
            "repo": string("GitHub repository as owner/name, cloned with the machine's gh login into ~/Projects. Give exactly one of \"folder\" or \"repo\"."),
        }),
        &[],
    )
}

fn projects_create(client: &mut Client, args: &Args) -> Result<Value, ToolFailure> {
    args.check(&["folder", "repo"])?;
    match (args.maybe("folder")?, args.maybe("repo")?) {
        (Some(folder), None) => {
            if !std::path::Path::new(folder).is_absolute() {
                return Err(ToolFailure::Invalid(
                    "\"folder\" must be an absolute path".to_string(),
                ));
            }
            post(client, "/projects", json!({ "folder": folder }))
        }
        (None, Some(repo)) => post(client, "/projects", json!({ "repo": repo })),
        _ => Err(ToolFailure::Invalid(
            "exactly one of \"folder\" (an absolute path) or \"repo\" (owner/name) is required"
                .to_string(),
        )),
    }
}

fn projects_get_schema() -> Value {
    object(json!({ "project": string(PROJECT) }), &["project"])
}

fn projects_get(client: &mut Client, args: &Args) -> Result<Value, ToolFailure> {
    args.check(&["project"])?;
    let project = args.id("project")?;
    get(client, &format!("/projects/{project}"))
}

// --- issues -----------------------------------------------------------------

fn issues_file_schema() -> Value {
    object(
        json!({
            "project": string(PROJECT),
            "title": string("One-line title of the issue."),
            "description": string("What the issue is about. Write a brief another bot can work from: context and why it matters, expected behavior, acceptance criteria, affected surfaces when known, and evidence or reproduction steps — guidance, not a fixed form. May be empty."),
            "status": choice("Starting status; defaults to todo.", &["todo", "in_progress", "in_review", "done", "canceled"]),
            "bot": string("Bot that files the issue. Defaults to the project's own bot; the bot must be allowed to act in the project."),
            "external_ticket": string("An external ticket key to record on the issue, such as a Jira key."),
            "priority": choice("Priority; omit or null for none.", &["urgent", "high", "medium", "low"]),
            "labels": json!({ "type": "array", "items": { "type": "string" }, "description": "Labels for the issue." }),
            "assignee": string("Bot id to assign the issue to. It must be allowed to act in the project."),
            "pull_request": string("Pull request URL to link to the issue."),
            "dispatch": string("Dispatch id in the same project to link to the issue."),
            "thread": string("Thread id to link to the issue."),
        }),
        &["project", "title"],
    )
}

fn issues_file(client: &mut Client, args: &Args) -> Result<Value, ToolFailure> {
    args.check(&[
        "project",
        "title",
        "description",
        "status",
        "bot",
        "external_ticket",
        "priority",
        "labels",
        "assignee",
        "pull_request",
        "dispatch",
        "thread",
    ])?;
    let project = args.id("project")?;
    let title = args.text("title")?;
    let mut body = json!({ "title": title });
    if let Some(description) = args.maybe("description")? {
        body["description"] = json!(description);
    }
    if let Some(status) = args.maybe("status")? {
        let status = IssueStatus::parse(status)
            .map_err(|error| ToolFailure::Invalid(format!("\"status\": {error}")))?;
        body["status"] = json!(status.as_str());
    }
    if let Some(bot) = args.maybe("bot")? {
        body["bot"] = json!(bot);
    }
    if let Some(ticket) = args.maybe("external_ticket")? {
        body["external_ticket"] = json!(ticket);
    }
    if let Some(priority) = args.maybe("priority")? {
        let clean = priority.trim();
        if clean.eq_ignore_ascii_case("none") {
            body["priority"] = Value::Null;
        } else {
            let priority = IssuePriority::parse(clean)
                .map_err(|error| ToolFailure::Invalid(format!("\"priority\": {error}")))?;
            body["priority"] = json!(priority.as_str());
        }
    }
    if let Some(labels) = args.strings("labels")? {
        body["labels"] = json!(labels);
    }
    for name in ["assignee", "pull_request", "dispatch", "thread"] {
        if let Some(value) = args.maybe(name)? {
            body[name] = json!(value);
        }
    }
    post(client, &format!("/projects/{project}/issues"), body)
}

fn issues_update_schema() -> Value {
    object(
        json!({
            "project": string(PROJECT),
            "issue": string(ISSUE),
            "title": string("New title; must not be empty."),
            "description": string("New description: context, expected behavior, acceptance criteria, affected surfaces when known, evidence or reproduction steps — guidance, not a fixed form."),
            "status": choice("New status.", &["todo", "in_progress", "in_review", "done", "canceled"]),
            "assignee": string("Bot id to assign; empty string or null clears it."),
            "priority": choice("New priority; empty string or null clears it.", &["urgent", "high", "medium", "low", "none"]),
            "labels": json!({ "type": "array", "items": { "type": "string" }, "description": "Replaces all labels; [] or null clears them." }),
            "pull_request": string("Pull request URL to link; empty string or null clears it."),
            "dispatch": string("Dispatch id in the same project to link; empty string or null clears it."),
            "thread": string("Thread id to link; empty string or null clears it."),
            "external_ticket": string("External ticket key; empty string or null clears it."),
        }),
        &["project", "issue"],
    )
}

fn issues_update(client: &mut Client, args: &Args) -> Result<Value, ToolFailure> {
    args.check(&[
        "project",
        "issue",
        "title",
        "description",
        "status",
        "assignee",
        "priority",
        "labels",
        "pull_request",
        "dispatch",
        "thread",
        "external_ticket",
    ])?;
    let project = args.id("project")?;
    let issue = args.id("issue")?;
    let mut body = Map::new();
    if args.given("title") {
        body.insert("title".into(), json!(args.text("title")?));
    }
    if args.given("description") {
        match args.value.get("description") {
            Some(Value::Null) => {
                body.insert("description".into(), json!(""));
            }
            Some(Value::String(text)) => {
                body.insert("description".into(), json!(text));
            }
            _ => {
                return Err(ToolFailure::Invalid(
                    "\"description\" must be a string".to_string(),
                ));
            }
        }
    }
    if let Some(change) = args.nullable("status")? {
        let Some(status) = change else {
            return Err(ToolFailure::Invalid(
                "\"status\" cannot be cleared".to_string(),
            ));
        };
        let status = IssueStatus::parse(status)
            .map_err(|error| ToolFailure::Invalid(format!("\"status\": {error}")))?;
        body.insert("status".into(), json!(status.as_str()));
    }
    if let Some(change) = args.nullable("priority")? {
        match change {
            Some(priority) if priority.trim().eq_ignore_ascii_case("none") => {
                body.insert("priority".into(), Value::Null);
            }
            Some(priority) => {
                let parsed = IssuePriority::parse(priority)
                    .map_err(|error| ToolFailure::Invalid(format!("\"priority\": {error}")))?;
                body.insert("priority".into(), json!(parsed.as_str()));
            }
            None => {
                body.insert("priority".into(), Value::Null);
            }
        }
    }
    if let Some(labels) = args.strings("labels")? {
        body.insert("labels".into(), json!(labels));
    }
    if let Some(change) = args.nullable("assignee")? {
        body.insert(
            "assignee".into(),
            change.map(Value::from).unwrap_or(Value::Null),
        );
    }
    for name in ["pull_request", "dispatch", "thread", "external_ticket"] {
        if let Some(change) = args.nullable(name)? {
            body.insert(
                name.to_string(),
                change.map(Value::from).unwrap_or(Value::Null),
            );
        }
    }
    post(
        client,
        &format!("/issues/{project}/{issue}/edit"),
        Value::Object(body),
    )
}

fn issues_list_schema() -> Value {
    object(
        json!({
            "project": string("Project id. Omit to list issues across every project."),
            "bot": string("Only issues filed by this bot id."),
            "status": choice("Only issues in this status.", &["todo", "in_progress", "in_review", "done", "canceled"]),
        }),
        &[],
    )
}

fn issues_list(client: &mut Client, args: &Args) -> Result<Value, ToolFailure> {
    args.check(&["project", "bot", "status"])?;
    let project = match args.maybe("project")? {
        Some(_) => Some(args.id("project")?),
        None => None,
    };
    let bot = match args.maybe("bot")? {
        Some(_) => Some(args.id("bot")?),
        None => None,
    };
    let wanted = match args.maybe("status")? {
        Some(status) => Some(
            IssueStatus::parse(status)
                .map_err(|error| ToolFailure::Invalid(format!("\"status\": {error}")))?,
        ),
        None => None,
    };
    let path = match (&project, &bot) {
        (Some(project), Some(bot)) => format!("/projects/{project}/captains/{bot}/issues"),
        (Some(project), None) => format!("/projects/{project}/issues"),
        (None, Some(bot)) => format!("/bots/{bot}/issues"),
        (None, None) => "/issues".to_string(),
    };
    let mut listing = get(client, &path)?;
    if let Some(wanted) = wanted {
        let kept: Vec<Value> = listing["issues"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|issue| issue["status"].as_str() == Some(wanted.as_str()))
            .collect();
        listing["issues"] = json!(kept);
    }
    Ok(listing)
}

fn issues_get_schema() -> Value {
    object(
        json!({ "project": string(PROJECT), "issue": string(ISSUE) }),
        &["project", "issue"],
    )
}

fn issues_get(client: &mut Client, args: &Args) -> Result<Value, ToolFailure> {
    args.check(&["project", "issue"])?;
    let project = args.id("project")?;
    let issue = args.id("issue")?;
    get(client, &format!("/projects/{project}/issues/{issue}"))
}

fn issues_set_status_schema() -> Value {
    object(
        json!({
            "project": string(PROJECT),
            "issue": string(ISSUE),
            "status": choice("The new status.", &["todo", "in_progress", "in_review", "done", "canceled"]),
        }),
        &["project", "issue", "status"],
    )
}

fn issues_set_status(client: &mut Client, args: &Args) -> Result<Value, ToolFailure> {
    args.check(&["project", "issue", "status"])?;
    let project = args.id("project")?;
    let issue = args.id("issue")?;
    let status = IssueStatus::parse(args.text("status")?)
        .map_err(|error| ToolFailure::Invalid(format!("\"status\": {error}")))?;
    post(
        client,
        &format!("/projects/{project}/issues/{issue}/status"),
        json!({ "status": status.as_str() }),
    )
}

fn issues_assign_schema() -> Value {
    object(
        json!({
            "project": string(PROJECT),
            "issue": string(ISSUE),
            "bot": string("Bot id to assign the issue to. It must be allowed to act in the project."),
        }),
        &["project", "issue", "bot"],
    )
}

fn issues_assign(client: &mut Client, args: &Args) -> Result<Value, ToolFailure> {
    args.check(&["project", "issue", "bot"])?;
    let project = args.id("project")?;
    let issue = args.id("issue")?;
    let bot = args.id("bot")?;
    post(
        client,
        &format!("/projects/{project}/issues/{issue}/assign"),
        json!({ "bot": bot }),
    )
}

fn issues_link_pull_schema() -> Value {
    object(
        json!({
            "project": string(PROJECT),
            "issue": string(ISSUE),
            "url": string("Pull request URL to link to the issue."),
        }),
        &["project", "issue", "url"],
    )
}

fn issues_link_pull(client: &mut Client, args: &Args) -> Result<Value, ToolFailure> {
    args.check(&["project", "issue", "url"])?;
    let project = args.id("project")?;
    let issue = args.id("issue")?;
    post(
        client,
        &format!("/projects/{project}/issues/{issue}/pull"),
        json!({ "url": args.text("url")? }),
    )
}

fn issues_comment_schema() -> Value {
    object(
        json!({
            "project": string(PROJECT),
            "issue": string(ISSUE),
            "bot": string("Bot that writes the comment. It must be allowed to act in the project."),
            "body": string("The comment's text."),
        }),
        &["project", "issue", "bot", "body"],
    )
}

fn issues_comment(client: &mut Client, args: &Args) -> Result<Value, ToolFailure> {
    args.check(&["project", "issue", "bot", "body"])?;
    let project = args.id("project")?;
    let issue = args.id("issue")?;
    let bot = args.id("bot")?;
    post(
        client,
        &format!("/projects/{project}/issues/{issue}/comments"),
        json!({ "bot": bot, "body": args.text("body")? }),
    )
}

// --- bots -------------------------------------------------------------------

fn bots_list_schema() -> Value {
    object(json!({}), &[])
}

fn bots_list(client: &mut Client, args: &Args) -> Result<Value, ToolFailure> {
    args.check(&[])?;
    get(client, "/bots")
}

fn bots_get_schema() -> Value {
    object(json!({ "bot": string(BOT) }), &["bot"])
}

fn bots_get(client: &mut Client, args: &Args) -> Result<Value, ToolFailure> {
    args.check(&["bot"])?;
    let bot = args.id("bot")?;
    get(client, &format!("/bots/{bot}"))
}

fn bots_rules_schema() -> Value {
    object(
        json!({
            "bot": string(BOT),
            "project": string("Project id to read the bot's rules for. Omit for its own rules only."),
        }),
        &["bot"],
    )
}

fn bots_rules(client: &mut Client, args: &Args) -> Result<Value, ToolFailure> {
    args.check(&["bot", "project"])?;
    let bot = args.id("bot")?;
    post(
        client,
        &format!("/bots/{bot}/rules"),
        json!({ "project": args.maybe("project")? }),
    )
}

fn bots_threads_schema() -> Value {
    object(json!({ "bot": string(BOT) }), &["bot"])
}

fn bots_threads(client: &mut Client, args: &Args) -> Result<Value, ToolFailure> {
    args.check(&["bot"])?;
    let bot = args.id("bot")?;
    get(client, &format!("/bots/{bot}/threads"))
}

fn bots_thread_start_schema() -> Value {
    object(
        json!({
            "bot": string(BOT),
            "project": string("Project the new thread runs in. Omit for a thread about no project."),
        }),
        &["bot"],
    )
}

fn bots_thread_start(client: &mut Client, args: &Args) -> Result<Value, ToolFailure> {
    args.check(&["bot", "project"])?;
    let bot = args.id("bot")?;
    post(
        client,
        &format!("/bots/{bot}/threads"),
        json!({ "project": args.maybe("project")? }),
    )
}

fn bots_thread_get_schema() -> Value {
    object(json!({ "bot": string(BOT), "thread": string(THREAD) }), &["bot", "thread"])
}

fn bots_thread_get(client: &mut Client, args: &Args) -> Result<Value, ToolFailure> {
    args.check(&["bot", "thread"])?;
    let bot = args.id("bot")?;
    let thread = args.id("thread")?;
    get(client, &format!("/bots/{bot}/threads/{thread}"))
}

fn bots_thread_live_schema() -> Value {
    object(json!({ "bot": string(BOT), "thread": string(THREAD) }), &["bot", "thread"])
}

fn bots_thread_live(client: &mut Client, args: &Args) -> Result<Value, ToolFailure> {
    args.check(&["bot", "thread"])?;
    let bot = args.id("bot")?;
    let thread = args.id("thread")?;
    get(client, &format!("/bots/{bot}/threads/{thread}/live"))
}

fn bots_say_schema() -> Value {
    object(
        json!({
            "bot": string(BOT),
            "thread": string(THREAD),
            "text": string("What to say to the bot in this thread. Required unless \"attachments\" is non-empty."),
            "attachments": json!({
                "type": "array",
                "description": "Files to copy into the thread's durable storage for this message. A missing or over-cap file refuses the whole send before anything is stored (10 MiB per file, 50 MiB per message).",
                "items": object(json!({
                    "path": string("Absolute path, or a path relative to the thread's project root."),
                    "name": string("Optional display name; defaults to the file's own name."),
                }), &["path"]),
            }),
            "reply_to": string("Optional entry id in the same thread this message replies to."),
        }),
        &["bot", "thread"],
    )
}

fn bots_say(client: &mut Client, args: &Args) -> Result<Value, ToolFailure> {
    args.check(&["bot", "thread", "text", "attachments", "reply_to"])?;
    let bot = args.id("bot")?;
    let thread = args.id("thread")?;
    let attachments = args.attachments("attachments")?;
    let reply_to = args.optional_text("reply_to")?;
    let text = match args.value.get("text") {
        Some(Value::String(text)) if !text.trim().is_empty() => text.clone(),
        Some(Value::String(_)) | None | Some(Value::Null) if !attachments.is_empty() => {
            String::new()
        }
        Some(Value::String(_)) | None | Some(Value::Null) => {
            return Err(ToolFailure::Invalid(
                "\"text\" is required and must be a non-empty string unless \"attachments\" is non-empty"
                    .to_string(),
            ));
        }
        Some(_) => {
            return Err(ToolFailure::Invalid("\"text\" must be a string".to_string()));
        }
    };
    let mut body = json!({ "text": text });
    if !attachments.is_empty() {
        body["attachments"] = Value::Array(attachments);
    }
    if let Some(reply_to) = reply_to {
        body["reply_to"] = json!(reply_to);
    }
    post(client, &format!("/bots/{bot}/threads/{thread}/messages"), body)
}

// --- dispatches -------------------------------------------------------------

fn dispatches_file_schema() -> Value {
    object(
        json!({
            "bot": string("Bot that executes the dispatch. It must be allowed to act in the project."),
            "project": string(PROJECT),
            "instruction": string("What the bot is to do. It runs in the background, in an isolated worktree, and it cannot ask questions mid-work."),
            "thread": string("Optional thread the bot journals the dispatch into. Defaults to its thread in this project."),
            "issue": string("Optional issue id the dispatch works; the issue is assigned to the executing bot and moved to in_progress."),
            "retry": choice("Use fresh only after explicitly choosing to start over after a timeout; it does not resume retained work.", &["fresh"]),
        }),
        &["bot", "project", "instruction"],
    )
}

fn dispatches_file(client: &mut Client, args: &Args) -> Result<Value, ToolFailure> {
    args.check(&["bot", "project", "instruction", "thread", "issue", "retry"])?;
    let bot = args.id("bot")?;
    let project = args.id("project")?;
    let instruction = args.text("instruction")?;
    let mut body = json!({ "bot": bot, "project": project, "instruction": instruction });
    if let Some(thread) = args.maybe("thread")? {
        body["thread"] = json!(thread);
    }
    if let Some(issue) = args.maybe("issue")? {
        body["issue"] = json!(issue);
    }
    if let Some(retry) = args.maybe("retry")? {
        if retry != "fresh" {
            return Err(ToolFailure::Invalid("\"retry\" must be \"fresh\"".into()));
        }
        body["retry"] = json!(retry);
    }
    post(client, "/dispatches", body)
}

fn dispatches_get_schema() -> Value {
    object(json!({ "dispatch": string(DISPATCH) }), &["dispatch"])
}

fn dispatches_get(client: &mut Client, args: &Args) -> Result<Value, ToolFailure> {
    args.check(&["dispatch"])?;
    let dispatch = args.id("dispatch")?;
    get(client, &format!("/dispatches/{dispatch}"))
}

fn dispatches_list_schema() -> Value {
    object(
        json!({
            "project": string("Only dispatches in this project."),
            "bot": string("Only dispatches executed by this bot."),
            "thread": string("Only dispatches tied to this thread."),
            "state": choice("Only dispatches in this state.", &["queued", "running", "settled", "failed", "cancelled"]),
        }),
        &[],
    )
}

fn dispatches_list(client: &mut Client, args: &Args) -> Result<Value, ToolFailure> {
    args.check(&["project", "bot", "thread", "state"])?;
    let project = args.maybe("project")?.map(str::to_string);
    let bot = args.maybe("bot")?.map(str::to_string);
    let thread = args.maybe("thread")?.map(str::to_string);
    let state = match args.maybe("state")? {
        Some(state) => Some(DispatchState::parse(state).ok_or_else(|| {
            ToolFailure::Invalid(format!(
                "\"state\" must be queued, running, settled, failed or cancelled, not {state:?}"
            ))
        })?),
        None => None,
    };
    let listing = get(client, "/dispatches")?;
    let kept: Vec<Value> = listing["dispatches"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|row| project.as_deref().is_none_or(|id| row["project"].as_str() == Some(id)))
        .filter(|row| bot.as_deref().is_none_or(|id| row["bot"].as_str() == Some(id)))
        .filter(|row| thread.as_deref().is_none_or(|id| row["thread"].as_str() == Some(id)))
        .filter(|row| state.is_none_or(|state| row["state"].as_str() == Some(state.as_str())))
        .collect();
    Ok(json!({ "dispatches": kept }))
}

fn dispatches_steer_schema() -> Value {
    object(
        json!({
            "dispatch": string(DISPATCH),
            "text": string("What to tell the running dispatch."),
        }),
        &["dispatch", "text"],
    )
}

fn dispatches_steer(client: &mut Client, args: &Args) -> Result<Value, ToolFailure> {
    args.check(&["dispatch", "text"])?;
    let dispatch = args.id("dispatch")?;
    post(
        client,
        &format!("/dispatches/{dispatch}/steer"),
        json!({ "text": args.text("text")? }),
    )
}

fn dispatches_cancel_schema() -> Value {
    object(
        json!({
            "dispatch": string(DISPATCH),
            "reason": string("Why it was stopped. Recorded on the dispatch."),
        }),
        &["dispatch"],
    )
}

fn dispatches_cancel(client: &mut Client, args: &Args) -> Result<Value, ToolFailure> {
    args.check(&["dispatch", "reason"])?;
    let dispatch = args.id("dispatch")?;
    post(
        client,
        &format!("/dispatches/{dispatch}/cancel"),
        json!({ "reason": args.maybe("reason")?.unwrap_or("") }),
    )
}

fn dispatches_land_schema() -> Value {
    object(
        json!({
            "dispatch": string(DISPATCH),
            "as": choice("How to land it: \"apply\" copies the branch's changes into the project folder; \"pull\" pushes the branch and opens a draft pull request through the machine's gh login. Neither merges anything.", &["apply", "pull"]),
        }),
        &["dispatch", "as"],
    )
}

fn dispatches_land(client: &mut Client, args: &Args) -> Result<Value, ToolFailure> {
    args.check(&["dispatch", "as"])?;
    let dispatch = args.id("dispatch")?;
    let path = match args.text("as")? {
        "apply" => format!("/dispatches/{dispatch}/apply"),
        "pull" => format!("/dispatches/{dispatch}/pull"),
        other => {
            return Err(ToolFailure::Invalid(format!(
                "\"as\" must be \"apply\" or \"pull\", not {other:?}"
            )));
        }
    };
    post(client, &path, json!({}))
}

fn dispatches_files_schema() -> Value {
    object(json!({ "dispatch": string(DISPATCH) }), &["dispatch"])
}

fn dispatches_files(client: &mut Client, args: &Args) -> Result<Value, ToolFailure> {
    args.check(&["dispatch"])?;
    let dispatch = args.id("dispatch")?;
    get(client, &format!("/dispatches/{dispatch}/files"))
}

fn dispatches_diff_schema() -> Value {
    object(json!({ "dispatch": string(DISPATCH) }), &["dispatch"])
}

fn dispatches_diff(client: &mut Client, args: &Args) -> Result<Value, ToolFailure> {
    args.check(&["dispatch"])?;
    let dispatch = args.id("dispatch")?;
    get(client, &format!("/dispatches/{dispatch}/diff"))
}

fn dispatches_evidence_schema() -> Value {
    object(
        json!({
            "dispatch": string(DISPATCH),
            "index": json!({
                "type": "integer",
                "minimum": 0,
                "description": "Zero-based evidence item index to read one artifact. Omit to list all evidence."
            }),
            "path": string("State-relative path of one file artifact (from the list or dispatches_get) to read. Cannot contain '..'."),
        }),
        &["dispatch"],
    )
}

fn dispatches_evidence(client: &mut Client, args: &Args) -> Result<Value, ToolFailure> {
    args.check(&["dispatch", "index", "path"])?;
    let dispatch = args.id("dispatch")?;
    let index = args.maybe_index("index")?;
    let path = args.maybe("path")?;
    match (index, path) {
        (None, None) => get(client, &format!("/dispatches/{dispatch}/evidence")),
        (Some(index), None) => get(client, &format!("/dispatches/{dispatch}/evidence/{index}")),
        (None, Some(path)) => {
            if !safe_evidence_path(path) {
                return Err(ToolFailure::Invalid(format!(
                    "\"path\" must be a relative state path without '..': {path:?}"
                )));
            }
            let listing = get(client, &format!("/dispatches/{dispatch}/evidence"))?;
            let items = listing["evidence"].as_array().cloned().unwrap_or_default();
            let found = items
                .iter()
                .position(|item| item["path"].as_str() == Some(path))
                .ok_or_else(|| ToolFailure::Missing {
                    kind: "evidence",
                    message: format!("dispatch {dispatch} has no evidence artifact at {path}"),
                })?;
            get(client, &format!("/dispatches/{dispatch}/evidence/{found}"))
        }
        (Some(_), Some(_)) => Err(ToolFailure::Invalid(
            "give either \"index\" or \"path\", not both".to_string(),
        )),
    }
}

fn safe_evidence_path(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains('\\')
        && !path.contains('\0')
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

// --- asks -------------------------------------------------------------------

fn asks_list_schema() -> Value {
    object(json!({}), &[])
}

fn asks_list(client: &mut Client, args: &Args) -> Result<Value, ToolFailure> {
    args.check(&[])?;
    get(client, "/asks")
}

fn asks_answer_schema() -> Value {
    object(
        json!({
            "ask": string("Ask id."),
            "answer": string("The answer. Accept or Decline for a bot-proposal ask; otherwise the answer the question asks for."),
        }),
        &["ask", "answer"],
    )
}

fn asks_answer(client: &mut Client, args: &Args) -> Result<Value, ToolFailure> {
    args.check(&["ask", "answer"])?;
    let ask = args.id("ask")?;
    post(
        client,
        &format!("/asks/{ask}/answer"),
        json!({ "answer": args.text("answer")? }),
    )
}

fn asks_decline_schema() -> Value {
    object(json!({ "ask": string("Ask id.") }), &["ask"])
}

fn asks_decline(client: &mut Client, args: &Args) -> Result<Value, ToolFailure> {
    args.check(&["ask"])?;
    let ask = args.id("ask")?;
    post(
        client,
        &format!("/asks/{ask}/answer"),
        json!({ "decline": true }),
    )
}

// --- routines ---------------------------------------------------------------

fn routines_list_schema() -> Value {
    object(json!({ "project": string(PROJECT) }), &["project"])
}

fn routines_list(client: &mut Client, args: &Args) -> Result<Value, ToolFailure> {
    args.check(&["project"])?;
    let project = args.id("project")?;
    get(client, &format!("/projects/{project}/routines"))
}

fn routines_create_schema() -> Value {
    object(
        json!({
            "project": string(PROJECT),
            "name": string("Name of the routine. A routine with the same name is replaced."),
            "every_secs": positive("How often it fires, in seconds."),
            "prompt": string("What the routine asks the bot when it fires."),
        }),
        &["project", "name", "every_secs", "prompt"],
    )
}

fn routines_create(client: &mut Client, args: &Args) -> Result<Value, ToolFailure> {
    args.check(&["project", "name", "every_secs", "prompt"])?;
    let project = args.id("project")?;
    post(
        client,
        &format!("/projects/{project}/routines"),
        json!({
            "name": args.text("name")?,
            "every_secs": args.uint("every_secs")?,
            "prompt": args.text("prompt")?,
        }),
    )
}

fn routines_get_schema() -> Value {
    object(
        json!({ "project": string(PROJECT), "name": string("Name of the routine.") }),
        &["project", "name"],
    )
}

fn routines_get(client: &mut Client, args: &Args) -> Result<Value, ToolFailure> {
    args.check(&["project", "name"])?;
    let project = args.id("project")?;
    let name = args.text("name")?;
    let listing = get(client, &format!("/projects/{project}/routines"))?;
    listing["routines"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|routine| routine["name"].as_str() == Some(name))
        .cloned()
        .ok_or_else(|| ToolFailure::Missing {
            kind: "not_found",
            message: format!("no routine named {name:?} in project {project}"),
        })
}

// --- plans (read only) ------------------------------------------------------

fn plans_list_schema() -> Value {
    object(json!({ "project": string(PROJECT) }), &["project"])
}

fn plans_list(client: &mut Client, args: &Args) -> Result<Value, ToolFailure> {
    args.check(&["project"])?;
    let project = args.id("project")?;
    get(client, &format!("/projects/{project}/plans"))
}

fn plans_get_schema() -> Value {
    object(
        json!({ "project": string(PROJECT), "plan": string("Plan id.") }),
        &["project", "plan"],
    )
}

fn plans_get(client: &mut Client, args: &Args) -> Result<Value, ToolFailure> {
    args.check(&["project", "plan"])?;
    let project = args.id("project")?;
    let plan = args.id("plan")?;
    get(client, &format!("/projects/{project}/plans/{plan}"))
}

// --- pull requests ----------------------------------------------------------

fn pulls_list_schema() -> Value {
    object(
        json!({
            "project": string("Project id to scope the list to one project."),
            "state": choice(
                "open (default) lists open pull requests; closed also includes recently closed or merged ones.",
                &["open", "closed"],
            ),
        }),
        &[],
    )
}

fn pulls_list(client: &mut Client, args: &Args) -> Result<Value, ToolFailure> {
    args.check(&["project", "state"])?;
    let mut query = Vec::new();
    if let Some(project) = args.maybe("project")? {
        let project = project.trim();
        monkey_domain::Id::parse(project)
            .map_err(|error| ToolFailure::Invalid(error.to_string()))?;
        query.push(format!("project={project}"));
    }
    if let Some(state) = args.maybe("state")? {
        let state = state.trim();
        if !matches!(state, "open" | "closed") {
            return Err(ToolFailure::Invalid(
                "\"state\" must be \"open\" or \"closed\"".to_string(),
            ));
        }
        query.push(format!("state={state}"));
    }
    let path = if query.is_empty() {
        "/pulls".to_string()
    } else {
        format!("/pulls?{}", query.join("&"))
    };
    get(client, &path)
}

fn pull_ref_properties() -> Value {
    json!({
        "repo": string("Repository as owner/name, with \"number\"."),
        "number": positive("Pull request number, with \"repo\"."),
        "url": string("GitHub pull request URL, instead of repo and number."),
    })
}

/// Resolves the pull request locally so an invalid URL, repo or number is
/// refused before the daemon is asked.
fn pull_target(args: &Args) -> Result<(String, u64), ToolFailure> {
    if let Some(url) = args.maybe("url")? {
        let pull = monkey_domain::pull_url(url)
            .map_err(|error| ToolFailure::Invalid(error.to_string()))?;
        return Ok((pull.name(), pull.number()));
    }
    let repo = args.text("repo")?.to_string();
    let parts: Vec<&str> = repo.split('/').collect();
    let valid = parts.len() == 2
        && parts.iter().all(|part| {
            !part.is_empty()
                && *part != "."
                && *part != ".."
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        });
    if !valid {
        return Err(ToolFailure::Invalid(
            "\"repo\" must be owner/name".to_string(),
        ));
    }
    let number = args.uint("number")?;
    Ok((repo, number))
}

fn pr_get_schema() -> Value {
    object(pull_ref_properties(), &[])
}

fn pr_get(client: &mut Client, args: &Args) -> Result<Value, ToolFailure> {
    args.check(&["repo", "number", "url"])?;
    let (repo, number) = pull_target(args)?;
    post(
        client,
        "/pulls/get",
        json!({ "repo": repo, "number": number }),
    )
}

fn pr_checks_schema() -> Value {
    object(pull_ref_properties(), &[])
}

fn pr_checks(client: &mut Client, args: &Args) -> Result<Value, ToolFailure> {
    args.check(&["repo", "number", "url"])?;
    let (repo, number) = pull_target(args)?;
    post(
        client,
        "/pulls/checks",
        json!({ "repo": repo, "number": number }),
    )
}

fn pr_comments_schema() -> Value {
    object(pull_ref_properties(), &[])
}

fn pr_comments(client: &mut Client, args: &Args) -> Result<Value, ToolFailure> {
    args.check(&["repo", "number", "url"])?;
    let (repo, number) = pull_target(args)?;
    post(
        client,
        "/pulls/comments",
        json!({ "repo": repo, "number": number }),
    )
}

fn pr_create_schema() -> Value {
    let mut properties = pull_ref_properties();
    // Create names the repository directly; a PR url is for existing ones.
    properties["repo"] = string("Repository as owner/name.");
    properties["title"] = string("Pull request title.");
    properties["body"] = string("Pull request body.");
    properties["base"] = string("Base branch.");
    properties["head"] = string("Head branch, already on the remote.");
    properties["project"] =
        string("Project id, with \"issue\", to link the pull request URL onto an issue.");
    properties["issue"] = string("Issue id to link the pull request URL onto.");
    if let Some(map) = properties.as_object_mut() {
        map.remove("number");
        map.remove("url");
    }
    object(properties, &["repo", "title", "base", "head"])
}

fn pr_create(client: &mut Client, args: &Args) -> Result<Value, ToolFailure> {
    args.check(&["repo", "title", "body", "base", "head", "project", "issue"])?;
    let repo = args.text("repo")?;
    let parts: Vec<&str> = repo.split('/').collect();
    let valid = parts.len() == 2
        && parts.iter().all(|part| {
            !part.is_empty()
                && *part != "."
                && *part != ".."
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        });
    if !valid {
        return Err(ToolFailure::Invalid(
            "\"repo\" must be owner/name".to_string(),
        ));
    }
    let project = args.maybe("project")?.map(str::to_string);
    let issue = args.maybe("issue")?.map(str::to_string);
    if project.is_some() != issue.is_some() {
        return Err(ToolFailure::Invalid(
            "linking an issue needs both \"project\" and \"issue\"".to_string(),
        ));
    }
    let mut body = json!({
        "repo": repo,
        "title": args.text("title")?,
        "body": args.maybe("body")?.unwrap_or_default(),
        "base": args.text("base")?,
        "head": args.text("head")?,
    });
    if let (Some(project), Some(issue)) = (project, issue) {
        body["project"] = json!(project);
        body["issue"] = json!(issue);
    }
    post(client, "/pulls/create", body)
}

fn pr_comment_schema() -> Value {
    let mut properties = pull_ref_properties();
    properties["body"] = string("Comment text.");
    object(properties, &["body"])
}

fn pr_comment(client: &mut Client, args: &Args) -> Result<Value, ToolFailure> {
    args.check(&["repo", "number", "url", "body"])?;
    let (repo, number) = pull_target(args)?;
    post(
        client,
        "/pulls/comment",
        json!({ "repo": repo, "number": number, "body": args.text("body")? }),
    )
}

fn pr_edit_schema() -> Value {
    let mut properties = pull_ref_properties();
    properties["title"] = string("New title.");
    properties["body"] = string("New body.");
    object(properties, &[])
}

fn pr_edit(client: &mut Client, args: &Args) -> Result<Value, ToolFailure> {
    args.check(&["repo", "number", "url", "title", "body"])?;
    let (repo, number) = pull_target(args)?;
    let title = args.maybe("title")?;
    let body = args.maybe("body")?;
    if title.is_none() && body.is_none() {
        return Err(ToolFailure::Invalid(
            "give a \"title\", a \"body\", or both".to_string(),
        ));
    }
    let mut payload = json!({ "repo": repo, "number": number });
    if let Some(title) = title {
        payload["title"] = json!(title);
    }
    if let Some(body) = body {
        payload["body"] = json!(body);
    }
    post(client, "/pulls/edit", payload)
}

// --- home -------------------------------------------------------------------

fn home_get_schema() -> Value {
    object(json!({}), &[])
}

fn home_get(client: &mut Client, args: &Args) -> Result<Value, ToolFailure> {
    args.check(&[])?;
    get(client, "/home")
}

// --- activity ---------------------------------------------------------------

fn activity_get_schema() -> Value {
    object(json!({}), &[])
}

fn activity_get(client: &mut Client, args: &Args) -> Result<Value, ToolFailure> {
    args.check(&[])?;
    get(client, "/activity")
}

// --- the table --------------------------------------------------------------

pub static TOOLS: &[Tool] = &[
    Tool {
        name: "projects_list",
        description: "List every project with its bots, threads and folder roots.",
        schema: projects_list_schema,
        call: projects_list,
    },
    Tool {
        name: "projects_create",
        description: "Create a project from a local folder or by cloning a GitHub repository. Its own bot and thread are created with it. Fails if the folder overlaps an existing project.",
        schema: projects_create_schema,
        call: projects_create,
    },
    Tool {
        name: "projects_get",
        description: "Read one project: its name, folder roots, bots and their threads.",
        schema: projects_get_schema,
        call: projects_get,
    },
    Tool {
        name: "issues_file",
        description: "File an issue in a project with optional priority, labels, assignee and links (pull request URL, dispatch, thread). The bot that files it must be allowed to act in the project; it defaults to the project's own bot.",
        schema: issues_file_schema,
        call: issues_file,
    },
    Tool {
        name: "issues_update",
        description: "Edit an issue's title, description, status, assignee, priority, labels, external ticket, or its pull request, dispatch and thread links. Only named fields change; null or empty clears a nullable field.",
        schema: issues_update_schema,
        call: issues_update,
    },
    Tool {
        name: "issues_list",
        description: "List issues, oldest first, in a project or across every project (each row carries project and qualified_id), optionally filtered by bot and status.",
        schema: issues_list_schema,
        call: issues_list,
    },
    Tool {
        name: "issues_get",
        description: "Read one issue: project, qualified_id, status, description, assignee, priority, labels, links, comments, open asks, and linked pulls (with verdict), dispatches and threads.",
        schema: issues_get_schema,
        call: issues_get,
    },
    Tool {
        name: "issues_set_status",
        description: "Move an issue to another status: todo, in_progress, in_review, done or canceled.",
        schema: issues_set_status_schema,
        call: issues_set_status,
    },
    Tool {
        name: "issues_assign",
        description: "Assign an issue to a bot that may act in its project.",
        schema: issues_assign_schema,
        call: issues_assign,
    },
    Tool {
        name: "issues_link_pull",
        description: "Record a pull request URL on an issue. Credentials in the URL are stripped.",
        schema: issues_link_pull_schema,
        call: issues_link_pull,
    },
    Tool {
        name: "issues_comment",
        description: "Add a comment to an issue as a bot that may act in its project.",
        schema: issues_comment_schema,
        call: issues_comment,
    },
    Tool {
        name: "bots_list",
        description: "List every bot: the root bot, each project's own bot and specialists, with their kind and catch-up line.",
        schema: bots_list_schema,
        call: bots_list,
    },
    Tool {
        name: "bots_get",
        description: "Read one bot with its threads (each with unread state), rules and dispatches.",
        schema: bots_get_schema,
        call: bots_get,
    },
    Tool {
        name: "bots_rules",
        description: "Read the rules a turn of this bot is built from: its scene, AGENTS.md, charter, rules, crew notes and the project's AGENTS.md files.",
        schema: bots_rules_schema,
        call: bots_rules,
    },
    Tool {
        name: "bots_threads",
        description: "List a bot's threads with the project each runs in, their engine session ids and unread state (unread, unread_count).",
        schema: bots_threads_schema,
        call: bots_threads,
    },
    Tool {
        name: "bots_threads_start",
        description: "Start a new thread for a bot, optionally in a project, and return its id and session id. A thread belongs to exactly one bot.",
        schema: bots_thread_start_schema,
        call: bots_thread_start,
    },
    Tool {
        name: "bots_thread_get",
        description: "Read a bot's thread: its entries (including dispatch journal entries, each entry's reply_to and any attached file parts), unread state, asks with answered_at/declined_at, cost and dispatches.",
        schema: bots_thread_get_schema,
        call: bots_thread_get,
    },
    Tool {
        name: "bots_thread_live",
        description: "Read what is happening in a bot's thread right now: its live view and the works in flight with their progress.",
        schema: bots_thread_live_schema,
        call: bots_thread_live,
    },
    Tool {
        name: "bots_say",
        description: "Say something to a bot in one of its threads and return when the turn settles, with its entries, asks and cost. Optionally attach files to copy into durable storage and reply to an earlier entry in the same thread. This drives the engine directly and can take minutes.",
        schema: bots_say_schema,
        call: bots_say,
    },
    Tool {
        name: "dispatches_file",
        description: "File a dispatch: one piece of background work for a bot in a project, run isolated in a worktree. It never asks the person: questions in its typed result report through the handing thread when one is given, else the daemon mirrors the settled report into the parent bot's thread; the parent answers first and only a question it cannot answer escalates to the person as an ask. Returns the dispatch as it starts; poll dispatches_get for progress and the typed result.",
        schema: dispatches_file_schema,
        call: dispatches_file,
    },
    Tool {
        name: "dispatches_get",
        description: "Read one dispatch: its state, live progress (text and tools), typed result (summary, changed files, findings, questions, report path, evidence), branch, reason, cost, linked issue (issue and issue_qualified_id) and pull request.",
        schema: dispatches_get_schema,
        call: dispatches_get,
    },
    Tool {
        name: "dispatches_list",
        description: "List dispatches, newest first, optionally filtered by project, bot, thread or state.",
        schema: dispatches_list_schema,
        call: dispatches_list,
    },
    Tool {
        name: "dispatches_steer",
        description: "Send a message to a running dispatch without stopping it.",
        schema: dispatches_steer_schema,
        call: dispatches_steer,
    },
    Tool {
        name: "dispatches_cancel",
        description: "Cancel a dispatch, recording why. A cancelled dispatch is not settled and cannot be landed.",
        schema: dispatches_cancel_schema,
        call: dispatches_cancel,
    },
    Tool {
        name: "dispatches_land",
        description: "Land a settled dispatch. \"apply\" copies the branch's changes into the project folder; \"pull\" pushes the branch and opens a draft pull request through the machine's gh login. This is the only call that lands anything; neither option merges or marks a pull request ready.",
        schema: dispatches_land_schema,
        call: dispatches_land,
    },
    Tool {
        name: "dispatches_files",
        description: "Read the paths a dispatch's branch changed against where it diverged (status, path, and the old path of a rename). Read-only.",
        schema: dispatches_files_schema,
        call: dispatches_files,
    },
    Tool {
        name: "dispatches_diff",
        description: "Read the unified diff of a dispatch's branch, capped at 512 KiB (the result says when it was truncated). Read-only.",
        schema: dispatches_diff_schema,
        call: dispatches_diff,
    },
    Tool {
        name: "dispatches_evidence",
        description: "Read a dispatch's evidence: list the before/after items (kind, label, size, path or content), or read one item by zero-based index or state-relative path. Read-only.",
        schema: dispatches_evidence_schema,
        call: dispatches_evidence,
    },
    Tool {
        name: "asks_list",
        description: "List every ask still waiting on the person, across all bots and threads, with the bot, project and thread each lives in, any bot proposal it carries (with bot and created_at), and answered_at/declined_at (null while open).",
        schema: asks_list_schema,
        call: asks_list,
    },
    Tool {
        name: "asks_answer",
        description: "Answer an ask. For a bot-proposal ask the answer is Accept or Decline; a proposal resolved as Accept creates the bot.",
        schema: asks_answer_schema,
        call: asks_answer,
    },
    Tool {
        name: "asks_decline",
        description: "Decline an ask, or turn down a bot proposal.",
        schema: asks_decline_schema,
        call: asks_decline,
    },
    Tool {
        name: "routines_list",
        description: "List a project's routines: what each prompts, how often it fires and whether it has run.",
        schema: routines_list_schema,
        call: routines_list,
    },
    Tool {
        name: "routines_create",
        description: "Add or replace a project routine that prompts its bot every N seconds.",
        schema: routines_create_schema,
        call: routines_create,
    },
    Tool {
        name: "routines_get",
        description: "Read one routine of a project by name.",
        schema: routines_get_schema,
        call: routines_get,
    },
    Tool {
        name: "plans_list",
        description: "List a project's plans (read-only).",
        schema: plans_list_schema,
        call: plans_list,
    },
    Tool {
        name: "plans_get",
        description: "Read one plan with its versions, gate and annotations (read-only).",
        schema: plans_get_schema,
        call: plans_get,
    },
    Tool {
        name: "pulls_list",
        description: "List open pull requests across every project's GitHub repositories (or one project with \"project\"), with state and draft, author, base/head, additions/deletions, timestamps and the checks verdict rollup. \"state\": \"closed\" also includes up to 25 recently closed or merged pull requests per repository. Cached in memory for 30 seconds; a repository that cannot be read is reported with readable:false and a scrubbed error. Read-only; never merges, marks ready or approves.",
        schema: pulls_list_schema,
        call: pulls_list,
    },
    Tool {
        name: "pr_get",
        description: "Read a GitHub pull request overview with this machine's gh login: title, state, draft, base/head, mergeable, review decision, approvals, additions/deletions, body, url, and linked issues (id, project, qualified_id, title, status). Name it by repo + number or by url. Read-only; never merges, marks ready or approves.",
        schema: pr_get_schema,
        call: pr_get,
    },
    Tool {
        name: "pr_checks",
        description: "Read a pull request's check rollup: verdict plus failing and pending checks (name, status, conclusion, url), and its linked issues. Name it by repo + number or by url. Read-only; never merges, marks ready or approves.",
        schema: pr_checks_schema,
        call: pr_checks,
    },
    Tool {
        name: "pr_comments",
        description: "List a pull request's issue and inline review comments, newest first, with path/line and resolved state for inline threads, and its linked issues. Name it by repo + number or by url. Read-only; never merges, marks ready or approves.",
        schema: pr_comments_schema,
        call: pr_comments,
    },
    Tool {
        name: "pr_create",
        description: "Open a draft pull request from a branch already on the remote through the machine's gh login. Always a draft: never merges, marks ready or approves. Optionally link the pull request URL onto an issue with project + issue; the result carries linked_issue and issues.",
        schema: pr_create_schema,
        call: pr_create,
    },
    Tool {
        name: "pr_comment",
        description: "Post a comment on a pull request. Never merges, marks ready or approves.",
        schema: pr_comment_schema,
        call: pr_comment,
    },
    Tool {
        name: "pr_edit",
        description: "Edit a pull request's title and/or body. Never merges, marks ready or approves.",
        schema: pr_edit_schema,
        call: pr_edit,
    },
    Tool {
        name: "home_get",
        description: "Read home: what needs the person (open asks with decision times, bot proposals with proposing bot and created_at), what changed (bots, dispatches, plans), and every thread with its status, unread and unread_count.",
        schema: home_get_schema,
        call: home_get,
    },
    Tool {
        name: "activity_get",
        description: "Read one cheap, read-only activity snapshot: daemon health (version, uptime, cached engine states), the roster (bots with kind and threads with status/unread/unread_count), works in flight with live progress, active and recent dispatches per bot, pending child questions and open escalations, open person asks, recent routine records and wakes, and recently completed issues. Mirrors GET /activity.",
        schema: activity_get_schema,
        call: activity_get,
    },
];
