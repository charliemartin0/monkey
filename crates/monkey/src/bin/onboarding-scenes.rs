use monkey::onboarding::{Failure, Flow, Step};
use rune::AppSpec;
use serde_json::json;

fn init() -> Flow {
    Flow::new(
        &json!({"state":"unconfigured","step":"engine"}),
        &json!({
            "engine":{"base_url":"http://127.0.0.1:8080/v1","model":"local-model",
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
        ],
        families: ("Noto Sans", "Adwaita Mono"),
        ..AppSpec::new("Monkey setup fixtures", (1080.0, 720.0), init, monkey::onboarding::view)
    });
}
