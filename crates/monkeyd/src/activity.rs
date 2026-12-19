//! `GET /activity`: one cheap, read-only snapshot for a polling TUI.
//!
//! Every section is a translation of a projection the daemon already keeps:
//! `home()` for the roster and recently completed issues, the live projection
//! for works in flight, the dispatch registry for in-flight progress, the
//! child-question read model, open asks, and routine records. No `gh`
//! subprocess runs and no engine is spawned; engine states come from the
//! daemon's cached probe registry (60 s TTL), never a fresh probe per poll.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use monkey_app::use_cases;
use monkey_domain::{Role, Timestamp};
use monkey_fs::dto::stamp_to_string;
use serde_json::{Value, json};

use crate::api::Api;
use monkey_app::EngineKind;

use crate::engine::EngineRegistry;
use crate::http::Response;

/// How many dispatches one bot may show in the snapshot, active first.
const DISPATCHES_PER_BOT: usize = 25;
/// How many routine records the snapshot carries, newest run first.
const ROUTINES_LIMIT: usize = 25;
/// How many routine wake-up entries the snapshot carries, newest first.
const RECENT_WAKES_LIMIT: usize = 25;
/// The probe cache TTL the daemon's registry uses.
const PROBE_TTL_SECS: u64 = 60;

static STARTED: OnceLock<Instant> = OnceLock::new();
static FALLBACK_REGISTRIES: OnceLock<Mutex<HashMap<PathBuf, Arc<EngineRegistry>>>> = OnceLock::new();

/// Records when the daemon started, for `health.uptime_ms`. `serve` calls it.
pub fn mark_started() {
    let _ = STARTED.set(Instant::now());
}

fn started() -> Instant {
    *STARTED.get_or_init(Instant::now)
}

/// The snapshot route's answer.
pub fn snapshot(api: &Api) -> Result<Response, monkey_app::UseCaseError> {
    Ok(Response::ok(&build(api)?))
}

fn build(api: &Api) -> Result<Value, monkey_app::UseCaseError> {
    let store: &dyn monkey_app::ProjectStore = &*api.store;
    let now = api.clock.now();
    let home = use_cases::home(store, &api.live)?;
    let bots = use_cases::bots(store)?;
    let open = use_cases::open_asks(store)?;

    let mut proposals: HashMap<String, Vec<monkey_domain::Proposal>> = HashMap::new();
    for item in &open {
        if !proposals.contains_key(item.bot.as_str()) {
            proposals.insert(item.bot.as_str().to_string(), store.proposals(&item.bot)?);
        }
    }
    let ask_row = |item: &use_cases::OpenAsk| {
        crate::api::open_ask_with_proposal(
            item,
            proposals
                .get(item.bot.as_str())
                .map(Vec::as_slice)
                .unwrap_or(&[]),
        )
    };

    let mut works = Vec::new();
    for thread in &home.threads {
        for view in api.live.views(&thread.bot, &thread.thread) {
            if !view.is_live() {
                continue;
            }
            works.push(json!({
                "bot": thread.bot.as_str(),
                "thread": thread.thread.as_str(),
                "project": thread.project.as_ref().map(|project| project.as_str()),
                "status": thread.status.as_str(),
                "kind": if view.work.is_some() { "dispatch" } else { "conversation" },
                "view": crate::api::live_view_json(&view),
            }));
        }
    }

    let mut dispatch_bots: Vec<Value> = Vec::new();
    let mut seen_bots: Vec<&str> = Vec::new();
    let mut push_bot = |bot: &str, name: &str, kind: Option<&str>| {
        let all: Vec<&monkey_domain::Dispatch> = home
            .changed
            .dispatches
            .iter()
            .filter(|dispatch| dispatch.bot().as_str() == bot)
            .collect();
        let total = all.len();
        let mut active: Vec<&monkey_domain::Dispatch> = all
            .iter()
            .copied()
            .filter(|dispatch| !dispatch.state().is_terminal())
            .collect();
        let mut recent: Vec<&monkey_domain::Dispatch> = all
            .iter()
            .copied()
            .filter(|dispatch| dispatch.state().is_terminal())
            .collect();
        active.sort_by_key(|dispatch| std::cmp::Reverse(dispatch.at()));
        recent.sort_by_key(|dispatch| std::cmp::Reverse(dispatch.at()));
        active.truncate(DISPATCHES_PER_BOT);
        recent.truncate(DISPATCHES_PER_BOT.saturating_sub(active.len()));
        dispatch_bots.push(json!({
            "bot": bot,
            "name": name,
            "kind": kind,
            "total": total,
            "active": active.iter().map(|dispatch| dispatch_row(api, dispatch)).collect::<Vec<_>>(),
            "recent": recent.iter().map(|dispatch| dispatch_row(api, dispatch)).collect::<Vec<_>>(),
        }));
    };
    for bot in &bots {
        seen_bots.push(bot.id().as_str());
        push_bot(bot.id().as_str(), bot.name(), Some(bot.kind().as_str()));
    }
    for dispatch in &home.changed.dispatches {
        if !seen_bots.contains(&dispatch.bot().as_str()) {
            seen_bots.push(dispatch.bot().as_str());
            push_bot(dispatch.bot().as_str(), "", None);
        }
    }

    let roster: Vec<Value> = bots
        .iter()
        .map(|bot| {
            let threads: Vec<Value> = home
                .threads
                .iter()
                .filter(|thread| thread.bot == *bot.id())
                .map(|thread| {
                    json!({
                        "id": thread.thread.as_str(),
                        "project": thread.project.as_ref().map(|project| project.as_str()),
                        "status": thread.status.as_str(),
                        "open_asks": thread.open_asks,
                        "unread": thread.unread.is_unread(),
                        "unread_count": thread.unread.unread_count,
                    })
                })
                .collect();
            json!({
                "id": bot.id().as_str(),
                "name": bot.name(),
                "kind": bot.kind().as_str(),
                "is_root": bot.is_root(),
                "threads": threads,
            })
        })
        .collect();

    let pending: Vec<Value> = use_cases::pending_child_questions(store)?
        .iter()
        .map(|question| {
            json!({
                "id": question.id.as_str(),
                "parent_bot": question.parent_bot.as_str(),
                "parent_thread": question.parent_thread.as_str(),
                "origin_bot": question.origin_bot.as_str(),
                "dispatch": question.dispatch.as_ref().map(|id| id.as_str()),
                "thread": question.thread.as_ref().map(|id| id.as_str()),
                "question": question.question,
            })
        })
        .collect();
    let escalations: Vec<Value> = open
        .iter()
        .filter(|item| item.ask.id().as_str().starts_with("child-escalation-"))
        .map(&ask_row)
        .collect();
    let asks: Vec<Value> = open.iter().map(&ask_row).collect();

    let mut routines: Vec<(Option<u64>, String, String, Value)> = Vec::new();
    for project in store.projects()? {
        for routine in store.routines(project.id())? {
            let last_run = routine.last_run().map(|at| at.millis());
            let next_run = last_run.map(|last| {
                last.saturating_add(routine.every().as_millis() as u64)
            });
            let row = json!({
                "project": project.id().as_str(),
                "project_name": project.name(),
                "name": routine.name(),
                "prompt": routine.prompt(),
                "every_secs": routine.every().as_secs(),
                "enabled": routine.enabled(),
                "due": routine.is_due(now),
                "last_run_ms": last_run,
                "last_run_at": routine.last_run().map(stamp_to_string),
                "next_run_ms": next_run,
            });
            routines.push((
                last_run,
                project.id().as_str().to_string(),
                routine.name().to_string(),
                row,
            ));
        }
    }
    routines.sort_by(|left, right| {
        right
            .0
            .cmp(&left.0)
            .then_with(|| left.1.cmp(&right.1))
            .then_with(|| left.2.cmp(&right.2))
    });
    routines.truncate(ROUTINES_LIMIT);

    let mut wakes: Vec<(u64, Value)> = Vec::new();
    for named in store.threads()? {
        let Some(project) = &named.project else {
            continue;
        };
        let project_routines = store.routines(project)?;
        let record = store.thread(&named.bot, &named.thread)?;
        for entry in record.entries() {
            if entry.role() != Role::Routine
                || entry.work().is_some()
                || entry.work_state().is_some()
                || entry.dispatch_result().is_some()
            {
                continue;
            }
            let text = entry.text();
            let routine = project_routines
                .iter()
                .find(|routine| routine.prompt() == text)
                .map(|routine| routine.name().to_string());
            wakes.push((
                entry.at().millis(),
                json!({
                    "project": project.as_str(),
                    "bot": named.bot.as_str(),
                    "thread": named.thread.as_str(),
                    "entry": entry.id().as_str(),
                    "at": stamp_to_string(entry.at()),
                    "routine": routine,
                    "prompt": text,
                }),
            ));
        }
    }
    wakes.sort_by_key(|wake| std::cmp::Reverse(wake.0));
    wakes.truncate(RECENT_WAKES_LIMIT);

    let mut completed: Vec<(String, Value)> = Vec::new();
    for project in &home.projects {
        for issue in &project.recently_completed {
            let mut row = crate::api::recently_completed_json(issue);
            row["project"] = json!(project.project.id().as_str());
            row["project_name"] = json!(project.project.name());
            row["qualified_id"] = json!(format!("{}/{}", project.project.id(), issue.id()));
            let order = issue
                .completed_at()
                .map(|at| at.millis().to_string())
                .unwrap_or_default();
            completed.push((order, row));
        }
    }
    completed.sort_by_key(|row| std::cmp::Reverse(row.0.clone()));

    Ok(json!({
        "snapshot_version": 1,
        "generated_at": stamp_to_string(now),
        "health": health_json(api, now),
        "roster": { "bots": roster },
        "works": works,
        "dispatches": {
            "per_bot_limit": DISPATCHES_PER_BOT,
            "bots": dispatch_bots,
        },
        "questions": {
            "pending_child_questions": pending,
            "open_escalations": escalations,
        },
        "asks": { "open": asks },
        "routines": {
            "run_history_stored": false,
            "note": "Routine records keep only last_run_ms; per-run history is not stored. Each row carries the last run and the next due time, and recent_wakes lists routine wake-up entries found in project threads (role routine, no work).",
            "limit": ROUTINES_LIMIT,
            "routines": routines.into_iter().map(|(_, _, _, row)| row).collect::<Vec<_>>(),
            "recent_wakes": wakes.into_iter().map(|(_, row)| row).collect::<Vec<_>>(),
        },
        "recently_completed": completed.into_iter().map(|(_, row)| row).collect::<Vec<_>>(),
    }))
}

fn dispatch_row(api: &Api, dispatch: &monkey_domain::Dispatch) -> Value {
    let progress = if dispatch.state().is_terminal() {
        None
    } else {
        api.dispatches.progress(dispatch.id().as_str())
    };
    json!({
        "id": dispatch.id().as_str(),
        "bot": dispatch.bot().as_str(),
        "thread": dispatch.thread().map(|thread| thread.as_str()),
        "project": dispatch.project().map(|project| project.as_str()),
        "assignment": dispatch.assignment(),
        "state": dispatch.state().as_str(),
        "at": stamp_to_string(dispatch.at()),
        "duration_ms": dispatch.duration_ms(),
        "branch": dispatch.branch(),
        "cost": dispatch.cost(),
        "summary": dispatch.result().map(|result| result.summary_line()),
        "reason": dispatch.reason(),
        "issue": dispatch.issue().map(|issue| issue.as_str()),
        "issue_qualified_id": dispatch
            .project()
            .zip(dispatch.issue())
            .map(|(project, issue)| format!("{project}/{issue}")),
        "applied": dispatch.applied(),
        "pull": dispatch.pull().map(|pull| json!({
            "url": pull.url(),
            "number": pull.number(),
        })),
        "progress": progress.map(|progress| json!({
            "text": progress.text,
            "tools": progress.tools.iter().map(|tool| json!({
                "call": tool.call,
                "name": tool.name,
            })).collect::<Vec<_>>(),
        })),
    })
}

fn health_json(api: &Api, now: Timestamp) -> Value {
    let root = api.store.root();
    let uptime_ms = started().elapsed().as_millis() as u64;
    let started_at = Timestamp::from_millis(now.millis().saturating_sub(uptime_ms));
    let (selected, config_error) = match crate::config::EngineConfig::load(root) {
        Ok(section) => (section.map(|section| section.kind), None),
        Err(error) => (None, Some(error.to_string())),
    };
    let managed = crate::onboarding::is_managed(root);
    let omp_version_status = api
        .binding
        .as_ref()
        .map(|binding| binding.version().as_str())
        .unwrap_or("unchecked");
    let probes = engine_probes(api);
    let states: Vec<Value> = probes
        .iter()
        .map(|(kind, probe)| {
            json!({
                "kind": kind.as_str(),
                "label": kind.label(),
                "selected": selected == Some(*kind),
                "status": probe.status.as_str(),
                "version": probe.version,
                "detail": probe.detail,
            })
        })
        .collect();
    json!({
        "version": env!("CARGO_PKG_VERSION"),
        "uptime_ms": uptime_ms,
        "started_at": stamp_to_string(started_at),
        "live_turns": api.live.running(),
        "engine": {
            "selected": selected.map(EngineKind::as_str),
            "managed": managed,
            "omp_version_status": omp_version_status,
            "probe_ttl_secs": PROBE_TTL_SECS,
            "config_error": config_error,
            "states": states,
        },
    })
}

fn engine_probes(api: &Api) -> Vec<(EngineKind, crate::engine::Probe)> {
    if let Some(probes) = api.dispatches.engine_probes() {
        return probes;
    }
    let root = api.store.root().to_path_buf();
    let registries = FALLBACK_REGISTRIES.get_or_init(|| Mutex::new(HashMap::new()));
    let registry = {
        let mut known = registries.lock().unwrap_or_else(|error| error.into_inner());
        Arc::clone(
            known
                .entry(root.clone())
                .or_insert_with(|| Arc::new(EngineRegistry::new(&root))),
        )
    };
    registry.probes()
}
