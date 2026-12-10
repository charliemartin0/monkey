//! Turning the rules and the transcript into the model's input.
//!
//! Read fresh on every turn: editing `captain.md`, `crew.md` or an `AGENTS.md`
//! changes the very next request.

use monkey_domain::{Entry, Role, Thread};

use crate::ports::{ProjectRules, Prompt, PromptLine, Speaker};

const PREAMBLE: &str = "You are the captain for this Monkey project. Every thread belongs to you.";

/// The system message: captain, crew, notes, then every `AGENTS.md`.
pub fn system_prompt(rules: &ProjectRules) -> String {
    let mut out = String::from(PREAMBLE);
    section(&mut out, "Captain rules (captain.md)", &rules.captain);
    section(&mut out, "Crew rules (crew.md)", &rules.crew);
    section(&mut out, "Captain notes (notes.md)", &rules.notes);
    for (path, text) in &rules.agents {
        section(&mut out, &format!("Project rules (AGENTS.md at {path})"), text);
    }
    out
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

pub fn prompt(rules: &ProjectRules, thread: &Thread) -> Prompt {
    Prompt {
        system: system_prompt(rules),
        history: conversation(thread),
    }
}
