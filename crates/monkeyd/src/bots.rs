//! Projecting bots into the engine's agent definitions.
//!
//! One record, two projections: `bots/<id>/bot.toml` (with the charter, the
//! rules and the tunables) is the truth, and `<agent_dir>/agents/<id>.md` is what
//! omp discovers when a task names the bot. The definition is rewritten from the
//! record; nothing reads it back.

use monkey_app::{BotRules, ProjectStore, Tunables};
use monkey_domain::Bot;
use monkey_omp::{AgentDefinition, OmpEngine};

/// The definition one bot projects to.
pub fn definition(bot: &Bot, tunables: &Tunables, rules: &BotRules) -> AgentDefinition {
    let mut body = String::new();
    let scene = monkey_app::prompt::scene(bot.kind().as_str()).trim();
    if !scene.is_empty() {
        body.push_str(scene);
        body.push_str("\n\n");
    }
    body.push_str(&format!("# {}\n\n{}\n", bot.name(), bot.charter()));
    if !rules.agents_md.trim().is_empty() {
        body.push_str("\n## AGENTS.md\n\n");
        body.push_str(rules.agents_md.trim());
        body.push('\n');
    }
    if !rules.rules.trim().is_empty() {
        body.push_str("\n## Rules\n\n");
        body.push_str(rules.rules.trim());
        body.push('\n');
    }
    AgentDefinition {
        name: bot.id().to_string(),
        description: first_line(bot.charter()),
        model: tunables.model_role.clone(),
        tools: tunables.tools.clone(),
        mcp: tunables.mcp.clone(),
        // A dispatch is background to the person and inline to its harness, so
        // the typed result and the branch arrive in the one call that spawned it.
        blocking: true,
        body,
    }
}

fn first_line(text: &str) -> String {
    let line = text.lines().next().unwrap_or_default().trim();
    let mut cut: String = line.chars().take(200).collect();
    if cut.len() < line.len() {
        cut.push('…');
    }
    if cut.is_empty() {
        "A bot.".to_string()
    } else {
        cut
    }
}

/// Rewrites every bot's definition and returns how many were written. A bot whose
/// definition cannot be written is reported on stderr and does not stop the rest:
/// a missing subagent definition is not worth a daemon that will not boot.
pub fn project(store: &dyn ProjectStore, engine: &OmpEngine) -> usize {
    let mut written = 0;
    let bots = match store.bots() {
        Ok(bots) => bots,
        Err(error) => {
            eprintln!("monkeyd: cannot read bots to project them: {error}");
            return 0;
        }
    };
    for bot in &bots {
        let tunables = store.tunables(bot.id()).unwrap_or_default();
        let rules = match store.rules(bot, None) {
            Ok(rules) => rules,
            Err(error) => {
                eprintln!("monkeyd: cannot read the rules of {}: {error}", bot.id());
                continue;
            }
        };
        let definition = definition(bot, &tunables, &rules);
        match engine.project_agent(&definition) {
            Ok(_) => written += 1,
            Err(error) => eprintln!("monkeyd: cannot project bot {}: {error}", bot.id()),
        }
    }
    written
}

#[cfg(test)]
mod tests {
    use monkey_app::{BotRules, Tunables};
    use monkey_domain::{Bot, BotKind, Id};

    use super::*;

    #[test]
    fn a_projected_agent_carries_its_kind_scene_and_its_agents_md() {
        let bot = Bot::start(
            Id::parse("01m9jp43f1001").unwrap(),
            "scout",
            BotKind::Specialist,
            "Reviews diffs.",
        )
        .unwrap();
        let rules = BotRules {
            agents_md: "Prefer small diffs.".into(),
            ..BotRules::default()
        };
        let body = definition(&bot, &Tunables::default(), &rules).body;
        let scene = body
            .find("You do the narrow job named in your charter")
            .expect(&body);
        let agents = body.find("Prefer small diffs.").expect(&body);
        assert!(scene < agents, "{body}");
        assert!(body.contains("Reviews diffs."), "{body}");
    }
}
