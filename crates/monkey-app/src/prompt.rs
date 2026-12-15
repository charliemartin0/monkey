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
//! 3. The bot's own `AGENTS.md`. The person's rules for this bot. An empty
//!    file adds no section, so it cannot erase the scene.
//! 4. Charter, `rules.md`, `notes.md`, `crew.md`, then each project-root
//!    `AGENTS.md` named with the path it came from.
//!
//! The scene files are the text. `prompts/ORDER.md` is the same order for the
//! next reader, and it is not injected.

use monkey_domain::{Entry, Role, Thread};

use crate::ports::{BotRules, Prompt, PromptLine, Speaker};

const ROOT_SCENE: &str = include_str!("../prompts/root.md");
const PROJECT_SCENE: &str = include_str!("../prompts/project.md");
const SPECIALIST_SCENE: &str = include_str!("../prompts/specialist.md");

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

/// The conversation. monkeyd's own entries stay out of the model's context; a
/// routine's wake-up reads as the person handing it over.
pub fn conversation(thread: &Thread) -> Vec<PromptLine> {
    thread
        .entries()
        .iter()
        .filter_map(|entry| match entry.role() {
            Role::Person => Some(PromptLine {
                speaker: Speaker::Person,
                text: entry_text(entry),
            }),
            Role::Captain => Some(PromptLine {
                speaker: Speaker::Captain,
                text: entry_text(entry),
            }),
            Role::Routine => Some(PromptLine {
                speaker: Speaker::Person,
                text: format!("[routine] {}", entry_text(entry)),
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

#[cfg(test)]
mod tests {
    use super::*;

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
            project.contains("You work the issue you were assigned"),
            "{project}"
        );
        assert!(
            specialist.contains("You do the narrow job named in your charter"),
            "{specialist}"
        );
        assert!(
            !root.contains("You work the issue you were assigned"),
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
            !specialist.contains("You work the issue you were assigned"),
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
    fn agents_md_is_included_after_the_kind_scene() {
        let prompt = system_prompt(&rules("project", "Prefer small diffs.\n"));
        let scene_at = prompt
            .find("You work the issue you were assigned")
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
            !prompt.contains("You work the issue you were assigned"),
            "{prompt}"
        );
        assert!(prompt.contains("You are scout"), "{prompt}");
    }
}
