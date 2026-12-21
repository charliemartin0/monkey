//! monkey: the Rune window. It lists the project, shows the captain's
//! transcript, renders the stored plan, and sends what the person types.
//!
//! It stores nothing. Everything it shows comes from a local `monkeyd` over
//! `<state>/monkey.sock`; when that daemon is not there, it says so.

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use rune::{AppSpec, Tx, Waker};

use monkey::client::UnixBackend;
use monkey::state::{Link, State};

struct Launch {
    state_root: PathBuf,
    project: Option<String>,
    scene: Option<String>,
    /// Whether rune's headless driver was given a `--script` too: a scene run with a script
    /// drives its cues on the clock, and a plain render holds the scene's still frame.
    script: bool,
}

static LAUNCH: OnceLock<Launch> = OnceLock::new();

const USAGE: &str = "\
monkey - the Monkey window

Usage:
  monkey [--state DIR] [--project ID]
  monkey --scene NAME --snap OUT.png
  monkey --scene NAME --script CASE.json --at 3.5 --snap OUT.png

Scenes: captains, captains-open, thread, home, issue, palette — the keyboard
selection scenes: palette-keyboard, palette-scroll-fixture,
slash-suggestions-keyboard, mention-suggestions-keyboard,
mention-suggestions-scroll-fixture — the live
ones: live, live-out, settled, ask, answered — the proposal ones: proposal,
proposal-more, proposal-more-open, proposal-accepted, proposal-declined,
proposal-failed — the diff fixture scenes: diff-unified-fixture,
diff-side-by-side-fixture, diff-context-expanded-fixture,
diff-whitespace-fixture, diff-empty-fixture, diff-states-fixture — the
dispatch diff fixtures: dispatch-changes-fixture, dispatch-diff-unified-fixture,
dispatch-diff-side-by-side-fixture, dispatch-diff-truncated-fixture,
dispatch-diff-empty-fixture, dispatch-diff-error-fixture, dispatch-evidence-fixture,
dispatch-evidence-group-fixture — and the
pull request scenes: pr-detail-fixture, pr-reply-fixture,
pr-reply-refused-fixture, pr-edit-fixture, pr-not-connected-fixture,
pr-issue-link-fixture, pr-checks-collapsed-fixture — the global pulls
scenes: pulls-list-fixture, pulls-scoped-fixture, pulls-closed-fixture,
pulls-unreadable-fixture, pulls-all-unreadable-fixture, pulls-empty-fixture,
pulls-no-repos-fixture, pulls-loading-fixture, pulls-scope-menu-fixture — and
the engineer settings scenes:
settings-engine-omp, settings-engine-omp-key-mode, settings-engine-cli,
settings-engine-overlay-error, settings-engine-agent-dir-error — the daemon
resilience scenes: daemon-disconnected-home, daemon-disconnected-worker,
daemon-reconnected — and the health surface scenes: doctor-healthy-fixture,
doctor-failed-fixture, doctor-socket-down-fixture — and the route scenes:
route-dispatch-fixture, route-degraded-fixture, settings-route-fixture — and the
attention scenes: attention-rail-fixture, attention-threads-fixture,
attention-ask-fixture, attention-proposal-fixture — and the issues scenes:
issue-compose-enriched-fixture, issue-detail-chips-fixture, pr-issues-fixture,
issues-cross-project-fixture, issue-cross-project-detail-fixture, issues-rows-fixture,
issues-filtered-fixture, issues-bot-menu-fixture, issues-no-match-fixture,
issues-empty-fixture — and the
composer scenes: composer-attachments-fixture, composer-attach-field-fixture,
composer-reply-fixture, composer-sent-fixture, composer-refusal-fixture — and the
feedback fixtures: toast-home-fixture, toast-thread-fixture, live-chip-idle-fixture,
live-chip-working-fixture, live-chip-running-fixture, live-chip-expanded-fixture.

The state root defaults to $MONKEY_STATE, else $XDG_DATA_HOME/monkey, else
~/.local/share/monkey. The window reads <state>/monkey.sock, so start monkeyd
first. Without --project it shows the only project there is. --scene renders a
named state of the window itself (no daemon, no model); a scene driven with a
--script runs its own hand-built engine on the clock, and every other flag
belongs to Rune: --snap writes a PNG, --size sets the window, --tree writes the
element tree.
";

fn main() {
    monkey::perf::init();
    let launch = match launch() {
        Ok(Some(launch)) => launch,
        Ok(None) => return,
        Err(message) => {
            eprintln!("monkey: {message}");
            std::process::exit(2);
        }
    };
    let _ = LAUNCH.set(launch);

    let app = rune::App::new(AppSpec {
        setup: Some(setup),
        poll: Some(poll),
        scenes: SCENES,
        on_key: Some(on_key),
        // Inter is bundled with Rune; code keeps the window's mono slot.
        families: ("Inter", "Adwaita Mono"),
        ..AppSpec::new("Monkey", (1080.0, 720.0), init, monkey::view::view)
    });
    monkey::perf::attach(app).run();
}

/// One named state of the window.
type Scene = (&'static str, fn(&mut State));

/// The states `--scene` can name: the window with data, no daemon behind it.
const SCENES: &[Scene] = &[
    ("thread", monkey::demo::thread_scene),
    ("home", monkey::demo::home_scene),
    ("home-add-project", monkey::demo::home_add_project_scene),
    ("home-work-fixture", monkey::demo::home_work_fixture_scene),
    ("home-dashboard-fixture", monkey::demo::home_dashboard_fixture_scene),
    ("home-mission-fixture", monkey::demo::home_mission_fixture_scene),
    ("bot-inbox-fixture", monkey::demo::bot_inbox_fixture_scene),
    ("home-briefing-fixture", monkey::demo::home_briefing_fixture_scene),
    ("home-digest-fixture", monkey::demo::home_digest_fixture_scene),
    ("root-answer-fixture", monkey::demo::root_answer_fixture),
    ("root-answer-fallback-fixture", monkey::demo::root_answer_fallback_fixture),
    ("home-digest-stale-fixture", monkey::demo::home_digest_stale_fixture_scene),
    ("home-digest-unavailable-fixture", monkey::demo::home_digest_unavailable_fixture_scene),
    ("bot-inbox-digest-fixture", monkey::demo::bot_inbox_digest_fixture_scene),
    ("home-inbox-cards-fixture", monkey::demo::home_inbox_cards_fixture),
    ("home-mission-open-fixture", monkey::demo::home_mission_open_scene),
    ("attention-rail-fixture", monkey::demo::attention_rail_fixture_scene),
    ("attention-threads-fixture", monkey::demo::attention_threads_fixture_scene),
    ("attention-ask-fixture", monkey::demo::attention_ask_fixture_scene),
    ("attention-proposal-fixture", monkey::demo::attention_proposal_fixture_scene),
    ("daemon-disconnected-home", monkey::demo::daemon_disconnected_home_scene),
    ("daemon-disconnected-worker", monkey::demo::daemon_disconnected_worker_scene),
    ("daemon-reconnected", monkey::demo::daemon_reconnected_scene),
    ("home-mission-empty-fixture", monkey::demo::home_mission_empty_fixture_scene),
    ("home-mission-empty-open-fixture", monkey::demo::home_mission_empty_open_scene),
    ("issue", monkey::demo::issue_scene),
    ("captains", monkey::demo::captains_closed_scene),
    ("captains-open", monkey::demo::captains_open_scene),
    ("palette", monkey::demo::palette_scene),
    ("palette-keyboard", monkey::demo::palette_keyboard_scene),
    ("palette-search-fixture", monkey::demo::palette_search_fixture_scene),
    ("palette-scroll-fixture", monkey::demo::palette_scroll_fixture_scene),
    ("composer-attachments-fixture", monkey::demo::composer_attachments_fixture),
    ("composer-empty-fixture", monkey::demo::composer_empty_fixture),
    ("composer-draft-fixture", monkey::demo::composer_draft_fixture),
    ("composer-metadata-fixture", monkey::demo::composer_metadata_fixture),
    ("composer-pending-fixture", monkey::demo::composer_pending_fixture),
    ("composer-running-fixture", monkey::demo::composer_running_fixture),
    ("composer-attach-field-fixture", monkey::demo::composer_attach_field_fixture),
    ("composer-reply-fixture", monkey::demo::composer_reply_fixture),
    ("composer-sent-fixture", monkey::demo::composer_sent_fixture),
    ("composer-refusal-fixture", monkey::demo::composer_refusal_fixture),
    ("toast-home-fixture", monkey::demo::toast_home_fixture),
    ("toast-thread-fixture", monkey::demo::toast_thread_fixture),
    ("live-chip-idle-fixture", monkey::demo::live_chip_idle_fixture),
    ("live-chip-working-fixture", monkey::demo::live_chip_working_fixture),
    ("live-chip-running-fixture", monkey::demo::live_chip_running_fixture),
    ("live-chip-expanded-fixture", monkey::demo::live_chip_expanded_fixture),
    ("slash-suggestions", monkey::demo::slash_suggestions_scene),
    ("slash-suggestions-keyboard", monkey::demo::slash_suggestions_keyboard_scene),
    ("mention-suggestions", monkey::demo::mention_suggestions_scene),
    ("mention-suggestions-keyboard", monkey::demo::mention_suggestions_keyboard_scene),
    ("mention-suggestions-scroll-fixture", monkey::demo::mention_suggestions_scroll_fixture_scene),
    ("dispatch-refusal", monkey::demo::dispatch_refusal_scene),
    ("mark", monkey::demo::mark_scene),
    ("live", monkey::demo::live_scene),
    ("live-out", monkey::demo::live_out_scene),
    ("settled", monkey::demo::settled_scene),
    ("ask", monkey::demo::ask_scene),
    ("answered", monkey::demo::answered_scene),
    ("bots", monkey::demo::bots_scene),
    ("charter", monkey::demo::charter_scene),
    ("charter-long", monkey::demo::charter_long_scene),
    ("turns", monkey::demo::turns_scene),
    ("groups", monkey::demo::groups_scene),
    ("proposal", monkey::demo::proposal_scene),
    ("proposal-more", monkey::demo::proposal_more_scene),
    ("proposal-more-open", monkey::demo::proposal_more_open_scene),
    ("proposal-accepted", monkey::demo::proposal_accepted_scene),
    ("proposal-declined", monkey::demo::proposal_declined_scene),
    ("proposal-failed", monkey::demo::proposal_failed_scene),
    ("setup-first-boot", monkey::demo::setup_first_boot_scene),
    ("setup-configured-boot", monkey::demo::setup_configured_boot_scene),
    ("setup-settings-rerun", monkey::demo::setup_settings_rerun_scene),
    ("settings-engine-omp", monkey::demo::settings_engine_omp_scene),
    ("settings-engine-omp-key-mode", monkey::demo::settings_engine_omp_key_mode_scene),
    ("settings-engine-cli", monkey::demo::settings_engine_cli_scene),
    ("settings-engine-overlay-error", monkey::demo::settings_engine_overlay_error_scene),
    ("settings-engine-agent-dir-error", monkey::demo::settings_engine_agent_dir_error_scene),
    ("doctor-healthy-fixture", monkey::demo::doctor_healthy_fixture_scene),
    ("doctor-failed-fixture", monkey::demo::doctor_failed_fixture_scene),
    ("doctor-socket-down-fixture", monkey::demo::doctor_socket_down_fixture_scene),
    ("trace-worked-fixture", monkey::demo::trace_worked_fixture_scene),
    ("trace-tool-footer-fixture", monkey::demo::trace_tool_footer_fixture_scene),
    ("trace-thought-fixture", monkey::demo::trace_thought_fixture_scene),
    ("trace-live-tool-fixture", monkey::demo::trace_live_tool_fixture_scene),
    ("trace-null-engine-fixture", monkey::demo::trace_null_engine_fixture_scene),
    ("trace-dispatch-fixture", monkey::demo::trace_dispatch_fixture_scene),
    ("route-dispatch-fixture", monkey::demo::route_dispatch_fixture_scene),
    ("route-degraded-fixture", monkey::demo::route_degraded_fixture_scene),
    ("settings-route-fixture", monkey::demo::settings_route_fixture_scene),
    ("settings-shortcuts-fixture", monkey::demo::settings_shortcuts_fixture_scene),
    ("streaming-keeps-message", monkey::demo::streaming_keeps_message_scene),
    ("streaming-settled-message", monkey::demo::streaming_settled_message_scene),
    ("bot-conversation-closed", monkey::demo::bot_conversation_closed_scene),
    ("thinking-fixture", monkey::demo::thinking_fixture_scene),
    ("busy-tools-fixture", monkey::demo::busy_tools_fixture_scene),
    ("busy-tools-open-fixture", monkey::demo::busy_tools_open_fixture_scene),
    ("tool-counting-fixture", monkey::demo::tool_counting_fixture_scene),
    ("thinking-stream-fixture", monkey::demo::thinking_stream_fixture_scene),
    ("dispatch-progress-fixture", monkey::demo::dispatch_progress_fixture_scene),
    ("dispatch-journal-fixture", monkey::demo::dispatch_journal_fixture_scene),
    ("dispatch-running", monkey::demo::dispatch_running_scene),
    ("dispatch-settled", monkey::demo::dispatch_settled_scene),
    ("dispatch-long", monkey::demo::dispatch_long_scene),
    ("dispatch-long-open", monkey::demo::dispatch_long_open_scene),
    ("dispatch-failed", monkey::demo::dispatch_failed_scene),
    ("dispatch-cancelled", monkey::demo::dispatch_cancelled_scene),
    ("dispatch-cli-running", monkey::demo::dispatch_cli_running_scene),
    ("dispatch-cli-failed", monkey::demo::dispatch_cli_failed_scene),
    ("dispatch-actions", monkey::demo::dispatch_actions_scene),
    ("dispatch-applied", monkey::demo::dispatch_applied_scene),
    ("dispatch-draft", monkey::demo::dispatch_draft_scene),
    ("dispatch-landed", monkey::demo::dispatch_landed_scene),
    ("dispatch-apply-refused", monkey::demo::dispatch_apply_refused_scene),
    ("dispatch-pull-refused", monkey::demo::dispatch_pull_refused_scene),
    ("timeline-long-top", monkey::demo::timeline_long_top_scene),
    ("timeline-long-bottom", monkey::demo::timeline_long_bottom_scene),
    ("reply-mid-stream", monkey::demo::reply_mid_stream_scene),
    ("reply-settled", monkey::demo::reply_settled_scene),
    ("diff-unified-fixture", monkey::demo::diff_unified_fixture_scene),
    ("diff-side-by-side-fixture", monkey::demo::diff_side_by_side_fixture_scene),
    ("diff-context-expanded-fixture", monkey::demo::diff_context_expanded_fixture_scene),
    ("diff-whitespace-fixture", monkey::demo::diff_whitespace_fixture_scene),
    ("diff-empty-fixture", monkey::demo::diff_empty_fixture_scene),
    ("diff-states-fixture", monkey::demo::diff_states_fixture_scene),
    ("dispatch-changes-fixture", monkey::demo::dispatch_changes_fixture_scene),
    ("dispatch-diff-unified-fixture", monkey::demo::dispatch_diff_unified_fixture_scene),
    ("dispatch-diff-side-by-side-fixture", monkey::demo::dispatch_diff_side_by_side_fixture_scene),
    ("dispatch-diff-truncated-fixture", monkey::demo::dispatch_diff_truncated_fixture_scene),
    ("dispatch-diff-empty-fixture", monkey::demo::dispatch_diff_empty_fixture_scene),
    ("dispatch-diff-error-fixture", monkey::demo::dispatch_diff_error_fixture_scene),
    ("dispatch-evidence-fixture", monkey::demo::dispatch_evidence_fixture_scene),
    ("dispatch-evidence-group-fixture", monkey::demo::dispatch_evidence_group_fixture_scene),
    ("pr-detail-fixture", monkey::demo::pr_detail_fixture_scene),
    ("pr-reply-fixture", monkey::demo::pr_reply_fixture_scene),
    ("pr-reply-refused-fixture", monkey::demo::pr_reply_refused_fixture_scene),
    ("pr-edit-fixture", monkey::demo::pr_edit_fixture_scene),
    ("pr-not-connected-fixture", monkey::demo::pr_not_connected_fixture_scene),
    ("pr-issue-link-fixture", monkey::demo::pr_issue_link_fixture_scene),
    ("pr-checks-collapsed-fixture", monkey::demo::pr_checks_collapsed_fixture_scene),
    ("pulls-list-fixture", monkey::demo::pulls_list_fixture_scene),
    ("pulls-scoped-fixture", monkey::demo::pulls_scoped_fixture_scene),
    ("pulls-closed-fixture", monkey::demo::pulls_closed_fixture_scene),
    ("pulls-unreadable-fixture", monkey::demo::pulls_unreadable_fixture_scene),
    ("pulls-all-unreadable-fixture", monkey::demo::pulls_all_unreadable_fixture_scene),
    ("pulls-empty-fixture", monkey::demo::pulls_empty_fixture_scene),
    ("pulls-no-repos-fixture", monkey::demo::pulls_no_repos_fixture_scene),
    ("pulls-loading-fixture", monkey::demo::pulls_loading_fixture_scene),
    ("pulls-scope-menu-fixture", monkey::demo::pulls_scope_menu_fixture_scene),
    ("issue-compose-enriched-fixture", monkey::demo::issue_compose_enriched_fixture_scene),
    ("issue-detail-chips-fixture", monkey::demo::issue_detail_chips_fixture_scene),
    ("issue-detail-status-fixture", monkey::demo::issue_detail_status_fixture_scene),
    ("issue-detail-priority-fixture", monkey::demo::issue_detail_priority_fixture_scene),
    ("issue-detail-assignee-fixture", monkey::demo::issue_detail_assignee_fixture_scene),
    ("issue-detail-labels-fixture", monkey::demo::issue_detail_labels_fixture_scene),
    ("issue-detail-comments-fixture", monkey::demo::issue_detail_comments_fixture_scene),
    ("issues-full-fixture", monkey::demo::issues_full_fixture_scene),
    ("pr-issues-fixture", monkey::demo::pr_issues_fixture_scene),
    ("issues-cross-project-fixture", monkey::demo::issues_cross_project_fixture_scene),
    ("issue-cross-project-detail-fixture", monkey::demo::issue_cross_project_detail_fixture_scene),
    ("issues-rows-fixture", monkey::demo::issues_rows_fixture_scene),
    ("issues-filtered-fixture", monkey::demo::issues_filtered_fixture_scene),
    ("issues-bot-menu-fixture", monkey::demo::issues_bot_menu_fixture_scene),
    ("issues-no-match-fixture", monkey::demo::issues_no_match_fixture_scene),
    ("issues-empty-fixture", monkey::demo::issues_empty_fixture_scene),
];

fn launch() -> Result<Option<Launch>, String> {
    let mut state_root = None;
    let mut project = None;
    let mut scene = None;
    let mut script = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--state" => state_root = Some(PathBuf::from(args.next().ok_or("--state needs a folder")?)),
            "--project" => project = Some(args.next().ok_or("--project needs an id")?),
            "--scene" => scene = Some(args.next().ok_or("--scene needs a name")?),
            "--script" => script = true,
            "-h" | "--help" => {
                print!("{USAGE}");
                return Ok(None);
            }
            "-V" | "--version" => {
                println!("monkey {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            other => {
                if let Some(dir) = other.strip_prefix("--state=") {
                    state_root = Some(PathBuf::from(dir));
                }
                if let Some(name) = other.strip_prefix("--scene=") {
                    scene = Some(name.to_string());
                }
                // Everything else belongs to Rune's own headless flags
                // (`--snap`, `--tree`, `--script`, `--at`, ...), which it reads itself.
            }
        }
    }
    Ok(Some(Launch {
        state_root: state_root.unwrap_or_else(default_state_root),
        project,
        scene,
        script,
    }))
}

fn default_state_root() -> PathBuf {
    if let Some(dir) = std::env::var_os("MONKEY_STATE") {
        return PathBuf::from(dir);
    }
    if let Some(dir) = std::env::var_os("XDG_DATA_HOME") {
        return PathBuf::from(dir).join("monkey");
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home).join(".local/share/monkey");
    }
    PathBuf::from("monkey-state")
}

fn init() -> State {
    let launch = LAUNCH.get().expect("launch arguments");
    if launch.scene.is_some() {
        let mut state = State::new(Link::new(Arc::new(monkey::demo::DemoBackend::new())));
        state.snapshot = monkey::demo::snapshot();
        state.scripted = launch.script;
        state.fixture = true;
        return state;
    }
    let backend = Arc::new(UnixBackend::new(
        launch.state_root.join("monkey.sock"),
        launch.project.clone(),
    ));
    State::new(Link::new(backend))
}

fn setup(state: &mut State, waker: Waker) {
    state.link.set_waker(waker);
    if !state.fixture {
        state.start_bootstrap();
        state.start_update_check();
    }
    state.link.refresh();
    state.apply();
}

/// Keys that reach the window when no control has focus: Ctrl+K opens the palette anywhere.
fn on_key(state: &mut State, event: &rune::KeyEvent, tx: &mut Tx) -> bool {
    let toast_before = state.toast_id();
    let consumed = monkey::shortcuts::handle(state, event);
    if consumed {
        if state.toast_id() != toast_before {
            tx.animated();
        } else {
            tx.instant();
        }
    }
    consumed
}

fn poll(state: &mut State, t: f64, tx: &mut Tx) -> bool {
    monkey::perf::observe(state);
    let toast_before = state.toast_id();
    let arrived = state.advance(t);
    let mut changed = arrived || state.apply();
    // The working header's second ticks from the wire's real start while a turn runs; the
    // poll commits only when the displayed second changes, never on every frame.
    if state.tick_working_duration() {
        changed = true;
    }
    // A step that just opened puts the keyboard in its first empty field, so the focus mark
    // says where typing goes; the request waits for the field to be drawn.
    if let Some(key) = state.take_setup_focus() {
        tx.focus_when_shown(key, true);
        changed = true;
    }
    if state.stream_pacing() {
        // Paced reply text advances a character at a time on the frame clock; keep frames
        // coming while there are characters left to reveal.
        tx.wake_after(std::time::Duration::from_millis(16));
    }
    if state.has_running_work() {
        // Keep a quiet wake armed so the duration ticks even when no wire frame arrives.
        tx.wake_after(std::time::Duration::from_millis(200));
    }
    if let Some(remaining) = state.toast_remaining() {
        // The toast auto-dismisses on the frame clock; arm the wake that brings the poll back
        // when its time is up. Paused toasts carry no deadline.
        tx.wake_after(remaining);
    }
    if changed {
        // A streaming change keeps motion: appended thoughts and growing rows ease in
        // instead of landing whole on every poll. A toast entering or leaving keeps its
        // fade and slide too. Everything else stays immediate.
        if state.streaming() || state.toast_id() != toast_before {
            tx.animated();
        } else {
            tx.instant();
        }
    }
    changed
}
