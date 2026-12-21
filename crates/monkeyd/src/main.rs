//! The monkeyd command line: run the daemon, create and list projects, send a
//! message, store a plan, and keep the model configuration and its key.

use std::io::{IsTerminal, Read};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use monkey_fs::FsStore;
use monkeyd::config::{self, EngineConfig, ImageConfig, ModelConfig};
use monkeyd::{Client, default_state_root};
use serde_json::{Value, json};

const USAGE: &str = "\
monkeyd - the Monkey daemon

Usage:
  monkeyd [--state DIR] serve
  monkeyd [--state DIR] doctor
  monkeyd [--state DIR] home
  monkeyd [--state DIR] bot list
  monkeyd [--state DIR] bot say [--bot ID] <text...>
  monkeyd [--state DIR] bot rules [--bot ID] [--project ID]
  monkeyd [--state DIR] project new <folder>
  monkeyd [--state DIR] project list
  monkeyd [--state DIR] say [--project ID] <text...>
  monkeyd [--state DIR] plan new --title TITLE [--file FILE] [--project ID]
  monkeyd [--state DIR] plan list [--project ID]
  monkeyd [--state DIR] routine new --name NAME --every SECONDS --prompt TEXT [--project ID]
  monkeyd [--state DIR] routine list [--project ID]
  monkeyd [--state DIR] dispatch new --bot ID --project ID [--thread ID] [--issue ID] [--retry-fresh] <instruction...>
  monkeyd [--state DIR] dispatch list
  monkeyd [--state DIR] dispatch show <id>
  monkeyd [--state DIR] dispatch steer <id> <text...>
  monkeyd [--state DIR] dispatch cancel <id> [reason...]
  monkeyd [--state DIR] ask list
  monkeyd [--state DIR] ask answer <ask> <value>
  monkeyd [--state DIR] ask decline <ask>
  monkeyd [--state DIR] config show
  monkeyd [--state DIR] config set --base-url URL --model NAME [--key-file FILE]
  monkeyd [--state DIR] config key
  monkeyd [--state DIR] config engine set --model PROVIDER/MODEL [--overlay FILE]
                                      [--agent-dir DIR] [--key-file FILE]
  monkeyd [--state DIR] config engine kind <omp|claude-code|codex|grok-build> [--model NAME]
  monkeyd [--state DIR] config engine off
  monkeyd [--state DIR] config image set --base-url URL --model NAME [--key-file FILE]
  monkeyd [--state DIR] config image show
  monkeyd [--state DIR] config image off
  monkeyd [--state DIR] mcp

The state root defaults to $MONKEY_STATE, else $XDG_DATA_HOME/monkey, else
~/.local/share/monkey. A server install runs with --state /var/lib/otter/monkey.
The daemon listens on <state>/monkey.sock, and — only when [server] in
config.toml says enabled = true — also on TCP at the configured address,
demanding a bearer token from a remote window (see docs/architecture.md).

`mcp` speaks the Model Context Protocol on stdin and stdout, newline-delimited
JSON-RPC 2.0, as a thin adapter over the same daemon socket. It owns no state
and never starts the daemon: if monkeyd is not running, tools answer with a
typed error saying so.
";

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("monkeyd: {message}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let mut state: Option<PathBuf> = None;
    let mut words: Vec<String> = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--state" {
            let dir = args.next().ok_or("--state needs a folder")?;
            state = Some(PathBuf::from(dir));
        } else if let Some(dir) = arg.strip_prefix("--state=") {
            state = Some(PathBuf::from(dir));
        } else {
            words.push(arg);
        }
    }

    let state = state.unwrap_or_else(default_state_root);
    // The MCP server never opens the store: it only talks to the daemon, and it
    // must not create or upgrade a state root to answer a tool call.
    if words.first().map(String::as_str) == Some("mcp") {
        if words.len() > 1 {
            return Err("usage: monkeyd [--state DIR] mcp".into());
        }
        return monkeyd::mcp::serve(&state).map_err(|error| error.to_string());
    }
    // The doctor examines a state root read-only and never opens the store:
    // it must not create or upgrade a state root to report on it.
    if words.first().map(String::as_str) == Some("doctor") {
        if words.len() > 1 {
            return Err("usage: monkeyd [--state DIR] doctor".into());
        }
        return doctor(&state);
    }
    let store = FsStore::open(&state).map_err(|error| error.to_string())?;
    let client = Client::new(store.socket_path());

    match words.first().map(String::as_str) {
        Some("-h" | "--help") => {
            print!("{USAGE}");
            Ok(())
        }
        Some("-V" | "--version") => {
            println!("monkeyd {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Some("serve") => monkeyd::serve(&state).map_err(|error| error.to_string()),
        Some("home") => home(&client),
        Some("bot") => bot(&client, &words[1..]),
        Some("project") => project(&client, &words[1..]),
        Some("say") => say(&client, &words[1..]),
        Some("plan") => plan(&client, &words[1..]),
        Some("routine") => routine(&client, &words[1..]),
        Some("dispatch") => dispatch(&client, &words[1..]),
        Some("ask") => ask(&client, &words[1..]),
        Some("config") => config_command(&state, &words[1..]),
        Some(other) => Err(format!("unknown command {other:?}\n\n{USAGE}")),
        None => {
            print!("{USAGE}");
            Ok(())
        }
    }
}

/// The adoption doctor: what works on this machine, and what to fix next.
/// The report prints even when checks fail; a non-zero exit then names the
/// count for scripts.
fn doctor(state: &Path) -> Result<(), String> {
    let report = monkeyd::doctor::Doctor::new(state).examine();
    println!("monkeyd doctor on {}", state.display());
    print!("{}", report.text());
    if report.failed() > 0 {
        return Err(format!("{} failed check(s)", report.failed()));
    }
    Ok(())
}

/// The three bands of home, as the daemon serves them.
fn home(client: &Client) -> Result<(), String> {
    let home: Value = client.get("/home").map_err(|error| error.to_string())?;
    let root = &home["root"];
    println!(
        "monkey ({})",
        root["bot"].as_str().unwrap_or("no root bot")
    );
    for line in root["catch_up"].as_str().unwrap_or("").lines() {
        println!("  {line}");
    }
    let asks = home["needs"]["asks"].as_array().cloned().unwrap_or_default();
    println!("\nneeds you ({} ask(s))", asks.len());
    for ask in asks {
        println!(
            "  {}  {}  [{}]",
            ask["id"].as_str().unwrap_or("?"),
            ask["title"].as_str().unwrap_or("?").replace('\n', " / "),
            ask["bot"].as_str().unwrap_or("?")
        );
    }
    let proposals = home["needs"]["proposals"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    for proposal in proposals {
        println!(
            "  proposal {}  {}",
            proposal["id"].as_str().unwrap_or("?"),
            proposal["charter_draft"].as_str().unwrap_or("")
        );
    }
    // A bot with no news is not a row: the band lists what changed, not who exists.
    let bots: Vec<Value> = home["changed"]["bots"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|bot| !bot["catch_up"].as_str().unwrap_or("").trim().is_empty())
        .collect();
    println!("\nchanged ({} bot(s))", bots.len());
    for bot in bots {
        println!(
            "  {}  {}  {}",
            bot["name"].as_str().unwrap_or("?"),
            bot["kind"].as_str().unwrap_or("?"),
            bot["catch_up"]
                .as_str()
                .unwrap_or("")
                .lines()
                .next()
                .unwrap_or("")
        );
    }
    let dispatches = home["changed"]["dispatches"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    for dispatch in dispatches.iter().take(5) {
        println!(
            "  dispatch {}  {}  {}",
            dispatch["id"].as_str().unwrap_or("?"),
            dispatch["state"].as_str().unwrap_or("?"),
            dispatch["summary"]
                .as_str()
                .or_else(|| dispatch["assignment"].as_str())
                .unwrap_or("")
        );
    }
    let plans = home["changed"]["plans"].as_array().cloned().unwrap_or_default();
    for plan in plans {
        println!(
            "  plan {}  {}  ({})",
            plan["plan"].as_str().unwrap_or("?"),
            plan["title"].as_str().unwrap_or("?"),
            plan["gate"].as_str().unwrap_or("?")
        );
    }
    let threads = home["threads"].as_array().cloned().unwrap_or_default();
    println!("\nthreads ({})", threads.len());
    for thread in threads {
        println!(
            "  {}  {}  {}  {}  {}",
            thread["id"].as_str().unwrap_or("?"),
            thread["bot_kind"].as_str().unwrap_or("?"),
            thread["status"].as_str().unwrap_or("?"),
            thread["open_asks"].as_u64().unwrap_or(0),
            thread["last"]["text"].as_str().unwrap_or("(empty)")
        );
    }
    Ok(())
}

fn bot(client: &Client, words: &[String]) -> Result<(), String> {
    match words.first().map(String::as_str) {
        Some("list") => {
            let bots = bots(client)?;
            for bot in bots {
                println!(
                    "{}  {}  {}  | {}",
                    bot["id"].as_str().unwrap_or("?"),
                    bot["kind"].as_str().unwrap_or("?"),
                    bot["name"].as_str().unwrap_or("?"),
                    bot["catch_up"]
                        .as_str()
                        .unwrap_or("")
                        .lines()
                        .next()
                        .unwrap_or("")
                );
            }
            Ok(())
        }
        Some("say") => {
            let mut wanted = None;
            let mut text: Vec<&str> = Vec::new();
            let mut args = words[1..].iter();
            while let Some(word) = args.next() {
                if word == "--bot" {
                    wanted = Some(args.next().ok_or("--bot needs an id")?.as_str());
                } else {
                    text.push(word);
                }
            }
            let text = text.join(" ");
            if text.trim().is_empty() {
                return Err("bot say needs something to say".into());
            }
            let chosen = choose_bot(client, wanted)?;
            let id = chosen["id"].as_str().unwrap_or_default();
            let bot: Value = client
                .get(&format!("/bots/{id}"))
                .map_err(|error| error.to_string())?;
            let thread = bot["threads"]
                .as_array()
                .and_then(|threads| threads.first())
                .and_then(|thread| thread["id"].as_str())
                .ok_or_else(|| format!("bot {id} has no thread"))?;
            let answer: Value = client
                .post(
                    &format!("/bots/{id}/threads/{thread}/messages"),
                    &json!({ "text": text }),
                )
                .map_err(|error| error.to_string())?;
            print!("{}", captain_text(&answer));
            Ok(())
        }
        Some("rules") => {
            let mut wanted = None;
            let mut project = None;
            let mut args = words[1..].iter();
            while let Some(word) = args.next() {
                match word.as_str() {
                    "--bot" => wanted = Some(args.next().ok_or("--bot needs an id")?.as_str()),
                    "--project" => {
                        project = Some(args.next().ok_or("--project needs an id")?.as_str())
                    }
                    other => return Err(format!("unknown option {other:?}")),
                }
            }
            let bot = choose_bot(client, wanted)?;
            let id = bot["id"].as_str().unwrap_or_default();
            let rules: Value = client
                .post(
                    &format!("/bots/{id}/rules"),
                    &json!({ "project": project }),
                )
                .map_err(|error| error.to_string())?;
            println!("# {}", rules["name"].as_str().unwrap_or(id));
            let kind = rules["kind"].as_str().unwrap_or("");
            if !kind.is_empty() {
                println!("\nkind: {kind}");
            }
            let scene = rules["scene"].as_str().unwrap_or("");
            if !scene.trim().is_empty() {
                println!("\n## scene\n\n{scene}");
            }
            let agents_md = rules["agents_md"].as_str().unwrap_or("");
            if !agents_md.trim().is_empty() {
                println!("\n## AGENTS.md\n\n{agents_md}");
            }
            println!("\n{}", rules["charter"].as_str().unwrap_or(""));
            for section in ["rules", "crew", "notes"] {
                let text = rules[section].as_str().unwrap_or("");
                if !text.trim().is_empty() {
                    println!("\n## {section}\n\n{text}");
                }
            }
            for agent in rules["agents"].as_array().into_iter().flatten() {
                println!(
                    "\n## AGENTS.md at {}\n\n{}",
                    agent["path"].as_str().unwrap_or("?"),
                    agent["text"].as_str().unwrap_or("")
                );
            }
            Ok(())
        }
        _ => Err("usage: monkeyd bot list | bot say [--bot ID] <text...> | bot rules [--bot ID]".into()),
    }
}

fn bots(client: &Client) -> Result<Vec<Value>, String> {
    let bots: Value = client.get("/bots").map_err(|error| error.to_string())?;
    Ok(bots["bots"].as_array().cloned().unwrap_or_default())
}

fn choose_bot(client: &Client, wanted: Option<&str>) -> Result<Value, String> {
    let bots = bots(client)?;
    match wanted {
        Some(id) => bots
            .into_iter()
            .find(|bot| bot["id"].as_str() == Some(id))
            .ok_or_else(|| format!("no bot {id}")),
        None => bots
            .into_iter()
            .find(|bot| bot["kind"].as_str() == Some("root"))
            .ok_or_else(|| "no root bot: is the daemon running?".to_string()),
    }
}

fn project(client: &Client, words: &[String]) -> Result<(), String> {
    match words {
        [verb, folder] if verb == "new" => {
            let project: Value = client
                .post("/projects", &json!({ "folder": folder }))
                .map_err(|error| error.to_string())?;
            println!(
                "created {} ({})",
                project["name"].as_str().unwrap_or("project"),
                project["id"].as_str().unwrap_or("?")
            );
            println!("thread {}", project["thread"].as_str().unwrap_or("?"));
            for root in project["roots"].as_array().into_iter().flatten() {
                println!("folder {}", root.as_str().unwrap_or("?"));
            }
            Ok(())
        }
        [verb] if verb == "list" => {
            let projects = projects(client)?;
            if projects.is_empty() {
                println!("no projects yet");
                return Ok(());
            }
            for project in projects {
                println!(
                    "{}  {}  {}",
                    project["id"].as_str().unwrap_or("?"),
                    project["name"].as_str().unwrap_or("?"),
                    project["roots"]
                        .as_array()
                        .and_then(|roots| roots.first())
                        .and_then(Value::as_str)
                        .unwrap_or("?")
                );
            }
            Ok(())
        }
        _ => Err("usage: monkeyd project new <folder> | monkeyd project list".into()),
    }
}

fn say(client: &Client, words: &[String]) -> Result<(), String> {
    let (project, text) = parse_project_and_words(client, words)?;
    if text.trim().is_empty() {
        return Err("say needs something to say".into());
    }
    let id = project["id"].as_str().unwrap_or_default();
    let thread = project["thread"].as_str().unwrap_or_default();
    let answer: Value = client
        .post(
            &format!("/projects/{id}/threads/{thread}/messages"),
            &json!({ "text": text }),
        )
        .map_err(|error| error.to_string())?;
    print!("{}", captain_text(&answer));
    Ok(())
}

/// An entry is parts, not one string: print its text parts and name the rest.
/// Optional newer entry fields such as `root_answer` are ignored here, so the
/// CLI keeps showing the plain-text fallback part.
fn captain_text(answer: &Value) -> String {
    let mut out = String::new();
    for entry in answer["entries"].as_array().into_iter().flatten() {
        if entry["role"] != "captain" {
            continue;
        }
        for part in entry["parts"].as_array().into_iter().flatten() {
            match part["kind"].as_str() {
                Some("text") => {
                    out.push_str(part["text"].as_str().unwrap_or_default());
                    out.push('\n');
                }
                Some("report") => {
                    out.push_str(part["body"].as_str().unwrap_or_default());
                    out.push('\n');
                }
                Some(other) => {
                    out.push('[');
                    out.push_str(other);
                    out.push_str("]\n");
                }
                None => {}
            }
        }
    }
    out
}

fn plan(client: &Client, words: &[String]) -> Result<(), String> {
    match words.first().map(String::as_str) {
        Some("new") => {
            let mut title = None;
            let mut file = None;
            let mut project_id = None;
            let mut index = 1;
            while index < words.len() {
                let word = words[index].as_str();
                let value = words
                    .get(index + 1)
                    .cloned()
                    .ok_or_else(|| format!("{word} needs a value"))?;
                match word {
                    "--title" => title = Some(value),
                    "--file" => file = Some(value),
                    "--project" => project_id = Some(value),
                    other => return Err(format!("unknown option {other:?}")),
                }
                index += 2;
            }
            let title = title.ok_or("--title is required")?;
            let markdown = match file {
                Some(path) => std::fs::read_to_string(&path)
                    .map_err(|error| format!("cannot read {path}: {error}"))?,
                None => read_markdown()?,
            };
            let project = choose_project(client, project_id.as_deref())?;
            let id = project["id"].as_str().unwrap_or_default();
            let plan: Value = client
                .post(
                    &format!("/projects/{id}/plans"),
                    &json!({ "title": title, "markdown": markdown }),
                )
                .map_err(|error| error.to_string())?;
            println!(
                "saved plan {} ({}), revision {}",
                plan["title"].as_str().unwrap_or("?"),
                plan["id"].as_str().unwrap_or("?"),
                plan["versions"].as_array().map(Vec::len).unwrap_or(1)
            );
            Ok(())
        }
        Some("list") => {
            let mut project_id = None;
            let mut index = 1;
            while index < words.len() {
                match words[index].as_str() {
                    "--project" => {
                        project_id = words.get(index + 1).cloned();
                        index += 2;
                    }
                    other => return Err(format!("unknown option {other:?}")),
                }
            }
            let project = choose_project(client, project_id.as_deref())?;
            let id = project["id"].as_str().unwrap_or_default();
            let plans: Value = client
                .get(&format!("/projects/{id}/plans"))
                .map_err(|error| error.to_string())?;
            for plan in plans["plans"].as_array().into_iter().flatten() {
                println!(
                    "{}  {}  {}  {} revision(s)",
                    plan["id"].as_str().unwrap_or("?"),
                    plan["gate"].as_str().unwrap_or("?"),
                    plan["title"].as_str().unwrap_or("?"),
                    plan["versions"].as_u64().unwrap_or(0)
                );
            }
            Ok(())
        }
        _ => Err("usage: monkeyd plan new --title TITLE [--file FILE] | plan list".into()),
    }
}

fn routine(client: &Client, words: &[String]) -> Result<(), String> {
    match words.first().map(String::as_str) {
        Some("new") => {
            let mut name = None;
            let mut every = None;
            let mut prompt = None;
            let mut project_id = None;
            let mut index = 1;
            while index < words.len() {
                let word = words[index].as_str();
                let value = words
                    .get(index + 1)
                    .cloned()
                    .ok_or_else(|| format!("{word} needs a value"))?;
                match word {
                    "--name" => name = Some(value),
                    "--every" => every = Some(value),
                    "--prompt" => prompt = Some(value),
                    "--project" => project_id = Some(value),
                    other => return Err(format!("unknown option {other:?}")),
                }
                index += 2;
            }
            let name = name.ok_or("--name is required")?;
            let every: u64 = every
                .ok_or("--every is required")?
                .parse()
                .map_err(|_| "--every takes a number of seconds")?;
            let prompt = prompt.ok_or("--prompt is required")?;
            let project = choose_project(client, project_id.as_deref())?;
            let id = project["id"].as_str().unwrap_or_default();
            let routine: Value = client
                .post(
                    &format!("/projects/{id}/routines"),
                    &json!({ "name": name, "every_secs": every, "prompt": prompt }),
                )
                .map_err(|error| error.to_string())?;
            println!(
                "routine {} every {}s",
                routine["name"].as_str().unwrap_or("?"),
                routine["every_secs"].as_u64().unwrap_or(0)
            );
            Ok(())
        }
        Some("list") => {
            let mut project_id = None;
            let mut index = 1;
            while index < words.len() {
                match words[index].as_str() {
                    "--project" => {
                        project_id = words.get(index + 1).cloned();
                        index += 2;
                    }
                    other => return Err(format!("unknown option {other:?}")),
                }
            }
            let project = choose_project(client, project_id.as_deref())?;
            let id = project["id"].as_str().unwrap_or_default();
            let routines: Value = client
                .get(&format!("/projects/{id}/routines"))
                .map_err(|error| error.to_string())?;
            for routine in routines["routines"].as_array().into_iter().flatten() {
                println!(
                    "{}  every {}s  {}",
                    routine["name"].as_str().unwrap_or("?"),
                    routine["every_secs"].as_u64().unwrap_or(0),
                    if routine["last_run_ms"].is_null() { "never ran" } else { "has run" }
                );
            }
            Ok(())
        }
        _ => Err("usage: monkeyd routine new --name NAME --every SECONDS --prompt TEXT | routine list".into()),
    }
}

/// Background work: file one, read the ones there are, steer or cancel a live one.
fn dispatch(client: &Client, words: &[String]) -> Result<(), String> {
    match words.first().map(String::as_str) {
        Some("new") => {
            let mut bot = None;
            let mut project = None;
            let mut thread = None;
            let mut issue = None;
            let mut retry_fresh = false;
            let mut text: Vec<&str> = Vec::new();
            let mut args = words[1..].iter();
            while let Some(word) = args.next() {
                match word.as_str() {
                    "--bot" => bot = Some(args.next().ok_or("--bot needs an id")?),
                    "--project" => project = Some(args.next().ok_or("--project needs an id")?),
                    "--thread" => thread = Some(args.next().ok_or("--thread needs an id")?),
                    "--issue" => issue = Some(args.next().ok_or("--issue needs an id")?),
                    "--retry-fresh" => retry_fresh = true,
                    _ => text.push(word),
                }
            }
            let instruction = text.join(" ");
            if instruction.trim().is_empty() {
                return Err("dispatch new needs an instruction".into());
            }
            let bot = match bot {
                Some(bot) => bot.clone(),
                None => {
                    let bots = bots(client)?;
                    bots.first()
                        .and_then(|bot| bot["id"].as_str())
                        .ok_or("no bot to dispatch to")?
                        .to_string()
                }
            };
            let project = match project {
                Some(project) => project.clone(),
                None => {
                    let projects = projects(client)?;
                    projects
                        .first()
                        .and_then(|project| project["id"].as_str())
                        .ok_or("no project to dispatch into")?
                        .to_string()
                }
            };
            let mut body = json!({ "bot": bot, "project": project, "instruction": instruction });
            if let Some(thread) = thread {
                body["thread"] = json!(thread);
            }
            if let Some(issue) = issue {
                body["issue"] = json!(issue);
            }
            if retry_fresh {
                body["retry"] = json!("fresh");
            }
            let dispatch: Value = client
                .post("/dispatches", &body)
                .map_err(|error| error.to_string())?;
            println!("{}", one_line_dispatch(&dispatch));
            Ok(())
        }
        Some("list") => {
            let dispatches: Value = client.get("/dispatches").map_err(|error| error.to_string())?;
            let rows = dispatches["dispatches"].as_array().cloned().unwrap_or_default();
            if rows.is_empty() {
                println!("no dispatches");
                return Ok(());
            }
            for dispatch in rows {
                println!("{}", one_line_dispatch(&dispatch));
            }
            Ok(())
        }
        Some("show") => {
            let id = words.get(1).ok_or("dispatch show needs an id")?;
            let dispatch: Value = client
                .get(&format!("/dispatches/{id}"))
                .map_err(|error| error.to_string())?;
            println!("{}", serde_json::to_string_pretty(&dispatch).unwrap_or_default());
            Ok(())
        }
        Some("steer") => {
            let id = words.get(1).ok_or("dispatch steer needs an id")?;
            let text = words[2..].join(" ");
            if text.trim().is_empty() {
                return Err("dispatch steer needs something to say".into());
            }
            let dispatch: Value = client
                .post(&format!("/dispatches/{id}/steer"), &json!({ "text": text }))
                .map_err(|error| error.to_string())?;
            println!("{}", one_line_dispatch(&dispatch));
            Ok(())
        }
        Some("cancel") => {
            let id = words.get(1).ok_or("dispatch cancel needs an id")?;
            let reason = words[2..].join(" ");
            let dispatch: Value = client
                .post(
                    &format!("/dispatches/{id}/cancel"),
                    &json!({ "reason": reason }),
                )
                .map_err(|error| error.to_string())?;
            println!("{}", one_line_dispatch(&dispatch));
            Ok(())
        }
        _ => Err("usage: monkeyd dispatch new|list|show|steer|cancel".into()),
    }
}

/// One dispatch on one line: what it is, where it stands, and what it said.
fn one_line_dispatch(dispatch: &Value) -> String {
    format!(
        "{}  {}  {}  {}",
        dispatch["id"].as_str().unwrap_or("?"),
        dispatch["state"].as_str().unwrap_or("?"),
        dispatch["bot"].as_str().unwrap_or("?"),
        dispatch["summary"]
            .as_str()
            .or_else(|| dispatch["assignment"].as_str())
            .unwrap_or("")
    )
}

/// The asks the engine is waiting on: list them, answer one, or turn it down.
fn ask(client: &Client, words: &[String]) -> Result<(), String> {
    match words {
        [verb] if verb == "list" => {
            let open: Value = client.get("/asks").map_err(|error| error.to_string())?;
            let asks = open["asks"].as_array().cloned().unwrap_or_default();
            if asks.is_empty() {
                println!("no open asks");
                return Ok(());
            }
            for ask in asks {
                println!(
                    "{}  {}  [{}]",
                    ask["id"].as_str().unwrap_or("?"),
                    ask["title"].as_str().unwrap_or("?").replace('\n', " / "),
                    ask["options"]
                        .as_array()
                        .map(|options| options
                            .iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(", "))
                        .unwrap_or_default()
                );
            }
            Ok(())
        }
        [verb, id, value] if verb == "answer" => {
            let answered: Value = client
                .post(&format!("/asks/{id}/answer"), &json!({ "answer": value }))
                .map_err(|error| error.to_string())?;
            println!(
                "answered {} with {}",
                ask_id(&answered),
                answered["answer"].as_str().unwrap_or(value)
            );
            Ok(())
        }
        [verb, id] if verb == "decline" => {
            let answered: Value = client
                .post(&format!("/asks/{id}/answer"), &json!({ "decline": true }))
                .map_err(|error| error.to_string())?;
            println!("declined {}", ask_id(&answered));
            Ok(())
        }
        _ => Err("usage: monkeyd ask list | ask answer <ask> <value> | ask decline <ask>".into()),
    }
}

fn ask_id(ask: &Value) -> &str {
    ask["id"].as_str().unwrap_or("?")
}

fn config_command(state: &Path, words: &[String]) -> Result<(), String> {
    match words {
        [verb] if verb == "show" => {
            match ModelConfig::load(state) {
                Ok(config) => {
                    println!("base_url {}", config.base_url);
                    println!("model {}", config.model);
                    println!("key_file {}", config.key_file.display());
                    match config.read_key() {
                        Ok(_) => println!("key present"),
                        Err(error) => println!("key unusable: {error}"),
                    }
                }
                Err(error) => println!("{error}"),
            }
            match ImageConfig::load(state) {
                Ok(Some(image)) => {
                    println!("image_base_url {}", image.base_url);
                    println!("image_model {}", image.model);
                    println!("image_key_file {}", image.key_file.display());
                    match image.read_key() {
                        Ok(_) => println!("image key present"),
                        Err(error) => println!("image key unusable: {error}"),
                    }
                }
                Ok(None) => println!("image endpoint: none (no avatars are drawn here)"),
                Err(error) => println!("image endpoint: {error}"),
            }
            Ok(())
        }
        [verb, rest @ ..] if verb == "set" => {
            let mut base_url = None;
            let mut model = None;
            let mut key_file = None;
            let mut index = 0;
            while index < rest.len() {
                let word = rest[index].as_str();
                let value = rest
                    .get(index + 1)
                    .cloned()
                    .ok_or_else(|| format!("{word} needs a value"))?;
                match word {
                    "--base-url" => base_url = Some(value),
                    "--model" => model = Some(value),
                    "--key-file" => key_file = Some(value),
                    other => return Err(format!("unknown option {other:?}")),
                }
                index += 2;
            }
            let base_url = base_url.ok_or("--base-url is required")?;
            let model = model.ok_or("--model is required")?;
            config::save_config(state, &base_url, &model, key_file.as_deref())
                .map_err(|error| error.to_string())?;
            println!("wrote {}", ModelConfig::path(state).display());
            Ok(())
        }
        [verb] if verb == "key" => {
            let key = read_secret()?;
            let path = config::save_key(state, &key).map_err(|error| error.to_string())?;
            println!("wrote {} (mode 0600)", path.display());
            Ok(())
        }
        [verb, rest @ ..] if verb == "engine" => engine_command(state, rest),
        [verb, rest @ ..] if verb == "image" => image_command(state, rest),
        _ => Err("usage: monkeyd config show | config set ... | config key | config engine ... | \
                 config image ..."
            .into()),
    }
}

fn engine_command(state: &Path, words: &[String]) -> Result<(), String> {
    match words {
        [verb] if verb == "show" => {
            match EngineConfig::load(state) {
                Ok(Some(config)) => {
                    println!("kind {}", config.kind.as_str());
                    println!("model {}", config.model);
                    println!(
                        "agent_dir {}",
                        config.agent_dir.display()
                    );
                    println!(
                        "overlay {}",
                        config
                            .overlay
                            .map(|path| path.display().to_string())
                            .unwrap_or_else(|| "(none)".to_string())
                    );
                    println!("key_file {}", config.key_file.display());
                }
                Ok(None) => println!("no [engine] configured: the model endpoint answers"),
                Err(error) => println!("{error}"),
            }
            Ok(())
        }
        [verb] if verb == "off" => {
            config::clear_engine(state).map_err(|error| error.to_string())?;
            println!("removed [engine]: the model endpoint answers");
            Ok(())
        }
        [verb, rest @ ..] if verb == "kind" => {
            let Some(kind_raw) = rest.first() else {
                return Err("config engine kind needs omp, claude-code, codex or grok-build".into());
            };
            let kind = monkey_app::EngineKind::parse(kind_raw)
                .ok_or_else(|| format!("unknown engine kind {kind_raw:?}"))?;
            let mut model = None;
            let mut index = 1;
            while index < rest.len() {
                let word = rest[index].as_str();
                let value = rest
                    .get(index + 1)
                    .cloned()
                    .ok_or_else(|| format!("{word} needs a value"))?;
                match word {
                    "--model" => model = Some(value),
                    other => return Err(format!("unknown option {other:?}")),
                }
                index += 2;
            }
            config::set_engine_kind(state, kind, model.as_deref())
                .map_err(|error| error.to_string())?;
            println!(
                "set engine kind {} in {}",
                kind.as_str(),
                ModelConfig::path(state).display()
            );
            Ok(())
        }
        [verb, rest @ ..] if verb == "set" => {
            let mut model = None;
            let mut overlay = None;
            let mut agent_dir = None;
            let mut key_file = None;
            let mut index = 0;
            while index < rest.len() {
                let word = rest[index].as_str();
                let value = rest
                    .get(index + 1)
                    .cloned()
                    .ok_or_else(|| format!("{word} needs a value"))?;
                match word {
                    "--model" => model = Some(value),
                    "--overlay" => overlay = Some(value),
                    "--agent-dir" => agent_dir = Some(value),
                    "--key-file" => key_file = Some(value),
                    other => return Err(format!("unknown option {other:?}")),
                }
                index += 2;
            }
            let model = model.ok_or("--model is required, as provider/model-id")?;
            config::save_engine(
                state,
                &model,
                overlay.as_deref(),
                key_file.as_deref(),
                agent_dir.as_deref(),
            )
            .map_err(|error| error.to_string())?;
            println!("wrote [engine] into {}", ModelConfig::path(state).display());
            Ok(())
        }
        _ => Err("usage: monkeyd config engine set --model PROVIDER/MODEL [--overlay FILE] \
                 [--agent-dir DIR] [--key-file FILE] | config engine kind omp|claude-code|codex|grok-build \
                 [--model NAME] | config engine show | config engine off"
            .into()),
    }
}

fn image_command(state: &Path, words: &[String]) -> Result<(), String> {
    match words {
        [verb] if verb == "show" => {
            match ImageConfig::load(state) {
                Ok(Some(config)) => {
                    println!("base_url {}", config.base_url);
                    println!("model {}", config.model);
                    println!("key_file {}", config.key_file.display());
                    match config.read_key() {
                        Ok(_) => println!("key present"),
                        Err(error) => println!("key unusable: {error}"),
                    }
                }
                Ok(None) => println!("no [image] configured: no avatars are drawn here"),
                Err(error) => println!("{error}"),
            }
            Ok(())
        }
        [verb] if verb == "off" => {
            config::clear_image(state).map_err(|error| error.to_string())?;
            println!("removed [image]: no avatars are drawn here");
            Ok(())
        }
        [verb, rest @ ..] if verb == "set" => {
            let mut base_url = None;
            let mut model = None;
            let mut key_file = None;
            let mut index = 0;
            while index < rest.len() {
                let word = rest[index].as_str();
                let value = rest
                    .get(index + 1)
                    .cloned()
                    .ok_or_else(|| format!("{word} needs a value"))?;
                match word {
                    "--base-url" => base_url = Some(value),
                    "--model" => model = Some(value),
                    "--key-file" => key_file = Some(value),
                    other => return Err(format!("unknown option {other:?}")),
                }
                index += 2;
            }
            let base_url = base_url.ok_or("--base-url is required")?;
            let model = model.ok_or("--model is required")?;
            config::save_image(state, &base_url, &model, key_file.as_deref())
                .map_err(|error| error.to_string())?;
            println!("wrote [image] into {}", ModelConfig::path(state).display());
            Ok(())
        }
        _ => Err("usage: monkeyd config image set --base-url URL --model NAME [--key-file FILE] | \
                 config image show | config image off"
            .into()),
    }
}

fn projects(client: &Client) -> Result<Vec<Value>, String> {
    let projects: Value = client.get("/projects").map_err(|error| error.to_string())?;
    Ok(projects["projects"].as_array().cloned().unwrap_or_default())
}

fn choose_project(client: &Client, wanted: Option<&str>) -> Result<Value, String> {
    let projects = projects(client)?;
    match wanted {
        Some(id) => projects
            .into_iter()
            .find(|project| project["id"].as_str() == Some(id))
            .ok_or_else(|| format!("no project {id}")),
        None => match projects.as_slice() {
            [only] => Ok(only.clone()),
            [] => Err("no projects yet: monkeyd project new <folder>".into()),
            _ => Err("more than one project: pass --project <id>".into()),
        },
    }
}

fn parse_project_and_words(client: &Client, words: &[String]) -> Result<(Value, String), String> {
    let mut project_id = None;
    let mut text: Vec<&str> = Vec::new();
    let mut args = words.iter();
    while let Some(word) = args.next() {
        if word == "--project" {
            project_id = Some(args.next().ok_or("--project needs an id")?.as_str());
        } else {
            text.push(word);
        }
    }
    let project = choose_project(client, project_id)?;
    Ok((project, text.join(" ")))
}

/// Reads markdown from stdin, or from the terminal until Ctrl-D.
fn read_markdown() -> Result<String, String> {
    let stdin = std::io::stdin();
    if stdin.is_terminal() {
        eprintln!("write the plan, then press Ctrl-D");
    }
    let mut text = String::new();
    stdin
        .lock()
        .read_to_string(&mut text)
        .map_err(|error| format!("could not read the plan: {error}"))?;
    if text.trim().is_empty() {
        return Err("the plan is empty".into());
    }
    Ok(text)
}

/// Reads the key from stdin, without echoing it when a person is typing.
fn read_secret() -> Result<String, String> {
    let stdin = std::io::stdin();
    if stdin.is_terminal() {
        eprintln!("paste the model key, then press Enter (it is not echoed)");
        return rpassword::read_password().map_err(|error| format!("could not read the key: {error}"));
    }
    let mut text = String::new();
    stdin
        .lock()
        .read_to_string(&mut text)
        .map_err(|error| format!("could not read the key: {error}"))?;
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::captain_text;
    use serde_json::json;

    #[test]
    fn cli_prints_a_root_answer_entrys_plain_text_fallback_without_parsing_the_annotation() {
        let answer = json!({
            "entries": [
                {"role": "person", "parts": [{"kind": "text", "text": "status?"}]},
                {"role": "captain", "parts": [{"kind": "text", "text": "Earlier streamed line."}]},
                {"role": "captain", "parts": [{"kind": "text", "text": "Two issues need attention."}],
                 "root_answer": {
                    "version": 1,
                    "person_entry_id": "person-1",
                    "status": "complete",
                    "observed_at": "2026-12-21T18:00:00Z",
                    "coverage": [],
                    "sections": [{"kind": "status", "title": "Now", "items": [
                        {"text": "An issue is in review.", "refs": ["issue:p1:i1"]}]}],
                    "sources": [{"ref": "issue:p1:i1", "kind": "issue", "label": "Recorded issue",
                        "observed_at": "2026-12-21T18:00:00Z",
                        "target": {"kind": "issue", "project": "p1", "issue": "i1"}}],
                    "actions": []
                 }}
            ]
        });
        let printed = captain_text(&answer);
        assert_eq!(
            printed,
            "Earlier streamed line.\nTwo issues need attention.\n"
        );
        assert!(!printed.contains("person_entry_id"));
        assert!(!printed.contains("root_answer"));
    }
}
