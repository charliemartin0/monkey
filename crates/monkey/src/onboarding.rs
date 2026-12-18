//! The onboarding wire and screen, kept separate from the window's navigation.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use rune::{Cx, El, ScrollSpec, TextEdit, col, el, row, text, text_input};

use crate::engine::{EngineConfig, EngineOption, EngineStatus};
use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Engine,
    Image,
}

impl Section {
    fn route(self) -> &'static str {
        match self {
            Self::Engine => "engine",
            Self::Image => "image",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    pub base_url: String,
    pub model: String,
    pub key_file: String,
    pub context_window: Option<u32>,
    pub max_output_tokens: Option<u32>,
}

impl Endpoint {
    fn body(&self) -> Value {
        json!({
            "base_url": self.base_url,
            "model": self.model,
            "key_file": self.key_file,
        })
    }

    fn save_body(&self, section: Section) -> Value {
        let mut body = self.body();
        if section == Section::Engine {
            body["context_window"] = json!(self.context_window);
            body["max_output_tokens"] = json!(self.max_output_tokens);
        }
        body
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub field: Option<String>,
    pub reason: String,
}

impl Failure {
    fn response(value: &Value) -> Self {
        let field = match value["field"].as_str() {
            Some("base_url" | "model" | "key_file" | "folder" | "context_window" | "max_output_tokens" | "kind" | "overlay" | "agent_dir") => {
                value["field"].as_str().map(str::to_owned)
            }
            _ => None,
        };
        let reason = value["reason"].as_str().filter(|reason| matches!(*reason,
            "invalid_url" | "invalid_model" | "invalid_kind" | "absolute_path_required" | "missing"
            | "insecure" | "empty" | "not_file" | "unreadable" | "invalid_fields"
            | "active_turn" | "overlap" | "required" | "must_be_positive"
            | "exceeds_context_window" | "not_a_setting_for_kind" | "overlay_not_found"
            | "overlay_unreadable" | "agent_dir_outside_state_root" | "model_required")).unwrap_or_else(|| {
            if value["error"].as_str() == Some("configuration unavailable") {
                "configuration_unavailable"
            } else {
                "unknown"
            }
        });
        Self {
            field,
            reason: reason.to_owned(),
        }
    }

    pub fn message(&self) -> &'static str {
        match self.reason.as_str() {
            "required" if self.field.as_deref() == Some("context_window") => "Enter the context window in tokens.",
            "required" if self.field.as_deref() == Some("max_output_tokens") => "Enter the maximum output in tokens.",
            "must_be_positive" => "Enter a positive whole number of tokens within the supported range.",
            "exceeds_context_window" => "Output must not exceed the context window.",
            "invalid_url" => "Enter a valid endpoint URL.",
            "invalid_model" => "Enter a model name.",
            "invalid_kind" => "That engine isn't supported by this daemon.",
            "required" if self.field.as_deref() == Some("model") => "omp needs a model endpoint. Run setup again to enter it.",
            "model_required" => "omp needs a model. Enter it as provider/model-id.",
            "not_a_setting_for_kind" if self.field.as_deref() == Some("agent_dir") => "This engine doesn't take an agent directory.",
            "not_a_setting_for_kind" => "This engine doesn't take a model setting.",
            "overlay_not_found" => "The overlay path does not exist.",
            "overlay_unreadable" => "The overlay must be a readable file.",
            "agent_dir_outside_state_root" => "Enter an agent directory inside Monkey's state folder.",
            "configuration_unavailable" => "Engine configuration is unavailable. Check that monkeyd is running and try again.",
            "absolute_path_required" => "Enter an absolute path.",
            "missing" => "The key file does not exist.",
            "insecure" => "The key file must have permissions 0600.",
            "empty" => "The key file is empty.",
            "not_file" => "The key path must point to a regular file.",
            "unreadable" => "The key file cannot be read by the daemon.",
            "invalid_fields" => "Check the fields and try again.",
            "active_turn" => "Wait for the active turn to finish before changing the engine.",
            "overlap" => "This folder overlaps an existing project.",
            "connection" => "Could not reach the local daemon. Check that it is running and try again.",
            _ => "Setup could not be saved. Please try again.",
        }
    }
}

pub fn probe_message(state: &str) -> &'static str {
    match state {
        "ok" => "Connection successful.",
        "unreachable" => "The endpoint could not be reached.",
        "tls" => "A secure connection could not be established. Check the endpoint's TLS certificate.",
        "refused_key" => "The endpoint refused the key.",
        "model_missing" => "The endpoint could not find this model.",
        "rate_limited" => "The endpoint is rate limiting requests. Try again later.",
        _ => "The connection test failed. Check the endpoint and try again.",
    }
}

pub struct Client {
    socket: PathBuf,
}

impl Client {
    pub fn new(socket: impl Into<PathBuf>) -> Self {
        Self { socket: socket.into() }
    }

    pub fn bootstrap(&self) -> Result<Value, Failure> {
        self.call("GET", "/bootstrap", None)
    }

    pub fn config(&self) -> Result<Value, Failure> {
        self.call("GET", "/config", None)
    }

    pub fn restart(&self) -> Result<Value, Failure> {
        self.call("POST", "/bootstrap/restart", Some(json!({})))
    }

    pub fn save(&self, section: Section, endpoint: &Endpoint) -> Result<Value, Failure> {
        self.call("POST", &format!("/bootstrap/{}", section.route()), Some(endpoint.save_body(section)))
    }

    pub fn probe(&self, section: Section, endpoint: &Endpoint) -> Result<Value, Failure> {
        self.call("POST", &format!("/bootstrap/{}/probe", section.route()), Some(endpoint.body()))
    }

    /// Selects the engine kind from Settings. The daemon saves the choice even when the CLI
    /// is missing or logged out, and answers with the full `/config` body carrying the typed
    /// state.
    pub fn select_engine(&self, kind: &str, model: Option<&str>) -> Result<Value, Failure> {
        self.select_engine_at("/config/engine/kind", kind, model)
    }

    /// Selects the engine kind during onboarding, on the bootstrap route the setup flow
    /// posts to.
    pub fn select_bootstrap_engine(&self, kind: &str, model: Option<&str>) -> Result<Value, Failure> {
        self.select_engine_at("/bootstrap/engine/kind", kind, model)
    }

    fn select_engine_at(&self, path: &str, kind: &str, model: Option<&str>) -> Result<Value, Failure> {
        let mut body = json!({ "kind": kind });
        if let Some(model) = model.map(str::trim).filter(|model| !model.is_empty()) {
            body["model"] = json!(model);
        }
        self.call("POST", path, Some(body))
    }

    /// Saves one engine kind's settings from Settings through `POST /config/engine/settings`.
    /// The daemon answers with the full `/config` shape and the new settings in it.
    pub fn save_engine_settings(&self, save: &crate::engine::SettingsSave) -> Result<Value, Failure> {
        self.call("POST", "/config/engine/settings", Some(save.body()))
    }

    pub fn skip_image(&self) -> Result<Value, Failure> {
        self.call("POST", "/bootstrap/image/skip", Some(json!({})))
    }

    pub fn project(&self, folder: &Path) -> Result<Value, Failure> {
        self.call("POST", "/bootstrap/project", Some(json!({"folder": folder})))
    }

    pub fn execute(&self, action: &Action) -> Result<Value, Failure> {
        match action {
            Action::Save(section, endpoint) => self.save(*section, endpoint),
            Action::Probe(section, endpoint) => self.probe(*section, endpoint),
            Action::SkipImage => self.skip_image(),
            Action::Project(folder) => self.project(Path::new(folder)),
            Action::SelectEngine { kind, model } => self.select_engine(kind, model.as_deref()),
            Action::SelectBootstrapEngine { kind, model } => {
                self.select_bootstrap_engine(kind, model.as_deref())
            }
            Action::SaveEngineSettings(save) => self.save_engine_settings(save),
            Action::Cancel | Action::Complete => Ok(Value::Null),
        }
    }

    fn call(&self, method: &str, path: &str, body: Option<Value>) -> Result<Value, Failure> {
        let body = body.map(|value| value.to_string()).unwrap_or_default();
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: monkeyd\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let raw = crate::client::unix_request(&self.socket, &request).map_err(|_| transport_failure())?;
        let (status, text) = crate::client::split_response(&raw).map_err(|_| transport_failure())?;
        let value: Value = serde_json::from_str(&text).map_err(|_| transport_failure())?;
        if status == 200 || status == 201 {
            Ok(value)
        } else {
            Err(Failure::response(&value))
        }
    }
}

fn transport_failure() -> Failure {
    Failure { field: None, reason: "connection".into() }
}

pub struct OmpNotice {
    pub problem: &'static str,
    pub bin: String,
    pub expected_version: String,
}

fn omp_notice(omp: &Value) -> Option<OmpNotice> {
    let problem = match omp["status"].as_str()? {
        "missing" => "omp could not be found.",
        "incompatible" => "omp has an incompatible version.",
        "timeout" => "The omp version check timed out.",
        "error" => "The omp version check failed.",
        _ => return None,
    };
    Some(OmpNotice {
        problem,
        bin: omp["bin"].as_str().unwrap_or("the configured executable").into(),
        expected_version: omp["expected_version"].as_str().unwrap_or("unknown").into(),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Engine,
    Image,
    Project,
    Configured,
}

impl Step {
    pub fn from_bootstrap(value: &Value) -> Result<Self, &'static str> {
        match (value["state"].as_str(), value["step"].as_str()) {
            (Some("configured"), None) => Ok(Self::Configured),
            (Some("unconfigured" | "rerun"), Some("engine")) => Ok(Self::Engine),
            (Some("unconfigured" | "rerun"), Some("image")) => Ok(Self::Image),
            (Some("unconfigured" | "rerun"), Some("project")) => Ok(Self::Project),
            _ => Err("The daemon returned an unrecognized setup state."),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Save(Section, Endpoint),
    Probe(Section, Endpoint),
    SelectEngine { kind: String, model: Option<String> },
    SelectBootstrapEngine { kind: String, model: Option<String> },
    SaveEngineSettings(crate::engine::SettingsSave),
    SkipImage,
    Project(String),
    Cancel,
    Complete,
}

#[derive(Default)]
pub struct Fields {
    pub base_url: TextEdit,
    pub model: TextEdit,
    pub key_file: TextEdit,
    pub context_window: TextEdit,
    pub max_output_tokens: TextEdit,
    pub key_status: String,
    status_path: String,
    pub needs_reentry: bool,
}

impl Fields {
    fn from_config(value: &Value, engine: bool) -> Self {
        let key = &value["key"];
        let needs_reentry = engine && value["base_url_status"].as_str() == Some("needs_reentry");
        let key_status = match (key["set"].as_bool(), key["usable"].as_bool()) {
            (Some(false), _) => "Key not set",
            (Some(true), Some(true)) => "Key set and usable",
            (Some(true), _) => "Key set but not usable",
            _ => "Key status unavailable",
        };
        Self {
            base_url: TextEdit::new(if needs_reentry {
                String::new()
            } else {
                value["base_url"].as_str().unwrap_or_default().to_owned()
            }),
            model: TextEdit::new({
                let model = value["model"].as_str().unwrap_or_default();
                model.split_once('/').map_or(model, |(_, id)| id).to_owned()
            }),
            key_file: TextEdit::new(key["path"].as_str().unwrap_or_default().to_owned()),
            context_window: TextEdit::new(if engine && value["limits_status"] == "set" { value["context_window"].as_u64().map(|v| v.to_string()).unwrap_or_default() } else { String::new() }),
            max_output_tokens: TextEdit::new(if engine && value["limits_status"] == "set" { value["max_output_tokens"].as_u64().map(|v| v.to_string()).unwrap_or_default() } else { String::new() }),
            key_status: key_status.into(),
            status_path: key["path"].as_str().unwrap_or_default().to_owned(),
            needs_reentry,
        }
    }

    fn endpoint(&self) -> Endpoint {
        Endpoint {
            base_url: self.base_url.text.clone(),
            model: self.model.text.clone(),
            key_file: self.key_file.text.clone(),
            context_window: self.context_window.text.parse().ok(),
            max_output_tokens: self.max_output_tokens.text.parse().ok(),
        }
    }
}

pub struct Flow {
    pub step: Step,
    pub rerun: bool,
    pub engine: Fields,
    pub image: Fields,
    pub engine_config: EngineConfig,
    pub selected_kind: Option<String>,
    pub folder: TextEdit,
    pub error: Option<Failure>,
    pub probe: Option<String>,
    pub pending: Option<Action>,
    pub busy: bool,
    pub omp_notice: Option<OmpNotice>,
    focus: Option<&'static str>,
}

impl Flow {
    pub fn new(bootstrap: &Value, config: &Value, rerun: bool) -> Result<Self, &'static str> {
        let engine_config = EngineConfig::from_config(&config["engine"]);
        let selected_kind = engine_config.kind.clone();
        let mut flow = Self {
            step: Step::from_bootstrap(bootstrap)?,
            rerun,
            engine: Fields::from_config(&config["engine"], true),
            image: Fields::from_config(&config["image"], false),
            engine_config,
            selected_kind,
            folder: TextEdit::default(),
            error: None,
            probe: None,
            pending: None,
            busy: false,
            omp_notice: omp_notice(&config["engine"]["omp"]),
            focus: None,
        };
        flow.focus = flow.first_focus();
        Ok(flow)
    }

    pub fn selected_engine(&self) -> Option<&EngineOption> {
        let kind = self.selected_kind.as_deref()?;
        self.engine_config.engines.iter().find(|option| option.kind == kind)
    }

    /// Whether the managed omp endpoint form belongs under the picker: true for a legacy
    /// install with no engine list and for the engine that requires a model endpoint.
    pub fn engine_form_visible(&self) -> bool {
        self.selected_engine().is_none_or(|option| option.model_required)
    }

    /// Highlights one engine option. Nothing is written until the person saves the step.
    pub fn choose_kind(&mut self, kind: &str) {
        if self.busy || !self.engine_config.engines.iter().any(|option| option.kind == kind) {
            return;
        }
        self.selected_kind = Some(kind.to_string());
        self.error = None;
        self.probe = None;
    }

    /// The field a step puts the keyboard in when it opens: the first one with nothing in it,
    /// so focus marks where typing goes. A prefilled step keeps focus on its first field.
    fn first_focus(&self) -> Option<&'static str> {
        fn empty(fields: &[(&'static str, &TextEdit)]) -> Option<&'static str> {
            fields
                .iter()
                .find(|(_, edit)| edit.text.trim().is_empty())
                .map(|(key, _)| *key)
        }
        match self.step {
            Step::Engine if !self.engine_form_visible() => None,
            Step::Engine => Some(
                empty(&[
                    ("setup-url", &self.engine.base_url),
                    ("setup-model", &self.engine.model),
                    ("setup-context", &self.engine.context_window),
                    ("setup-output", &self.engine.max_output_tokens),
                    ("setup-key", &self.engine.key_file),
                ])
                .unwrap_or("setup-url"),
            ),
            Step::Image => Some(
                empty(&[
                    ("setup-url", &self.image.base_url),
                    ("setup-model", &self.image.model),
                    ("setup-key", &self.image.key_file),
                ])
                .unwrap_or("setup-url"),
            ),
            Step::Project => Some("setup-folder"),
            Step::Configured => None,
        }
    }

    /// The focus this step owes the window, once.
    pub fn take_focus(&mut self) -> Option<&'static str> {
        self.focus.take()
    }

    /// The Cancel control: a request to leave without writing. A busy setup ignores it, the
    /// same way the button does.
    pub fn request_cancel(&mut self) {
        self.emit(Action::Cancel);
    }

    fn emit(&mut self, action: Action) {
        if !self.busy {
            self.error = None;
            self.probe = None;
            self.busy = !matches!(action, Action::Cancel | Action::Complete);
            self.pending = Some(action);
        }
    }

    pub fn take_action(&mut self) -> Option<Action> {
        self.pending.take()
    }

    pub fn failed(&mut self, failure: Failure) {
        self.busy = false;
        self.error = Some(failure);
    }

    fn absorb_engine(&mut self, response: &Value) {
        if response.get("engine").is_none_or(Value::is_null) {
            return;
        }
        self.engine_config = EngineConfig::from_config(&response["engine"]);
        if let Some(kind) = &self.engine_config.kind {
            self.selected_kind = Some(kind.clone());
        } else if self.engine_config.engines.is_empty() {
            self.selected_kind = None;
        } else if let Some(kind) = &self.selected_kind
            && !self.engine_config.engines.iter().any(|option| &option.kind == kind)
        {
            self.selected_kind = None;
        }
    }

    pub fn saved(&mut self, action: &Action, response: &Value) -> Result<(), &'static str> {
        self.busy = false;
        self.error = None;
        match action {
            Action::Probe(..) => {
                self.probe = Some(probe_message(response["state"].as_str().unwrap_or("")).into());
            }
            Action::Save(Section::Engine, _) | Action::Save(Section::Image, _) | Action::SkipImage => {
                self.engine = Fields::from_config(&response["engine"], true);
                self.image = Fields::from_config(&response["image"], false);
                self.absorb_engine(response);
                if matches!(action, Action::Save(Section::Engine, _)) {
                    self.omp_notice = omp_notice(&response["engine"]["omp"]);
                }
                let before = self.step;
                self.step = if matches!(action, Action::Save(Section::Engine, _)) && self.omp_notice.is_some() {
                    Step::Engine
                } else if self.rerun {
                    match action {
                        Action::Save(Section::Engine, _) => Step::Image,
                        _ => Step::Project,
                    }
                } else {
                    Step::from_bootstrap(&response["bootstrap"])?
                };
                // A step that stayed put keeps the person where they were; only a new step
                // takes the keyboard.
                if self.step != before {
                    self.focus = self.first_focus();
                }
            }
            Action::SelectEngine { .. } | Action::SelectBootstrapEngine { .. } => {
                self.engine = Fields::from_config(&response["engine"], true);
                self.image = Fields::from_config(&response["image"], false);
                self.absorb_engine(response);
                let model_required = self.selected_engine().is_some_and(|option| option.model_required);
                self.omp_notice = if model_required {
                    omp_notice(&response["engine"]["omp"])
                } else {
                    None
                };
                let unavailable_cli = self.selected_engine()
                    .is_some_and(|option| !option.model_required)
                    && self.engine_config.status != EngineStatus::Ok;
                let before = self.step;
                self.step = if unavailable_cli {
                    Step::Engine
                } else if self.rerun {
                    Step::Image
                } else {
                    Step::from_bootstrap(&response["bootstrap"])?
                };
                if self.step != before {
                    self.focus = self.first_focus();
                }
            }
            Action::Project(_) => {
                self.step = Step::Configured;
                self.focus = self.first_focus();
            }
            Action::SaveEngineSettings(_) | Action::Cancel | Action::Complete => {}
        }
        Ok(())
    }

    fn save(&mut self) {
        match self.step {
            Step::Engine => {
                if let Some(option) = self.selected_engine()
                    && !option.model_required
                {
                    let kind = option.kind.clone();
                    self.emit(Action::SelectBootstrapEngine { kind, model: None });
                    return;
                }
                for (name, text) in [("context_window", &self.engine.context_window.text), ("max_output_tokens", &self.engine.max_output_tokens.text)] {
                    let reason = if text.trim().is_empty() { Some("required") }
                        else if !matches!(text.parse::<u32>(), Ok(1..=u32::MAX)) { Some("must_be_positive") }
                        else { None };
                    if let Some(reason) = reason {
                        self.error = Some(Failure { field: Some(name.into()), reason: reason.into() });
                        return;
                    }
                }
                let endpoint = self.engine.endpoint();
                if endpoint.max_output_tokens > endpoint.context_window {
                    self.error = Some(Failure { field: Some("max_output_tokens".into()), reason: "exceeds_context_window".into() });
                    return;
                }
                self.emit(Action::Save(Section::Engine, endpoint));
            }
            Step::Image => self.emit(Action::Save(Section::Image, self.image.endpoint())),
            Step::Project => self.emit(Action::Project(self.folder.text.clone())),
            Step::Configured => self.emit(Action::Complete),
        }
    }

    fn probe(&mut self) {
        match self.step {
            Step::Engine if self.engine_form_visible() => self.emit(Action::Probe(Section::Engine, self.engine.endpoint())),
            Step::Image => self.emit(Action::Probe(Section::Image, self.image.endpoint())),
            _ => {}
        }
    }

    fn back(&mut self) {
        if !self.busy {
            self.error = None;
            self.probe = None;
            self.step = match self.step {
                Step::Image => Step::Engine,
                Step::Project => Step::Image,
                other => other,
            };
            self.focus = self.first_focus();
        }
    }
}

fn label(key: &str, value: impl Into<String>) -> El {
    text(value.into()).key(key.to_owned()).font(theme::BODY).color(theme::text()).wrap()
}

pub trait FlowHost: 'static {
    fn flow(&mut self) -> &mut Flow;
    fn flow_changed(&mut self) {}
}

impl FlowHost for Flow {
    fn flow(&mut self) -> &mut Flow { self }
}

fn control<S: FlowHost>(key: &'static str, title: &'static str, action: fn(&mut Flow)) -> El {
    let primary = key == "setup-save";
    row().key(key).px(12.0).py(8.0).fill(if primary { theme::accent() } else { theme::clear() })
        .role("button").label(title).focusable(true).tab_always(true)
        .focus_ring(1.0, 2.0, theme::accent())
        .on_press(move |s: &mut S| { action(s.flow()); s.flow_changed(); })
        .on_key(move |s: &mut S, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter) || matches!(&event.key, rune::Key::Text(value) if value == " ") {
                action(s.flow());
                s.flow_changed();
                true
            } else { false }
        })
        .child(text(title).key(format!("{key}-label")).font(theme::LABEL)
            .color(if primary { theme::on_accent() } else if key == "setup-cancel" { theme::muted() } else { theme::text() }))
}

fn field<S: FlowHost>(key: &'static str, title: &'static str, edit: &TextEdit, bind: fn(&mut Flow) -> &mut TextEdit) -> El {
    let placeholder = match key {
        "setup-url" => "Enter an endpoint URL",
        "setup-model" => "Enter a model ID",
        "setup-key" => "Enter an absolute key file path",
        "setup-context" => "Enter the model's context window",
        "setup-output" => "Enter the maximum output size",
        _ => "Enter an absolute folder path",
    };
    col().key(format!("{key}-group")).w_full().gap(4.0)
        .child(text(title).key(format!("{key}-label")).font(theme::SMALL).color(theme::muted()))
        .child(text_input(edit, theme::BODY).key(key).label_static(title).single_line()
            .w_full().h(36.0).color(theme::text()).placeholder(placeholder, theme::muted())
            .input_mode(if matches!(key, "setup-context" | "setup-output") { rune::InputMode::Numeric } else { rune::InputMode::Text })
            .border_sides([0.0, 0.0, 1.0, 0.0], if edit.focused { theme::accent() } else { theme::border_strong() })
            .on_edit(move |s: &mut S| bind(s.flow())))
}

fn choose_from_flow<S: FlowHost>(state: &mut S, kind: &str) {
    state.flow().choose_kind(kind);
}

/// The engine picker rows shared by onboarding and Settings: every engine the daemon listed,
/// with its typed state and the hints that fit it. Selected carries the one accent mark; the
/// status is the daemon's typed word, never a generic failure.
pub fn engine_options<S: 'static>(
    prefix: &'static str,
    engines: &[EngineOption],
    selected: Option<&str>,
    busy: Option<&str>,
    choose: fn(&mut S, &str),
) -> El {
    let mut list = col().key(format!("{prefix}-options")).w_full().gap(2.0);
    for option in engines {
        let is_selected = selected == Some(option.kind.as_str());
        let saving = busy == Some(option.kind.as_str());
        let kind = option.kind.clone();
        let key_kind = kind.clone();
        let key = format!("{prefix}-{}", option.kind);
        let mut option_row = row()
            .key(key.clone())
            .w_full()
            .px(12.0)
            .py(8.0)
            .gap(10.0)
            .items_start()
            .radius(theme::RADIUS_CONTROL)
            .fill(if is_selected { theme::selected() } else { theme::clear() })
            .hover_fill(theme::hover())
            .role("button")
            .label(option.label.clone())
            .focusable(true)
            .tab_always(true)
            .focus_ring(1.0, 2.0, theme::accent())
            .on_press(move |s: &mut S| choose(s, &kind))
            .on_key(move |s: &mut S, event: &rune::KeyEvent, _: &mut rune::Tx| {
                if matches!(event.key, rune::Key::Enter)
                    || matches!(&event.key, rune::Key::Text(value) if value == " ")
                {
                    choose(s, &key_kind);
                    true
                } else {
                    false
                }
            });
        if is_selected {
            option_row = option_row.child(
                el()
                    .key(format!("{key}-mark"))
                    .absolute(0.0, 9.0)
                    .size(2.0, 12.0)
                    .fill(theme::accent()),
            );
        }
        let mut words = col()
            .key(format!("{key}-words"))
            .grow(1.0)
            .min_w(0.0)
            .gap(2.0)
            .child(
                row()
                    .key(format!("{key}-head"))
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(
                        text(option.label.clone())
                            .key(format!("{key}-label"))
                            .font(theme::BODY)
                            .color(theme::text())
                            .grow(1.0)
                            .min_w(0.0)
                            .wrap(),
                    )
                    .child(
                        text(option.status.label())
                            .key(format!("{key}-status"))
                            .font(theme::SMALL)
                            .color(theme::muted())
                            .shrink(),
                    ),
            );
        for (role, line) in option.guidance() {
            words = words.child(
                text(line)
                    .key(format!("{key}-{role}"))
                    .font(theme::SMALL)
                    .color(theme::muted())
                    .w_full()
                    .wrap(),
            );
        }
        if saving {
            words = words.child(
                text("Saving…")
                    .key(format!("{key}-saving"))
                    .font(theme::SMALL)
                    .color(theme::muted()),
            );
        }
        list = list.child(option_row.child(words));
    }
    list
}

pub fn view(flow: &Flow, _: &mut Cx<Flow>) -> El {
    view_for::<Flow>(flow, None)
}

pub fn view_for<S: FlowHost>(flow: &Flow, health: Option<El>) -> El {
    let title = match flow.step {
        Step::Engine => "Choose your engine",
        Step::Image => "Set up images",
        Step::Project => "Choose your first project",
        Step::Configured => "Setup complete",
    };
    let position = match flow.step {
        Step::Engine => "1 of 3 · Engine",
        Step::Image => "2 of 3 · Images",
        Step::Project => "3 of 3 · Project",
        Step::Configured => "Setup complete",
    };
    let mut body = col().key("setup-body").w(theme::MEASURE).shrink().pt(44.0).pb(32.0).gap(16.0)
        .child(row().key("setup-identity").w_full().gap(12.0).center_y()
            .child(crate::mark::wordmark(13.0, theme::muted()).key("setup-wordmark"))
            .child(text(position).key("setup-position").font(theme::SMALL).color(theme::muted())))
        .child(text(title).key("setup-title").font(theme::TITLE).color(theme::text()).wrap());
    if let Some(health) = health {
        body = body.child(health);
    }
    match flow.step {
        Step::Engine => {
            if flow.engine_config.engines.is_empty() {
                body = body.child(label("setup-description", "Connect a text model. Enter the path to a local key file, not the key itself."));
            } else {
                body = body.child(label("setup-engine-description", "Choose the engine Monkey runs on. Each engine keeps its own sign-in and requirements."));
                body = body.child(engine_options::<S>(
                    "setup-engine",
                    &flow.engine_config.engines,
                    flow.selected_kind.as_deref(),
                    flow.busy.then_some(flow.selected_kind.as_deref()).flatten(),
                    choose_from_flow::<S>,
                ));
            }
            if flow.engine_form_visible() {
                let fields = &flow.engine;
                if !flow.engine_config.engines.is_empty() {
                    let description = match flow.selected_engine() {
                        Some(option) => format!(
                            "Connect the text model {} uses. Enter the path to a local key file, not the key itself.",
                            option.label
                        ),
                        None => "Connect a text model. Enter the path to a local key file, not the key itself.".to_string(),
                    };
                    body = body.child(label("setup-endpoint-description", description));
                }
                if fields.needs_reentry {
                    body = body.child(text("The existing endpoint was configured outside Monkey and must be entered here to continue.")
                        .key("setup-reentry").font(theme::SMALL).color(theme::muted()).wrap());
                }
                body = body
                    .child(field::<S>("setup-url", "Endpoint URL", &fields.base_url, |s| &mut s.engine.base_url))
                    .child(field::<S>("setup-model", "Model", &fields.model, |s| &mut s.engine.model));
                let limit_field = |key, title, edit: &TextEdit, bind: fn(&mut Flow) -> &mut TextEdit, name: &str| {
                    let mut group = col().key(format!("{key}-column")).grow(1.0).shrink().min_w(0.0)
                        .child(field::<S>(key, title, edit, bind));
                    if let Some(error) = flow.error.as_ref().filter(|e| e.field.as_deref() == Some(name) && e.reason != "exceeds_context_window") {
                        group = group.child(text(error.message()).key(format!("{key}-error")).font(theme::SMALL).color(theme::danger()).wrap());
                    }
                    group
                };
                body = body.child(row().key("setup-limits").w_full().gap(16.0)
                    .child(limit_field("setup-context", "Context window (tokens)", &fields.context_window, |s| &mut s.engine.context_window, "context_window"))
                    .child(limit_field("setup-output", "Maximum output (tokens)", &fields.max_output_tokens, |s| &mut s.engine.max_output_tokens, "max_output_tokens")));
                let context = fields.context_window.text.parse::<u32>();
                let output = fields.max_output_tokens.text.parse::<u32>();
                if matches!((context, output), (Ok(c), Ok(o)) if o > c) || flow.error.as_ref().is_some_and(|e| e.reason == "exceeds_context_window") {
                    body = body.child(text("Output must not exceed the context window.").key("setup-limit-relation").font(theme::SMALL).color(theme::danger()).wrap());
                }
                body = body.child(field::<S>("setup-key", "Key file path", &fields.key_file, |s| &mut s.engine.key_file));
                body = if fields.key_file.text == fields.status_path && fields.key_status == "Key set but not usable" {
                    body.child(row().key("setup-key-status").child(text("Key set but ").key("setup-key-prefix")
                        .font(theme::SMALL).color(theme::muted()))
                        .child(text("not usable").key("setup-key-unusable").font(theme::SMALL).color(theme::danger())))
                } else {
                    body.child(text(if fields.key_file.text == fields.status_path { &fields.key_status } else {
                        "Key status is for the saved path; save to check this path."
                    }).key("setup-key-status").font(theme::SMALL).color(theme::muted()).wrap())
                };
            } else if let Some(option) = flow.selected_engine() {
                body = body.child(label(
                    "setup-engine-note",
                    format!("{} uses its own CLI sign-in. No model endpoint is needed here.", option.label),
                ));
            }
        }
        Step::Image => {
            let fields = &flow.image;
            body = body.child(label("setup-description", "Optional. Images use their own key file, separate from the text model's; enter its path, or skip to keep any existing image endpoint."));
            body = body
                .child(field::<S>("setup-url", "Endpoint URL", &fields.base_url, |s| &mut s.image.base_url))
                .child(field::<S>("setup-model", "Model", &fields.model, |s| &mut s.image.model))
                .child(field::<S>("setup-key", "Key file path", &fields.key_file, |s| &mut s.image.key_file));
            body = if fields.key_file.text == fields.status_path && fields.key_status == "Key set but not usable" {
                body.child(row().key("setup-key-status").child(text("Key set but ").key("setup-key-prefix")
                    .font(theme::SMALL).color(theme::muted()))
                    .child(text("not usable").key("setup-key-unusable").font(theme::SMALL).color(theme::danger())))
            } else {
                body.child(text(if fields.key_file.text == fields.status_path { &fields.key_status } else {
                    "Key status is for the saved path; save to check this path."
                }).key("setup-key-status").font(theme::SMALL).color(theme::muted()).wrap())
            };
        }
        Step::Project => {
            body = body.child(label("setup-project-description", "Choose an absolute folder path. A default bot is created with the project."))
                .child(field::<S>("setup-folder", "Project folder", &flow.folder, |s| &mut s.folder));
        }
        Step::Configured => {
            body = body.child(label("setup-configured", "Your setup is configured."));
        }
    }
    if let Some(notice) = &flow.omp_notice && flow.step == Step::Engine {
        body = body.child(col().key("setup-omp-status").w_full().gap(4.0)
            .child(text("Settings saved.").key("setup-omp-saved").font(theme::SMALL).color(theme::text()))
            .child(text(notice.problem).key("setup-omp-problem").font(theme::SMALL).color(theme::danger()).wrap())
            .child(row().key("setup-omp-instruction").w_full().pl(1.0).gap(4.0)
                .child(text("Fix").key("setup-omp-fix").font(theme::SMALL).color(theme::muted()))
                .child(text(notice.bin.clone()).key("setup-omp-bin").font(theme::SMALL).color(theme::text()).shrink().min_w(0.0).wrap())
                .child(text("for version").key("setup-omp-version-label").font(theme::SMALL).color(theme::muted()))
                .child(text(notice.expected_version.clone()).key("setup-omp-version").font(theme::SMALL).color(theme::text()).wrap()))
            .child(text("Save this step again to recheck.").key("setup-omp-retry").pl(1.0).font(theme::SMALL).color(theme::muted()).wrap()));
    }
    if let Some(error) = &flow.error && !matches!(error.field.as_deref(), Some("context_window" | "max_output_tokens")) {
        body = body.child(text(error.message()).key("setup-error").font(theme::BODY).color(theme::danger()).wrap());
    }
    if let Some(probe) = &flow.probe {
        body = body.child(label("setup-probe-result", probe));
    }
    if flow.busy {
        body = body.child(label("setup-busy", "Working…"));
    } else {
        let mut actions = row().key("setup-actions").gap(8.0);
        if matches!(flow.step, Step::Image | Step::Project) {
            actions = actions.child(control::<S>("setup-back", "Back", Flow::back));
        }
        if flow.step == Step::Image || (flow.step == Step::Engine && flow.engine_form_visible()) {
            actions = actions.child(control::<S>("setup-test", "Test connection", Flow::probe));
        }
        if flow.step == Step::Image {
            actions = actions.child(control::<S>("setup-skip", "Skip images", |s| s.emit(Action::SkipImage)));
        }
        let save_label = if flow.step == Step::Configured {
            "Continue"
        } else if flow.step == Step::Engine
            && flow.selected_engine().is_some_and(|option| !option.model_required && option.status != EngineStatus::Ok)
        {
            "Check again"
        } else {
            "Save and continue"
        };
        actions = actions.child(control::<S>("setup-save", save_label, Flow::save));
        if flow.rerun {
            actions = actions.child(control::<S>("setup-cancel", "Cancel", |s| s.emit(Action::Cancel)));
        }
        body = body.child(actions);
    }
    col().key("setup").w_full().h_full().fill(theme::ground())
        .scroll(ScrollSpec { stick_bottom: false })
        .child(row().key("setup-column").w_full().justify_center().child(body))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake {
        writes: Vec<Action>,
    }

    impl Fake {
        fn run(&mut self, flow: &mut Flow, response: Value) {
            let action = flow.take_action().expect("action");
            self.writes.push(action.clone());
            flow.saved(&action, &response).expect("fixture response");
        }
    }

    fn config(step: &str) -> Value {
        json!({
            "bootstrap":{"state":"unconfigured","step":step},
            "engine":{"base_url":"http://localhost/v1","model":"monkey/text",
                "limits_status":"set","context_window":32768,"max_output_tokens":4096,
                "key":{"path":"/state/text.key","set":true,"usable":true}},
            "image":{"base_url":"http://localhost/image","model":"image",
                "key":{"path":"/state/image.key","set":true,"usable":false}}
        })
    }

    #[test]
    fn fake_flow_resumes_and_only_writes_on_explicit_actions() {
        let mut flow = Flow::new(&json!({"state":"unconfigured","step":"image"}), &config("image"), false).unwrap();
        let mut fake = Fake { writes: vec![] };
        assert_eq!(flow.step, Step::Image);
        assert_eq!(flow.engine.model.text, "text");
        assert_eq!(flow.image.key_status, "Key set but not usable");
        flow.back();
        assert!(flow.take_action().is_none());
        flow.save();
        fake.run(&mut flow, config("image"));
        assert_eq!(flow.step, Step::Image);
        flow.emit(Action::SkipImage);
        fake.run(&mut flow, config("project"));
        assert_eq!(flow.image.base_url.text, "http://localhost/image");
        assert_eq!(flow.step, Step::Project);
        flow.folder = TextEdit::new("/home/person/project");
        flow.save();
        fake.run(&mut flow, json!({"project":"p","default_bot":"b"}));
        assert_eq!(flow.step, Step::Configured);
        assert!(matches!(fake.writes.as_slice(), [Action::Save(Section::Engine, _), Action::SkipImage, Action::Project(_)]));
    }

    #[test]
    fn rerun_cancel_and_probe_do_not_save() {
        let mut flow = Flow::new(&json!({"state":"rerun","step":"engine"}), &config("engine"), true).unwrap();
        let mut fake = Fake { writes: vec![] };
        flow.probe();
        fake.run(&mut flow, json!({"state":"refused_key"}));
        assert_eq!(flow.probe.as_deref(), Some("The endpoint refused the key."));
        flow.emit(Action::Cancel);
        assert_eq!(flow.take_action(), Some(Action::Cancel));
        assert!(matches!(fake.writes.as_slice(), [Action::Probe(Section::Engine, _)]));
        assert_eq!(Step::from_bootstrap(&json!({"state":"configured","step":null})), Ok(Step::Configured));
    }

    #[test]
    fn legacy_url_reentry_is_explicit_and_never_guessed() {
        let mut config = config("engine");
        config["engine"]["base_url_status"] = json!("needs_reentry");
        config["engine"]["base_url"] = json!("http://should-not-be-shown");
        config["engine"]["model"] = json!("legacy/model/name");
        let mut flow = Flow::new(&json!({"state":"rerun","step":"engine"}), &config, true).unwrap();
        assert!(flow.engine.needs_reentry);
        assert!(flow.engine.base_url.text.is_empty());
        assert_eq!(flow.engine.model.text, "model/name");
        flow.emit(Action::Cancel);
        assert_eq!(flow.take_action(), Some(Action::Cancel));
        config["engine"]["base_url_status"] = json!("unknown");
        let flow = Flow::new(&json!({"state":"rerun","step":"engine"}), &config, true).unwrap();
        assert!(!flow.engine.needs_reentry);
        assert_eq!(flow.engine.base_url.text, "http://should-not-be-shown");
    }

    #[test]
    fn limits_are_required_and_probes_do_not_need_them() {
        let mut config = config("engine");
        config["engine"]["limits_status"] = json!("needs_input");
        let mut flow = Flow::new(&json!({"state":"unconfigured","step":"engine"}), &config, false).unwrap();
        assert!(flow.engine.context_window.text.is_empty());
        flow.save();
        assert_eq!(flow.error.as_ref().unwrap().reason, "required");
        flow.probe();
        assert!(matches!(flow.take_action(), Some(Action::Probe(Section::Engine, _))));
        flow.busy = false;
        flow.engine.context_window = TextEdit::new("4096");
        flow.engine.max_output_tokens = TextEdit::new("8192");
        flow.save();
        assert_eq!(flow.error.as_ref().unwrap().reason, "exceeds_context_window");
        assert!(flow.take_action().is_none());
    }

    #[test]
    fn each_step_opens_in_its_first_empty_field() {
        let mut fresh = config("engine");
        fresh["engine"] = json!({"key":{"path":"/state/model.key","set":false,"usable":false}});
        let mut flow = Flow::new(&json!({"state":"unconfigured","step":"engine"}), &fresh, false).unwrap();
        assert_eq!(flow.take_focus(), Some("setup-url"));
        assert_eq!(flow.take_focus(), None, "the request is made once");

        let mut flow = Flow::new(&json!({"state":"unconfigured","step":"engine"}), &config("engine"), false).unwrap();
        flow.engine.max_output_tokens = TextEdit::default();
        assert_eq!(flow.first_focus(), Some("setup-output"), "an empty limit comes before the key path");

        let mut flow = Flow::new(&json!({"state":"unconfigured","step":"project"}), &config("project"), false).unwrap();
        assert_eq!(flow.take_focus(), Some("setup-folder"));
        flow.back();
        assert_eq!(flow.take_focus(), Some("setup-url"), "going back focuses the step it returns to");

        let flow = Flow::new(&json!({"state":"configured","step":null}), &config("engine"), false).unwrap();
        assert_eq!(flow.first_focus(), None);
    }

    #[test]
    fn failed_omp_check_does_not_advance_rerun() {
        for status in ["missing", "incompatible", "timeout", "error"] {
            let mut flow = Flow::new(&json!({"state":"rerun","step":"engine"}), &config("engine"), true).unwrap();
            flow.save();
            let action = flow.take_action().unwrap();
            let mut response = config("engine");
            response["engine"]["omp"] = json!({"status":status,"bin":"/opt/omp","expected_version":"19.6.1"});
            flow.saved(&action, &response).unwrap();
            assert_eq!(flow.step, Step::Engine);
            let notice = flow.omp_notice.as_ref().unwrap();
            assert_eq!(notice.bin, "/opt/omp");
            assert_eq!(notice.expected_version, "19.6.1");
            assert!(notice.problem.starts_with("omp") || notice.problem.starts_with("The omp"));
        }
    }

    #[test]
    fn endpoint_sends_only_path_and_configuration() {
        let endpoint = Endpoint {
            base_url: "https://example.test/v1".into(),
            model: "model".into(),
            key_file: "/state/model.key".into(),
            context_window: Some(32768),
            max_output_tokens: Some(4096),
        };
        assert_eq!(endpoint.body(), json!({
            "base_url": "https://example.test/v1",
            "model": "model",
            "key_file": "/state/model.key"
        }));
        assert_eq!(endpoint.save_body(Section::Engine)["context_window"], 32768);
        assert!(endpoint.save_body(Section::Image).get("context_window").is_none());
    }

    #[test]
    fn failures_do_not_surface_provider_body() {
        let error = Failure::response(&json!({
            "field": "key_file", "reason": "insecure", "body": "sensitive provider response"
        }));
        assert_eq!(error.field.as_deref(), Some("key_file"));
        assert_eq!(error.message(), "The key file must have permissions 0600.");
        assert!(!format!("{error:?}").contains("sensitive provider response"));
    }

    #[test]
    fn probe_causes_are_distinct() {
        let states = ["ok", "unreachable", "tls", "refused_key", "model_missing", "rate_limited", "probe_failed"];
        let messages: std::collections::HashSet<_> = states.iter().map(|state| probe_message(state)).collect();
        assert_eq!(messages.len(), states.len());
    }

    fn picker_engines(claude_status: &str) -> Value {
        json!([
            {
                "kind": "omp", "label": "omp", "bin": "/opt/omp", "status": "ok",
                "detail": null, "version": "omp/19.6.1",
                "install_hint": "Install omp 19.6.1", "sign_in_hint": "Configure a model key",
                "model_required": true,
                "capabilities": {
                    "persistent_session": true, "resume_by_id": true,
                    "mid_turn_steering": true, "thinking_stream": true,
                    "tool_events": true, "ask_person": true,
                    "subagents": true, "worktree_fan_out": true, "host_tools": true
                }
            },
            {
                "kind": "claude-code", "label": "Claude Code", "bin": "/usr/bin/claude",
                "status": claude_status,
                "detail": if claude_status == "logged_out" { Some("run `claude auth login`") } else if claude_status == "missing_binary" { Some("claude was not found on PATH") } else { None },
                "version": null,
                "install_hint": "Install Claude Code so `claude` is on PATH",
                "sign_in_hint": "Run `claude auth login`",
                "model_required": false,
                "capabilities": {
                    "persistent_session": true, "resume_by_id": true,
                    "mid_turn_steering": true, "thinking_stream": true,
                    "tool_events": true, "ask_person": false,
                    "subagents": false, "worktree_fan_out": false, "host_tools": false
                }
            }
        ])
    }

    fn picker_config(step: &str, kind: &str, status: &str, claude_status: &str) -> Value {
        let mut value = config(step);
        value["engine"]["kind"] = json!(kind);
        value["engine"]["label"] = json!("omp");
        value["engine"]["status"] = json!(status);
        value["engine"]["detail"] = json!(null);
        value["engine"]["version"] = json!(null);
        value["engine"]["capabilities"] = json!(null);
        value["engine"]["engines"] = picker_engines(claude_status);
        value["engine"]["omp"] = json!({"status":"ok","bin":"/opt/omp","expected_version":"19.6.1"});
        value
    }

    #[test]
    fn engine_picker_selects_locally_and_saves_the_cli_kind_only_on_save() {
        let initial = picker_config("engine", "omp", "ok", "missing_binary");
        let mut flow = Flow::new(&json!({"state":"unconfigured","step":"engine"}), &initial, false).unwrap();
        assert_eq!(flow.selected_kind.as_deref(), Some("omp"));
        assert!(flow.engine_form_visible(), "omp keeps its endpoint form");
        assert_eq!(flow.engine_config.engines.len(), 2);
        assert_eq!(flow.take_focus(), Some("setup-url"));

        flow.choose_kind("claude-code");
        assert_eq!(flow.selected_kind.as_deref(), Some("claude-code"));
        assert!(!flow.engine_form_visible(), "the CLI has its own sign-in, not an endpoint form");
        assert!(flow.take_action().is_none(), "choosing a row writes nothing by itself");

        flow.save();
        let action = flow.take_action().expect("the save action");
        assert_eq!(action, Action::SelectBootstrapEngine { kind: "claude-code".into(), model: None });

        let unavailable = picker_config("engine", "claude-code", "missing_binary", "missing_binary");
        flow.saved(&action, &unavailable).unwrap();
        assert_eq!(flow.step, Step::Engine, "an unavailable engine never advances or falls back to omp");
        assert_eq!(flow.selected_kind.as_deref(), Some("claude-code"));
        assert_eq!(flow.engine_config.status, EngineStatus::MissingBinary);
        assert!(flow.omp_notice.is_none(), "omp's own status is not read for a CLI engine");

        flow.save();
        let action = flow.take_action().expect("recheck action");
        let ready = picker_config("image", "claude-code", "ok", "ok");
        flow.saved(&action, &ready).unwrap();
        assert_eq!(flow.step, Step::Image, "an available engine proceeds to the next step");

        let cli_flow = Flow::new(
            &json!({"state":"unconfigured","step":"engine"}),
            &picker_config("engine", "claude-code", "logged_out", "logged_out"),
            false,
        ).unwrap();
        assert!(!cli_flow.engine_form_visible());
        assert_eq!(cli_flow.first_focus(), None, "a CLI holds no endpoint field to focus");
        assert_eq!(cli_flow.engine_config.status, EngineStatus::LoggedOut);
    }

    #[test]
    fn null_kind_never_highlights_an_invented_engine() {
        let mut legacy = picker_config("engine", "omp", "unconfigured", "missing_binary");
        legacy["engine"]["kind"] = json!(null);
        legacy["engine"]["label"] = json!(null);
        legacy["engine"]["base_url_status"] = json!("set");
        let flow = Flow::new(&json!({"state":"unconfigured","step":"engine"}), &legacy, false).unwrap();
        assert_eq!(flow.selected_kind, None, "a legacy endpoint is not an omp choice");
        assert!(flow.selected_engine().is_none());
        assert!(flow.engine_form_visible(), "the legacy endpoint form still opens");

        let mut root_legacy = picker_config("engine", "omp", "unconfigured", "missing_binary");
        root_legacy["engine"]["kind"] = json!(null);
        root_legacy["engine"]["label"] = json!(null);
        root_legacy["engine"]["base_url"] = json!(null);
        root_legacy["engine"]["model"] = json!(null);
        root_legacy["engine"]["key"] = json!({"path":"/state/model.key","set":false,"usable":false});
        root_legacy["engine"]["base_url_status"] = json!("unset");
        root_legacy["model"] = json!("legacy/model");
        root_legacy["base_url"] = json!("http://localhost/v1");
        root_legacy["key"] = json!("present");
        let flow = Flow::new(&json!({"state":"unconfigured","step":"engine"}), &root_legacy, false).unwrap();
        assert_eq!(flow.selected_kind, None, "a legacy [model] endpoint is not an omp choice");

        let mut fresh = picker_config("engine", "omp", "unconfigured", "missing_binary");
        fresh["engine"]["kind"] = json!(null);
        fresh["engine"]["label"] = json!(null);
        fresh["engine"]["base_url"] = json!(null);
        fresh["engine"]["base_url_status"] = json!("unset");
        fresh["engine"]["model"] = json!(null);
        fresh["engine"]["key"] = json!({"path":"/state/model.key","set":false,"usable":false});
        fresh["model"] = json!(null);
        fresh["base_url"] = json!(null);
        fresh["key"] = json!("missing");
        let flow = Flow::new(&json!({"state":"unconfigured","step":"engine"}), &fresh, false).unwrap();
        assert_eq!(flow.selected_kind, None, "a null kind is never highlighted as omp");
        assert!(flow.selected_engine().is_none());
        assert!(flow.engine_form_visible(), "the default omp endpoint form still opens");
    }

    #[test]
    fn engine_kind_and_unavailable_failures_are_typed() {
        assert_eq!(
            Failure::response(&json!({"section":"engine","field":"kind","reason":"invalid_kind"})).message(),
            "That engine isn't supported by this daemon."
        );
        let required = Failure::response(&json!({"section":"engine","field":"model","reason":"required"}));
        assert_eq!(required.field.as_deref(), Some("model"));
        assert_eq!(required.message(), "omp needs a model endpoint. Run setup again to enter it.");
        assert_eq!(
            Failure::response(&json!({"reason":"active_turn"})).message(),
            "Wait for the active turn to finish before changing the engine."
        );
        assert_eq!(
            Failure::response(&json!({"error":"configuration unavailable"})).message(),
            "Engine configuration is unavailable. Check that monkeyd is running and try again."
        );
    }
}
