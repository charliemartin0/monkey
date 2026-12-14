use monkey::onboarding::{Failure, Flow, Step};
use rune::AppSpec;
use serde_json::json;

fn init() -> Flow {
    Flow::new(
        &json!({"state":"unconfigured","step":"engine"}),
        &json!({
            "engine":{"base_url":"http://127.0.0.1:8080/v1","model":"local-model",
                "limits_status":"set","context_window":32768,"max_output_tokens":4096,
                "key":{"path":"/home/charlie/.config/monkey/model.key","set":true,"usable":true}},
            "image":{"key":{"path":"/home/charlie/.config/monkey/image.key","set":false,"usable":false}}
        }),
        false,
    ).expect("fixture")
}

fn engine(s: &mut Flow) { s.step = Step::Engine; }
fn image(s: &mut Flow) { s.step = Step::Image; }
fn project(s: &mut Flow) { s.step = Step::Project; }
fn configured(s: &mut Flow) { s.step = Step::Configured; }
fn probe_ok(s: &mut Flow) { s.probe = Some(monkey::onboarding::probe_message("ok").into()); }
fn probe_unreachable(s: &mut Flow) { s.probe = Some(monkey::onboarding::probe_message("unreachable").into()); }
fn probe_tls(s: &mut Flow) { s.probe = Some(monkey::onboarding::probe_message("tls").into()); }
fn probe_refused(s: &mut Flow) { s.probe = Some(monkey::onboarding::probe_message("refused_key").into()); }
fn probe_model(s: &mut Flow) { s.probe = Some(monkey::onboarding::probe_message("model_missing").into()); }
fn probe_rate(s: &mut Flow) { s.probe = Some(monkey::onboarding::probe_message("rate_limited").into()); }
fn probe_failed(s: &mut Flow) { s.probe = Some(monkey::onboarding::probe_message("probe_failed").into()); }
fn field_error(s: &mut Flow) { s.error = Some(Failure { field: Some("base_url".into()), reason: "invalid_url".into() }); }
fn active_turn(s: &mut Flow) { s.error = Some(Failure { field: None, reason: "active_turn".into() }); }
fn overlap(s: &mut Flow) { s.step = Step::Project; s.error = Some(Failure { field: Some("folder".into()), reason: "overlap".into() }); }
fn needs_reentry(s: &mut Flow) {
    *s = Flow::new(&json!({"state":"rerun","step":"engine"}), &json!({
        "engine":{"model":"legacy/model","base_url":null,"base_url_status":"needs_reentry",
            "key":{"path":"/state/model.key","set":true,"usable":false}},
        "image":{}
    }), true).expect("fixture");
}
fn limits_empty(s: &mut Flow) {
    s.engine.context_window = rune::TextEdit::default();
    s.engine.max_output_tokens = rune::TextEdit::default();
}
fn limits_set(_: &mut Flow) {}
fn limit_required(s: &mut Flow) {
    limits_empty(s);
    s.error = Some(Failure { field: Some("context_window".into()), reason: "required".into() });
}
fn limit_exceeds(s: &mut Flow) {
    s.engine.context_window = rune::TextEdit::new("4096");
    s.engine.max_output_tokens = rune::TextEdit::new("8192");
    s.error = Some(Failure { field: Some("max_output_tokens".into()), reason: "exceeds_context_window".into() });
}
fn omp(s: &mut Flow, status: &str) {
    *s = Flow::new(&json!({"state":"unconfigured","step":"engine"}), &json!({
        "engine":{"base_url":"http://127.0.0.1:8080/v1","model":"monkey/local-model",
            "limits_status":"set","context_window":32768,"max_output_tokens":4096,
            "key":{"path":"/state/model.key","set":true,"usable":true},
            "omp":{"status":status,"bin":"/home/person/.bun/bin/omp","expected_version":"19.6.1"}},
        "image":{}
    }), false).expect("fixture");
}
fn omp_missing(s: &mut Flow) { omp(s, "missing"); }
fn omp_incompatible(s: &mut Flow) { omp(s, "incompatible"); }
fn omp_timeout(s: &mut Flow) { omp(s, "timeout"); }
fn omp_error(s: &mut Flow) { omp(s, "error"); }

fn main() {
    rune::run(AppSpec {
        scenes: &[
            ("engine", engine), ("image", image), ("project", project),
            ("configured", configured), ("probe-ok", probe_ok),
            ("probe-unreachable", probe_unreachable), ("probe-refused", probe_refused),
            ("probe-tls", probe_tls),
            ("probe-model", probe_model), ("probe-rate", probe_rate),
            ("probe-failed", probe_failed), ("field-error", field_error),
            ("active-turn", active_turn), ("overlap", overlap),
            ("needs-reentry", needs_reentry),
            ("limits-empty", limits_empty), ("limits-set", limits_set),
            ("limit-required", limit_required), ("limit-exceeds", limit_exceeds),
            ("omp-missing", omp_missing), ("omp-incompatible", omp_incompatible),
            ("omp-timeout", omp_timeout), ("omp-error", omp_error),
        ],
        families: ("Noto Sans", "Adwaita Mono"),
        ..AppSpec::new("Monkey setup fixtures", (1080.0, 720.0), init, monkey::onboarding::view)
    });
}
