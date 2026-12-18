//! The per-engine settings page in Settings: one form per engine kind, showing exactly the
//! fields that kind takes from `engine.engines[].settings`. omp has a model, an overlay path,
//! an agent directory and a read-only key state; every CLI takes the overlay only. The form
//! saves through `POST /config/engine/settings`, omitting unchanged fields and sending `null`
//! when a field is cleared back to the daemon's default. A refusal keeps the draft in place.

use rune::{El, TextEdit, col, row, text, text_input};

use crate::engine::{EngineConfig, EngineSettings, SettingsSave};
use crate::onboarding::Failure;
use crate::state::State;
use crate::theme;

/// The editable Settings form for the selected engine kind, with the draft and its typed
/// refusal. Synced from the `settings` object whenever a `/config` shape arrives.
#[derive(Default)]
pub struct Editor {
    base: Option<EngineSettings>,
    pub model: TextEdit,
    pub overlay: TextEdit,
    pub agent_dir: TextEdit,
    pub error: Option<Failure>,
    pub saving: bool,
    pub saved: bool,
}

impl Editor {
    /// Takes the selected kind's settings from the config just read. Switching kinds replaces
    /// the whole draft with the new kind's fields, so nothing from the previous page lingers.
    pub fn sync(&mut self, config: &EngineConfig) {
        match config.selected_settings() {
            Some(settings) => {
                self.base = Some(settings.clone());
                self.model = TextEdit::new(settings.model.clone().unwrap_or_default());
                self.overlay = TextEdit::new(settings.overlay.clone().unwrap_or_default());
                self.agent_dir = TextEdit::new(settings.agent_dir.clone().unwrap_or_default());
            }
            None => {
                self.base = None;
                self.model = TextEdit::default();
                self.overlay = TextEdit::default();
                self.agent_dir = TextEdit::default();
            }
        }
        self.error = None;
        self.saving = false;
        self.saved = false;
    }

    pub fn base(&self) -> Option<&EngineSettings> {
        self.base.as_ref()
    }

    /// Starts one save: the typed payload for the visible kind, with the draft untouched until
    /// the daemon answers. Returns `None` when a save is already in flight or nothing is shown.
    pub fn save(&mut self) -> Option<SettingsSave> {
        if self.saving {
            return None;
        }
        let base = self.base.as_ref()?;
        let payload = SettingsSave::from_edits(base, &self.model.text, &self.overlay.text, &self.agent_dir.text);
        self.error = None;
        self.saved = false;
        self.saving = true;
        Some(payload)
    }

    /// A refusal: the typed error is kept for its field and the draft stays exactly as typed.
    pub fn failed(&mut self, failure: Failure) {
        self.saving = false;
        self.saved = false;
        self.error = Some(failure);
    }
}

fn meta_row(key: &'static str, label: &'static str, value: &str, style: rune::tok::TextStyle) -> El {
    row()
        .key(key)
        .w_full()
        .gap(8.0)
        .items_start()
        .child(
            text(label)
                .key(format!("{key}-label"))
                .font(theme::SMALL)
                .color(theme::muted())
                .shrink(),
        )
        .child(
            text(value.to_string())
                .key(format!("{key}-value"))
                .font(style)
                .color(theme::text())
                .wrap(),
        )
}

fn field(
    key: &'static str,
    title: &'static str,
    placeholder: &'static str,
    edit: &TextEdit,
    bind: fn(&mut State) -> &mut TextEdit,
    error: Option<String>,
) -> El {
    let mut head = row()
        .key(format!("{key}-head"))
        .w_full()
        .gap(10.0)
        .center_y()
        .child(
            text(title)
                .key(format!("{key}-label"))
                .font(theme::SMALL)
                .color(theme::muted())
                .shrink(),
        );
    if let Some(error) = error {
        head = head.child(
            text(error)
                .key(format!("{key}-error"))
                .font(theme::SMALL)
                .color(theme::danger())
                .grow(1.0)
                .min_w(0.0)
                .wrap(),
        );
    }
    col()
        .key(format!("{key}-group"))
        .w_full()
        .gap(4.0)
        .child(head)
        .child(
            text_input(edit, theme::BODY)
                .key(key)
                .label_static(title)
                .single_line()
                .w_full()
                .h(36.0)
                .color(theme::text())
                .placeholder(placeholder, theme::muted())
                .border_sides([0.0, 0.0, 1.0, 0.0], if edit.focused { theme::accent() } else { theme::border_strong() })
                .on_edit(move |s: &mut State| bind(s)),
        )
}

fn save_control(saving: bool) -> El {
    let mut button = row()
        .key("settings-save")
        .px(12.0)
        .py(8.0)
        .radius(theme::RADIUS_CONTROL)
        .fill(theme::accent())
        .role("button")
        .label("Save settings")
        .focusable(true)
        .tab_always(true)
        .focus_ring(1.0, 2.0, theme::accent())
        .on_press(|s: &mut State| {
            s.save_engine_settings();
        })
        .on_key(|s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                s.save_engine_settings();
                true
            } else {
                false
            }
        });
    if saving {
        button = button.opacity(0.7);
    }
    button.child(
        text("Save settings")
            .key("settings-save-label")
            .font(theme::LABEL)
            .color(theme::on_accent()),
    )
}

/// The selected engine's settings page, or `None` when the daemon sent no settings object
/// (a legacy reply or no selected engine). Only the fields the kind takes are ever drawn.
pub fn section(state: &State) -> Option<El> {
    let editor = &state.engine_settings;
    let settings = editor.base()?;
    let field_error = |name: &str| -> Option<String> {
        editor
            .error
            .as_ref()
            .filter(|failure| failure.field.as_deref() == Some(name))
            .map(|failure| failure.message().to_string())
    };
    let mut section = col()
        .key("settings-page")
        .w_full()
        .gap(12.0)
        .pt(16.0)
        .border_sides([0.5, 0.0, 0.0, 0.0], theme::line())
        .child(
            text(format!("{} settings", settings.label))
                .key("settings-page-title")
                .font(theme::CAPTION)
                .color(theme::muted()),
        );
    if let Some(bin) = &settings.bin {
        section = section.child(meta_row("settings-bin", "Binary", bin, theme::CODE));
    }
    if settings.takes_model() {
        let key_status = settings.key_status().unwrap_or("status unavailable");
        section = section.child(meta_row("settings-key", "Key", key_status, theme::SMALL));
    }
    if settings.takes_model() {
        section = section.child(field(
            "settings-model",
            "Model (provider/model-id, required)",
            "provider/model-id",
            &editor.model,
            |s| &mut s.engine_settings.model,
            field_error("model"),
        ));
    }
    if settings.takes_overlay() {
        section = section.child(field(
            "settings-overlay",
            "Overlay path",
            "/path/to/overlay.yml",
            &editor.overlay,
            |s| &mut s.engine_settings.overlay,
            field_error("overlay"),
        ));
    }
    if settings.takes_agent_dir() {
        section = section.child(field(
            "settings-agent-dir",
            "Agent directory path",
            "/path/in/state/engine/omp",
            &editor.agent_dir,
            |s| &mut s.engine_settings.agent_dir,
            field_error("agent_dir"),
        ));
    }
    section = section.child(
        row()
            .key("settings-actions")
            .w_full()
            .gap(8.0)
            .child(save_control(editor.saving)),
    );
    let shown_on_field = |failure: &Failure| {
        let name = failure.field.as_deref();
        (name == Some("model") && settings.takes_model())
            || (name == Some("overlay") && settings.takes_overlay())
            || (name == Some("agent_dir") && settings.takes_agent_dir())
    };
    let section_error = editor.error.as_ref().filter(|failure| !shown_on_field(failure));
    let status = if editor.saving {
        Some(("settings-page-saving", "Saving…".to_string(), theme::muted()))
    } else if let Some(error) = section_error {
        Some(("settings-page-error", error.message().to_string(), theme::danger()))
    } else if editor.saved {
        Some(("settings-page-saved", "Saved.".to_string(), theme::muted()))
    } else {
        None
    };
    if let Some((key, words, color)) = status {
        section = section.child(
            text(words)
                .key(key)
                .font(theme::SMALL)
                .color(color)
                .wrap(),
        );
    }
    Some(section)
}
