//! `GET /briefing`: a grounded root briefing projection.
//!
//! The product projection lives in `monkey_app::briefing`; this module only
//! translates it to the route's JSON, checks evidence artifact presence through
//! the daemon's evidence adapter, and adds route URLs. It performs no GitHub or
//! `gh` call.

use std::path::Path;

use monkey_app::briefing as app;
use monkey_domain::DispatchEvidence;
use monkey_fs::dto::stamp_to_string;
use serde_json::{Value, json};

use crate::api::{
    Api, evidence_json, open_ask_with_proposal, proposal_json, recently_completed_json,
};
use crate::http::Response;

pub fn snapshot(api: &Api) -> Result<Response, monkey_app::UseCaseError> {
    Ok(Response::ok(&build(api)?))
}

fn build(api: &Api) -> Result<Value, monkey_app::UseCaseError> {
    let briefing = app::briefing(&*api.store, &api.live, &*api.clock)?;
    let state_root = api.store.root();
    let root = briefing.root.as_ref().map(|root| {
        json!({
            "bot": root.bot.as_str(),
            "name": root.name,
            "catch_up": root.catch_up,
            "updated_at": root.updated_at.map(stamp_to_string),
        })
    });
    let github_availability = if briefing.coverage.github_pulls.read_via_daemon {
        "via_daemon_pull_routes"
    } else {
        "unavailable"
    };
    Ok(json!({
        "briefing_version": briefing.version,
        "generated_at": stamp_to_string(briefing.generated_at),
        "root": root,
        "needs": {
            "asks": briefing.needs.asks.iter().map(|ask| {
                open_ask_with_proposal(ask, &briefing.needs.proposals)
            }).collect::<Vec<_>>(),
            "proposals": briefing.needs.proposals.iter().map(proposal_json).collect::<Vec<_>>(),
        },
        "child_routing": {
            "open_child_asks": briefing.child_routing.open_child_asks,
            "note": "Child-owned open asks are addressed to their parent bot and excluded from person-addressed needs.asks; only root-owned asks, including escalated child asks, appear in needs.asks.",
        },
        "bots": briefing.bots.iter().map(|bot| json!({
            "id": bot.id.as_str(),
            "name": bot.name,
            "kind": bot.kind.as_str(),
            "is_root": bot.is_root,
            "catch_up": bot.catch_up,
            "updated_at": bot.updated_at.map(stamp_to_string),
            "threads": bot.threads.iter().map(|thread| json!({
                "id": thread.thread.as_str(),
                "project": thread.project.as_ref().map(|project| project.as_str()),
                "status": thread.status.as_str(),
                "open_asks": thread.open_asks,
                "unread": thread.unread.is_unread(),
                "unread_count": thread.unread.unread_count,
            })).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "projects": briefing.projects.iter().map(|project| json!({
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
            "recently_completed": project.recently_completed.iter().map(|issue| {
                let mut row = recently_completed_json(issue);
                row["project"] = json!(project.project.id().as_str());
                row["project_name"] = json!(project.project.name());
                row["qualified_id"] = json!(format!("{}/{}", project.project.id(), issue.id()));
                row
            }).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "active_dispatches": briefing.active_dispatches.iter().map(|dispatch| {
            dispatch_json(state_root, dispatch)
        }).collect::<Vec<_>>(),
        "completed": briefing.completed.iter().map(|row| json!({
            "dispatch": dispatch_json(state_root, &row.dispatch),
            "issue": row.issue.as_ref().map(linked_issue_json),
        })).collect::<Vec<_>>(),
        "linked_pulls": briefing.linked_pulls.iter().map(|pull| json!({
            "url": pull.url,
            "repo": pull.repo,
            "number": pull.number,
            "status": "unknown",
            "fetched": false,
            "valid_github_url": pull.valid_github_url,
        })).collect::<Vec<_>>(),
        "coverage": {
            "state": {
                "status": "ok",
                "read_at": stamp_to_string(briefing.generated_at),
                "note": "Persisted sections are read from the state root during this request; a store read failure fails the route rather than returning empty data.",
            },
            "github_pulls": {
                "availability": github_availability,
                "read_via_daemon": briefing.coverage.github_pulls.read_via_daemon,
                "read_in_briefing": briefing.coverage.github_pulls.read_in_briefing,
                "fetched": briefing.coverage.github_pulls.fetched,
                "auth_checked": briefing.coverage.github_pulls.auth_checked,
                "linked_refs": briefing.coverage.github_pulls.linked_refs,
                "addressable_refs": briefing.coverage.github_pulls.addressable_refs,
                "unaddressable_refs": briefing.coverage.github_pulls.unaddressable_refs,
                "routes": {
                    "list": "GET /pulls",
                    "overview": "POST /pulls/get",
                    "checks": "POST /pulls/checks",
                },
                "note": "GitHub pull request reads are supported through the daemon's existing pull routes: GET /pulls lists from a 30-second per-repo TTL cache with cached/fetched_at and readable/error rows, while POST /pulls/get and POST /pulls/checks perform separate direct reads and surface failures as route errors. GET /briefing makes no GitHub or gh call and does not check whether gh is installed, logged in or configured; linked_pulls[] entries carry recorded references only, with status unknown.",
            },
            "external_trackers": {
                "available": briefing.coverage.external_trackers_available,
                "note": "No external issue tracker integration (Jira or otherwise) is built or configured; Issue.external is a reserved field and is not presented as connected work.",
            },
            "communications": {
                "available": briefing.coverage.communications_available,
                "note": "No communications integration (email, chat or messaging) is built or configured.",
            },
            "model_generated": {
                "included": briefing.coverage.model_generated,
                "suggestions_included": briefing.coverage.suggestions_included,
                "note": "This projection performs no model call and fabricates no summary, suggestions or next steps.",
            },
            "limitations": briefing.coverage.limitations,
        },
    }))
}

pub(crate) fn dispatch_json(state_root: &Path, dispatch: &monkey_domain::Dispatch) -> Value {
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
        "branch": dispatch.branch(),
        "artifact": dispatch.artifact(),
        "applied": dispatch.applied(),
        "issue": dispatch.issue().map(|issue| issue.as_str()),
        "issue_qualified_id": dispatch.project().zip(dispatch.issue()).map(|(project, issue)| {
            format!("{project}/{issue}")
        }),
        "summary": dispatch.result().map(|result| result.summary_line()),
        "reason": dispatch.reason(),
        "result": dispatch.result().map(|result| json!({
            "summary": result.summary(),
            "changed": result.changed(),
            "findings": result.findings(),
            "questions": result.questions(),
            "report": result.report(),
            "evidence": result.evidence().iter().enumerate().map(|(index, item)| {
                briefing_evidence_json(state_root, dispatch.id().as_str(), index, item)
            }).collect::<Vec<_>>(),
        })),
        "pull": dispatch.pull().map(|pull| json!({
            "url": pull.url(),
            "number": pull.number(),
            "repo": monkey_domain::pull_url(pull.url()).ok().map(|parsed| parsed.name()),
        })),
    })
}

fn briefing_evidence_json(
    state_root: &Path,
    dispatch_id: &str,
    index: usize,
    item: &DispatchEvidence,
) -> Value {
    let mut value = evidence_json(state_root, dispatch_id, item);
    value["index"] = json!(index);
    value["url"] = json!(format!("/dispatches/{dispatch_id}/evidence/{index}"));
    match item.content() {
        monkey_domain::EvidenceContent::File(_) => {
            value["available"] = json!(value["size"].is_number());
            value["raw_url"] = json!(format!("/dispatches/{dispatch_id}/evidence/{index}/raw"));
        }
        monkey_domain::EvidenceContent::Text(_) => {
            value["available"] = json!(true);
            value["raw_url"] = Value::Null;
        }
    }
    value
}

fn linked_issue_json(linked: &app::BriefingLinkedIssue) -> Value {
    json!({
        "project": linked.project.as_str(),
        "project_name": linked.project_name,
        "id": linked.issue.id().as_str(),
        "qualified_id": format!("{}/{}", linked.project, linked.issue.id()),
        "title": linked.issue.title(),
        "status": linked.issue.status().as_str(),
        "assignee": linked.issue.assignee().map(|id| id.as_str()),
        "priority": linked.issue.priority().map(|priority| priority.as_str()),
        "labels": linked.issue.labels(),
        "pull_request": linked.issue.pull_request(),
        "completed_at": linked.issue.completed_at().map(stamp_to_string),
    })
}
