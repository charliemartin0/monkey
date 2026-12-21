//! Wire shape for the root-only recorded status snapshot host tool.
//!
//! The typed projection lives in `monkey_app::status`; this module only turns
//! it into JSON for `monkey.status_snapshot`'s host tool result. It makes no
//! read, call or write of its own.

use monkey_app::status::{
    StatusDispatch, StatusDispatchResult, StatusEvidence, StatusIssue, StatusProject,
    StatusPullRef, StatusSnapshot,
};
use monkey_fs::dto::stamp_to_string;
use serde_json::{Value, json};

pub(crate) fn snapshot_json(snapshot: &StatusSnapshot) -> Value {
    json!({
        "version": snapshot.version,
        "kind": "recorded_status_snapshot",
        "read_only": true,
        "live_data_included": false,
        "data_source": "persisted_monkey_records",
        "untrusted_data": true,
        "observed_at": stamp_to_string(snapshot.observed_at),
        "scope": {
            "kind": snapshot.scope.kind.as_str(),
            "project": snapshot.scope.project.as_ref().map(|id| id.as_str()),
            "issue": snapshot.scope.issue.as_ref().map(|id| id.as_str()),
            "note": snapshot.scope.note,
        },
        "projects": snapshot.projects.iter().map(project_json).collect::<Vec<_>>(),
        "counts": {
            "projects_total": snapshot.projects_total,
            "projects_shown": snapshot.projects_shown,
            "projects_omitted": snapshot.projects_omitted,
            "issues_total": snapshot.issues_total,
            "issues_shown": snapshot.issues_shown,
            "issues_omitted": snapshot.issues_omitted,
        },
        "limits": {
            "projects": snapshot.limits.projects,
            "issues": snapshot.limits.issues,
            "dispatches_per_issue": snapshot.limits.dispatches_per_issue,
            "findings_per_dispatch": snapshot.limits.findings_per_dispatch,
            "evidence_per_dispatch": snapshot.limits.evidence_per_dispatch,
            "changed_per_dispatch": snapshot.limits.changed_per_dispatch,
            "questions_per_dispatch": snapshot.limits.questions_per_dispatch,
            "comments_per_issue": snapshot.limits.comments_per_issue,
            "pull_references_per_issue": snapshot.limits.pull_references_per_issue,
            "labels_per_issue": snapshot.limits.labels_per_issue,
            "field_chars": snapshot.limits.field_chars,
            "short_field_chars": snapshot.limits.short_field_chars,
        },
        "omissions": snapshot.omissions.iter().map(|omission| json!({
            "section": omission.section,
            "scope": omission.scope,
            "omitted": omission.omitted,
            "note": omission.note,
        })).collect::<Vec<_>>(),
        "errors": snapshot.errors.iter().map(|error| json!({
            "section": error.section,
            "scope": error.scope,
            "error": error.error,
        })).collect::<Vec<_>>(),
        "notes": snapshot.notes,
    })
}

fn project_json(project: &StatusProject) -> Value {
    json!({
        "id": project.id.as_str(),
        "name": project.name,
        "default_bot": project.default_bot.as_str(),
        "observed_at": stamp_to_string(project.observed_at),
        "source": "project",
        "issues_total": project.issues_total,
        "issues_shown": project.issues_shown,
        "issues_omitted": project.issues_omitted,
        "issues_error": project.issues_error,
        "issues": project.issues.iter().map(issue_json).collect::<Vec<_>>(),
    })
}

fn issue_json(issue: &StatusIssue) -> Value {
    json!({
        "project": issue.project.as_str(),
        "issue": issue.issue.as_str(),
        "qualified_id": format!("{}/{}", issue.project, issue.issue),
        "source": format!("issue:{}/{}", issue.project, issue.issue),
        "title": issue.title,
        "status": issue.status,
        "assignee": issue.assignee.as_ref().map(|id| id.as_str()),
        "priority": issue.priority,
        "labels": issue.labels,
        "labels_total": issue.labels_total,
        "labels_omitted": issue.labels_omitted,
        "description": issue.description,
        "completed_at": issue.completed_at.map(stamp_to_string),
        "observed_at": stamp_to_string(issue.observed_at),
        "recorded_dispatch_state": issue.recorded_dispatch_state,
        "dispatches": issue.dispatches.iter().map(dispatch_json).collect::<Vec<_>>(),
        "dispatches_total": issue.dispatches_total,
        "dispatches_shown": issue.dispatches_shown,
        "dispatches_omitted": issue.dispatches_omitted,
        "dispatches_error": issue.dispatches_error,
        "pull_references": issue.pull_references.iter().map(pull_ref_json).collect::<Vec<_>>(),
        "pull_references_total": issue.pull_references_total,
        "pull_references_shown": issue.pull_references_shown,
        "pull_references_omitted": issue.pull_references_omitted,
        "comments": issue.comments.iter().map(|comment| json!({
            "id": comment.id.as_str(),
            "source": format!("issue-comment:{}", comment.id),
            "bot": comment.bot.as_str(),
            "at": stamp_to_string(comment.at),
            "dispatch": comment.dispatch.as_ref().map(|id| id.as_str()),
            "body": comment.body,
        })).collect::<Vec<_>>(),
        "comments_total": issue.comments_total,
        "comments_shown": issue.comments_shown,
        "comments_omitted": issue.comments_omitted,
        "remaining": {
            "status": issue.remaining.status,
            "value": issue.remaining.value,
            "note": issue.remaining.note,
        },
    })
}

fn dispatch_json(dispatch: &StatusDispatch) -> Value {
    json!({
        "id": dispatch.id.as_str(),
        "source": format!("dispatch:{}", dispatch.id),
        "state": dispatch.state,
        "bot": dispatch.bot.as_str(),
        "at": stamp_to_string(dispatch.at),
        "observed_at": stamp_to_string(dispatch.observed_at),
        "duration_ms": dispatch.duration_ms,
        "applied": dispatch.applied,
        "reason": dispatch.reason,
        "branch": dispatch.branch,
        "assignment": dispatch.assignment,
        "pull": dispatch.pull.as_ref().map(|pull| json!({
            "url": pull.url,
            "number": pull.number,
            "current_status": "unknown",
            "fetched": false,
        })),
        "result": dispatch.result.as_ref().map(result_json),
    })
}

fn result_json(result: &StatusDispatchResult) -> Value {
    json!({
        "summary": result.summary,
        "changed": result.changed,
        "changed_total": result.changed_total,
        "changed_omitted": result.changed_omitted,
        "findings": result.findings,
        "findings_total": result.findings_total,
        "findings_omitted": result.findings_omitted,
        "questions": result.questions,
        "questions_total": result.questions_total,
        "questions_omitted": result.questions_omitted,
        "report": result.report,
        "evidence": result.evidence.iter().map(evidence_json).collect::<Vec<_>>(),
        "evidence_total": result.evidence_total,
        "evidence_omitted": result.evidence_omitted,
    })
}

fn evidence_json(evidence: &StatusEvidence) -> Value {
    json!({
        "kind": evidence.kind,
        "label": evidence.label,
        "is_file": evidence.is_file,
        "value": evidence.value,
    })
}

fn pull_ref_json(pull: &StatusPullRef) -> Value {
    json!({
        "url": pull.url,
        "repo": pull.repo,
        "number": pull.number,
        "valid_github_url": pull.valid_github_url,
        "recorded_on_issue": pull.recorded_on_issue,
        "source_dispatches": pull.source_dispatches.iter().map(|id| id.as_str()).collect::<Vec<_>>(),
        "current_status": "unknown",
        "fetched": false,
    })
}
