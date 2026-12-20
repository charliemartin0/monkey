#![cfg(unix)]

use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn wait_until(timeout: Duration, mut condition: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if condition() {
            return true;
        }
        thread::sleep(Duration::from_millis(100));
    }
    false
}

#[test]
fn replaced_daemon_executes_standin_and_releases_socket() {
    let temp = tempfile::tempdir().unwrap();
    let binary = temp.path().join("monkeyd");
    let replacement = temp.path().join("replacement");
    let marker = temp.path().join("activated");
    let state = temp.path().join("state");
    let socket = state.join("monkey.sock");
    fs::copy(env!("CARGO_BIN_EXE_monkeyd"), &binary).unwrap();
    let mut daemon = ChildGuard(
        Command::new(&binary)
            .arg("--state")
            .arg(&state)
            .arg("serve")
            .env("MONKEY_TEST_MARKER", &marker)
            .env_remove("MONKEY_UPDATE_FROM_VERSION")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    assert!(
        wait_until(Duration::from_secs(30), || {
            monkeyd::http::request(&socket, "GET", "/health", None).is_ok()
        }),
        "daemon did not start"
    );
    let mut ongoing = UnixStream::connect(&socket).unwrap();
    ongoing.write_all(b"GET /health HTTP/1.1\r\n").unwrap();
    thread::sleep(Duration::from_secs(1));

    fs::write(
        &replacement,
        "#!/bin/sh\nprintf '%s' \"$MONKEY_UPDATE_FROM_VERSION\" > \"$MONKEY_TEST_MARKER\"\nexec sleep 30\n",
    )
    .unwrap();
    fs::set_permissions(&replacement, fs::Permissions::from_mode(0o755)).unwrap();
    fs::rename(&replacement, &binary).unwrap();

    assert!(
        wait_until(Duration::from_secs(45), || {
            monkeyd::http::request(&socket, "GET", "/health", None)
                .ok()
                .and_then(|(_, body)| serde_json::from_str::<serde_json::Value>(&body).ok())
                .is_some_and(|body| body["update"]["pending"] == true)
        }),
        "pending update was not reported"
    );
    assert!(
        !marker.exists(),
        "activation interrupted the in-flight request"
    );
    drop(ongoing);
    assert!(
        wait_until(Duration::from_secs(60), || marker.exists()),
        "replacement did not activate"
    );
    assert_eq!(
        fs::read_to_string(&marker).unwrap(),
        env!("CARGO_PKG_VERSION")
    );
    assert!(
        daemon.0.try_wait().unwrap().is_none(),
        "stand-in exited early"
    );
    let listener = monkeyd::server::bind(&socket).expect("old listener must close on exec");
    drop(listener);
}

#[test]
fn invalid_replacement_keeps_old_daemon_serving() {
    let temp = tempfile::tempdir().unwrap();
    let binary = temp.path().join("monkeyd");
    let replacement = temp.path().join("replacement");
    let state = temp.path().join("state");
    let socket = state.join("monkey.sock");
    let log = temp.path().join("stderr");
    fs::copy(env!("CARGO_BIN_EXE_monkeyd"), &binary).unwrap();
    let mut daemon = ChildGuard(
        Command::new(&binary)
            .arg("--state")
            .arg(&state)
            .arg("serve")
            .env_remove("MONKEY_UPDATE_FROM_VERSION")
            .stdout(Stdio::null())
            .stderr(Stdio::from(fs::File::create(&log).unwrap()))
            .spawn()
            .unwrap(),
    );
    assert!(
        wait_until(Duration::from_secs(30), || {
            monkeyd::http::request(&socket, "GET", "/health", None).is_ok()
        }),
        "daemon did not start"
    );
    fs::write(&replacement, "not an executable image\n").unwrap();
    fs::set_permissions(&replacement, fs::Permissions::from_mode(0o755)).unwrap();
    fs::rename(&replacement, &binary).unwrap();
    assert!(
        wait_until(Duration::from_secs(45), || {
            fs::read_to_string(&log)
                .unwrap_or_default()
                .contains("update activation failed")
                || daemon.0.try_wait().unwrap().is_some()
        }),
        "failed exec was not reported"
    );
    assert!(
        fs::read_to_string(&log)
            .unwrap_or_default()
            .contains("update activation failed"),
        "daemon exited without reporting failed exec: {}",
        fs::read_to_string(&log).unwrap_or_default()
    );
    assert!(daemon.0.try_wait().unwrap().is_none());
    let (status, body) = monkeyd::http::request(&socket, "GET", "/health", None).unwrap();
    assert_eq!(status, 200);
    let body: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(body["update"]["pending"], true);
}
