//! The monkeyd command line: run the daemon, create a project, list projects.

use std::path::PathBuf;
use std::process::ExitCode;

use monkey_core::{Store, default_state_root};
use monkeyd::Client;
use serde_json::{Value, json};

const USAGE: &str = "\
monkeyd - the Monkey daemon

Usage:
  monkeyd [--state DIR] serve
  monkeyd [--state DIR] project new <folder>
  monkeyd [--state DIR] project list

The state root defaults to $MONKEY_STATE, else $XDG_DATA_HOME/monkey, else
~/.local/share/monkey. A server install runs with --state /var/lib/otter/monkey.
The daemon listens on <state>/monkey.sock.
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
        } else if arg == "-h" || arg == "--help" {
            print!("{USAGE}");
            return Ok(());
        } else if arg == "-V" || arg == "--version" {
            println!("monkeyd {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        } else {
            words.push(arg);
        }
    }

    let state = state.unwrap_or_else(default_state_root);
    let store = Store::open(&state).map_err(|e| e.to_string())?;
    let client = Client::new(store.socket_path());

    match words.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["serve"] => monkeyd::serve(&state).map_err(|e| e.to_string()),
        ["project", "new", folder] => project_new(&client, folder),
        ["project", "list"] => project_list(&client),
        [] => {
            print!("{USAGE}");
            Ok(())
        }
        other => Err(format!("unknown command {:?}\n\n{USAGE}", other.join(" "))),
    }
}

fn project_new(client: &Client, folder: &str) -> Result<(), String> {
    let project: Value = client
        .post("/projects", &json!({ "folder": folder }))
        .map_err(|e| e.to_string())?;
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

fn project_list(client: &Client) -> Result<(), String> {
    let projects: Value = client.get("/projects").map_err(|e| e.to_string())?;
    let projects = projects["projects"].as_array().cloned().unwrap_or_default();
    if projects.is_empty() {
        println!("no projects yet");
        return Ok(());
    }
    for project in projects {
        println!(
            "{}  {}  {}",
            project["id"].as_str().unwrap_or("?"),
            project["name"].as_str().unwrap_or("?"),
            project["roots"].as_array().and_then(|r| r.first()).and_then(Value::as_str).unwrap_or("?")
        );
    }
    Ok(())
}
