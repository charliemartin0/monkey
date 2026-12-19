//! Opt-in integration regression using the pinned omp and a loopback provider.

use std::fs;
use std::io::{BufRead, BufReader};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use monkey_app::{Clock, Dispatcher, ProjectStore, use_cases};
use monkey_domain::{DispatchState, EvidenceContent, EvidenceKind};
use monkey_fs::FsStore;
use monkeyd::{Dispatches, SystemClock};
use tempfile::TempDir;

struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn git(root: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

#[test]
#[ignore = "requires omp 19.6.1, python3, and an isolated HOME"]
fn ignored_evidence_survives_a_real_isolated_task_and_staging_is_cleaned() {
    let home = std::env::var("MONKEY_TEST_HOME").expect("set MONKEY_TEST_HOME to an isolated HOME");
    assert_eq!(std::env::var("HOME").unwrap(), home);
    let omp_bin = std::env::var("MONKEY_REAL_OMP").expect("set MONKEY_REAL_OMP");
    let version = Command::new(&omp_bin).arg("--version").output().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&version.stdout).trim(),
        "omp/19.6.1"
    );

    let tmp = TempDir::new_in(&home).unwrap();
    let repo = tmp.path().join("repo");
    fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-b", "main"]);
    git(&repo, &["config", "user.name", "Evidence fixture"]);
    git(&repo, &["config", "user.email", "evidence@example.invalid"]);
    fs::write(repo.join(".gitignore"), "*.png\n").unwrap();
    fs::write(repo.join("tracked.txt"), "original\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "fixture"]);

    let script = tmp.path().join("provider.py");
    let marker = tmp.path().join("stage-path");
    fs::write(&script, include_str!("fixtures/evidence-provider.py")).unwrap();
    let child = Command::new("python3")
        .arg(&script)
        .arg(&marker)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut server = Server(child);
    let mut port = String::new();
    BufReader::new(server.0.stdout.take().unwrap())
        .read_line(&mut port)
        .unwrap();
    let port: u16 = port.trim().parse().unwrap();

    let state = tmp.path().join("state");
    let agent = tmp.path().join("agent");
    fs::create_dir(&agent).unwrap();
    fs::write(agent.join("models.yml"), format!(
        "providers:\n  local:\n    baseUrl: http://127.0.0.1:{port}/v1\n    apiKey: TEST_KEY\n    models:\n      - id: test\n        name: test\n        api: openai-completions\n        reasoning: false\n        input: [text]\n        contextWindow: 32768\n        maxTokens: 4096\n        cost: {{input: 0, output: 0, cacheRead: 0, cacheWrite: 0}}\n"
    )).unwrap();
    let key = tmp.path().join("fixture-key");
    fs::write(&key, "fixture").unwrap();
    fs::set_permissions(&key, fs::Permissions::from_mode(0o600)).unwrap();
    let store = Arc::new(FsStore::open(&state).unwrap());
    let project = use_cases::create_project(&*store, &SystemClock, repo.to_str().unwrap()).unwrap();
    let omp = monkey_omp::OmpEngine::start(monkey_omp::EngineConfig {
        bin: omp_bin.into(),
        model: "local/test".into(),
        agent_dir: agent,
        key_file: key,
        work_dir: tmp.path().to_owned(),
        request_timeout: Duration::from_secs(60),
        ready_timeout: Duration::from_secs(60),
        ..Default::default()
    })
    .unwrap();
    omp.project_agent(&monkey_omp::AgentDefinition {
        name: project.default_bot().to_string(),
        description: "fixture worker".into(),
        model: Some("local/test".into()),
        tools: vec!["bash".into()],
        mcp: None,
        blocking: true,
        body: "Perform the task.".into(),
    })
    .unwrap();
    let dispatcher: Arc<dyn Dispatcher> = Arc::new(monkey_omp::OmpDispatcher::new(&omp).unwrap());
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let dispatches = Dispatches::new(Arc::clone(&store), clock, Some(dispatcher));
    let dispatches = Arc::new(dispatches);
    let dispatch = dispatches
        .start(
            project.default_bot().as_str(),
            project.id().as_str(),
            "Write ignored evidence",
            None,
            None,
        )
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(90);
    let settled = loop {
        let current = store.dispatch(dispatch.id()).unwrap();
        if current.state().is_terminal() && dispatches.running() == 0 {
            break current;
        }
        assert!(
            Instant::now() < deadline,
            "dispatch timed out: {:?}",
            current.state()
        );
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(settled.state(), DispatchState::Settled, "{settled:?}");
    let evidence = settled.result().unwrap().evidence();
    assert_eq!(evidence.len(), 2);
    let EvidenceContent::File(path) = evidence[0].content() else {
        panic!("{evidence:?}")
    };
    let expected = base64::engine::general_purpose::STANDARD
        .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=")
        .unwrap();
    assert_eq!(fs::read(state.join(path)).unwrap(), expected);
    assert_eq!(evidence[1].kind(), EvidenceKind::Note);
    assert!(
        matches!(evidence[1].content(), EvidenceContent::Text(text) if text.starts_with("missing:"))
    );
    let staging = fs::read_to_string(marker).unwrap();
    assert!(!Path::new(&staging).exists(), "staging survived settlement");
    let branch = settled.branch().unwrap();
    assert_eq!(
        git(&repo, &["diff", "--name-only", "main", branch]),
        "tracked.txt"
    );
    assert_eq!(git(&repo, &["status", "--porcelain"]), "");
    assert_eq!(
        fs::read_to_string(repo.join("tracked.txt")).unwrap(),
        "original\n"
    );
}
