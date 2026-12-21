use serde::Deserialize;
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct RootAnswer {
    version: u32,
    person_entry_id: String,
    pub status: String,
    pub observed_at: String,
    pub coverage: Vec<String>,
    pub sections: Vec<Section>,
    pub sources: Vec<Source>,
    pub actions: Vec<Action>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Section {
    pub kind: String,
    pub title: String,
    pub items: Vec<Item>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Item {
    pub text: String,
    pub refs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Source {
    #[serde(rename = "ref")]
    pub reference: String,
    pub kind: String,
    pub label: String,
    pub observed_at: String,
    pub target: Target,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Action {
    pub kind: String,
    pub label: String,
    pub target: Target,
    pub refs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Target {
    Bot { bot: String },
    Project { project: String },
    Ask { bot: String, thread: String, ask: String },
    Thread { bot: String, thread: String },
    Issue { project: String, issue: String },
    Dispatch { bot: String, dispatch: String },
    Pull { repo: String, number: u64, url: String },
    Proposal { proposal: String },
}

fn bounded(value: &str, max: usize) -> bool {
    !value.trim().is_empty() && value.chars().count() <= max && !value.chars().any(char::is_control)
}

pub fn parse(value: &Value) -> Option<RootAnswer> {
    let answer: RootAnswer = serde_json::from_value(value.clone()).ok()?;
    if answer.version != 1
        || !bounded(&answer.person_entry_id, 256)
        || !matches!(answer.status.as_str(), "complete" | "partial")
        || !bounded(&answer.observed_at, 128)
        || answer.coverage.len() > 16
        || answer.coverage.iter().any(|line| !bounded(line, 240))
        || answer.sections.is_empty() || answer.sections.len() > 4
        || answer.sources.is_empty() || answer.sources.len() > 8
        || answer.actions.len() > 3
    {
        return None;
    }
    if answer.sources.iter().any(|source| {
        !bounded(&source.reference, 1024) || !bounded(&source.label, 80)
            || !bounded(&source.observed_at, 128)
            || !matches!(source.kind.as_str(), "bot" | "project" | "ask" | "thread" | "issue" | "dispatch" | "pull" | "proposal")
    }) {
        return None;
    }
    let valid_refs = |refs: &[String]| {
        !refs.is_empty() && refs.len() <= 4
            && refs.iter().all(|reference| answer.sources.iter().any(|source| source.reference == *reference))
    };
    if answer.sections.iter().any(|section| {
        !matches!(section.kind.as_str(), "summary" | "status" | "evidence" | "next_steps")
            || !bounded(&section.title, 80) || section.items.is_empty() || section.items.len() > 4
            || section.items.iter().any(|item| !bounded(&item.text, 400) || !valid_refs(&item.refs))
    }) || answer.actions.iter().any(|action| {
        !bounded(&action.label, 80) || !valid_refs(&action.refs)
            || !matches!((&*action.kind, &action.target),
                ("open_issue", Target::Issue { .. }) | ("open_thread", Target::Thread { .. })
                | ("read_result", Target::Dispatch { .. }) | ("check_pull", Target::Pull { .. }))
            || !action.refs.iter().any(|reference| answer.sources.iter().any(|source|
                source.reference == *reference && source.target == action.target))
    }) {
        return None;
    }
    Some(answer)
}

#[cfg(test)]
mod tests {
    use super::parse;
    use serde_json::json;

    fn answer() -> serde_json::Value {
        json!({
            "version": 1, "person_entry_id": "e1", "status": "partial",
            "observed_at": "2026-12-21T18:00:00Z",
            "coverage": ["Some projects were omitted."],
            "sections": [{"kind":"status", "title":"Needs attention",
                "items":[{"text":"An issue is in review.", "refs":["issue:p1:i1"]}]}],
            "sources":[{"ref":"issue:p1:i1", "kind":"issue", "label":"Recorded issue",
                "observed_at":"2026-12-21T18:00:00Z",
                "target":{"kind":"issue","project":"p1","issue":"i1"}}],
            "actions":[{"kind":"open_issue","label":"Open issue","refs":["issue:p1:i1"],
                "target":{"kind":"issue","project":"p1","issue":"i1"}}]
        })
    }

    #[test]
    fn only_supported_grounded_shapes_replace_the_fallback() {
        let original = answer();
        assert!(parse(&original).is_some());
        let mut value = original.clone();
        value["version"] = json!(2);
        assert!(parse(&value).is_none());
        value = original.clone();
        value["sections"][0]["items"][0]["refs"] = json!(["unknown"]);
        assert!(parse(&value).is_none());
        value = original.clone();
        value["actions"][0]["target"]["issue"] = json!("other");
        assert!(parse(&value).is_none());
        value = original;
        value["sections"][0]["kind"] = json!("future");
        assert!(parse(&value).is_none());
    }
}
