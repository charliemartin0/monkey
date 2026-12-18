use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use monkey::onboarding::{Action, Failure, Section, Step};
use monkey::state::{Backend, Link, LiveReply, Page, Snapshot, State, ToolOutput};
use rune::{Env, Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};

struct Fake {
    bootstrap: Value,
    calls: Mutex<Vec<Action>>,
    restarts: Mutex<usize>,
}

fn config(step: &str) -> Value {
    json!({
        "bootstrap":{"state":"unconfigured","step":step},
        "engine":{"base_url":"http://localhost/v1","model":"monkey/model",
            "limits_status":"set","context_window":32768,"max_output_tokens":4096,
            "key":{"path":"/state/model.key","set":true,"usable":true},
            "omp":{"status":"ok"}},
        "image":{"base_url":"http://localhost/image","model":"image",
            "key":{"path":"/state/image.key","set":true,"usable":true}}
    })
}

impl Backend for Fake {
    fn setup_bootstrap(&self) -> Result<(Value, Value), Failure> {
        Ok((self.bootstrap.clone(), config("engine")))
    }
    fn setup_restart(&self) -> Result<Value, Failure> {
        *self.restarts.lock().unwrap() += 1;
        Ok(json!({"state":"rerun","step":"engine","config":config("engine")}))
    }
    fn setup_action(&self, action: &Action) -> Result<Value, Failure> {
        self.calls.lock().unwrap().push(action.clone());
        Ok(match action {
            Action::Save(Section::Engine, _) => config("image"),
            Action::SkipImage => config("project"),
            Action::Project(_) => json!({"project":"p","default_bot":"b"}),
            Action::Probe(..) => json!({"state":"ok"}),
            _ => config("project"),
        })
    }
    fn snapshot(&self) -> Result<Snapshot, String> { Ok(monkey::demo::snapshot()) }
    fn poll_live(&self, _: bool) -> Result<LiveReply, String> { Ok(LiveReply::default()) }
    fn send(&self, _: &str) -> Result<(), String> { Ok(()) }
    fn set_issue_status(&self, _project: &str, _: &str, _: &str) -> Result<(), String> { Ok(()) }
    fn answer_ask(&self, _: &str, _: Option<&str>, _: bool) -> Result<(), String> { Ok(()) }
    fn tool_output(&self, _: &str) -> Result<ToolOutput, String> { Ok(ToolOutput::Settled) }
}

fn wait(state: &mut State, ready: impl Fn(&State) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        state.apply();
        if ready(state) { return; }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("setup result did not arrive");
}

fn runtime(fake: Arc<Fake>) -> Runtime<State> {
    let mut state = State::new(Link::new(fake));
    state.start_bootstrap();
    wait(&mut state, |s| !s.setup_loading);
    let mut runtime = Runtime::new(state, monkey::view::view, (1080.0, 720.0), Env::new(true, 1.0));
    // The window's own keys, wired the way the app wires them: a key no control claims falls
    // through to the window, so setup is reachable with Escape as it is on a real launch.
    runtime.on_key = Some(|state: &mut State, event: &rune::KeyEvent, _: &mut rune::Tx| {
        monkey::shortcuts::handle(state, event)
    });
    runtime.frame(0.0);
    runtime
}

#[test]
fn fresh_launch_saves_explicit_steps_and_completes_home() {
    let fake = Arc::new(Fake { bootstrap: json!({"state":"unconfigured","step":"engine"}), calls: Mutex::new(vec![]), restarts: Mutex::new(0) });
    let mut rt = runtime(fake.clone());
    assert_eq!(rt.state.setup.as_ref().unwrap().step, Step::Engine);
    assert!(fake.calls.lock().unwrap().is_empty());
    rt.click("setup-save");
    wait(&mut rt.state, |s| s.setup.as_ref().is_some_and(|f| f.step == Step::Image));
    rt.frame(0.0);
    rt.click("setup-skip");
    wait(&mut rt.state, |s| s.setup.as_ref().is_some_and(|f| f.step == Step::Project));
    rt.state.setup.as_mut().unwrap().folder = rune::TextEdit::new("/home/person/project");
    rt.frame(0.0);
    rt.click("setup-save");
    wait(&mut rt.state, |s| s.setup.is_none());
    assert_eq!(rt.state.page, Page::Home);
    let calls = fake.calls.lock().unwrap();
    assert!(matches!(calls.as_slice(), [Action::Save(Section::Engine, _), Action::SkipImage, Action::Project(_)]));
}

#[test]
fn configured_launch_and_cancelled_settings_rerun_do_not_write() {
    let fake = Arc::new(Fake { bootstrap: json!({"state":"configured","step":null}), calls: Mutex::new(vec![]), restarts: Mutex::new(0) });
    let mut rt = runtime(fake.clone());
    assert!(rt.state.setup.is_none());
    assert_eq!(rt.state.page, Page::Home);
    rt.state.open_settings();
    rt.frame(0.0);
    rt.frame(0.0);
    rt.click("settings-setup");
    wait(&mut rt.state, |s| s.setup.is_some());
    assert_eq!(rt.state.setup.as_ref().unwrap().engine.model.text, "model");
    rt.frame(0.0);
    rt.click("setup-cancel");
    assert!(rt.state.setup.is_none());
    assert_eq!(rt.state.page, Page::Home);
    assert_eq!(*fake.restarts.lock().unwrap(), 1);
    assert!(fake.calls.lock().unwrap().is_empty());
}

/// A rerun was entered to change a binding, not to be moved. Leaving it — by Escape or by
/// the Cancel control — puts the person back in the conversation they were reading, not in
/// whichever conversation the window would otherwise default to.
#[test]
fn a_rerun_leaves_back_to_the_conversation_it_was_opened_from() {
    let fake = Arc::new(Fake {
        bootstrap: json!({"state":"configured","step":null}),
        calls: Mutex::new(vec![]),
        restarts: Mutex::new(0),
    });
    let mut rt = runtime(fake.clone());
    rt.state.thread = "worst-thread".to_string();
    rt.state.page = Page::Thread;
    rt.frame(0.0);

    rt.state.open_settings();
    rt.frame(0.0);
    rt.frame(0.0);
    assert_eq!(rt.state.page, Page::Settings);
    rt.click("settings-setup");
    wait(&mut rt.state, |s| s.setup.is_some());
    rt.frame(0.0);

    rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
    rt.frame(0.0);
    assert!(rt.state.setup.is_none(), "Escape leaves the rerun");
    assert_eq!(rt.state.page, Page::Thread, "back in the conversation it was opened from");
    assert_eq!(rt.state.thread, "worst-thread");
    assert!(fake.calls.lock().unwrap().is_empty(), "and nothing is written");
}

#[test]
fn escape_cancels_a_settings_rerun_and_writes_nothing() {
    let fake = Arc::new(Fake {
        bootstrap: json!({"state":"configured","step":null}),
        calls: Mutex::new(vec![]),
        restarts: Mutex::new(0),
    });
    let mut rt = runtime(fake.clone());
    rt.state.open_settings();
    rt.frame(0.0);
    rt.click("settings-setup");
    wait(&mut rt.state, |state| state.setup.is_some());
    rt.frame(0.0);
    assert!(rt.state.setup.as_ref().unwrap().rerun);
    // A field has focus on this screen, which is when Escape used to do nothing.
    rt.click("setup-url");
    rt.frame(0.0);
    rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
    rt.frame(0.0);
    assert!(rt.state.setup.is_none(), "escape leaves the rerun");
    assert_eq!(rt.state.page, Page::Home);
    assert!(fake.calls.lock().unwrap().is_empty(), "cancel writes nothing");
}
