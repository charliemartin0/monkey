//! Per-engine settings pages in Settings: one form per engine kind with exactly its fields,
//! save payloads (omitted vs cleared), typed errors in place next to their field, drafts kept
//! across refusals, and the picker and onboarding left intact.

use std::io::{Read, Write};
use std::os::unix::net::UnixListener;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use monkey::engine::{EngineConfig, SettingsSave};
use monkey::onboarding::{Action, Failure};
use monkey::state::{
    Backend, Link, LiveReply, Page, ProjectView, Snapshot, State, ToolOutput,
};
use monkey::theme;
use rune::{Env, Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};

const OMP_MODEL: &str = "synthetic/hf:deepseek-ai/DeepSeek-V4.1-Flash-1017";
const OMP_OVERLAY: &str = "/home/otter/.local/share/monkey/engine/extra-overlay.yml";
const OMP_AGENT_DIR: &str = "/home/otter/.local/share/monkey/engine/managed/provider-x1y2";
const CLAUDE_OVERLAY: &str = "/home/otter/.local/share/monkey/engine/claude-overlay.yml";
const OMP_BIN: &str = "/home/otter/.bun/bin/omp";
const CLAUDE_BIN: &str = "/home/otter/.local/bin/claude";
const ENGINE_KEY_PATH: &str = "/state/secret-text.key";

struct Fake {
    bootstrap: Value,
    config: Mutex<Value>,
    snapshot: Mutex<Snapshot>,
    actions: Mutex<Vec<Action>>,
    selection: Mutex<Result<Value, Failure>>,
    save: Mutex<Result<Value, Failure>>,
}

impl Fake {
    fn configured(config: Value) -> Fake {
        Fake {
            bootstrap: json!({"state":"configured","step":null}),
            config: Mutex::new(config),
            snapshot: Mutex::new(settings_snapshot()),
            actions: Mutex::new(Vec::new()),
            selection: Mutex::new(Ok(json!({}))),
            save: Mutex::new(Ok(json!({}))),
        }
    }
}

impl Backend for Fake {
    fn setup_bootstrap(&self) -> Result<(Value, Value), Failure> {
        Ok((self.bootstrap.clone(), self.config.lock().unwrap().clone()))
    }
    fn setup_action(&self, action: &Action) -> Result<Value, Failure> {
        self.actions.lock().unwrap().push(action.clone());
        match action {
            Action::SelectEngine { .. } | Action::SelectBootstrapEngine { .. } => {
                self.selection.lock().unwrap().clone()
            }
            Action::SaveEngineSettings(_) => self.save.lock().unwrap().clone(),
            _ => Ok(self.config.lock().unwrap().clone()),
        }
    }
    fn snapshot(&self) -> Result<Snapshot, String> {
        Ok(self.snapshot.lock().unwrap().clone())
    }
    fn poll_live(&self, _: bool) -> Result<LiveReply, String> {
        Ok(LiveReply::default())
    }
    fn send(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn set_issue_status(&self, _project: &str, _: &str, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn answer_ask(&self, _: &str, _: Option<&str>, _: bool) -> Result<(), String> {
        Ok(())
    }
    fn tool_output(&self, _: &str) -> Result<ToolOutput, String> {
        Ok(ToolOutput::Settled)
    }
}

fn settings_snapshot() -> Snapshot {
    Snapshot {
        project: Some(ProjectView {
            id: "p1".into(),
            name: "demo".into(),
            roots: vec!["/home/otter/demo".into()],
        }),
        project_names: vec![("p1".into(), "demo".into())],
        ..Default::default()
    }
}

fn caps(full: bool) -> Value {
    json!({
        "persistent_session": true,
        "resume_by_id": true,
        "mid_turn_steering": full,
        "thinking_stream": true,
        "tool_events": true,
        "ask_person": full,
        "subagents": full,
        "worktree_fan_out": full,
        "host_tools": full
    })
}

fn label_of(kind: &str) -> &'static str {
    match kind {
        "omp" => "omp",
        "claude-code" => "Claude Code",
        "codex" => "Codex CLI",
        _ => "Grok Build",
    }
}

fn bin_of(kind: &str) -> &'static str {
    match kind {
        "omp" => OMP_BIN,
        "claude-code" => CLAUDE_BIN,
        "codex" => "/home/otter/.local/bin/codex",
        _ => "/home/otter/.local/bin/grok",
    }
}

fn config_with(
    selected: &str,
    status: &str,
    detail: Option<&str>,
    key_present: bool,
    key_mode_ok: bool,
) -> Value {
    let invites = |kind: &str| {
        let entry_status = if kind == selected { status } else { "ok" };
        let entry_detail = if kind == selected { detail } else { None };
        let full = kind == "omp";
        let (install_hint, sign_in_hint) = match kind {
            "omp" => (
                "Install omp 19.6.1 and make `omp` available (`$MONKEY_OMP` or PATH).",
                "Configure a model key with `monkeyd config key` and models.yml in the agent directory.",
            ),
            "claude-code" => (
                "Install Claude Code so `claude` is on PATH (`$MONKEY_CLAUDE` overrides it).",
                "Run `claude auth login`; Monkey uses the CLI's own sign-in and never stores a key.",
            ),
            "codex" => (
                "Install the Codex CLI so `codex` is on PATH (`$MONKEY_CODEX` overrides it).",
                "Run `codex login`; Monkey uses the CLI's own sign-in and never stores a key.",
            ),
            _ => (
                "Install Grok Build so `grok` is on PATH (`$MONKEY_GROK` overrides it).",
                "Run `grok login`; Monkey uses the CLI's own sign-in and never stores a key.",
            ),
        };
        let selected_here = kind == selected;
        let settings = match kind {
            "omp" => json!({
                "kind": "omp",
                "label": "omp",
                "bin": OMP_BIN,
                "model": selected_here.then_some(OMP_MODEL),
                "overlay": selected_here.then_some(OMP_OVERLAY),
                "agent_dir": if selected_here { OMP_AGENT_DIR } else { "/home/otter/.local/share/monkey/engine/omp" },
                "key_present": key_present,
                "key_mode_ok": key_mode_ok
            }),
            "claude-code" => json!({
                "kind": "claude-code",
                "label": "Claude Code",
                "bin": CLAUDE_BIN,
                "model": null,
                "overlay": selected_here.then_some(CLAUDE_OVERLAY)
            }),
            other => json!({
                "kind": other,
                "label": label_of(other),
                "bin": bin_of(other),
                "model": null,
                "overlay": null
            }),
        };
        json!({
            "kind": kind,
            "label": label_of(kind),
            "bin": bin_of(kind),
            "status": entry_status,
            "detail": entry_detail,
            "version": if kind == "omp" && entry_status == "ok" { json!("omp/19.6.1") } else { Value::Null },
            "install_hint": install_hint,
            "sign_in_hint": sign_in_hint,
            "model_required": kind == "omp",
            "capabilities": caps(full),
            "settings": settings
        })
    };
    json!({
        "bootstrap": {"state": "configured", "step": null},
        "engine": {
            "kind": selected,
            "label": label_of(selected),
            "status": status,
            "detail": detail,
            "version": if selected == "omp" && status == "ok" { json!("omp/19.6.1") } else { Value::Null },
            "capabilities": caps(selected == "omp"),
            "engines": [
                invites("omp"),
                invites("claude-code"),
                invites("codex"),
                invites("grok-build")
            ],
            "model": if selected == "omp" { json!(OMP_MODEL) } else { Value::Null },
            "base_url": "http://localhost/v1",
            "base_url_status": "set",
            "context_window": 32768,
            "max_output_tokens": 4096,
            "limits_status": "set",
            "omp": {"bin": OMP_BIN, "expected_version": "19.6.1", "status": "ok"},
            "key": {"path": ENGINE_KEY_PATH, "set": true, "usable": true}
        },
        "image": {
            "base_url": "http://localhost/image",
            "model": "image",
            "key": {"path": "/state/image.key", "set": true, "usable": true}
        }
    })
}

fn omp_config() -> Value {
    config_with("omp", "ok", None, true, true)
}

fn cli_config() -> Value {
    config_with(
        "claude-code",
        "missing_binary",
        Some("claude was not found on PATH"),
        true,
        true,
    )
}

fn wait_for(state: &mut State, ready: impl Fn(&State) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        state.apply();
        if ready(state) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the expected window state never arrived");
}

fn runtime_with(fake: Arc<Fake>) -> Runtime<State> {
    let mut state = State::new(Link::new(fake));
    state.start_bootstrap();
    wait_for(&mut state, |s| {
        !s.setup_loading && s.engine.engines.len() == 4 && s.snapshot.project.is_some()
    });
    state.open_settings();
    let mut runtime = Runtime::new(state, monkey::view::view, (1080.0, 900.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    runtime.frame(0.0);
    runtime
}

fn click(runtime: &mut Runtime<State>, key: &str) {
    runtime.click(key);
    runtime.frame(0.0);
    runtime.frame(0.0);
}

/// Applies a state change made outside Rune's event loop and redraws the view.
fn redraw(runtime: &mut Runtime<State>) {
    runtime.update(|_, _| {});
    runtime.frame(0.0);
    runtime.frame(0.0);
}

fn elements(runtime: &Runtime<State>) -> Vec<rune::ElementInfo> {
    runtime
        .elements()
        .into_iter()
        .filter(|element| !element.exiting)
        .collect()
}

fn shown(runtime: &Runtime<State>) -> String {
    elements(runtime)
        .into_iter()
        .filter_map(|element| element.text)
        .collect::<Vec<_>>()
        .join("\n")
}

fn has_key(runtime: &Runtime<State>, key: &str) -> bool {
    elements(runtime)
        .iter()
        .any(|element| element.key.as_deref() == Some(key))
}

fn element(runtime: &Runtime<State>, key: &str) -> rune::ElementInfo {
    elements(runtime)
        .into_iter()
        .find(|element| element.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("{key} is drawn:\n{}", shown(runtime)))
}

fn text_of(runtime: &Runtime<State>, key: &str) -> String {
    element(runtime, key).text.unwrap_or_default()
}

#[test]
fn omp_page_renders_its_own_fields_bin_and_key_state_without_key_secrets() {
    for (present, mode_ok, expected) in [
        (true, true, "present · mode ok"),
        (true, false, "present · needs 0600"),
        (false, false, "missing"),
    ] {
        let fake = Arc::new(Fake::configured(config_with("omp", "ok", None, present, mode_ok)));
        let rt = runtime_with(fake);
        assert_eq!(rt.state.page, Page::Settings);
        assert!(has_key(&rt, "settings-page"), "the omp settings page is drawn");
        assert_eq!(text_of(&rt, "settings-page-title"), "omp settings");
        assert_eq!(text_of(&rt, "settings-bin-value"), OMP_BIN);
        assert_eq!(text_of(&rt, "settings-key-value"), expected);
        for key in ["settings-model", "settings-overlay", "settings-agent-dir"] {
            let field = element(&rt, key);
            assert_eq!(field.role, "textbox", "{key} is an editable field");
            assert!(field.focusable, "{key} is keyboard reachable");
        }
        let page = shown(&rt);
        assert!(page.contains(OMP_MODEL), "{page}");
        assert!(page.contains(OMP_OVERLAY), "{page}");
        assert!(page.contains(OMP_AGENT_DIR), "{page}");
        assert!(page.contains("Model (provider/model-id, required)"), "{page}");
        assert!(page.contains("Overlay path"), "{page}");
        assert!(page.contains("Agent directory path"), "{page}");
        assert!(!page.contains(ENGINE_KEY_PATH), "the settings object never shows the key path: {page}");
        assert!(!page.contains("key bytes"), "{page}");
        assert_ne!(element(&rt, "settings-key").role, "textbox", "key state is read-only");
        assert!(has_key(&rt, "settings-save"));
        assert!(!has_key(&rt, "settings-model-error"));
    }
}

#[test]
fn cli_page_renders_overlay_only_and_never_a_ghost_model_agent_dir_or_key() {
    for kind in ["claude-code", "codex", "grok-build"] {
        let fake = Arc::new(Fake::configured(config_with(kind, "missing_binary", Some("not installed"), false, false)));
        let rt = runtime_with(fake);
        assert!(has_key(&rt, "settings-page"), "{kind} page exists");
        assert!(has_key(&rt, "settings-overlay"), "{kind} takes an overlay");
        assert_eq!(text_of(&rt, "settings-bin-value"), bin_of(kind));
        for ghost in ["settings-model", "settings-agent-dir", "settings-key"] {
            assert!(!has_key(&rt, ghost), "{kind} never draws {ghost}");
        }
        let page = shown(&rt);
        assert!(!page.contains("Model (provider/model-id"), "{kind} never shows a model field: {page}");
        assert!(!page.contains("Agent directory"), "{kind} never shows an agent dir: {page}");
        assert!(!page.contains("provider/model-id"), "{page}");
        assert!(!page.contains("0600"), "{page}");
        assert!(!page.contains(ENGINE_KEY_PATH), "{page}");
        assert!(page.contains("Not installed"), "typed state stays visible: {page}");
        assert!(page.contains("not installed"), "detail stays visible: {page}");
    }
}

#[test]
fn non_ok_cli_stays_editable_and_its_save_payload_has_no_ghost_fields() {
    let initial = cli_config();
    let fake = Arc::new(Fake::configured(initial.clone()));
    let mut rt = runtime_with(fake.clone());
    let page = shown(&rt);
    assert!(page.contains("Not installed"), "{page}");
    assert!(page.contains("Install Claude Code so `claude` is on PATH"), "{page}");
    assert!(page.contains("Run `claude auth login`"), "{page}");
    assert_eq!(text_of(&rt, "settings-overlay"), CLAUDE_OVERLAY);

    let mut updated = initial.clone();
    updated["engine"]["engines"][1]["settings"]["overlay"] = json!(null);
    updated["engine"]["engines"][1]["status"] = json!("missing_binary");
    updated["engine"]["status"] = json!("missing_binary");
    *fake.save.lock().unwrap() = Ok(updated);
    rt.state.engine_settings.overlay = rune::TextEdit::new("");
    rt.state.engine_settings.model = rune::TextEdit::new("ghost/model");
    rt.state.engine_settings.agent_dir = rune::TextEdit::new("/state/ghost");
    click(&mut rt, "settings-save");
    wait_for(&mut rt.state, |s| !s.engine_settings.saving && s.engine_settings.saved);
    let actions = fake.actions.lock().unwrap();
    let Action::SaveEngineSettings(save) = actions.last().expect("a save was posted") else {
        panic!("expected a settings save, got {actions:?}");
    };
    assert_eq!(save.kind, "claude-code");
    assert_eq!(save.model, None, "a CLI save never sends model");
    assert_eq!(save.agent_dir, None, "a CLI save never sends agent_dir");
    assert_eq!(save.overlay, Some(None), "empty overlay clears back to default");
    assert_eq!(save.body(), json!({"kind":"claude-code","overlay":null}));
    drop(actions);
    redraw(&mut rt);
    assert_eq!(text_of(&rt, "settings-overlay"), "", "returned config is shown after save");
    assert_eq!(rt.state.engine.status, monkey::engine::EngineStatus::MissingBinary);
    assert!(shown(&rt).contains("Saved."), "{}", shown(&rt));
}

#[test]
fn omp_save_omits_unchanged_fields_sets_changes_and_null_clears() {
    let initial = omp_config();
    let fake = Arc::new(Fake::configured(initial.clone()));
    let mut rt = runtime_with(fake.clone());

    click(&mut rt, "settings-save");
    wait_for(&mut rt.state, |s| !s.engine_settings.saving && s.engine_settings.saved);
    let body = {
        let actions = fake.actions.lock().unwrap();
        let Action::SaveEngineSettings(save) = actions.last().unwrap() else {
            panic!("expected a settings save");
        };
        save.body()
    };
    assert_eq!(body, json!({"kind":"omp"}), "untouched omp fields are omitted");

    let mut updated = initial.clone();
    updated["engine"]["model"] = json!("synthetic/hf:new-model");
    updated["engine"]["engines"][0]["settings"]["model"] = json!("synthetic/hf:new-model");
    updated["engine"]["engines"][0]["settings"]["overlay"] = json!(null);
    updated["engine"]["engines"][0]["settings"]["agent_dir"] = json!("/home/otter/.local/share/monkey/engine/managed/new");
    *fake.save.lock().unwrap() = Ok(updated);
    rt.state.engine_settings.model = rune::TextEdit::new(" synthetic/hf:new-model ");
    rt.state.engine_settings.overlay = rune::TextEdit::new("");
    redraw(&mut rt);
    click(&mut rt, "settings-save");
    wait_for(&mut rt.state, |s| !s.engine_settings.saving && s.engine_settings.saved);
    {
        let actions = fake.actions.lock().unwrap();
        let Action::SaveEngineSettings(save) = actions.last().unwrap() else {
            panic!("expected a settings save");
        };
        assert_eq!(save.model, Some(Some("synthetic/hf:new-model".into())));
        assert_eq!(save.overlay, Some(None));
        assert_eq!(save.agent_dir, None, "unchanged agent_dir is omitted");
        assert_eq!(
            save.body(),
            json!({"kind":"omp","model":"synthetic/hf:new-model","overlay":null})
        );
    }
    redraw(&mut rt);
    assert_eq!(text_of(&rt, "settings-model"), "synthetic/hf:new-model");
    assert_eq!(text_of(&rt, "settings-overlay"), "");
    assert_eq!(text_of(&rt, "settings-agent-dir"), "/home/otter/.local/share/monkey/engine/managed/new");
    assert_eq!(rt.state.engine.model.as_deref(), Some("synthetic/hf:new-model"));
    assert!(shown(&rt).contains("Saved."), "{}", shown(&rt));
}

#[test]
fn typing_in_the_fields_updates_the_draft_that_saves() {
    let initial = omp_config();
    let fake = Arc::new(Fake::configured(initial.clone()));
    let mut rt = runtime_with(fake.clone());
    let mut updated = initial.clone();
    updated["engine"]["engines"][0]["settings"]["overlay"] = json!("/home/otter/.local/share/monkey/engine/typed.yml");
    *fake.save.lock().unwrap() = Ok(updated);
    rt.state.engine_settings.overlay = rune::TextEdit::new("");
    redraw(&mut rt);
    click(&mut rt, "settings-overlay");
    for letter in "/home/otter/.local/share/monkey/engine/typed.yml".chars() {
        rt.key(KeyEvent {
            key: Key::Text(letter.to_string()),
            mods: Mods::default(),
        });
    }
    rt.frame(0.0);
    assert_eq!(
        rt.state.engine_settings.overlay.text,
        "/home/otter/.local/share/monkey/engine/typed.yml",
        "the field is bound to the settings draft"
    );
    click(&mut rt, "settings-save");
    wait_for(&mut rt.state, |s| !s.engine_settings.saving && s.engine_settings.saved);
    let actions = fake.actions.lock().unwrap();
    let Action::SaveEngineSettings(save) = actions.last().unwrap() else {
        panic!("expected a settings save");
    };
    assert_eq!(
        save.body(),
        json!({"kind":"omp","overlay":"/home/otter/.local/share/monkey/engine/typed.yml"}),
        "the typed draft is what the save posts"
    );
}

#[test]
fn each_typed_error_renders_next_to_its_field_without_moving_the_save_button() {
    let cases = [
        ("model", "model_required", "settings-model-error", "omp needs a model. Enter it as provider/model-id."),
        ("model", "not_a_setting_for_kind", "settings-model-error", "This engine doesn't take a model setting."),
        ("overlay", "overlay_not_found", "settings-overlay-error", "The overlay path does not exist."),
        ("overlay", "overlay_unreadable", "settings-overlay-error", "The overlay must be a readable file."),
        ("agent_dir", "agent_dir_outside_state_root", "settings-agent-dir-error", "Enter an agent directory inside Monkey's state folder."),
        ("agent_dir", "not_a_setting_for_kind", "settings-agent-dir-error", "This engine doesn't take an agent directory."),
        ("kind", "invalid_kind", "settings-page-error", "That engine isn't supported by this daemon."),
    ];
    for (field, reason, expected_key, message) in cases {
        let fake = Arc::new(Fake::configured(omp_config()));
        *fake.save.lock().unwrap() = Err(Failure {
            field: Some(field.into()),
            reason: reason.into(),
        });
        let mut rt = runtime_with(fake.clone());
        let save_before = element(&rt, "settings-save").rect;
        let model_before = element(&rt, "settings-model").rect;
        let overlay_before = element(&rt, "settings-overlay").rect;
        let agent_before = element(&rt, "settings-agent-dir").rect;

        rt.state.engine_settings.model = rune::TextEdit::new("synthetic/hf:draft-model");
        rt.state.engine_settings.overlay = rune::TextEdit::new("/home/otter/.local/share/monkey/engine/draft.yml");
        rt.state.engine_settings.agent_dir = rune::TextEdit::new("/home/otter/.local/share/monkey/engine/managed/draft");
        rt.frame(0.0);
        click(&mut rt, "settings-save");
        wait_for(&mut rt.state, |s| !s.engine_settings.saving && s.engine_settings.error.is_some());
        redraw(&mut rt);

        for candidate in [
            "settings-model-error",
            "settings-overlay-error",
            "settings-agent-dir-error",
            "settings-page-error",
        ] {
            if candidate == expected_key {
                assert_eq!(text_of(&rt, candidate), message, "{reason} shows its typed message at {candidate}");
                assert_eq!(
                    element(&rt, candidate).text_color,
                    Some(theme::danger()),
                    "{reason} is danger ink"
                );
            } else if candidate == "settings-page-error" {
                assert!(!has_key(&rt, candidate), "{reason} is not shown in the section slot instead of its field");
            } else {
                assert!(!has_key(&rt, candidate), "{reason} only renders next to its own field");
            }
        }
        let page = shown(&rt);
        assert!(!page.contains(reason), "the raw reason is not the copy: {page}");

        assert_eq!(rt.state.engine_settings.model.text, "synthetic/hf:draft-model");
        assert_eq!(rt.state.engine_settings.overlay.text, "/home/otter/.local/share/monkey/engine/draft.yml");
        assert_eq!(rt.state.engine_settings.agent_dir.text, "/home/otter/.local/share/monkey/engine/managed/draft");
        assert_eq!(rt.state.engine.kind.as_deref(), Some("omp"), "a refusal never changes the config");

        assert_eq!(element(&rt, "settings-save").rect, save_before, "{reason} must not move the save control");
        assert_eq!(element(&rt, "settings-model").rect, model_before, "{reason} keeps the model field still");
        assert_eq!(element(&rt, "settings-overlay").rect, overlay_before, "{reason} keeps the overlay field still");
        assert_eq!(element(&rt, "settings-agent-dir").rect, agent_before, "{reason} keeps the agent field still");
    }
}

#[test]
fn active_turn_and_503_show_typed_messages_and_preserve_the_draft() {
    for (field, reason, message) in [
        (None, "active_turn", "Wait for the active turn to finish before changing the engine."),
        (None, "configuration_unavailable", "Engine configuration is unavailable. Check that monkeyd is running and try again."),
    ] {
        let fake = Arc::new(Fake::configured(omp_config()));
        *fake.save.lock().unwrap() = Err(Failure {
            field: field.map(str::to_string),
            reason: reason.into(),
        });
        let mut rt = runtime_with(fake.clone());
        rt.state.engine_settings.model = rune::TextEdit::new("synthetic/hf:kept-model");
        rt.state.engine_settings.overlay = rune::TextEdit::new("/home/otter/.local/share/monkey/engine/kept.yml");
        rt.state.engine_settings.agent_dir = rune::TextEdit::new("/home/otter/.local/share/monkey/engine/managed/kept");
        rt.frame(0.0);
        click(&mut rt, "settings-save");
        wait_for(&mut rt.state, |s| !s.engine_settings.saving && s.engine_settings.error.is_some());
        redraw(&mut rt);
        assert_eq!(text_of(&rt, "settings-page-error"), message);
        assert_eq!(element(&rt, "settings-page-error").text_color, Some(theme::danger()));
        assert_eq!(text_of(&rt, "settings-model"), "synthetic/hf:kept-model");
        assert_eq!(text_of(&rt, "settings-overlay"), "/home/otter/.local/share/monkey/engine/kept.yml");
        assert_eq!(text_of(&rt, "settings-agent-dir"), "/home/otter/.local/share/monkey/engine/managed/kept");
        assert_eq!(rt.state.engine.kind.as_deref(), Some("omp"));
        assert_eq!(rt.state.engine_settings.error.as_ref().map(|e| e.reason.as_str()), Some(reason));
        assert!(fake.actions.lock().unwrap().iter().any(|action| matches!(action, Action::SaveEngineSettings(_))));
    }
}

#[test]
fn picker_still_selects_and_switches_the_settings_page_between_kinds() {
    let omp = omp_config();
    let cli = cli_config();
    let fake = Arc::new(Fake::configured(omp.clone()));
    *fake.selection.lock().unwrap() = Ok(cli.clone());
    let mut rt = runtime_with(fake.clone());
    let page = shown(&rt);
    for label in ["omp", "Claude Code", "Codex CLI", "Grok Build"] {
        assert!(page.contains(label), "picker keeps every engine: {page}");
    }
    assert!(has_key(&rt, "settings-engine-omp-mark"));
    assert!(has_key(&rt, "settings-model"));

    rt.state.engine_settings.overlay = rune::TextEdit::new("/home/otter/.local/share/monkey/engine/unsaved.yml");
    rt.frame(0.0);
    click(&mut rt, "settings-engine-claude-code");
    wait_for(&mut rt.state, |s| {
        s.engine_busy.is_none() && s.engine.kind.as_deref() == Some("claude-code")
    });
    redraw(&mut rt);
    {
        let actions = fake.actions.lock().unwrap();
        assert!(matches!(
            actions.as_slice(),
            [Action::SelectEngine { kind, model }] if kind == "claude-code" && model.is_none()
        ));
    }
    assert!(has_key(&rt, "settings-engine-claude-code-mark"));
    assert!(!has_key(&rt, "settings-model"), "the cli page has no ghost model field");
    assert!(!has_key(&rt, "settings-agent-dir"));
    assert!(!has_key(&rt, "settings-key"));
    assert_eq!(text_of(&rt, "settings-overlay"), CLAUDE_OVERLAY, "new kind's stored overlay replaces the old draft");
    let page = shown(&rt);
    assert!(page.contains("Not installed"), "{page}");
    assert!(page.contains("claude was not found on PATH"), "{page}");

    *fake.selection.lock().unwrap() = Err(Failure {
        field: None,
        reason: "active_turn".into(),
    });
    click(&mut rt, "settings-engine-omp");
    wait_for(&mut rt.state, |s| s.engine_busy.is_none() && s.engine_error.is_some());
    redraw(&mut rt);
    assert_eq!(rt.state.engine.kind.as_deref(), Some("claude-code"), "a refused pick keeps the saved kind");
    assert!(shown(&rt).contains("Wait for the active turn to finish before changing the engine."));
    assert!(has_key(&rt, "settings-overlay"));
    assert!(!has_key(&rt, "settings-model"));
}

#[test]
fn settings_save_success_keeps_the_picker_and_updated_engine_state() {
    let initial = cli_config();
    let fake = Arc::new(Fake::configured(initial.clone()));
    let mut rt = runtime_with(fake.clone());
    let mut ready = initial.clone();
    ready["engine"]["status"] = json!("ok");
    ready["engine"]["detail"] = Value::Null;
    ready["engine"]["engines"][1]["status"] = json!("ok");
    ready["engine"]["engines"][1]["detail"] = Value::Null;
    ready["engine"]["engines"][1]["settings"]["overlay"] = json!("/home/otter/.local/share/monkey/engine/new-overlay.yml");
    *fake.save.lock().unwrap() = Ok(ready);
    rt.state.engine_settings.overlay = rune::TextEdit::new("/home/otter/.local/share/monkey/engine/new-overlay.yml");
    rt.frame(0.0);
    click(&mut rt, "settings-save");
    wait_for(&mut rt.state, |s| !s.engine_settings.saving && s.engine_settings.saved);
    redraw(&mut rt);
    assert_eq!(rt.state.engine.status, monkey::engine::EngineStatus::Ok);
    assert!(has_key(&rt, "settings-engine-claude-code-mark"));
    assert!(has_key(&rt, "settings-overlay"));
    assert!(!has_key(&rt, "settings-model"));
    let page = shown(&rt);
    assert!(page.contains("Ready"), "picker shows the returned status: {page}");
    assert!(page.contains("Saved."), "{page}");
}

#[test]
fn onboarding_keeps_its_picker_and_endpoint_fields_without_settings_pages() {
    let config = config_with("omp", "ok", None, true, true);
    struct Onboarding(Fake);
    impl Backend for Onboarding {
        fn setup_bootstrap(&self) -> Result<(Value, Value), Failure> {
            Ok((json!({"state":"unconfigured","step":"engine"}), self.0.config.lock().unwrap().clone()))
        }
        fn setup_action(&self, action: &Action) -> Result<Value, Failure> {
            self.0.setup_action(action)
        }
        fn snapshot(&self) -> Result<Snapshot, String> {
            Ok(self.0.snapshot.lock().unwrap().clone())
        }
        fn poll_live(&self, fetch: bool) -> Result<LiveReply, String> {
            self.0.poll_live(fetch)
        }
        fn send(&self, text: &str) -> Result<(), String> {
            self.0.send(text)
        }
        fn set_issue_status(&self, project: &str, a: &str, b: &str) -> Result<(), String> {
            self.0.set_issue_status(project, a, b)
        }
        fn answer_ask(&self, a: &str, b: Option<&str>, c: bool) -> Result<(), String> {
            self.0.answer_ask(a, b, c)
        }
        fn tool_output(&self, call: &str) -> Result<ToolOutput, String> {
            self.0.tool_output(call)
        }
    }
    let fake = Arc::new(Onboarding(Fake::configured(config)));
    let mut state = State::new(Link::new(fake));
    state.start_bootstrap();
    wait_for(&mut state, |s| !s.setup_loading && s.setup.is_some());
    let mut rt = Runtime::new(state, monkey::view::view, (1080.0, 900.0), Env::new(true, 1.0));
    rt.frame(0.0);
    assert!(has_key(&rt, "setup-engine-options"));
    assert!(has_key(&rt, "setup-url"));
    assert!(has_key(&rt, "setup-model"));
    assert!(has_key(&rt, "setup-key"));
    assert!(!has_key(&rt, "settings-page"), "settings pages live in Settings, not onboarding");
    assert!(!has_key(&rt, "settings-overlay"));
}

#[test]
fn settings_client_posts_the_settings_route_and_parses_typed_errors() {
    let path = std::env::temp_dir().join(format!("monkey-engine-settings-{}.sock", std::process::id()));
    let listener = UnixListener::bind(&path).unwrap();
    let responses = [
        (json!({"engine":{"kind":"omp"}}), 200u16),
        (json!({"section":"engine","field":"agent_dir","reason":"agent_dir_outside_state_root"}), 400),
        (json!({"section":"engine","field":"overlay","reason":"overlay_not_found"}), 400),
        (json!({"reason":"active_turn"}), 409),
        (json!({"error":"configuration unavailable"}), 503),
    ];
    let server = std::thread::spawn(move || {
        let mut requests = Vec::new();
        for (body, status) in responses {
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = String::new();
            socket.read_to_string(&mut request).unwrap();
            requests.push(request);
            let text = body.to_string();
            let status_line = match status {
                200 => "200 OK",
                400 => "400 Bad Request",
                409 => "409 Conflict",
                _ => "503 Service Unavailable",
            };
            write!(socket, "HTTP/1.1 {status_line}\r\nContent-Length: {}\r\n\r\n{text}", text.len()).unwrap();
        }
        requests
    });

    let client = monkey::onboarding::Client::new(&path);
    let settings = EngineConfig::from_config(&omp_config()["engine"]).selected_settings().unwrap().clone();
    let unchanged = SettingsSave::from_edits(&settings, OMP_MODEL, OMP_OVERLAY, OMP_AGENT_DIR);
    let cleared = SettingsSave::from_edits(&settings, "", "", "");
    let set = SettingsSave::from_edits(&settings, "synthetic/hf:set-model", OMP_OVERLAY, OMP_AGENT_DIR);
    assert_eq!(client.save_engine_settings(&unchanged).unwrap()["engine"]["kind"], "omp");
    let agent_dir = client.save_engine_settings(&cleared).unwrap_err();
    assert_eq!((agent_dir.field.as_deref(), agent_dir.reason.as_str()), (Some("agent_dir"), "agent_dir_outside_state_root"));
    let overlay = client.save_engine_settings(&cleared).unwrap_err();
    assert_eq!((overlay.field.as_deref(), overlay.reason.as_str()), (Some("overlay"), "overlay_not_found"));
    let busy = client.save_engine_settings(&cleared).unwrap_err();
    assert_eq!((busy.field.as_deref(), busy.reason.as_str()), (None, "active_turn"));
    let unavailable = client.save_engine_settings(&set).unwrap_err();
    assert_eq!((unavailable.field.as_deref(), unavailable.reason.as_str()), (None, "configuration_unavailable"));
    assert_eq!(busy.message(), "Wait for the active turn to finish before changing the engine.");
    assert_eq!(unavailable.message(), "Engine configuration is unavailable. Check that monkeyd is running and try again.");

    let requests = server.join().unwrap();
    for request in &requests {
        assert!(request.starts_with("POST /config/engine/settings "), "{request}");
    }
    assert!(requests[0].contains(r#"{"kind":"omp"}"#), "unchanged fields are omitted: {}", requests[0]);
    assert!(!requests[0].contains(r#""model""#), "{}", requests[0]);
    assert!(!requests[0].contains(r#""overlay""#), "{}", requests[0]);
    assert!(!requests[0].contains(r#""agent_dir""#), "{}", requests[0]);
    assert!(
        requests[1].contains(r#"{"agent_dir":null,"kind":"omp","model":null,"overlay":null}"#),
        "cleared fields are explicit nulls: {}",
        requests[1]
    );
    assert!(
        requests[4].contains(r#"{"kind":"omp","model":"synthetic/hf:set-model"}"#),
        "changed model is set, unchanged fields omitted: {}",
        requests[4]
    );
    std::fs::remove_file(path).unwrap();
}
