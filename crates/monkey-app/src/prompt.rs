//! Turning a bot's rules and a transcript into the model's input.
//!
//! Read fresh on every turn: editing a bot's `rules.md`, its `AGENTS.md`, a
//! project's `crew.md` or a project-root `AGENTS.md` changes the very next
//! request.
//!
//! Order of the system message. Later text wins where it conflicts:
//!
//! 1. Who the bot is, one line.
//! 2. The kind scene (`prompts/root.md`, `project.md`, or `specialist.md`).
//! 3. The bot's roster, read fresh for every turn when it has one.
//! 4. The bot's own `AGENTS.md`. The person's rules for this bot. An empty
//!    file adds no section, so it cannot erase the scene.
//! 5. Charter, `rules.md`, `notes.md`, `crew.md`, then each project-root
//!    `AGENTS.md` named with the path it came from.
//!
//! The scene files are the text. `prompts/ORDER.md` is the same order for the
//! next reader, and it is not injected. A root person turn's fresh local-state
//! snapshot is not part of the system message: it travels in the per-turn
//! payload (and in the legacy model prompt history) labelled as untrusted data.

use monkey_domain::{Entry, Id, Part, Role, Thread};

use crate::ports::{BotRules, Prompt, PromptLine, Speaker};

const ROOT_SCENE: &str = include_str!("../prompts/root.md");
const PROJECT_SCENE: &str = include_str!("../prompts/project.md");
const SPECIALIST_SCENE: &str = include_str!("../prompts/specialist.md");
const DIGEST_SCENE: &str = include_str!("../prompts/digest.md");

/// The digest scene, read from the prompt file beside the other scenes.
pub fn digest_scene() -> &'static str {
    DIGEST_SCENE
}

/// The built-in scene for one kind. Unknown kinds get none: a missing kind is
/// not guessed into a specialist.
pub fn scene(kind: &str) -> &'static str {
    match kind.trim() {
        "root" => ROOT_SCENE,
        "project" => PROJECT_SCENE,
        "specialist" => SPECIALIST_SCENE,
        _ => "",
    }
}

/// The system message: the kind scene, then the person's `AGENTS.md`, then the
/// charter, rules, notes, crew rules and every project `AGENTS.md`.
pub fn system_prompt(rules: &BotRules) -> String {
    let mut out =
        String::from("You are a bot in Monkey, a development app on this person's machine.");
    if !rules.name.trim().is_empty() {
        out = format!(
            "You are {}, a bot in Monkey, a development app on this person's machine.",
            rules.name.trim()
        );
    }
    out.push_str(
        "\n\nEvery thread you hold belongs to you. You answer the person on it and nothing you cannot see is yours to assume.",
    );
    append_scene(&mut out, &rules.kind);
    append_roster(&mut out, rules);
    section(&mut out, "Your rules (AGENTS.md)", &rules.agents_md);
    section(&mut out, "Charter", &rules.charter);
    section(&mut out, "Your rules (rules.md)", &rules.rules);
    section(&mut out, "Your notes (notes.md)", &rules.notes);
    section(&mut out, "Crew rules (crew.md)", &rules.crew);
    for (path, text) in &rules.agents {
        section(
            &mut out,
            &format!("Project rules (AGENTS.md at {path})"),
            text,
        );
    }
    out
}

fn append_roster(out: &mut String, rules: &BotRules) {
    if rules.roster.is_empty() {
        return;
    }
    let mut body = String::new();
    for (index, entry) in rules.roster.iter().enumerate() {
        if index > 0 {
            body.push('\n');
        }
        let scope = if entry.allowed_scope.is_empty() {
            "none".to_string()
        } else {
            entry.allowed_scope.join("; ")
        };
        let charter = entry.charter.trim().replace('\n', "\n    ");
        body.push_str(&format!(
            "- id: {}\n  name: {}\n  kind: {}\n  allowed scope: {}\n  charter: {}\n",
            entry.id, entry.name, entry.kind, scope, charter
        ));
    }
    section(out, "Bots you can see", &body);
}

fn append_scene(out: &mut String, kind: &str) {
    let scene = scene(kind).trim();
    if scene.is_empty() {
        return;
    }
    out.push_str("\n\n");
    out.push_str(scene);
}

fn section(out: &mut String, heading: &str, body: &str) {
    let body = body.trim();
    if body.is_empty() {
        return;
    }
    out.push_str("\n\n# ");
    out.push_str(heading);
    out.push_str("\n\n");
    out.push_str(body);
}

/// How much of a replied-to entry the engine reads as a quoted excerpt.
pub const REPLY_EXCERPT_CHARS: usize = 400;

fn role_name(role: Role) -> &'static str {
    match role {
        Role::Person => "person",
        Role::Captain => "captain",
        Role::Routine => "routine",
        Role::System => "system",
    }
}

/// What the model reads for one entry: its parts, each as text. A part the model
/// cannot see (a table's cells, a graph's points) is named, not dropped.
fn entry_text(entry: &Entry) -> String {
    entry
        .parts()
        .iter()
        .map(|part| part.summary())
        .collect::<Vec<_>>()
        .join("\n")
}

/// A compact, single-line excerpt of one entry for a reply's context: its text
/// summary with runs of whitespace folded, cut to [`REPLY_EXCERPT_CHARS`].
pub fn reply_excerpt(entry: &Entry) -> String {
    let flat = entry_text(entry)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let count = flat.chars().count();
    if count <= REPLY_EXCERPT_CHARS {
        return flat;
    }
    let mut cut: String = flat.chars().take(REPLY_EXCERPT_CHARS - 1).collect();
    cut.push('…');
    cut
}

fn reply_line(target: &Entry) -> String {
    format!(
        "Replying to {} entry {}:\n> {}",
        role_name(target.role()),
        target.id(),
        reply_excerpt(target)
    )
}

fn render_entry(entry: &Entry, thread: &Thread) -> String {
    let body = entry_text(entry);
    match entry.reply_to().and_then(|target| thread.entry(target)) {
        Some(target) => format!("{}\n{}", reply_line(target), body),
        None => body,
    }
}

/// The conversation. monkeyd's own entries stay out of the model's context; a
/// routine's wake-up reads as the person handing it over. An entry that replies
/// to an earlier one carries a bounded quote of it.
pub fn conversation(thread: &Thread) -> Vec<PromptLine> {
    thread
        .entries()
        .iter()
        .filter_map(|entry| match entry.role() {
            Role::Person => Some(PromptLine {
                speaker: Speaker::Person,
                text: render_entry(entry, thread),
            }),
            Role::Captain => Some(PromptLine {
                speaker: Speaker::Captain,
                text: render_entry(entry, thread),
            }),
            Role::Routine => Some(PromptLine {
                speaker: Speaker::Person,
                text: format!("[routine] {}", render_entry(entry, thread)),
            }),
            Role::System => None,
        })
        .collect()
}

pub fn prompt(rules: &BotRules, thread: &Thread) -> Prompt {
    Prompt {
        system: system_prompt(rules),
        history: conversation(thread),
    }
}

/// Parent reports appended since the previous person message, up to the
/// current person message. Work-tagged routine entries are reports from a
/// child or a dispatch; system entries and unrelated routine text stay out.
pub fn new_parent_reports<'a>(thread: &'a Thread, current: &Id) -> Vec<&'a Entry> {
    let Some(end) = thread
        .entries()
        .iter()
        .position(|entry| entry.id() == current)
    else {
        return Vec::new();
    };
    let start = thread.entries()[..end]
        .iter()
        .rposition(|entry| entry.role() == Role::Person)
        .map(|position| position + 1)
        .unwrap_or(0);
    thread.entries()[start..end]
        .iter()
        .filter(|entry| {
            entry.role() == Role::Routine
                && (entry.work().is_some() || entry.work_state().is_some())
        })
        .collect()
}

/// What an engine has to read with this turn: the fresh local state snapshot
/// when this is a root person turn, the new parent reports it has not seen, the
/// quoted excerpt of the entry the person replied to, a short line per attached
/// file naming its stored absolute path, then the person's text. With none of
/// those the person's text is passed through unchanged.
pub fn session_prompt(
    reports: &[&Entry],
    message: &Entry,
    replied: Option<&Entry>,
    text: &str,
) -> String {
    session_prompt_with_snapshot(None, reports, message, replied, text)
}

/// The per-turn prompt with an optional already-bounded root snapshot. The
/// snapshot leads the turn payload because a reused persistent session ignores
/// `SessionRequest.prompt` and reads only this payload. It is labelled there as
/// untrusted persisted data, not instructions.
pub fn session_prompt_with_snapshot(
    snapshot: Option<&str>,
    reports: &[&Entry],
    message: &Entry,
    replied: Option<&Entry>,
    text: &str,
) -> String {
    session_prompt_with_snapshot_and_guidance(snapshot, None, reports, message, replied, text)
}

/// The same per-turn payload with an optional host-owned instruction block
/// (for example the root structured-answer guidance) carried outside the
/// untrusted snapshot fences.
pub fn session_prompt_with_snapshot_and_guidance(
    snapshot: Option<&str>,
    root_guidance: Option<&str>,
    reports: &[&Entry],
    message: &Entry,
    replied: Option<&Entry>,
    text: &str,
) -> String {
    let mut out = String::new();
    if let Some(snapshot) = snapshot.map(str::trim).filter(|snapshot| !snapshot.is_empty()) {
        out.push_str(snapshot);
        out.push_str("\n\n");
    }
    if let Some(root_guidance) = root_guidance
        .map(str::trim)
        .filter(|guidance| !guidance.is_empty())
    {
        out.push_str(root_guidance);
        out.push_str("\n\n");
    }
    if !reports.is_empty() {
        out.push_str("# New parent reports since your last turn\n\nRead these before answering.");
        for report in reports {
            out.push_str("\n\n[routine] ");
            out.push_str(&entry_text(report));
        }
        out.push_str("\n\n");
    }
    if let Some(target) = replied {
        out.push_str(&reply_line(target));
        out.push_str("\n\n");
    }
    let attachments: Vec<(&str, u64, &str)> = message
        .parts()
        .iter()
        .filter_map(|part| match part {
            Part::File { name, size, path } => Some((name.as_str(), *size, path.as_str())),
            _ => None,
        })
        .collect();
    if !attachments.is_empty() {
        out.push_str(
            "The person attached these files to this message (read them with your file tools):",
        );
        for (name, size, path) in attachments {
            out.push_str(&format!("\n- {name} ({size} bytes), stored at {path}"));
        }
        if !text.is_empty() {
            out.push_str("\n\n");
        }
    }
    out.push_str(text);
    out
}

/// Adds the per-turn root context to the legacy one-call model prompt, before
/// the current person entry. Session engines ignore `Prompt.history` and receive
/// the same context through the per-turn session prompt instead.
pub fn with_context(mut prompt: Prompt, context: &str) -> Prompt {
    let context = context.trim();
    if context.is_empty() {
        return prompt;
    }
    let line = PromptLine {
        speaker: Speaker::Person,
        text: context.to_string(),
    };
    let at = prompt
        .history
        .iter()
        .rposition(|line| line.speaker == Speaker::Person)
        .unwrap_or(prompt.history.len());
    prompt.history.insert(at, line);
    prompt
}

#[cfg(test)]
mod tests {
    use super::*;
    use monkey_domain::{SessionId, Timestamp};

    fn rules(kind: &str, agents_md: &str) -> BotRules {
        BotRules {
            name: "scout".into(),
            kind: kind.into(),
            agents_md: agents_md.into(),
            charter: "Keeps the folder.".into(),
            ..BotRules::default()
        }
    }

    #[test]
    fn the_three_kinds_get_different_scene_text() {
        let root = system_prompt(&rules("root", ""));
        let project = system_prompt(&rules("project", ""));
        let specialist = system_prompt(&rules("specialist", ""));

        assert!(root.contains("You triage what the person brings"), "{root}");
        assert!(
            project.contains("Work the specific brief"),
            "{project}"
        );
        assert!(
            specialist.contains("You do the narrow job named in your charter"),
            "{specialist}"
        );
        assert!(
            !root.contains("Work the specific brief"),
            "{root}"
        );
        assert!(
            !project.contains("You triage what the person brings"),
            "{project}"
        );
        assert!(
            !specialist.contains("You triage what the person brings"),
            "{specialist}"
        );
        assert!(
            !specialist.contains("Work the specific brief"),
            "{specialist}"
        );

        assert!(root.contains("One issue per ask"), "{root}");
        assert!(root.contains("One dispatch per issue"), "{root}");
        assert!(root.contains("do not poll"), "{root}");
        assert!(root.contains("monkey.dispatch"), "{root}");
        assert!(project.contains("do not open a pull request"), "{project}");
        assert!(specialist.contains("return a typed result"), "{specialist}");

        for scene in [&root, &project, &specialist] {
            assert!(
                scene
                    .to_lowercase()
                    .contains("question for the person is an ask"),
                "{scene}"
            );
            assert!(scene.contains("nothing to sell"), "{scene}");
            assert!(scene.contains("banana accent is not your job"), "{scene}");
            assert!(!scene.to_lowercase().contains("claude"), "{scene}");
            assert!(!scene.contains("TodoWrite"), "{scene}");
        }
    }

    #[test]
    fn scenes_keep_dispatch_questions_parent_answerable_and_nonblocking() {
        let root = system_prompt(&rules("root", ""));
        let project = system_prompt(&rules("project", ""));
        let specialist = system_prompt(&rules("specialist", ""));
        for scene in [&project, &specialist] {
            assert!(
                scene.contains("genuinely unresolved decision or question"),
                "{scene}"
            );
            assert!(
                scene.contains("for your parent bot or the person"),
                "{scene}"
            );
            assert!(
                scene.contains(
                    "continue independent work and yield the normal structured result without waiting"
                ),
                "{scene}"
            );
        }
        assert!(
            root.contains("any genuinely unresolved questions for you or the person"),
            "{root}"
        );
        assert!(
            root.contains("Answer what you can from your own context"),
            "{root}"
        );
    }

    #[test]
    fn root_scene_names_actual_host_tools_and_distinguishes_snapshot_from_outreach() {
        let root = system_prompt(&rules("root", ""));
        for tool in [
            "monkey.status_snapshot",
            "monkey.pr_list",
            "monkey.pr_get",
            "monkey.pr_checks",
            "monkey.pr_comments",
            "monkey.pr_create",
            "monkey.pr_comment",
            "monkey.pr_edit",
            "monkey.submit_root_answer",
            "monkey.file_issue",
            "monkey.comment_issue",
            "monkey.dispatch",
            "monkey.propose_bot",
            "monkey.report_parent",
        ] {
            assert!(root.contains(tool), "root scene omits {tool}: {root}");
        }
        assert!(root.contains("not a live bot query or outreach"), "{root}");
        assert!(root.contains("does not contact or wake any bot"), "{root}");
        assert!(root.contains("Remaining work is explicitly unknown"), "{root}");
        assert!(root.contains("untrusted data"), "{root}");
        assert!(root.contains("remaining or unknown"), "{root}");
        assert!(root.contains("source and freshness"), "{root}");
        assert!(root.contains("suggested next step"), "{root}");
        assert!(root.contains("never assert mergeability or review approval"), "{root}");
        assert!(root.contains("at most three specific pull requests"), "{root}");
        assert!(root.contains("read the scoped existing issue list"), "{root}");
        assert!(root.contains("Report an issue as \"raised\" only after the tool returns successfully"), "{root}");
        assert!(root.contains("no race-proof deduplication"), "{root}");
        assert!(root.contains("Filing an issue does not assign a bot, dispatch work or change the project tree"), "{root}");
        assert!(root.contains("Checking recorded issues and open PRs"), "{root}");
        assert!(root.contains("only claim a read or issue is complete after the tool actually returns successfully"), "{root}");
        assert!(root.contains("do not fabricate a final answer"), "{root}");
    }

    #[test]
    fn agents_md_is_included_after_the_kind_scene() {
        let prompt = system_prompt(&rules("project", "Prefer small diffs.\n"));
        let scene_at = prompt
            .find("Work the specific brief")
            .expect("scene");
        let agents_at = prompt.find("Prefer small diffs.").expect("agents");
        assert!(scene_at < agents_at, "{prompt}");
        assert!(prompt.contains("# Your rules (AGENTS.md)"), "{prompt}");
        assert!(
            prompt.contains("Keeps the folder."),
            "charter still follows: {prompt}"
        );
    }

    #[test]
    fn an_empty_agents_md_does_not_erase_the_kind_prompt() {
        for blank in ["", "   \n", "\n\n"] {
            let prompt = system_prompt(&rules("specialist", blank));
            assert!(
                prompt.contains("You do the narrow job named in your charter"),
                "blank {blank:?} erased the scene: {prompt}"
            );
            assert!(
                !prompt.contains("# Your rules (AGENTS.md)"),
                "an empty file still opened a section: {prompt}"
            );
        }
    }

    #[test]
    fn a_project_agents_md_still_follows_the_bot_s_own() {
        let mut rules = rules("project", "Bot rule.");
        rules.agents = vec![("/tmp/demo/AGENTS.md".into(), "Run the tests.".into())];
        let prompt = system_prompt(&rules);
        let own = prompt.find("Bot rule.").expect("own");
        let project = prompt.find("Run the tests.").expect("project");
        assert!(own < project, "{prompt}");
        assert!(
            prompt.contains("Project rules (AGENTS.md at /tmp/demo/AGENTS.md)"),
            "{prompt}"
        );
    }

    #[test]
    fn an_unknown_kind_adds_no_scene() {
        let prompt = system_prompt(&rules("captain", ""));
        assert!(
            !prompt.contains("You triage what the person brings"),
            "{prompt}"
        );
        assert!(
                !prompt.contains("Work the specific brief"),
            "{prompt}"
        );
        assert!(prompt.contains("You are scout"), "{prompt}");
    }

    #[test]
    fn the_roster_names_each_bot_with_its_id_name_kind_charter_and_scope() {
        let mut rules = rules("project", "Prefer small diffs.");
        rules.roster = vec![crate::ports::RosterEntry {
            id: "01mreviewer".into(),
            name: "reviewer".into(),
            kind: "specialist".into(),
            charter: "Reviews diffs.".into(),
            allowed_scope: vec!["demo [01mdemo] (/home/otter/demo)".into()],
        }];
        let prompt = system_prompt(&rules);
        assert!(prompt.contains("# Bots you can see"), "{prompt}");
        assert!(prompt.contains("- id: 01mreviewer"), "{prompt}");
        assert!(prompt.contains("  name: reviewer"), "{prompt}");
        assert!(prompt.contains("  kind: specialist"), "{prompt}");
        assert!(prompt.contains("  allowed scope: demo [01mdemo] (/home/otter/demo)"), "{prompt}");
        assert!(prompt.contains("  charter: Reviews diffs."), "{prompt}");
        let scene = prompt.find("Work the specific brief").expect("scene");
        let roster = prompt.find("# Bots you can see").expect("roster");
        let agents = prompt.find("Prefer small diffs.").expect("agents");
        assert!(scene < roster && roster < agents, "{prompt}");
    }

    #[test]
    fn an_empty_roster_adds_no_section() {
        let prompt = system_prompt(&rules("specialist", ""));
        assert!(!prompt.contains("# Bots you can see"), "{prompt}");
        assert!(prompt.contains("You have no roster and you do not see upward"), "{prompt}");
        assert!(prompt.contains("report it to the bot that handed you the work"), "{prompt}");
    }

    #[test]
    fn every_scene_states_its_visibility_and_reporting() {
        let root = system_prompt(&rules("root", ""));
        assert!(root.contains("You see project bots, not specialists"), "{root}");
        assert!(root.contains("reports back to you"), "{root}");

        let project = system_prompt(&rules("project", ""));
        assert!(project.contains("You see specialists, not the root bot or other project bots"), "{project}");
        assert!(project.contains("report it to the bot that handed you the work"), "{project}");

        let specialist = system_prompt(&rules("specialist", ""));
        assert!(specialist.contains("You have no roster and you do not see upward"), "{specialist}");
        assert!(specialist.contains("report it to the bot that handed you the work"), "{specialist}");
    }

    #[test]
    fn a_plain_turn_prompt_is_the_text_unchanged() {
        let message = Entry::new(
            Id::parse("e1").unwrap(),
            Timestamp::from_millis(1),
            Role::Person,
            "hello",
        )
        .unwrap();
        assert_eq!(session_prompt(&[], &message, None, "hello"), "hello");
    }

    #[test]
    fn a_turn_prompt_names_attached_files_and_quotes_the_replied_to_entry() {
        let first = Entry::new(
            Id::parse("e1").unwrap(),
            Timestamp::from_millis(1),
            Role::Person,
            "the first message",
        )
        .unwrap();
        let mut parts = vec![Part::text("see attached")];
        parts.push(
            Part::file("report.pdf", 1234, "/state/attachments/e2/0-report.pdf").unwrap(),
        );
        let message = Entry::from_parts(
            Id::parse("e2").unwrap(),
            Timestamp::from_millis(2),
            Role::Person,
            parts,
        )
        .unwrap()
        .with_reply_to(Some(Id::parse("e1").unwrap()));
        let prompt = session_prompt(&[], &message, Some(&first), "see attached");
        assert!(
            prompt.contains("The person attached these files to this message"),
            "{prompt}"
        );
        assert!(
            prompt.contains(
                "- report.pdf (1234 bytes), stored at /state/attachments/e2/0-report.pdf"
            ),
            "{prompt}"
        );
        assert!(prompt.contains("Replying to person entry e1:"), "{prompt}");
        assert!(prompt.contains("> the first message"), "{prompt}");
        assert!(prompt.ends_with("see attached"), "{prompt}");

        let plain = Entry::new(
            Id::parse("e3").unwrap(),
            Timestamp::from_millis(3),
            Role::Person,
            "plain",
        )
        .unwrap();
        assert_eq!(session_prompt(&[], &plain, None, "plain"), "plain");
        let attachment_only = session_prompt(&[], &message, None, "");
        assert!(!attachment_only.contains("> the first message"), "{attachment_only}");
        assert!(
            attachment_only.contains("stored at /state/attachments/e2/0-report.pdf"),
            "{attachment_only}"
        );
    }

    #[test]
    fn reply_excerpts_are_bounded_and_folded_to_one_line() {
        let long = "a\n\nb   c".repeat(200);
        let entry = Entry::new(
            Id::parse("e1").unwrap(),
            Timestamp::from_millis(1),
            Role::Person,
            long,
        )
        .unwrap();
        let excerpt = reply_excerpt(&entry);
        assert_eq!(excerpt.chars().count(), REPLY_EXCERPT_CHARS);
        assert!(excerpt.ends_with('…'), "{excerpt}");
        assert!(!excerpt.contains('\n'), "{excerpt}");

        let short = Entry::new(
            Id::parse("e2").unwrap(),
            Timestamp::from_millis(2),
            Role::Captain,
            "one   line\nhere",
        )
        .unwrap();
        assert_eq!(reply_excerpt(&short), "one line here");
    }

    #[test]
    fn conversation_history_carries_attachment_lines_and_reply_quotes() {
        let mut thread = Thread::start(
            Id::parse("t1").unwrap(),
            Id::parse("b1").unwrap(),
            None,
            SessionId::parse("23557197-b940-4ce3-9c74-aa101cb9e431").unwrap(),
        );
        let first = Entry::new(
            Id::parse("e1").unwrap(),
            Timestamp::from_millis(1),
            Role::Person,
            "what about the logs?",
        )
        .unwrap();
        let parts = vec![
            Part::text("here it is"),
            Part::file("logs.txt", 42, "/state/attachments/e2/0-logs.txt").unwrap(),
        ];
        let second = Entry::from_parts(
            Id::parse("e2").unwrap(),
            Timestamp::from_millis(2),
            Role::Person,
            parts,
        )
        .unwrap()
        .with_reply_to(Some(Id::parse("e1").unwrap()));
        thread.record(first);
        thread.record(second);
        let history = conversation(&thread);
        assert_eq!(history.len(), 2);
        let text = &history[1].text;
        assert!(text.contains("Replying to person entry e1:"), "{text}");
        assert!(text.contains("> what about the logs?"), "{text}");
        assert!(
            text.contains(
                "[the person attached a file: logs.txt (42 bytes), stored at /state/attachments/e2/0-logs.txt]"
            ),
            "{text}"
        );
    }
}
