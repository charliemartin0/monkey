//! Grounded root briefing: one read-only projection for the person's home.
//!
//! It draws only from persisted records (`home`, `open_asks`, projects,
//! issues and dispatches with their typed results). It performs no GitHub or
//! `gh` call, no model call, invents no suggestions or next steps, mutates no
//! state, and keeps child-owned asks routed to their parent bot.

use std::collections::{HashMap, HashSet};

use monkey_domain::{BotKind, Dispatch, DispatchState, Id, Issue, Project, Proposal, Timestamp};

use crate::ports::{Clock, ProjectStore, ThreadUnread, UseCaseError};
use crate::{Activity, Live, use_cases};

/// The briefing contract version.
pub const VERSION: u32 = 1;
/// Most non-terminal dispatches carried in the briefing.
pub const ACTIVE_DISPATCH_LIMIT: usize = 25;
/// Most settled dispatches with results carried in the briefing.
pub const COMPLETED_LIMIT: usize = 25;

#[derive(Debug, Clone, PartialEq)]
pub struct Briefing {
    pub version: u32,
    pub generated_at: Timestamp,
    pub root: Option<BriefingRoot>,
    pub needs: BriefingNeeds,
    pub child_routing: ChildRouting,
    pub bots: Vec<BriefingBot>,
    pub projects: Vec<BriefingProject>,
    pub active_dispatches: Vec<Dispatch>,
    pub completed: Vec<BriefingCompleted>,
    pub linked_pulls: Vec<LinkedPullRef>,
    pub coverage: BriefingCoverage,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BriefingRoot {
    pub bot: Id,
    pub name: String,
    pub catch_up: String,
    pub updated_at: Option<Timestamp>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BriefingNeeds {
    /// Root-owned open asks only: person-addressed questions, including
    /// escalations. Child-owned asks stay routed to their parent.
    pub asks: Vec<use_cases::OpenAsk>,
    pub proposals: Vec<Proposal>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChildRouting {
    /// Open asks on non-root bot threads, addressed to their parent bot and
    /// deliberately absent from `needs.asks` until escalated to the root.
    pub open_child_asks: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BriefingBot {
    pub id: Id,
    pub name: String,
    pub kind: BotKind,
    pub is_root: bool,
    pub catch_up: String,
    pub updated_at: Option<Timestamp>,
    pub threads: Vec<BriefingThread>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BriefingThread {
    pub thread: Id,
    pub project: Option<Id>,
    pub status: Activity,
    pub open_asks: usize,
    pub unread: ThreadUnread,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BriefingProject {
    pub project: Project,
    pub issues: Vec<BriefingIssue>,
    pub recently_completed: Vec<Issue>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BriefingIssue {
    pub issue: Issue,
    pub dispatch_running: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BriefingCompleted {
    pub dispatch: Dispatch,
    pub issue: Option<BriefingLinkedIssue>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BriefingLinkedIssue {
    pub project: Id,
    pub project_name: String,
    pub issue: Issue,
}

/// A recorded pull request reference from an issue or dispatch. It is never
/// fetched here: current state, draft flag and checks stay unknown until a
/// consumer reads the existing pull routes.
#[derive(Debug, Clone, PartialEq)]
pub struct LinkedPullRef {
    /// The canonical GitHub pull request URL, or the raw recorded string when
    /// it is not a valid GitHub pull request URL.
    pub url: String,
    pub repo: Option<String>,
    pub number: Option<u64>,
    pub valid_github_url: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BriefingCoverage {
    pub github_pulls: GitHubPullCoverage,
    pub external_trackers_available: bool,
    pub communications_available: bool,
    pub model_generated: bool,
    pub suggestions_included: bool,
    pub limitations: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GitHubPullCoverage {
    /// GitHub pull reads are supported through the daemon's existing pull
    /// routes, not fetched by this projection.
    pub read_via_daemon: bool,
    pub read_in_briefing: bool,
    pub fetched: bool,
    /// No check of the machine's gh installation, login or token is made.
    pub auth_checked: bool,
    pub linked_refs: usize,
    pub addressable_refs: usize,
    pub unaddressable_refs: usize,
}

/// Builds the root briefing from persisted state only. Store failures
/// propagate as errors so a failed read is never returned as empty data.
pub fn briefing(
    store: &dyn ProjectStore,
    live: &Live,
    clock: &dyn Clock,
) -> Result<Briefing, UseCaseError> {
    let generated_at = clock.now();
    let home = use_cases::home(store, live)?;
    let bots = use_cases::bots(store)?;

    let root_bot = bots.iter().find(|bot| bot.is_root()).cloned();
    let root_line = root_bot
        .as_ref()
        .and_then(|bot| home.root.as_ref().filter(|root| root.bot == *bot.id()));
    let root = root_bot.as_ref().map(|bot| BriefingRoot {
        bot: bot.id().clone(),
        name: bot.name().to_string(),
        catch_up: root_line
            .map(|root| root.catch_up.clone())
            .unwrap_or_default(),
        updated_at: root_line.and_then(|root| root.updated_at),
    });

    let needs = BriefingNeeds {
        asks: home.needs.asks.clone(),
        proposals: home.needs.proposals.clone(),
    };

    let mut child_open_asks = 0;
    for named in store.threads()? {
        if bots
            .iter()
            .any(|bot| bot.is_root() && bot.id() == &named.bot)
        {
            continue;
        }
        child_open_asks += store
            .asks(&named.bot, &named.thread)?
            .iter()
            .filter(|ask| ask.resolution().is_open())
            .count();
    }
    let child_routing = ChildRouting {
        open_child_asks: child_open_asks,
    };

    let bot_rows = bots
        .iter()
        .map(|bot| {
            let known = home
                .changed
                .bots
                .iter()
                .find(|row| row.bot == *bot.id());
            let (catch_up, updated_at) = if bot.is_root() {
                (
                    root.as_ref()
                        .map(|root| root.catch_up.clone())
                        .unwrap_or_default(),
                    root.as_ref().and_then(|root| root.updated_at),
                )
            } else {
                (
                    known.map(|row| row.catch_up.clone()).unwrap_or_default(),
                    known.and_then(|row| row.updated_at),
                )
            };
            let threads = home
                .threads
                .iter()
                .filter(|row| row.bot == *bot.id())
                .map(|row| BriefingThread {
                    thread: row.thread.clone(),
                    project: row.project.clone(),
                    status: row.status,
                    open_asks: row.open_asks,
                    unread: row.unread,
                })
                .collect();
            BriefingBot {
                id: bot.id().clone(),
                name: bot.name().to_string(),
                kind: bot.kind(),
                is_root: bot.is_root(),
                catch_up,
                updated_at,
                threads,
            }
        })
        .collect();

    let projects: Vec<BriefingProject> = home
        .projects
        .iter()
        .map(|project| BriefingProject {
            project: project.project.clone(),
            issues: project
                .issues
                .iter()
                .map(|row| BriefingIssue {
                    issue: row.issue.clone(),
                    dispatch_running: row.dispatch_running,
                })
                .collect(),
            recently_completed: project.recently_completed.clone(),
        })
        .collect();

    let mut all_issues: HashMap<(Id, Id), BriefingLinkedIssue> = HashMap::new();
    for project in &home.projects {
        for issue in store.issues(project.project.id())? {
            all_issues.insert(
                (project.project.id().clone(), issue.id().clone()),
                BriefingLinkedIssue {
                    project: project.project.id().clone(),
                    project_name: project.project.name().to_string(),
                    issue,
                },
            );
        }
    }

    let mut dispatches = home.changed.dispatches.clone();
    dispatches.sort_by(|left, right| {
        right
            .at()
            .cmp(&left.at())
            .then_with(|| left.id().cmp(right.id()))
    });
    let mut active_dispatches: Vec<Dispatch> = dispatches
        .iter()
        .filter(|dispatch| !dispatch.state().is_terminal())
        .cloned()
        .collect();
    active_dispatches.truncate(ACTIVE_DISPATCH_LIMIT);
    let completed: Vec<BriefingCompleted> = dispatches
        .iter()
        .filter(|dispatch| dispatch.state() == DispatchState::Settled)
        .take(COMPLETED_LIMIT)
        .map(|dispatch| {
            let issue = dispatch
                .project()
                .zip(dispatch.issue())
                .and_then(|(project, issue)| {
                    all_issues.get(&(project.clone(), issue.clone())).cloned()
                });
            BriefingCompleted {
                dispatch: dispatch.clone(),
                issue,
            }
        })
        .collect();

    let mut urls: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for project in &projects {
        for row in &project.issues {
            if let Some(url) = row.issue.pull_request() {
                collect_pull_url(&mut urls, &mut seen, url);
            }
        }
        for issue in &project.recently_completed {
            if let Some(url) = issue.pull_request() {
                collect_pull_url(&mut urls, &mut seen, url);
            }
        }
    }
    for dispatch in &active_dispatches {
        if let Some(pull) = dispatch.pull() {
            collect_pull_url(&mut urls, &mut seen, pull.url());
        }
    }
    for row in &completed {
        if let Some(url) = row
            .issue
            .as_ref()
            .and_then(|linked| linked.issue.pull_request())
        {
            collect_pull_url(&mut urls, &mut seen, url);
        }
        if let Some(pull) = row.dispatch.pull() {
            collect_pull_url(&mut urls, &mut seen, pull.url());
        }
    }

    let linked_pulls: Vec<LinkedPullRef> = urls
        .into_iter()
        .map(|url| match monkey_domain::pull_url(&url) {
            Ok(parsed) => LinkedPullRef {
                url: parsed.url().to_string(),
                repo: Some(parsed.name()),
                number: Some(parsed.number()),
                valid_github_url: true,
            },
            Err(_) => LinkedPullRef {
                url,
                repo: None,
                number: None,
                valid_github_url: false,
            },
        })
        .collect();
    let addressable_refs = linked_pulls
        .iter()
        .filter(|pull| pull.valid_github_url)
        .count();
    let unaddressable_refs = linked_pulls.len().saturating_sub(addressable_refs);

    let coverage = BriefingCoverage {
        github_pulls: GitHubPullCoverage {
            read_via_daemon: true,
            read_in_briefing: false,
            fetched: false,
            auth_checked: false,
            linked_refs: linked_pulls.len(),
            addressable_refs,
            unaddressable_refs,
        },
        external_trackers_available: false,
        communications_available: false,
        model_generated: false,
        suggestions_included: false,
        limitations: vec![
            "No model-generated summary, suggestions or next steps: this projection carries persisted Monkey records only.".to_string(),
            "GET /briefing performs no GitHub or gh call and does not check whether gh is installed, logged in or configured. linked_pulls[] carries recorded references with status unknown; read current pull state, draft flag and checks through the daemon's existing pull routes: GET /pulls lists with a 30-second per-repo TTL cache and fetched_at/cached plus readable/error rows, while POST /pulls/get and POST /pulls/checks perform direct reads and surface failures as route errors.".to_string(),
            "A dispatch's `pull` is only the draft link recorded when it settled, not current PR state, and settlement does not mark changes applied, a pull request ready, or a pull request merged.".to_string(),
            "Child-owned open asks are routed to their parent bot and excluded from needs.asks; only root-owned asks, including escalated child asks, are person-addressed.".to_string(),
            "No external issue tracker or communications integration is built or configured (Jira or otherwise); nothing is asserted about GitHub CLI authentication.".to_string(),
            "Issue.external is a reserved field and is not presented as connected work.".to_string(),
            "Live streaming turn progress is not included; /activity and the thread live route expose in-flight engine progress.".to_string(),
            "Completed work is capped at 25 newest settled dispatches, active dispatches at 25 newest non-terminal dispatches, and recently completed issues keep the home projection's 10-per-project cap; linked_pulls[] is derived from those briefing sections and adds no fetch.".to_string(),
            "Valid GitHub pull request URLs in linked_pulls[] are canonicalized; invalid recorded references are kept with valid_github_url:false and are not addressable by the pull routes.".to_string(),
        ],
    };

    Ok(Briefing {
        version: VERSION,
        generated_at,
        root,
        needs,
        child_routing,
        bots: bot_rows,
        projects,
        active_dispatches,
        completed,
        linked_pulls,
        coverage,
    })
}

fn collect_pull_url(urls: &mut Vec<String>, seen: &mut HashSet<String>, raw: &str) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return;
    }
    let canonical = monkey_domain::pull_url(trimmed)
        .map(|pull| pull.url().to_string())
        .unwrap_or_else(|_| trimmed.to_string());
    if seen.insert(canonical.clone()) {
        urls.push(canonical);
    }
}
