//! What the window shows: the project, its captain's transcript, and the plan.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::{Value, json};

use crate::state::{Backend, Snapshot};
/// The window talks to a local `monkeyd` over its unix socket.
pub struct UnixBackend {
    socket: PathBuf,
    project: Option<String>,
    resolved: Mutex<Option<(String, String)>>,
}

impl UnixBackend {
    pub fn new(socket: impl Into<PathBuf>, project: Option<String>) -> UnixBackend {
        UnixBackend {
            socket: socket.into(),
            project,
            resolved: Mutex::new(None),
        }
    }

    /// The project and thread to show, from `--project` or the only project there is.
    fn target(&self) -> Result<(String, String), String> {
        if let Some((project, thread)) = self.resolved.lock().expect("target lock").clone() {
            return Ok((project, thread));
        }
        let projects = self.get("/projects")?;
        let projects = projects["projects"].as_array().cloned().unwrap_or_default();
        let chosen = match &self.project {
            Some(id) => projects
                .iter()
                .find(|project| project["id"].as_str() == Some(id.as_str()))
                .cloned()
                .ok_or_else(|| format!("no project {id}"))?,
            None => match projects.as_slice() {
                [only] => only.clone(),
                [] => return Err(no_project()),
                _ => projects
                    .last()
                    .cloned()
                    .ok_or_else(|| "no projects".to_string())?,
            },
        };
        let project = chosen["id"].as_str().unwrap_or_default().to_string();
        let thread = chosen["thread"].as_str().unwrap_or_default().to_string();
        *self.resolved.lock().expect("target lock") = Some((project.clone(), thread.clone()));
        Ok((project, thread))
    }

    fn get(&self, path: &str) -> Result<Value, String> {
        self.call("GET", path, None)
    }

    fn post(&self, path: &str, body: &Value) -> Result<Value, String> {
        self.call("POST", path, Some(body.to_string()))
    }

    fn call(&self, method: &str, path: &str, body: Option<String>) -> Result<Value, String> {
        let body = body.unwrap_or_default();
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: monkeyd\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let raw = unix_request(&self.socket, &request)?;
        let (status, text) = split_response(&raw)?;
        let value: Value = serde_json::from_str(&text)
            .map_err(|error| format!("monkeyd answered with something odd: {error}"))?;
        if status != 200 && status != 201 {
            let message = value
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("no reason given");
            return Err(message.to_string());
        }
        Ok(value)
    }
}

impl Backend for UnixBackend {
    fn snapshot(&self) -> Result<Snapshot, String> {
        let (project, _) = self.target()?;
        let detail = self.get(&format!("/projects/{project}"))?;
        let captains: Vec<crate::state::CaptainView> = detail["captains"]
            .as_array()
            .map(|captains| captains.iter().map(captain_view).collect())
            .unwrap_or_default();

        let plans = self.get(&format!("/projects/{project}/plans"))?;
        let plan = plans["plans"]
            .as_array()
            .and_then(|plans| plans.last())
            .map(|summary| {
                let id = summary["id"].as_str().unwrap_or_default();
                self.get(&format!("/projects/{project}/plans/{id}"))
                    .map(|plan| {
                        let latest = plan["versions"]
                            .as_array()
                            .and_then(|versions| versions.last())
                            .cloned()
                            .unwrap_or(Value::Null);
                        crate::state::PlanView {
                            id: id.to_string(),
                            title: plan["title"].as_str().unwrap_or("Plan").to_string(),
                            gate: plan["gate"].as_str().unwrap_or("open").to_string(),
                            markdown: latest["markdown"].as_str().unwrap_or_default().to_string(),
                        }
                    })
            })
            .transpose()?;

        let issues = self.get(&format!("/projects/{project}/issues"))?;
        let issues = issues["issues"]
            .as_array()
            .map(|issues| issues.iter().map(issue_view).collect())
            .unwrap_or_default();

        let mut snapshot = Snapshot {
            project: Some(crate::state::ProjectView {
                id: project.clone(),
                name: detail["name"].as_str().unwrap_or("project").to_string(),
                roots: detail["roots"]
                    .as_array()
                    .map(|roots| {
                        roots
                            .iter()
                            .filter_map(|root| root.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default(),
            }),
            captains,
            plan,
            issues,
            asks: Vec::new(),
        };

        // The engine's turn state and its asks. Both routes are newer than the daemon this
        // window first learned from, so a route that does not exist yet is a quiet default
        // — settled, nothing waiting — never a failed window.
        if let Ok(live) = self.get(&format!("/projects/{project}/live")) {
            snapshot.apply_live(&live_reply(&live));
        }
        if let Ok(asks) = self.get(&format!("/projects/{project}/asks")) {
            snapshot.asks = asks["asks"]
                .as_array()
                .map(|asks| asks.iter().map(ask_view).collect())
                .unwrap_or_default();
        }
        Ok(snapshot)
    }

    fn poll_live(&self, fetch_asks: bool) -> Result<crate::state::LiveReply, String> {
        let (project, _) = self.target()?;
        let live = self.get(&format!("/projects/{project}/live"))?;
        let mut reply = live_reply(&live);
        if fetch_asks {
            let asks = self.get(&format!("/projects/{project}/asks"))?;
            reply.asks = Some(
                asks["asks"]
                    .as_array()
                    .map(|asks| asks.iter().map(ask_view).collect())
                    .unwrap_or_default(),
            );
        }
        Ok(reply)
    }

    fn send(&self, text: &str) -> Result<(), String> {
        let (project, thread) = self.target()?;
        self.post(
            &format!("/projects/{project}/threads/{thread}/messages"),
            &json!({ "text": text }),
        )?;
        Ok(())
    }

    fn set_issue_status(&self, issue: &str, status: &str) -> Result<(), String> {
        let (project, _) = self.target()?;
        self.post(
            &format!("/projects/{project}/issues/{issue}/status"),
            &json!({ "status": status }),
        )?;
        Ok(())
    }

    /// One live call's whole output. The route answers plain text while the turn is live and
    /// a JSON 410 once it settled, so it is read here rather than through `get`, which only
    /// speaks JSON and treats a 410 as a failure.
    fn tool_output(&self, call: &str) -> Result<crate::state::ToolOutput, String> {
        let (project, thread) = self.target()?;
        let request = format!(
            "GET /projects/{project}/threads/{thread}/tools/{call} HTTP/1.1\r\nHost: monkeyd\r\nConnection: close\r\n\r\n"
        );
        let raw = unix_request(&self.socket, &request)?;
        let (status, text) = split_response(&raw)?;
        match status {
            200 => Ok(crate::state::ToolOutput::Lines(lines_of(&text))),
            410 => Ok(crate::state::ToolOutput::Settled),
            _ => Err(serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|value| value["error"].as_str().map(str::to_string))
                .unwrap_or_else(|| format!("monkeyd answered {status} for call {call}"))),
        }
    }

    fn answer_ask(&self, ask: &str, answer: Option<&str>, decline: bool) -> Result<(), String> {
        let (project, _) = self.target()?;
        let body = match answer {
            Some(answer) if !decline => json!({ "answer": answer }),
            _ => json!({ "decline": true }),
        };
        self.post(&format!("/projects/{project}/asks/{ask}/answer"), &body)?;
        Ok(())
    }
}

/// `GET /projects/:id/live` answers one poll: per thread, the `status` the wire names and
/// the `live` object (context, queue, and the stream itself); per captain, the rollup the
/// rail reads. The window copies it and decides nothing.
fn live_reply(live: &Value) -> crate::state::LiveReply {
    let threads = live["threads"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|thread| {
            let id = thread
                .get("thread")
                .and_then(Value::as_str)
                .or_else(|| thread.get("id").and_then(Value::as_str))?;
            let view = &thread["live"];
            Some(crate::state::ThreadLive {
                thread: id.to_string(),
                status: crate::state::TurnState::parse(
                    thread["status"].as_str().unwrap_or("idle"),
                ),
                open_asks: thread["open_asks"].as_u64().unwrap_or(0) as usize,
                entry: view["message_id"].as_str().unwrap_or_default().to_string(),
                streaming: view["streaming"].as_bool().unwrap_or(false),
                settled: view["settled"].as_bool().unwrap_or(false),
                text: view["text"].as_str().unwrap_or_default().to_string(),
                tools: view["tools"]
                    .as_array()
                    .map(|tools| {
                        tools
                            .iter()
                            .map(|tool| crate::state::LiveToolView {
                                call: tool["call_id"]
                                    .as_str()
                                    .or_else(|| tool["call"].as_str())
                                    .unwrap_or_default()
                                    .to_string(),
                                name: tool["name"].as_str().unwrap_or_default().to_string(),
                                summary: tool["summary"].as_str().unwrap_or_default().to_string(),
                                tail: lines_of(tool["tail"].as_str().unwrap_or_default()),
                                lines: tool["lines"].as_u64().unwrap_or(0) as usize,
                                done: tool["done"].as_bool().unwrap_or(false),
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
                context_percent: view["context_percent"].as_u64().map(|p| p as u8),
                queued: view["queued"].as_u64().unwrap_or(0) as usize,
            })
        })
        .collect();
    let captains = live["captains"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|rollup| {
            let id = rollup
                .get("captain")
                .and_then(Value::as_str)
                .or_else(|| rollup.get("id").and_then(Value::as_str))?;
            Some((
                id.to_string(),
                crate::state::TurnState::parse(rollup["status"].as_str().unwrap_or("idle")),
            ))
        })
        .collect();
    crate::state::LiveReply {
        threads,
        captains,
        asks: None,
    }
}


fn issue_view(issue: &Value) -> crate::state::IssueView {
    crate::state::IssueView {
        id: issue["id"].as_str().unwrap_or_default().to_string(),
        captain: issue["captain"].as_str().unwrap_or_default().to_string(),
        title: issue["title"].as_str().unwrap_or_default().to_string(),
        status: crate::state::Status::parse(issue["status"].as_str().unwrap_or("todo")),
        body: issue["body"].as_str().unwrap_or_default().to_string(),
    }
}

/// A captain and its threads, each thread carrying the entries it holds.
fn captain_view(captain: &Value) -> crate::state::CaptainView {
    let threads = captain["threads"]
        .as_array()
        .map(|threads| threads.iter().map(thread_view).collect())
        .unwrap_or_default();
    crate::state::CaptainView {
        id: captain["id"].as_str().unwrap_or_default().to_string(),
        name: captain["name"].as_str().unwrap_or("captain").to_string(),
        threads,
        turn: crate::state::TurnState::Idle,
    }
}

fn thread_view(thread: &Value) -> crate::state::ThreadView {
    let entries: Vec<crate::state::EntryView> = thread["entries"]
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .map(|entry| crate::state::EntryView {
                    id: entry["id"].as_str().unwrap_or_default().to_string(),
                    role: entry["role"].as_str().unwrap_or("system").to_string(),
                    parts: entry["parts"]
                        .as_array()
                        .map(|parts| parts.iter().map(part_view).collect())
                        .unwrap_or_default(),
                })
                .collect()
        })
        .unwrap_or_default();
    crate::state::ThreadView {
        id: thread["id"].as_str().unwrap_or_default().to_string(),
        title: crate::state::ThreadView::title_of(&entries),
        entries,
        // Settled, nothing waiting, nothing queued: the `/live` route says otherwise when
        // the engine runs, and a thread the route never names is a resting one.
        live: crate::state::LiveView::default(),
    }
}

/// Text as lines: what a tool route answers with, kept whole.
fn lines_of(text: &str) -> Vec<String> {
    let body = text.strip_suffix('\n').unwrap_or(text);
    if body.is_empty() {
        return Vec::new();
    }
    body.split('\n').map(str::to_string).collect()
}

fn part_view(part: &Value) -> crate::state::PartView {
    match part["kind"].as_str().unwrap_or("text") {
        "table" => crate::state::PartView::Table {
            columns: strings(&part["columns"]),
            rows: part["rows"]
                .as_array()
                .map(|rows| rows.iter().map(strings).collect())
                .unwrap_or_default(),
        },
        "graph" => crate::state::PartView::Graph {
            title: part["title"].as_str().unwrap_or("graph").to_string(),
            series: part["series"]
                .as_array()
                .map(|series| series.iter().map(series_view).collect())
                .unwrap_or_default(),
        },
        "report" => crate::state::PartView::Report {
            title: part["title"].as_str().unwrap_or("report").to_string(),
            body: part["body"].as_str().unwrap_or_default().to_string(),
        },
        "tool" => crate::state::PartView::Tool {
            call: part["call"].as_str().unwrap_or_default().to_string(),
            command: part["command"].as_str().unwrap_or_default().to_string(),
            output: strings(&part["output"]),
            done: part["done"].as_bool().unwrap_or(false),
        },
        "crew" => crate::state::PartView::Crew {
            name: part["name"].as_str().unwrap_or_default().to_string(),
            line: part["line"].as_str().unwrap_or_default().to_string(),
        },
        _ => crate::state::PartView::Text(
            part["text"].as_str().unwrap_or_default().to_string(),
        ),
    }
}

fn series_view(series: &Value) -> crate::state::SeriesView {
    crate::state::SeriesView {
        label: series["label"].as_str().unwrap_or("series").to_string(),
        points: series["points"]
            .as_array()
            .map(|points| {
                points
                    .iter()
                    .filter_map(|point| match point.as_array().map(Vec::as_slice) {
                        Some([x, y]) => Some((x.as_f64()?, y.as_f64()?)),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default(),
    }
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .map(|item| item.as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

fn no_project() -> String {
    "no project yet: create one with `monkeyd project new <folder>`".to_string()
}

fn unix_request(socket: &Path, request: &str) -> Result<Vec<u8>, String> {
    use std::io::{Read, Write};
    let mut stream = std::os::unix::net::UnixStream::connect(socket).map_err(|_| {
        format!(
            "monkeyd is not running at {}: start it with `monkeyd serve`",
            socket.display()
        )
    })?;
    stream
        .write_all(request.as_bytes())
        .map_err(|error| format!("could not talk to monkeyd: {error}"))?;
    stream
        .shutdown(std::net::Shutdown::Write)
        .map_err(|error| format!("could not talk to monkeyd: {error}"))?;
    let mut raw = Vec::new();
    stream
        .read_to_end(&mut raw)
        .map_err(|error| format!("could not read monkeyd's answer: {error}"))?;
    Ok(raw)
}

fn split_response(raw: &[u8]) -> Result<(u16, String), String> {
    let end = raw
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or_else(|| "monkeyd answered without headers".to_string())?;
    let head = String::from_utf8_lossy(&raw[..end]);
    let status = head
        .split_whitespace()
        .nth(1)
        .and_then(|status| status.parse().ok())
        .ok_or_else(|| "monkeyd answered without a status".to_string())?;
    Ok((
        status,
        String::from_utf8_lossy(&raw[end + 4..]).to_string(),
    ))
}

/// One ask from `GET /projects/:id/asks`: open first, then the settled record. Each carries
/// thread, captain, question, detail, options, resolution and answer. Today's route carries
/// no clock reading, so an answered ask's line shows how it went without a time rather than
/// invent one — the spec flags the gap.
fn ask_view(ask: &Value) -> crate::state::AskView {
    // The route's word for the question is `title` (MONK-15's ask record); `question` is
    // accepted so the shape the spec names and the shape the wire ships stay one.
    let question = ask
        .get("question")
        .and_then(Value::as_str)
        .or_else(|| ask.get("title").and_then(Value::as_str))
        .unwrap_or_default()
        .to_string();
    let resolution = match ask["resolution"].as_str() {
        // The window holds no rule about which words mean no: the wire says `declined`.
        Some("declined") => crate::state::AskResolution::Answered {
            answer: "Decline".to_string(),
            at: asked_at(ask),
        },
        Some("answered") => crate::state::AskResolution::Answered {
            answer: ask["answer"].as_str().unwrap_or_default().to_string(),
            at: asked_at(ask),
        },
        _ => crate::state::AskResolution::Open,
    };
    crate::state::AskView {
        id: ask["id"].as_str().unwrap_or_default().to_string(),
        captain: ask["captain"].as_str().unwrap_or_default().to_string(),
        thread: ask["thread"].as_str().unwrap_or_default().to_string(),
        detail: ask["detail"].as_str().map(str::to_string),
        options: strings(&ask["options"]),
        approval: ask["approval"].as_bool().unwrap_or(false),
        opened_at: asked_at(ask),
        resolution,
        question,
    }
}

/// The clock reading a person says: "10:14" out of the wire's ISO moment. Until the route
/// grows an answered-at, the record's time is the moment the ask was put.
fn asked_at(ask: &Value) -> String {
    ask.get("at")
        .or_else(|| ask.get("answered_at"))
        .or_else(|| ask.get("opened_at"))
        .and_then(Value::as_str)
        .map(crate::state::hhmm)
        .unwrap_or_default()
}
