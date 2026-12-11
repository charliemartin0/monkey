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
        let captains = detail["captains"]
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

        Ok(Snapshot {
            project: Some(crate::state::ProjectView {
                id: project,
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
        })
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
    }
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
