//! Composer wire: message attachments and reply_to entries over both message
//! routes, against a mock model that records what the engine was asked.

mod common;

use std::fs::{self, File};
use std::path::Path;

use common::{Daemon, MockModel, folder};
use monkey_app::ports::{MAX_ATTACHMENT_FILE_BYTES, MAX_ATTACHMENT_TOTAL_BYTES};
use monkeyd::config;
use serde_json::{Value, json};
use tempfile::TempDir;

const KEY: &str = "composer-wire-not-a-secret";

fn daemon_state(tmp: &TempDir, mock: &MockModel) -> std::path::PathBuf {
    let state = tmp.path().join("state");
    config::save_config(&state, &mock.base_url, "mock-model", None).unwrap();
    config::save_key(&state, KEY).unwrap();
    state
}

fn last_message(mock: &MockModel, index: usize) -> String {
    mock.requests()[index].body["messages"]
        .as_array()
        .unwrap()
        .last()
        .and_then(|message| message["content"].as_str())
        .unwrap_or_default()
        .to_string()
}

fn raw_post(state: &Path, path: &str, body: &Value) -> (u16, Value) {
    let (status, text) = monkeyd::http::request(
        &state.join("monkey.sock"),
        "POST",
        path,
        Some(&body.to_string()),
    )
    .unwrap();
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

fn messages_paths(project: &str, bot: &str, thread: &str) -> Vec<String> {
    vec![
        format!("/projects/{project}/threads/{thread}/messages"),
        format!("/bots/{bot}/threads/{thread}/messages"),
    ]
}

#[test]
fn attachments_and_reply_to_work_over_both_message_routes() {
    let tmp = TempDir::new().unwrap();
    let mock = MockModel::start("noted");
    let state = daemon_state(&tmp, &mock);
    let project_folder = folder(tmp.path(), "composer");
    fs::create_dir_all(project_folder.join("files")).unwrap();
    fs::write(project_folder.join("files/spec.txt"), b"spec bytes").unwrap();
    let outside = tmp.path().join("outside.txt");
    fs::write(&outside, b"outside bytes").unwrap();

    let daemon = Daemon::start(&state);
    let client = daemon.client();
    let project = client
        .post("/projects", &json!({ "folder": project_folder }))
        .unwrap();
    let project_id = project["id"].as_str().unwrap().to_string();
    let bot = project["bots"][0].as_str().unwrap().to_string();
    let thread = project["thread"].as_str().unwrap().to_string();

    // Text with no attachments behaves exactly as before.
    let first = client
        .post(
            &format!("/projects/{project_id}/threads/{thread}/messages"),
            &json!({ "text": "hello" }),
        )
        .unwrap();
    let first_entry = &first["entries"][0];
    assert_eq!(first_entry["parts"][0]["kind"], "text");
    assert_eq!(first_entry["parts"][0]["text"], "hello");
    assert_eq!(first_entry["parts"].as_array().unwrap().len(), 1);
    assert!(first_entry["reply_to"].is_null());
    assert!(first["entries"][1]["reply_to"].is_null());
    assert_eq!(last_message(&mock, 0), "hello");
    let first_id = first_entry["id"].as_str().unwrap().to_string();

    // The bots route: text, an absolute attachment, a project-relative one,
    // and a reply to the earlier entry.
    let second = client
        .post(
            &format!("/bots/{bot}/threads/{thread}/messages"),
            &json!({
                "text": "two files",
                "attachments": [
                    { "path": outside.to_string_lossy(), "name": "Outside.txt" },
                    { "path": "files/spec.txt" }
                ],
                "reply_to": first_id,
            }),
        )
        .unwrap();
    let person = &second["entries"][0];
    assert_eq!(person["reply_to"], json!(first_id));
    let parts = person["parts"].as_array().unwrap();
    assert_eq!(parts.len(), 3, "{person}");
    assert_eq!(parts[0], json!({ "kind": "text", "text": "two files" }));
    assert_eq!(parts[1]["kind"], "file");
    assert_eq!(parts[1]["name"], "Outside.txt");
    assert_eq!(parts[1]["size"], 13);
    let outside_stored = parts[1]["path"].as_str().unwrap().to_string();
    assert_eq!(parts[2]["kind"], "file");
    assert_eq!(parts[2]["name"], "spec.txt");
    assert_eq!(parts[2]["size"], 10);
    let spec_stored = parts[2]["path"].as_str().unwrap().to_string();
    let person_id = person["id"].as_str().unwrap().to_string();

    for (stored, original, bytes) in [
        (&outside_stored, outside.as_path(), b"outside bytes".as_slice()),
        (
            &spec_stored,
            project_folder.join("files/spec.txt").as_path(),
            b"spec bytes".as_slice(),
        ),
    ] {
        let stored_path = Path::new(stored);
        assert!(stored_path.is_absolute(), "{stored}");
        assert!(stored_path.starts_with(&state), "{stored} is in durable state");
        assert_ne!(stored_path, original, "never references the sender's location");
        assert_eq!(fs::read(stored_path).unwrap(), bytes);
        assert!(
            stored.contains(&format!("{person_id}/")),
            "stored under the entry: {stored}"
        );
    }
    assert!(outside_stored.ends_with("0-Outside.txt"), "{outside_stored}");
    assert!(spec_stored.ends_with("1-spec.txt"), "{spec_stored}");

    // Moving or deleting the sender's file leaves the stored copy intact.
    fs::remove_file(&outside).unwrap();
    fs::remove_file(project_folder.join("files/spec.txt")).unwrap();
    assert_eq!(fs::read(&outside_stored).unwrap(), b"outside bytes");

    let prompt = last_message(&mock, 1);
    assert!(prompt.contains(&outside_stored), "{prompt}");
    assert!(prompt.contains(&spec_stored), "{prompt}");
    assert!(prompt.contains("the person attached a file"), "{prompt}");
    assert!(prompt.contains("Outside.txt"), "{prompt}");
    assert!(
        prompt.contains(&format!("Replying to person entry {first_id}:")),
        "{prompt}"
    );
    assert!(prompt.contains("> hello"), "{prompt}");
    assert!(prompt.contains("two files"), "{prompt}");

    // Every entry payload carries the new fields: both thread reads.
    for path in [
        format!("/bots/{bot}/threads/{thread}"),
        format!("/projects/{project_id}/threads/{thread}"),
    ] {
        let transcript = client.get(&path).unwrap();
        let entries = transcript["entries"].as_array().unwrap();
        let entry = entries
            .iter()
            .find(|entry| entry["id"] == json!(person_id))
            .expect("the attached message is served");
        assert_eq!(entry["reply_to"], json!(first_id));
        assert_eq!(entry["parts"], person["parts"]);
        let first_served = entries
            .iter()
            .find(|entry| entry["id"] == json!(first_id))
            .expect("the replied-to entry is served");
        assert!(first_served["reply_to"].is_null());
    }

    // The project alias route accepts an attachment-only message too.
    let third = client
        .post(
            &format!("/projects/{project_id}/threads/{thread}/messages"),
            &json!({
                "attachments": [{ "path": outside_stored, "name": "Copy of outside.txt" }],
                "reply_to": person_id,
            }),
        )
        .unwrap();
    let third_person = &third["entries"][0];
    assert_eq!(third_person["parts"].as_array().unwrap().len(), 1);
    assert_eq!(third_person["parts"][0]["kind"], "file");
    assert_eq!(third_person["parts"][0]["name"], "Copy of outside.txt");
    assert_eq!(third_person["parts"][0]["size"], 13);
    assert_eq!(third_person["reply_to"], json!(person_id));
    let third_stored = third_person["parts"][0]["path"].as_str().unwrap();
    assert!(third_stored.ends_with("0-Copy-of-outside.txt"), "{third_stored}");
    assert_eq!(fs::read(third_stored).unwrap(), b"outside bytes");
    let third_prompt = last_message(&mock, 2);
    assert!(third_prompt.contains(third_stored), "{third_prompt}");
    assert!(third_prompt.contains("> two files"), "{third_prompt}");
    assert!(
        third_prompt.contains(&format!("Replying to person entry {person_id}:")),
        "{third_prompt}"
    );

    daemon.stop();
}

#[test]
fn refused_sends_are_typed_and_store_no_draft_on_either_route() {
    let tmp = TempDir::new().unwrap();
    let mock = MockModel::start("noted");
    let state = daemon_state(&tmp, &mock);
    let project_folder = folder(tmp.path(), "composer-errors");
    fs::write(project_folder.join("notes.txt"), "project notes").unwrap();

    let daemon = Daemon::start(&state);
    let client = daemon.client();
    let project = client
        .post("/projects", &json!({ "folder": project_folder }))
        .unwrap();
    let project_id = project["id"].as_str().unwrap().to_string();
    let bot = project["bots"][0].as_str().unwrap().to_string();
    let thread = project["thread"].as_str().unwrap().to_string();

    let bots = client.get("/bots").unwrap();
    let root = bots["bots"]
        .as_array()
        .unwrap()
        .iter()
        .find(|bot| bot["kind"] == "root")
        .expect("the root bot exists");
    let root_id = root["id"].as_str().unwrap().to_string();
    let root_threads = client.get(&format!("/bots/{root_id}/threads")).unwrap();
    let root_thread = root_threads["threads"][0]["id"].as_str().unwrap().to_string();
    let root_message = client
        .post(
            &format!("/bots/{root_id}/threads/{root_thread}/messages"),
            &json!({ "text": "root hello" }),
        )
        .unwrap();
    let root_entry = root_message["entries"][0]["id"].as_str().unwrap().to_string();
    assert_eq!(mock.requests().len(), 1);

    let entries_now = |client: &monkeyd::Client| -> usize {
        client
            .get(&format!("/bots/{bot}/threads/{thread}"))
            .unwrap()["entries"]
            .as_array()
            .unwrap()
            .len()
    };
    let attachments_dir = state
        .join("projects")
        .join(&project_id)
        .join("threads")
        .join(&thread)
        .join("attachments");

    let missing_abs = tmp.path().join("does-not-exist.txt");
    let big = tmp.path().join("big.bin");
    let big_file = File::create(&big).unwrap();
    big_file
        .set_len(MAX_ATTACHMENT_FILE_BYTES + 1)
        .unwrap();
    let nine_mb = tmp.path().join("nine.bin");
    let nine_file = File::create(&nine_mb).unwrap();
    nine_file.set_len(9 * 1024 * 1024).unwrap();

    for path in messages_paths(&project_id, &bot, &thread) {
        let before = entries_now(&client);

        // Missing absolute file: 400 naming the path; nothing stored.
        let (status, body) = raw_post(
            &state,
            &path,
            &json!({
                "text": "draft missing",
                "attachments": [{ "path": missing_abs.to_string_lossy() }],
            }),
        );
        assert_eq!(status, 400, "{path}: {body}");
        assert!(
            body["error"]
                .as_str()
                .unwrap()
                .contains(&missing_abs.to_string_lossy().to_string()),
            "{path}: {body}"
        );
        assert_eq!(entries_now(&client), before, "{path}: draft text was not stored");

        // Missing relative file, resolved against the project root.
        let (status, body) = raw_post(
            &state,
            &path,
            &json!({
                "text": "draft relative",
                "attachments": [{ "path": "files/nope.txt" }],
            }),
        );
        assert_eq!(status, 400, "{path}: {body}");
        let error = body["error"].as_str().unwrap();
        assert!(error.contains("files/nope.txt"), "{path}: {body}");
        assert_eq!(entries_now(&client), before);

        // Over the per-file cap: 400 naming the file and the cap.
        let (status, body) = raw_post(
            &state,
            &path,
            &json!({
                "text": "draft big",
                "attachments": [{ "path": big.to_string_lossy() }],
            }),
        );
        assert_eq!(status, 400, "{path}: {body}");
        let error = body["error"].as_str().unwrap();
        assert!(error.contains(&big.to_string_lossy().to_string()), "{error}");
        assert!(error.contains(&MAX_ATTACHMENT_FILE_BYTES.to_string()), "{error}");
        assert_eq!(entries_now(&client), before);

        // Over the per-message cap: 400 naming the file and the total cap,
        // and every copy already made for the refused entry is cleaned up.
        let copies: Vec<Value> = (0..6)
            .map(|_| json!({ "path": nine_mb.to_string_lossy() }))
            .collect();
        let (status, body) = raw_post(
            &state,
            &path,
            &json!({ "text": "draft total", "attachments": copies }),
        );
        assert_eq!(status, 400, "{path}: {body}");
        let error = body["error"].as_str().unwrap();
        assert!(error.contains(&nine_mb.to_string_lossy().to_string()), "{error}");
        assert!(
            error.contains(&MAX_ATTACHMENT_TOTAL_BYTES.to_string()),
            "{error}"
        );
        assert_eq!(entries_now(&client), before);
        assert!(
            !attachments_dir.exists()
                || fs::read_dir(&attachments_dir).unwrap().next().is_none(),
            "a refused send leaves no copied attachments"
        );

        // A reply naming an entry in another thread is a typed 404.
        let (status, body) = raw_post(
            &state,
            &path,
            &json!({ "text": "draft foreign reply", "reply_to": root_entry }),
        );
        assert_eq!(status, 404, "{path}: {body}");
        assert!(body["error"].as_str().unwrap().contains(&root_entry), "{body}");
        assert_eq!(entries_now(&client), before);

        // An unknown entry in this thread is also a typed 404.
        let (status, body) = raw_post(
            &state,
            &path,
            &json!({ "text": "draft unknown reply", "reply_to": "nosuchentry" }),
        );
        assert_eq!(status, 404, "{path}: {body}");
        assert_eq!(entries_now(&client), before);

        // A malformed reply id and malformed attachment shapes are 400s.
        let (status, _) = raw_post(
            &state,
            &path,
            &json!({ "text": "draft bad reply", "reply_to": "BAD/ID" }),
        );
        assert_eq!(status, 400);
        let (status, _) = raw_post(
            &state,
            &path,
            &json!({ "text": "draft bad shape", "attachments": [{ "name": "no path" }] }),
        );
        assert_eq!(status, 400);
        let (status, _) = raw_post(
            &state,
            &path,
            &json!({ "text": "draft extra field", "attachments": [{ "path": "notes.txt", "kind": "x" }] }),
        );
        assert_eq!(status, 400);
        assert_eq!(entries_now(&client), before);
    }

    // None of the refused sends reached the engine.
    assert_eq!(mock.requests().len(), 1);

    // A relative path on a projectless thread cannot resolve: 400 naming it.
    let (status, body) = raw_post(
        &state,
        &format!("/bots/{root_id}/threads/{root_thread}/messages"),
        &json!({
            "text": "root relative",
            "attachments": [{ "path": "notes.txt" }],
        }),
    );
    assert_eq!(status, 400, "{body}");
    assert!(body["error"].as_str().unwrap().contains("notes.txt"), "{body}");
    assert_eq!(mock.requests().len(), 1);

    daemon.stop();
}
