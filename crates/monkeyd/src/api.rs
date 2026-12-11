//! Routes: the JSON the window and the CLI speak. Every rule lives behind a use
//! case; this file only translates.

use std::sync::Arc;

use monkey_app::ports::{ModelError, StoreError};
use monkey_app::{Clock, Model, ProjectStore, UseCaseError, use_cases};
use monkey_domain::{Annotation, AnnotationKind, Entry, Id, Issue, IssueStatus, Plan, Project};
use monkey_fs::FsStore;
use monkey_fs::dto::stamp_to_string;
use serde_json::{Value, json};

use crate::http::{Request, Response};

pub struct Api {
    pub store: Arc<FsStore>,
    pub model: Arc<dyn Model>,
    pub clock: Arc<dyn Clock>,
}

impl Api {
    fn store(&self) -> &dyn ProjectStore {
        &*self.store
    }

    pub fn handle(&self, request: &Request) -> Response {
        let segments: Vec<&str> = request.path.split('/').filter(|s| !s.is_empty()).collect();
        match self.route(request, &segments) {
            Ok(response) => response,
            Err(error) => failure(error),
        }
    }

    fn route(&self, request: &Request, segments: &[&str]) -> Result<Response, UseCaseError> {
        let method = request.method.as_str();
        match (method, segments) {
            ("GET", ["health"]) => Ok(Response::ok(&json!({
                "ok": true,
                "version": env!("CARGO_PKG_VERSION"),
            }))),
            ("GET", ["projects"]) => {
                let projects = use_cases::projects(self.store())?;
                Ok(Response::ok(&json!({
                    "projects": projects.iter().map(project_json).collect::<Vec<_>>(),
                })))
            }
            ("POST", ["projects"]) => {
                let folder = field(&request.body, "folder")?;
                let project = use_cases::create_project(self.store(), &*self.clock, &folder)?;
                Ok(Response::json(201, &project_json(&project)))
            }
            ("GET", ["projects", id]) => {
                let project = use_cases::project(self.store(), id)?;
                Ok(Response::ok(&project_json(&project)))
            }
            ("GET", ["projects", id, "threads", thread]) => {
                let project = use_cases::project(self.store(), id)?;
                let found = Id::parse(*thread)
                    .ok()
                    .and_then(|thread| project.thread(&thread).cloned());
                let Some(found) = found else {
                    return Err(StoreError::NotFound {
                        kind: "thread",
                        id: thread.to_string(),
                    }
                    .into());
                };
                Ok(Response::ok(&json!({
                    "entries": found.entries().iter().map(entry_json).collect::<Vec<_>>(),
                })))
            }
            ("POST", ["projects", id, "threads", thread, "messages"]) => {
                let text = field(&request.body, "text")?;
                let (message, answer) = use_cases::take_turn(
                    self.store(),
                    &*self.model,
                    &*self.clock,
                    id,
                    thread,
                    &text,
                )?;
                Ok(Response::json(
                    201,
                    &json!({ "entries": [entry_json(&message), entry_json(&answer)] }),
                ))
            }
            ("GET", ["projects", id, "issues"]) => {
                let issues = use_cases::issues(self.store(), id)?;
                Ok(Response::ok(&json!({
                    "issues": issues.iter().map(issue_json).collect::<Vec<_>>(),
                })))
            }
            ("POST", ["projects", id, "issues"]) => {
                let title = field(&request.body, "title")?;
                let body = field_or_empty(&request.body, "body")?;
                let project = use_cases::project(self.store(), id)?;
                let captain = match field_or_empty(&request.body, "captain")? {
                    named if named.is_empty() => project.first_captain().id().to_string(),
                    named => named,
                };
                let issue = use_cases::create_issue(
                    self.store(),
                    &*self.clock,
                    id,
                    &captain,
                    &title,
                    &body,
                )?;
                Ok(Response::json(201, &issue_json(&issue)))
            }
            ("GET", ["projects", id, "captains", captain, "issues"]) => {
                let issues = use_cases::issues(self.store(), id)?;
                let issues: Vec<_> = issues
                    .into_iter()
                    .filter(|issue| issue.captain().as_str() == *captain)
                    .collect();
                Ok(Response::ok(&json!({
                    "issues": issues.iter().map(issue_json).collect::<Vec<_>>(),
                })))
            }
            ("GET", ["projects", id, "issues", issue]) => {
                let issue = use_cases::issue(self.store(), id, issue)?;
                Ok(Response::ok(&issue_json(&issue)))
            }
            ("POST", ["projects", id, "issues", issue, "status"]) => {
                let status = field(&request.body, "status")?;
                let status = IssueStatus::parse(&status)?;
                let issue = use_cases::set_issue_status(self.store(), id, issue, status)?;
                Ok(Response::ok(&issue_json(&issue)))
            }
            ("GET", ["config"]) => Ok(Response::ok(&self.config_json())),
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
                let routine =
                    use_cases::add_routine(self.store(), id, name, every_secs, prompt)?;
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
                let plan =
                    use_cases::save_plan(self.store(), &*self.clock, id, &title, &markdown)?;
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
            _ => Ok(Response::error(
                404,
                format!("{method} {} is not a route", request.path),
            )),
        }
    }

    fn config_json(&self) -> Value {
        match crate::config::ModelConfig::load(self.store.root()) {
            Ok(config) => match config.read_key() {
                Ok(_) => json!({
                    "base_url": config.base_url,
                    "model": config.model,
                    "key_file": config.key_file,
                    "key": "present",
                }),
                Err(error) => json!({
                    "base_url": config.base_url,
                    "model": config.model,
                    "key_file": config.key_file,
                    "key": "missing",
                    "error": error.to_string(),
                }),
            },
            Err(error) => json!({
                "base_url": Value::Null,
                "model": Value::Null,
                "key": "missing",
                "error": error.to_string(),
            }),
        }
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
    };
    Response::error(status, error.to_string())
}

fn invalid(message: impl Into<String>) -> UseCaseError {
    UseCaseError::Domain(monkey_domain::DomainError::Invalid(message.into()))
}

fn field(body: &str, name: &str) -> Result<String, UseCaseError> {
    let value: Value =
        serde_json::from_str(body).map_err(|_| invalid("body must be JSON"))?;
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

fn project_json(project: &Project) -> Value {
    json!({
        "id": project.id().as_str(),
        "name": project.name(),
        "roots": project.roots(),
        "created": stamp_to_string(project.created()),
        "thread": project.first_thread().id().as_str(),
        "captains": project
            .captains()
            .iter()
            .map(captain_json)
            .collect::<Vec<_>>(),
    })
}

/// A captain with its threads, each thread carrying its own entries: the window draws
/// whichever thread is chosen without a second call.
fn captain_json(captain: &monkey_domain::Captain) -> Value {
    json!({
        "id": captain.id().as_str(),
        "name": captain.name(),
        "threads": captain
            .threads()
            .iter()
            .map(|thread| json!({
                "id": thread.id().as_str(),
                "entries": thread.entries().iter().map(entry_json).collect::<Vec<_>>(),
            }))
            .collect::<Vec<_>>(),
    })
}

fn entry_json(entry: &Entry) -> Value {
    json!({
        "id": entry.id().as_str(),
        "at": stamp_to_string(entry.at()),
        "role": match entry.role() {
            monkey_domain::Role::Person => "person",
            monkey_domain::Role::Captain => "captain",
            monkey_domain::Role::Routine => "routine",
            monkey_domain::Role::System => "system",
        },
        "parts": entry.parts().iter().map(part_json).collect::<Vec<_>>(),
    })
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
    }
}

/// An issue travels with the captain that filed it: the rail hangs it under that captain.
fn issue_json(issue: &Issue) -> Value {
    json!({
        "id": issue.id().as_str(),
        "captain": issue.captain().as_str(),
        "title": issue.title(),
        "status": issue.status().as_str(),
        "body": issue.body(),
    })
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
