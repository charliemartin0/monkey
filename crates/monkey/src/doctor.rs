//! The window's health surface: a typed reading of the daemon's `GET /doctor` and its quiet
//! presentation in Settings and first-run onboarding.
//!
//! The daemon owns the checks and their fix hints; the window renders them whole, grouped
//! into the contract's bands in order, and never invents a fix or a control to change the
//! machine. Reads happen only when the surface opens and when the person presses Refresh.

use rune::{El, col, row, text};
use serde_json::Value;

use crate::state::State;
use crate::theme;

/// Whether a check passed, wants attention, needs fixing, or does not apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Ok,
    Warn,
    Fail,
    Skip,
}

impl Status {
    pub fn from_wire(value: &str) -> Option<Self> {
        match value {
            "ok" => Some(Self::Ok),
            "warn" => Some(Self::Warn),
            "fail" => Some(Self::Fail),
            "skip" => Some(Self::Skip),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Warn => "warn",
            Self::Fail => "fail",
            Self::Skip => "skip",
        }
    }
}

/// The band a check belongs to, in the order the contract and the CLI print them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Config,
    Engine,
    Tool,
    State,
    Daemon,
}

impl Kind {
    pub const ALL: [Kind; 5] = [Kind::Config, Kind::Engine, Kind::Tool, Kind::State, Kind::Daemon];

    pub fn from_wire(value: &str) -> Option<Self> {
        match value {
            "config" => Some(Self::Config),
            "engine" => Some(Self::Engine),
            "tool" => Some(Self::Tool),
            "state" => Some(Self::State),
            "daemon" => Some(Self::Daemon),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Config => "config",
            Self::Engine => "engine",
            Self::Tool => "tool",
            Self::State => "state",
            Self::Daemon => "daemon",
        }
    }

    /// The CLI's heading for this band.
    pub fn heading(self) -> &'static str {
        match self {
            Self::Config => "config.toml",
            Self::Engine => "engines",
            Self::Tool => "tools",
            Self::State => "state root",
            Self::Daemon => "daemon",
        }
    }
}

/// One check exactly as `GET /doctor` names it: a stable name, its status and band, and the
/// daemon's own words (a failing check's detail ends in its fix hint).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub name: String,
    pub status: Status,
    pub kind: Kind,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Summary {
    pub ok: bool,
    pub failed: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub checks: Vec<Check>,
    pub summary: Summary,
}

impl Report {
    /// Parses the route's typed shape strictly: every check carries all four fields with a
    /// known status and kind, and the summary carries both fields with their types. Anything
    /// else is a malformed read the surface says plainly instead of drawing half a report.
    pub fn from_json(value: &Value) -> Result<Self, String> {
        let object = value
            .as_object()
            .ok_or_else(|| "The health report was not an object.".to_string())?;
        let raw_checks = object
            .get("checks")
            .and_then(Value::as_array)
            .ok_or_else(|| "The health report has no checks list.".to_string())?;
        let mut checks = Vec::with_capacity(raw_checks.len());
        for (index, raw) in raw_checks.iter().enumerate() {
            let check = raw
                .as_object()
                .ok_or_else(|| format!("Health check {} was not an object.", index + 1))?;
            let name = check
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("Health check {} has no name.", index + 1))?;
            let status_word = check
                .get("status")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("Health check `{name}` has no status."))?;
            let status = Status::from_wire(status_word).ok_or_else(|| {
                format!("Health check `{name}` has an unknown status `{status_word}`.")
            })?;
            let kind_word = check
                .get("kind")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("Health check `{name}` has no kind."))?;
            let kind = Kind::from_wire(kind_word)
                .ok_or_else(|| format!("Health check `{name}` has an unknown kind `{kind_word}`."))?;
            let detail = check
                .get("detail")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("Health check `{name}` has no detail."))?;
            checks.push(Check {
                name: name.to_string(),
                status,
                kind,
                detail: detail.to_string(),
            });
        }
        let summary = object
            .get("summary")
            .and_then(Value::as_object)
            .ok_or_else(|| "The health report has no summary.".to_string())?;
        let ok = summary
            .get("ok")
            .and_then(Value::as_bool)
            .ok_or_else(|| "The health report's summary has no ok flag.".to_string())?;
        let failed = summary
            .get("failed")
            .and_then(Value::as_u64)
            .ok_or_else(|| "The health report's summary has no failed count.".to_string())?;
        Ok(Report {
            checks,
            summary: Summary {
                ok,
                failed: failed as usize,
            },
        })
    }

    /// The summary line's words: `healthy` when the daemon says the install is, else the
    /// daemon's own failed count.
    pub fn summary_line(&self) -> String {
        if self.summary.ok {
            "healthy".to_string()
        } else {
            format!("{} failed", self.summary.failed)
        }
    }

    pub fn skipped_count(&self) -> usize {
        self.checks
            .iter()
            .filter(|check| check.status == Status::Skip)
            .count()
    }

    pub fn checks_in(&self, kind: Kind, include_skipped: bool) -> Vec<&Check> {
        self.checks
            .iter()
            .filter(|check| check.kind == kind && (include_skipped || check.status != Status::Skip))
            .collect()
    }
}

/// What the window holds for the health surface: the last report or read error, whether a
/// read is in flight, and the two disclosures (skipped checks, and the onboarding panel).
#[derive(Default)]
pub struct Model {
    pub report: Option<Report>,
    pub error: Option<String>,
    pub loading: bool,
    pub show_skipped: bool,
    pub onboarding_open: bool,
}

fn slug(name: &str) -> String {
    let mut out = String::new();
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        "check".to_string()
    } else {
        out
    }
}

fn summary_el(report: &Report) -> El {
    let line = report.summary_line();
    let color = if report.summary.ok {
        theme::muted()
    } else {
        theme::danger()
    };
    text(line.clone())
        .key("doctor-summary")
        .role("status")
        .label(format!("Health check: {line}"))
        .font(theme::LABEL)
        .color(color)
        .grow(1.0)
        .min_w(0.0)
        .shrink()
        .wrap()
}

fn refresh_control(loading: bool) -> El {
    let mut control = row()
        .key("doctor-refresh")
        .shrink()
        .px(10.0)
        .py(5.0)
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .role("button")
        .label("Refresh health checks")
        .help("Refresh health checks")
        .focusable(true)
        .tab_always(true)
        .focus_ring(1.0, 2.0, theme::accent())
        .hover_fill(theme::hover())
        .focus_fill(theme::hover())
        .on_press(|s: &mut State| {
            s.refresh_doctor();
        })
        .on_key(|s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                s.refresh_doctor();
                true
            } else {
                false
            }
        });
    if loading {
        control = control.opacity(0.7);
    }
    control.child(
        text("Refresh")
            .key("doctor-refresh-label")
            .font(theme::LABEL)
            .color(theme::text()),
    )
}

fn check_row(check: &Check) -> El {
    let slug = slug(&check.name);
    let (mark_font, mark_color, name_color, detail_color) = match check.status {
        Status::Ok => (theme::SMALL, theme::muted(), theme::text(), theme::muted()),
        Status::Warn => (theme::LABEL, theme::muted(), theme::text(), theme::muted()),
        Status::Fail => (theme::LABEL, theme::danger(), theme::danger(), theme::danger()),
        Status::Skip => (theme::SMALL, theme::muted(), theme::muted(), theme::muted()),
    };
    row()
        .key(format!("doctor-check-{slug}"))
        .w_full()
        .gap(10.0)
        .items_start()
        .role("group")
        .label(format!(
            "{}: {}. {}",
            check.name,
            check.status.as_str(),
            check.detail
        ))
        .child(
            text(check.status.as_str())
                .key(format!("doctor-mark-{slug}"))
                .font(mark_font)
                .color(mark_color)
                .w(34.0)
                .shrink(),
        )
        .child(
            col()
                .key(format!("doctor-words-{slug}"))
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(check.name.clone())
                        .key(format!("doctor-name-{slug}"))
                        .font(theme::LABEL)
                        .color(name_color)
                        .w_full()
                        .wrap(),
                )
                .child(
                    text(check.detail.clone())
                        .key(format!("doctor-detail-{slug}"))
                        .font(theme::SMALL)
                        .color(detail_color)
                        .w_full()
                        .wrap(),
                ),
        )
}

fn bands(report: &Report, show_skipped: bool) -> El {
    let mut list = col().key("doctor-bands").w_full().gap(14.0);
    for kind in Kind::ALL {
        let checks = report.checks_in(kind, show_skipped);
        if checks.is_empty() {
            continue;
        }
        let mut rows = col()
            .key(format!("doctor-band-{}-checks", kind.as_str()))
            .w_full()
            .gap(10.0);
        for check in checks {
            rows = rows.child(check_row(check));
        }
        list = list.child(
            col()
                .key(format!("doctor-band-{}", kind.as_str()))
                .w_full()
                .gap(8.0)
                .child(
                    text(kind.heading())
                        .key(format!("doctor-band-{}-heading", kind.as_str()))
                        .font(theme::CAPTION)
                        .color(theme::muted()),
                )
                .child(rows),
        );
    }
    list
}

fn skip_disclosure(report: &Report, show_skipped: bool) -> Option<El> {
    let count = report.skipped_count();
    if count == 0 {
        return None;
    }
    let noun = if count == 1 { "check" } else { "checks" };
    let visible = if show_skipped {
        format!("Hide {count} skipped {noun}")
    } else {
        format!("Show {count} skipped {noun}")
    };
    Some(
        row()
            .key("doctor-skip-toggle")
            .shrink()
            .px(2.0)
            .py(4.0)
            .center_y()
            .radius(theme::RADIUS_CONTROL)
            .role("button")
            .label(visible.clone())
            .help(visible.clone())
            .expanded(show_skipped)
            .controls("doctor-bands")
            .focusable(true)
            .tab_always(true)
            .focus_ring(1.0, 2.0, theme::accent())
            .hover_fill(theme::hover())
            .focus_fill(theme::hover())
            .on_press(|s: &mut State| s.toggle_doctor_skipped())
            .on_key(|s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
                if matches!(event.key, rune::Key::Enter)
                    || matches!(&event.key, rune::Key::Text(value) if value == " ")
                {
                    s.toggle_doctor_skipped();
                    true
                } else {
                    false
                }
            })
            .child(
                text(visible)
                    .key("doctor-skip-toggle-label")
                    .font(theme::SMALL)
                    .color(theme::muted()),
            ),
    )
}

fn status_text(model: &Model) -> Option<El> {
    if model.report.is_some() || model.error.is_some() {
        return None;
    }
    let (key, words) = if model.loading {
        ("doctor-loading", "Checking…")
    } else {
        ("doctor-empty", "Not checked")
    };
    Some(
        text(words)
            .key(key)
            .font(theme::SMALL)
            .color(theme::muted())
            .grow(1.0)
            .min_w(0.0)
            .wrap(),
    )
}

fn error_text(error: &str) -> El {
    text(error.to_string())
        .key("doctor-error")
        .role("alert")
        .font(theme::SMALL)
        .color(theme::danger())
        .w_full()
        .wrap()
}

fn header(model: &Model, onboarding: bool) -> El {
    let mut head = row()
        .key("doctor-header")
        .w_full()
        .gap(12.0)
        .center_y()
        .child(
            text("Health")
                .key("doctor-title")
                .font(theme::CAPTION)
                .color(theme::muted())
                .shrink(),
        );
    if let Some(report) = &model.report {
        head = head.child(summary_el(report));
    } else if let Some(line) = status_text(model) {
        head = head.child(line);
    } else {
        head = head.child(
            col()
                .key("doctor-summary-spacer")
                .grow(1.0)
                .min_w(0.0)
                .shrink(),
        );
    }
    if model.report.is_some() && onboarding {
        head = head.child(onboarding_toggle(model.onboarding_open));
    }
    head.child(refresh_control(model.loading))
}

fn onboarding_toggle(open: bool) -> El {
    let visible = if open { "Hide checks" } else { "Show checks" };
    let label = if open {
        "Hide health checks"
    } else {
        "Show health checks"
    };
    row()
        .key("doctor-toggle")
        .shrink()
        .px(10.0)
        .py(5.0)
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .role("button")
        .label_static(label)
        .help(label)
        .expanded(open)
        .controls("doctor-bands")
        .focusable(true)
        .tab_always(true)
        .focus_ring(1.0, 2.0, theme::accent())
        .hover_fill(theme::hover())
        .focus_fill(theme::hover())
        .on_press(|s: &mut State| s.toggle_doctor_onboarding())
        .on_key(|s: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
            if matches!(event.key, rune::Key::Enter)
                || matches!(&event.key, rune::Key::Text(value) if value == " ")
            {
                s.toggle_doctor_onboarding();
                true
            } else {
                false
            }
        })
        .child(
            text(visible)
                .key("doctor-toggle-label")
                .font(theme::LABEL)
                .color(theme::text()),
        )
}

/// The body a surface shows under its header: the error plainly, or the report's bands and
/// quiet skipped disclosure, or nothing while the first read is in flight.
fn body(model: &Model, open: bool) -> Option<El> {
    if let Some(error) = &model.error {
        return Some(error_text(error));
    }
    let report = model.report.as_ref()?;
    if !open {
        return None;
    }
    let mut content = col().key("doctor-bands-and-skipped").w_full().gap(12.0)
        .child(bands(report, model.show_skipped));
    if let Some(toggle) = skip_disclosure(report, model.show_skipped) {
        content = content.child(toggle);
    }
    Some(content)
}

/// The Settings section: always open, beneath the engine settings, with one Refresh control.
pub fn settings_section(state: &State) -> El {
    let model = &state.doctor;
    let mut section = col()
        .key("doctor-settings-section")
        .w_full()
        .gap(12.0)
        .pt(16.0)
        .border_sides([0.5, 0.0, 0.0, 0.0], theme::line())
        .child(header(model, false));
    if let Some(content) = body(model, true) {
        section = section.child(content);
    }
    section
}

/// The first-run onboarding offer: a quiet summary at the top of the engine step that the
/// person can open, and that opens itself the moment the daemon reports a failure.
pub fn onboarding_section(state: &State) -> El {
    let model = &state.doctor;
    let mut section = col()
        .key("setup-health")
        .w_full()
        .gap(10.0)
        .child(header(model, true));
    let open = state.doctor.onboarding_open;
    if let Some(content) = body(model, open) {
        section = section.child(content);
    }
    section
}
