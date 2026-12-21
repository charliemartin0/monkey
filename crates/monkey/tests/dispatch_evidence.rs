//! Dispatch evidence in the window: typed parsing of every kind (unknown kinds ignored),
//! before/after pairing and single items, notes as muted lines rather than images, image
//! pairing on one displayed size, mermaid diagrams through the existing renderer, raw reads
//! by index through the client and the worker, honest failed reads, empty evidence drawing
//! nothing, and no fetch until the person opens the evidence surface.

use std::collections::{BTreeMap, HashSet};
use std::io::{Read, Write};
use std::os::unix::net::UnixListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use monkey::client::UnixBackend;
use monkey::dispatch_diff::DetailTab;
use monkey::evidence::{
    EvidenceBody, EvidenceGroup, EvidenceItem, EvidenceKind, Family, layout, parse_result_evidence,
};
use monkey::state::{
    Backend, CaptainView, ConversationDispatch, ConversationResult, EntryView, Link, LiveReply,
    LiveView, Page, PartView, RawState, Snapshot, State, ThreadView, TurnState,
};
use monkey::{demo, theme, view::view};
use rune::{Env, Key, KeyEvent, Mods, Runtime};

fn scene(setup: fn(&mut State), size: (f32, f32)) -> Runtime<State> {
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = demo::snapshot();
    state.fixture = true;
    setup(&mut state);
    let mut runtime = Runtime::new(state, view, size, Env::new(true, 1.0));
    runtime.frame(0.0);
    settle(&mut runtime);
    runtime
}

fn settle(runtime: &mut Runtime<State>) {
    for _ in 0..60 {
        if !runtime.frame(1.0 / 60.0) && runtime.wake_deadline().is_none() {
            break;
        }
    }
}

fn element(runtime: &Runtime<State>, key: &str) -> Option<rune::ElementInfo> {
    runtime
        .elements()
        .into_iter()
        .find(|element| !element.exiting && element.key.as_deref() == Some(key))
}

fn drawn(runtime: &Runtime<State>, key: &str) -> bool {
    element(runtime, key).is_some()
}

fn shown(runtime: &Runtime<State>, key: &str) -> String {
    element(runtime, key)
        .and_then(|element| element.text)
        .unwrap_or_else(|| panic!("{key} is not drawn as text"))
}

fn all_text(runtime: &Runtime<State>) -> String {
    runtime
        .elements()
        .into_iter()
        .filter(|element| !element.exiting)
        .filter_map(|element| element.text)
        .collect::<Vec<_>>()
        .join("\n")
}

fn press_enter(runtime: &mut Runtime<State>, key: &str) {
    runtime.update(|_, tx| tx.focus(key.to_string(), true));
    settle(runtime);
    assert!(
        element(runtime, key).is_some_and(|element| element.focused),
        "{key} takes focus"
    );
    runtime.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    settle(runtime);
}

fn wait_for(state: &mut State, ready: impl Fn(&State) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(4);
    while Instant::now() < deadline {
        state.apply();
        if ready(state) {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("the evidence read never arrived");
}

fn unique_keys(runtime: &Runtime<State>) -> bool {
    let keys: Vec<String> = runtime
        .elements()
        .into_iter()
        .filter(|element| !element.exiting)
        .filter_map(|element| element.key)
        .collect();
    let before = keys.len();
    let unique: HashSet<_> = keys.iter().collect();
    unique.len() == before
}

#[test]
fn typed_parsing_reads_every_evidence_kind_and_ignores_unknown_or_malformed_items() {
    let parsed = parse_result_evidence(&serde_json::json!([
        {"kind": "video", "label": "Clip", "content": "not a supported kind"},
        {"kind": "image_before", "label": "Before", "size": 10822,
         "path": "dispatches/d1/evidence/monkey-evidence/before.png"},
        {"kind": "image_after", "label": "After", "size": null, "path": "dispatches/d1/evidence/monkey-evidence/after.png"},
        {"kind": "image_after", "label": "No path"},
        {"kind": "diagram_before", "label": "Before", "size": 40, "content": "graph TD\n  A --> B"},
        {"kind": "diagram_after", "label": "After", "size": 52, "content": "flowchart LR\n  A --> B"},
        {"kind": "proof_before", "label": "Failing input", "size": 31, "content": "x -> error"},
        {"kind": "proof_after", "label": "After", "size": 23, "content": "x -> ok"},
        {"kind": "proof_before", "label": "No content"},
        {"kind": "note", "label": "After", "size": 55,
         "content": "missing: monkey-evidence/after.png was not found on the branch or worktree"}
    ]));
    assert_eq!(parsed.len(), 7, "unknown and malformed items are ignored");
    assert_eq!(
        parsed.iter().map(|item| item.index).collect::<Vec<_>>(),
        vec![1, 2, 4, 5, 6, 7, 9],
        "each kept item remembers its wire index for the raw route"
    );
    assert_eq!(parsed[0].kind, EvidenceKind::ImageBefore);
    assert_eq!(parsed[0].label, "Before");
    assert_eq!(parsed[0].size, Some(10822));
    assert_eq!(
        parsed[0].body,
        EvidenceBody::File {
            path: "dispatches/d1/evidence/monkey-evidence/before.png".into()
        }
    );
    assert_eq!(parsed[1].kind, EvidenceKind::ImageAfter);
    assert_eq!(parsed[1].size, None, "a vanished artifact's null size stays null");
    assert_eq!(parsed[2].kind, EvidenceKind::DiagramBefore);
    assert_eq!(parsed[2].content(), Some("graph TD\n  A --> B"));
    assert_eq!(parsed[3].kind, EvidenceKind::DiagramAfter);
    assert_eq!(parsed[4].kind, EvidenceKind::ProofBefore);
    assert_eq!(parsed[4].content(), Some("x -> error"));
    assert_eq!(parsed[5].kind, EvidenceKind::ProofAfter);
    assert_eq!(parsed[6].kind, EvidenceKind::Note);
    assert!(parsed[6].content().unwrap().starts_with("missing:"));

    assert!(parse_result_evidence(&serde_json::json!(null)).is_empty());
    assert!(parse_result_evidence(&serde_json::json!({"not": "a list"})).is_empty());
    assert!(parse_result_evidence(&serde_json::json!([])).is_empty());
}

#[test]
fn pairing_joins_matching_before_and_after_and_leaves_unpaired_items_alone() {
    let items = parse_result_evidence(&serde_json::json!([
        {"kind": "image_before", "label": "Before", "size": 1, "path": "a.png"},
        {"kind": "image_after", "label": "After", "size": 1, "path": "b.png"},
        {"kind": "diagram_before", "label": "Before", "size": 8, "content": "graph TD\nA-->B"},
        {"kind": "diagram_after", "label": "After", "size": 8, "content": "graph TD\nB-->A"},
        {"kind": "proof_before", "label": "Failing input", "size": 8, "content": "bad"},
        {"kind": "proof_after", "label": "After", "size": 3, "content": "ok"},
        {"kind": "proof_after", "label": "Extra proof", "size": 4, "content": "more"},
        {"kind": "image_before", "label": "Lonely before", "size": 1, "path": "c.png"},
        {"kind": "note", "label": "After", "size": 8, "content": "truncated: x"},
        {"kind": "diagram_before", "label": "Cross family", "size": 5, "content": "graph TD\nC"}
    ]));
    let plan = layout(&items);
    assert_eq!(plan.groups.len(), 6);
    match &plan.groups[0] {
        EvidenceGroup::Pair { family, before, after } => {
            assert_eq!(*family, Family::Image);
            assert_eq!(before.index, 0);
            assert_eq!(after.index, 1);
        }
        other => panic!("expected the image pair, got {other:?}"),
    }
    match &plan.groups[1] {
        EvidenceGroup::Pair { family, before, after } => {
            assert_eq!(*family, Family::Diagram);
            assert_eq!(before.index, 2);
            assert_eq!(after.index, 3);
        }
        other => panic!("expected the diagram pair, got {other:?}"),
    }
    match &plan.groups[2] {
        EvidenceGroup::Pair { family, before, after } => {
            assert_eq!(*family, Family::Proof);
            assert_eq!(before.index, 4);
            assert_eq!(after.index, 5);
        }
        other => panic!("expected the proof pair, got {other:?}"),
    }
    assert!(matches!(&plan.groups[3], EvidenceGroup::Single(item) if item.index == 6));
    assert!(matches!(&plan.groups[4], EvidenceGroup::Single(item) if item.index == 7));
    assert!(
        matches!(&plan.groups[5], EvidenceGroup::Single(item) if item.index == 9),
        "a diagram before never pairs with a proof after"
    );
    assert_eq!(plan.notes.len(), 1);
    assert_eq!(plan.notes[0].index, 8);
    assert_eq!(plan.notes[0].kind, EvidenceKind::Note);

    let lone = layout(&parse_result_evidence(&serde_json::json!([
        {"kind": "image_after", "label": "After only", "size": 1, "path": "b.png"}
    ])));
    assert!(matches!(&lone.groups[..], [EvidenceGroup::Single(item)] if item.kind == EvidenceKind::ImageAfter));
    assert!(lone.notes.is_empty());
}

#[test]
fn the_evidence_surface_renders_pairs_labels_note_and_draws_nothing_when_empty() {
    let runtime = scene(demo::dispatch_evidence_fixture_scene, (1440.0, 900.0));
    assert_eq!(runtime.state.dispatch_diff.as_ref().unwrap().tab, DetailTab::Evidence);
    assert_eq!(shown(&runtime, "dispatch-evidence-label"), "Evidence");
    let section = element(&runtime, "dispatch-evidence-label").unwrap();
    assert_eq!(section.text_color, Some(theme::muted()), "the section label stays muted");
    assert!(unique_keys(&runtime));

    let panel = element(&runtime, "dispatch-evidence-panel").expect("the evidence surface");
    assert!(panel.scroll_axes[1], "the evidence surface scrolls vertically");
    assert!(drawn(&runtime, "dispatch-diff-evidence-tab"));
    let evidence_tab = element(&runtime, "dispatch-diff-evidence-tab").unwrap();
    assert_eq!(evidence_tab.role, "tab");
    assert_eq!(evidence_tab.fill, theme::raised(), "the open tab carries the step");
    assert!(evidence_tab.focusable);
    let changes_tab = element(&runtime, "dispatch-diff-tab").unwrap();
    assert_eq!(changes_tab.role, "tab");
    assert!(changes_tab.focusable);
    assert!(element(&runtime, "dispatch-diff-close").unwrap().focusable);

    // Image pair: both frames share one displayed size, sit side by side and preserve aspect.
    let before = element(&runtime, "dispatch-evidence-0-image").expect("before image");
    let after = element(&runtime, "dispatch-evidence-1-image").expect("after image");
    assert_eq!((before.rect[2], before.rect[3]), (after.rect[2], after.rect[3]),
        "both sides of the image pair share one displayed size: {:?} vs {:?}",
        before.rect, after.rect);
    assert!(before.rect[2] > 0.0 && before.rect[3] > 0.0, "{:?}", before.rect);
    assert!(before.rect[0] + before.rect[2] <= after.rect[0] + 0.5,
        "the two sides sit side by side: {:?} {:?}", before.rect, after.rect);
    assert!((before.rect[2] / before.rect[3] - 1.6).abs() < 0.02, "16:10 frame: {:?}", before.rect);
    assert_eq!(before.fill, theme::ground(), "images sit on the ground");
    assert_eq!(before.border_color, Some(theme::line()), "a hairline edge frames the image");
    assert_eq!(shown(&runtime, "dispatch-evidence-0-label"), "Before");
    assert_eq!(shown(&runtime, "dispatch-evidence-1-label"), "After");
    let label = element(&runtime, "dispatch-evidence-0-label").unwrap();
    assert_eq!(label.text_color, Some(theme::muted()), "item labels stay muted");

    // Diagram pair: drawn through the window's existing mermaid renderer.
    assert!(drawn(&runtime, "dispatch-evidence-2-node-0"), "before diagram boxes");
    assert!(drawn(&runtime, "dispatch-evidence-3-node-0"), "after diagram boxes");
    assert_eq!(shown(&runtime, "dispatch-evidence-2-node-0"), "Request");
    let diagram_nodes: Vec<String> = runtime
        .elements()
        .into_iter()
        .filter_map(|element| element.key)
        .filter(|key| key.starts_with("dispatch-evidence-3-node-"))
        .collect();
    assert!(diagram_nodes.len() >= 5, "the after diagram draws its added node: {diagram_nodes:?}");

    // Proof pair: text/code excerpts on the settled code surface.
    assert!(shown(&runtime, "dispatch-evidence-4-proof-line-0").contains("curl"));
    assert!(shown(&runtime, "dispatch-evidence-5-proof-line-1").contains("250ms"));
    assert_eq!(shown(&runtime, "dispatch-evidence-4-label"), "Failing input");

    // The note is one muted line under the evidence section, never an image.
    let note = shown(&runtime, "dispatch-evidence-6-note");
    assert_eq!(
        note,
        "After — missing: monkey-evidence/detail.png was not found on the branch or worktree"
    );
    assert_eq!(element(&runtime, "dispatch-evidence-6-note").unwrap().text_color, Some(theme::muted()));
    assert!(!drawn(&runtime, "dispatch-evidence-6-image"));
    assert!(!drawn(&runtime, "dispatch-evidence-6-cell"));
    let raw_keys: Vec<usize> = runtime
        .state
        .evidence_cache("dispatch-1")
        .unwrap()
        .raw
        .keys()
        .copied()
        .collect();
    assert_eq!(raw_keys, vec![0, 1], "only file items are raw-fetched; inline items and notes are not");

    // Empty evidence draws nothing at all: no section header, no tab and no action.
    let empty = scene(demo::dispatch_diff_unified_fixture_scene, (1440.0, 900.0));
    assert!(drawn(&empty, "diff-viewer"), "the changes pane still works");
    assert!(!drawn(&empty, "dispatch-diff-evidence-tab"));
    assert!(!drawn(&empty, "dispatch-evidence-label"));
    assert!(!all_text(&empty).contains("Evidence"), "{}", all_text(&empty));
    let empty_group = scene(demo::dispatch_changes_fixture_scene, (1440.0, 900.0));
    assert!(!drawn(&empty_group, "part-turn-1-evidence-action"));
    assert!(!all_text(&empty_group).contains("View evidence"));
}

#[test]
fn an_unpaired_item_renders_alone_with_its_label() {
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = demo::snapshot();
    state.fixture = true;
    demo::dispatch_changes_fixture_scene(&mut state);
    let dispatch = state
        .snapshot
        .captains
        .last_mut()
        .and_then(|captain| captain.threads.last_mut())
        .and_then(|thread| thread.live.dispatches.get_mut("dispatch-1"))
        .expect("the settled dispatch");
    dispatch.result.as_mut().unwrap().evidence = vec![EvidenceItem {
        index: 0,
        kind: EvidenceKind::ImageAfter,
        label: "After only".into(),
        size: Some(demo::EVIDENCE_AFTER_PNG.len() as u64),
        body: EvidenceBody::File {
            path: "dispatches/dispatch-1/evidence/monkey-evidence/after.png".into(),
        },
    }];
    state.open_dispatch_evidence_fixture(
        "dispatch-1",
        demo::dispatch_files_fixture(),
        demo::dispatch_diff_fixture(false),
        &[(0, demo::EVIDENCE_AFTER_PNG.to_vec())],
    );
    let mut runtime = Runtime::new(state, view, (1440.0, 900.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    settle(&mut runtime);
    assert_eq!(shown(&runtime, "dispatch-evidence-0-label"), "After only");
    assert!(drawn(&runtime, "dispatch-evidence-0-image"));
    assert!(!drawn(&runtime, "dispatch-evidence-pair-0"), "an unpaired item has no partner slot");
}

#[test]
fn raw_evidence_fetch_by_index_reads_bytes_and_keeps_daemon_text_on_refusal() {
    let path = std::env::temp_dir().join(format!("monkey-evidence-client-{}.sock", std::process::id()));
    let listener = UnixListener::bind(&path).unwrap();
    let png: Vec<u8> = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 1, 2, 255];
    let body = png.clone();
    let server = std::thread::spawn(move || {
        let refused = r#"{"error":"evidence 9 was not found"}"#;
        let inline = r#"{"error":"evidence 0 is inline text, not a file artifact"}"#;
        for (expected, status, content_type, payload) in [
            ("GET /dispatches/d1/evidence/1/raw ", 200u16, "image/png", body.as_slice()),
            ("GET /dispatches/d1/evidence/9/raw ", 404, "application/json", refused.as_bytes()),
            ("GET /dispatches/d1/evidence/0/raw ", 400, "application/json", inline.as_bytes()),
        ] {
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = String::new();
            socket.read_to_string(&mut request).unwrap();
            assert!(request.starts_with(expected), "{request}");
            let head = format!(
                "HTTP/1.1 {status} OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n\r\n",
                payload.len()
            );
            socket.write_all(head.as_bytes()).unwrap();
            socket.write_all(payload).unwrap();
        }
    });
    let backend = UnixBackend::new(&path, None);
    let bytes = backend.dispatch_evidence_raw("d1", 1).unwrap();
    assert_eq!(&*bytes, &png[..], "binary bytes arrive untouched");
    assert_eq!(
        backend.dispatch_evidence_raw("d1", 9).unwrap_err(),
        "evidence 9 was not found"
    );
    assert_eq!(
        backend.dispatch_evidence_raw("d1", 0).unwrap_err(),
        "evidence 0 is inline text, not a file artifact"
    );
    server.join().unwrap();
    std::fs::remove_file(path).unwrap();
}

fn evidence_dispatch(id: &str) -> ConversationDispatch {
    ConversationDispatch {
        id: id.to_string(),
        bot: "quality-lead".into(),
        project: "brk1".into(),
        state: "settled".into(),
        branch: Some("feat/queue-retry".into()),
        result: Some(ConversationResult {
            summary: "Reviewed the queue worker and updated the retry policy.".into(),
            changed: vec!["crates/monkey/src/diff.rs".into()],
            evidence: demo::dispatch_evidence_fixture(),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn evidence_snapshot(dispatches: Vec<ConversationDispatch>) -> Snapshot {
    let mut snapshot = demo::snapshot();
    snapshot.captains.clear();
    snapshot.captains.push(CaptainView {
        id: "monkey".into(),
        name: "monkey".into(),
        turn: TurnState::Idle,
        threads: vec![ThreadView {
            id: "monkey-thread".into(),
            title: String::new(),
            entries: vec![
                EntryView {
                    id: "person".into(),
                    role: "person".into(),
                    parts: vec![PartView::Text("Review the queue worker before release.".into())],
                    route: None,
                    reply_to: None,
                    duration_ms: None,
                },
                EntryView {
                    id: "turn".into(),
                    role: "captain".into(),
                    route: None,
                    parts: vec![
                        PartView::Text("I've asked for a review.".into()),
                        PartView::Tool {
                            call: "call-1".into(),
                            name: "monkey.dispatch".into(),
                            command: String::new(),
                            output: vec![r#"{"id":"dispatch-1","state":"queued"}"#.into()],
                            done: true,
                            exit_code: None, duration_ms: None,
                            status: None,
                        },
                    ],
                    reply_to: None,
                    duration_ms: None,
                },
            ],
            live: LiveView {
                dispatches: dispatches
                    .into_iter()
                    .map(|dispatch| (dispatch.id.clone(), dispatch))
                    .collect(),
                ..Default::default()
            },
        }],
    });
    snapshot
}

type RawFixture = BTreeMap<usize, Result<Arc<[u8]>, String>>;

struct EvidenceBackend {
    snapshot: Mutex<Snapshot>,
    raws: Mutex<RawFixture>,
    raw_calls: Mutex<BTreeMap<(String, usize), usize>>,
    files_calls: AtomicUsize,
    diff_calls: AtomicUsize,
}

impl EvidenceBackend {
    fn new(snapshot: Snapshot, raws: RawFixture) -> Arc<Self> {
        Arc::new(EvidenceBackend {
            snapshot: Mutex::new(snapshot),
            raws: Mutex::new(raws),
            raw_calls: Mutex::new(BTreeMap::new()),
            files_calls: AtomicUsize::new(0),
            diff_calls: AtomicUsize::new(0),
        })
    }

    fn raw_calls(&self) -> BTreeMap<(String, usize), usize> {
        self.raw_calls.lock().unwrap().clone()
    }
}

impl Backend for EvidenceBackend {
    fn snapshot(&self) -> Result<Snapshot, String> {
        Ok(self.snapshot.lock().unwrap().clone())
    }

    fn poll_live(&self, _fetch_asks: bool) -> Result<LiveReply, String> {
        Ok(LiveReply::default())
    }

    fn send(&self, _text: &str) -> Result<(), String> {
        Ok(())
    }

    fn set_issue_status(&self, _project: &str, _issue: &str, _status: &str) -> Result<(), String> {
        Ok(())
    }

    fn answer_ask(&self, _ask: &str, _answer: Option<&str>, _decline: bool) -> Result<(), String> {
        Ok(())
    }

    fn dispatch_files(&self, _id: &str) -> Result<monkey::dispatch_diff::DispatchFiles, String> {
        self.files_calls.fetch_add(1, Ordering::SeqCst);
        Ok(demo::dispatch_files_fixture())
    }

    fn dispatch_diff(&self, _id: &str) -> Result<monkey::dispatch_diff::DispatchDiff, String> {
        self.diff_calls.fetch_add(1, Ordering::SeqCst);
        Ok(demo::dispatch_diff_fixture(false))
    }

    fn dispatch_evidence_raw(&self, id: &str, index: usize) -> Result<Arc<[u8]>, String> {
        *self
            .raw_calls
            .lock()
            .unwrap()
            .entry((id.to_string(), index))
            .or_insert(0) += 1;
        self.raws
            .lock()
            .unwrap()
            .get(&index)
            .cloned()
            .unwrap_or_else(|| Err(format!("evidence {index} was not found")))
    }

    fn tool_output(&self, _call: &str) -> Result<monkey::state::ToolOutput, String> {
        Err("a test backend has no tool output".into())
    }
}

fn live_state(backend: Arc<EvidenceBackend>, snapshot: Snapshot) -> State {
    let mut state = State::new(Link::new(backend));
    state.snapshot = snapshot;
    state.page = Page::Thread;
    state.thread = "monkey-thread".into();
    state.rail_open = false;
    state
}

#[test]
fn evidence_raw_bytes_are_fetched_once_on_open_and_cached_per_dispatch() {
    let snapshot = evidence_snapshot(vec![evidence_dispatch("dispatch-1"), evidence_dispatch("dispatch-2")]);
    let raws: RawFixture = [
        (0usize, Ok(Arc::<[u8]>::from(demo::EVIDENCE_BEFORE_PNG))),
        (1usize, Ok(Arc::<[u8]>::from(demo::EVIDENCE_AFTER_PNG))),
    ]
    .into_iter()
    .collect();
    let backend = EvidenceBackend::new(snapshot.clone(), raws);
    let mut state = live_state(backend.clone(), snapshot);

    // Nothing is fetched for dispatches the person has not opened.
    state.link.refresh();
    std::thread::sleep(Duration::from_millis(120));
    state.apply();
    assert!(backend.raw_calls().is_empty(), "no evidence fetch before any open");
    assert_eq!(backend.files_calls.load(Ordering::SeqCst), 0);

    // Opening the changes tab reads changes only; the evidence bytes still wait.
    state.open_dispatch_diff("dispatch-1", None);
    wait_for(&mut state, |state| {
        state.dispatch_diff.as_ref().is_some_and(|pane| pane.is_loaded())
    });
    assert_eq!(backend.files_calls.load(Ordering::SeqCst), 1);
    assert_eq!(backend.diff_calls.load(Ordering::SeqCst), 1);
    assert!(backend.raw_calls().is_empty(), "View changes does not fetch evidence");
    state.link.refresh();
    std::thread::sleep(Duration::from_millis(80));
    state.apply();
    assert!(backend.raw_calls().is_empty(), "no timer fetches evidence");

    // Opening the evidence tab starts one raw read per file item, by wire index.
    state.select_dispatch_evidence_tab();
    wait_for(&mut state, |state| {
        (0..=1).all(|index| {
            matches!(state.evidence_raw("dispatch-1", index), Some(RawState::Loaded))
                && state
                    .evidence_image("dispatch-1", index)
                    .is_some_and(|image| image.is_ready())
        })
    });
    assert_eq!(
        backend.raw_calls(),
        BTreeMap::from([
            (("dispatch-1".to_string(), 0), 1),
            (("dispatch-1".to_string(), 1), 1),
        ]),
        "one raw read per file item, never for the unopened dispatch"
    );
    assert_eq!(backend.files_calls.load(Ordering::SeqCst), 1, "the tab does not re-read changes");
    assert_eq!(backend.diff_calls.load(Ordering::SeqCst), 1);

    // Switching tabs, closing and reopening reuse the per-dispatch cache.
    state.select_dispatch_diff_all();
    assert_eq!(backend.raw_calls().len(), 2, "leaving the tab does not drop or refetch");
    state.select_dispatch_evidence_tab();
    state.close_dispatch_diff();
    state.open_dispatch_evidence("dispatch-1");
    wait_for(&mut state, |state| {
        state.dispatch_diff.as_ref().is_some_and(|pane| pane.is_loaded())
    });
    std::thread::sleep(Duration::from_millis(80));
    state.apply();
    assert_eq!(
        backend.raw_calls(),
        BTreeMap::from([
            (("dispatch-1".to_string(), 0), 1),
            (("dispatch-1".to_string(), 1), 1),
        ]),
        "reopening the evidence surface never refetches the same bytes"
    );
}

#[test]
fn refreshing_open_evidence_from_a_bot_inbox_keeps_the_person_in_the_inbox() {
    let snapshot = evidence_snapshot(vec![evidence_dispatch("dispatch-1")]);
    let raws: RawFixture = [
        (0usize, Ok(Arc::<[u8]>::from(demo::EVIDENCE_BEFORE_PNG))),
        (1usize, Ok(Arc::<[u8]>::from(demo::EVIDENCE_AFTER_PNG))),
    ]
    .into_iter()
    .collect();
    let backend = EvidenceBackend::new(snapshot.clone(), raws);
    let mut state = live_state(backend.clone(), snapshot);
    state.open_dispatch_evidence("dispatch-1");
    state.page = Page::BotInbox("quality-lead".into());
    let mut changed = evidence_dispatch("dispatch-1");
    changed.result.as_mut().unwrap().summary = "Revised summary.".into();
    let revised = evidence_snapshot(vec![changed]);
    *backend.snapshot.lock().unwrap() = revised.clone();
    state.link.refresh();
    wait_for(&mut state, |state| state.snapshot == revised);
    assert!(matches!(&state.page, Page::BotInbox(id) if id == "quality-lead"));
    let pane = state.dispatch_diff.as_ref().expect("the evidence pane stays open");
    assert_eq!(pane.dispatch, "dispatch-1");
    assert_eq!(pane.tab, DetailTab::Evidence);
}

#[test]
fn a_failed_raw_read_shows_a_quiet_honest_line_for_that_item() {
    let snapshot = evidence_snapshot(vec![evidence_dispatch("dispatch-1")]);
    let raws: RawFixture = [
        (0usize, Err("evidence 0 was not found".to_string())),
        (1usize, Ok(Arc::<[u8]>::from(demo::EVIDENCE_AFTER_PNG))),
    ]
    .into_iter()
    .collect();
    let backend = EvidenceBackend::new(snapshot.clone(), raws);
    let mut state = live_state(backend.clone(), snapshot);
    state.open_dispatch_evidence("dispatch-1");
    wait_for(&mut state, |state| {
        matches!(
            state.evidence_raw("dispatch-1", 0),
            Some(RawState::Failed(message)) if message == "evidence 0 was not found"
        ) && matches!(state.evidence_raw("dispatch-1", 1), Some(RawState::Loaded))
            && state
                .evidence_image("dispatch-1", 1)
                .is_some_and(|image| image.is_ready())
    });
    wait_for(&mut state, |state| {
        state.dispatch_diff.as_ref().is_some_and(|pane| pane.is_loaded())
    });

    let mut runtime = Runtime::new(state, view, (1440.0, 900.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    settle(&mut runtime);
    assert_eq!(
        shown(&runtime, "dispatch-evidence-0-image-unavailable"),
        "Image unavailable — evidence 0 was not found"
    );
    let unavailable = element(&runtime, "dispatch-evidence-0-image-unavailable").unwrap();
    assert_eq!(unavailable.text_color, Some(theme::muted()));
    assert!(!drawn(&runtime, "dispatch-evidence-0-image"), "no blank or broken box is left behind");
    assert!(drawn(&runtime, "dispatch-evidence-1-image"), "the other side still draws");
    assert_eq!(shown(&runtime, "dispatch-evidence-0-label"), "Before");
}

#[test]
fn undecodable_image_bytes_show_an_honest_line_too() {
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = demo::snapshot();
    state.fixture = true;
    demo::dispatch_evidence_group_fixture_scene(&mut state);
    state.open_dispatch_evidence("dispatch-1");
    assert!(state.record_evidence_raw(
        "dispatch-1",
        0,
        Ok(Arc::from(b"not an image".as_slice())),
    ));
    if let Some(image) = state.evidence_image("dispatch-1", 0) {
        let _ = image.wait();
    }
    let mut runtime = Runtime::new(state, view, (1440.0, 900.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    settle(&mut runtime);
    assert_eq!(
        shown(&runtime, "dispatch-evidence-0-image-unavailable"),
        "Image unavailable — the image could not be decoded"
    );
    assert!(!drawn(&runtime, "dispatch-evidence-0-image"));
}

#[test]
fn view_evidence_action_and_tab_are_keyboard_reachable_and_do_not_move_the_transcript() {
    let mut runtime = scene(demo::dispatch_evidence_group_fixture_scene, (1440.0, 900.0));
    let action = element(&runtime, "part-turn-1-evidence-action").expect("View evidence action");
    assert_eq!(action.role, "button");
    assert!(action.focusable);
    assert_eq!(shown(&runtime, "part-turn-1-evidence-action-label"), "View evidence");
    assert!(drawn(&runtime, "part-turn-1-changes-action"));

    press_enter(&mut runtime, "part-turn-1-evidence-action");
    let pane = runtime.state.dispatch_diff.as_ref().expect("the pane opens");
    assert_eq!(pane.tab, DetailTab::Evidence);
    assert_eq!(pane.dispatch, "dispatch-1");
    assert!(drawn(&runtime, "dispatch-evidence-label"), "the evidence surface is open");

    // The transcript behind the pane keeps its box while the evidence bytes arrive.
    let thread_before = element(&runtime, "thread-column").expect("the conversation stays").rect;
    let pane_before = element(&runtime, "dispatch-diff-pane").unwrap().rect;
    runtime.update(|state, _| {
        state.install_evidence_fixture(
            "dispatch-1",
            &[
                (0, demo::EVIDENCE_BEFORE_PNG.to_vec()),
                (1, demo::EVIDENCE_AFTER_PNG.to_vec()),
            ],
        );
    });
    runtime.frame(0.0);
    settle(&mut runtime);
    assert!(drawn(&runtime, "dispatch-evidence-0-image"));
    let thread_after = element(&runtime, "thread-column").unwrap().rect;
    let pane_after = element(&runtime, "dispatch-diff-pane").unwrap().rect;
    assert_eq!(thread_before, thread_after, "evidence appearing does not reflow the transcript");
    assert_eq!(pane_before, pane_after, "the pane keeps its box while items fill in");

    // Keyboard can move to Changes and back to Evidence, and the close control closes.
    press_enter(&mut runtime, "dispatch-diff-tab");
    assert_eq!(runtime.state.dispatch_diff.as_ref().unwrap().tab, DetailTab::Changes);
    assert!(!drawn(&runtime, "dispatch-evidence-label"));
    assert!(drawn(&runtime, "dispatch-diff-pending"), "the fixture's changes read waits for its answer");
    press_enter(&mut runtime, "dispatch-diff-evidence-tab");
    assert_eq!(runtime.state.dispatch_diff.as_ref().unwrap().tab, DetailTab::Evidence);
    assert_eq!(
        shown(&runtime, "dispatch-evidence-0-label"),
        "Before",
        "the cached and decoded evidence is still there after switching back"
    );
    assert!(drawn(&runtime, "dispatch-evidence-0-image"));
    assert!(drawn(&runtime, "dispatch-evidence-label"));
    press_enter(&mut runtime, "dispatch-diff-close");
    assert!(runtime.state.dispatch_diff.is_none());
    assert_eq!(shown(&runtime, "part-turn-1-evidence-action-label"), "View evidence");
}
