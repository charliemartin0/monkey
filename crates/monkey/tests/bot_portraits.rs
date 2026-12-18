//! Bot portraits: the approved pool assignment, custom-avatar preservation, the reduced-motion
//! still, the bounded animation cache and the Settings credits.

use std::sync::Arc;

use monkey::state::{AvatarView, BotKind, Link, Page, State};
use monkey::{avatars, demo, view::view};
use rune::{Env, Runtime};

fn state() -> State {
    let mut state = State::new(Link::new(Arc::new(demo::DemoBackend::new())));
    state.snapshot = demo::snapshot();
    state.fixture = true;
    state
}

const PNG: &[u8] = &[
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 16, 0, 0, 0, 16, 8, 2,
    0, 0, 0, 144, 145, 104, 54, 0, 0, 0, 9, 112, 72, 89, 115, 0, 0, 0, 1, 0, 0, 0, 1, 0, 79, 37,
    196, 214, 0, 0, 0, 33, 73, 68, 65, 84, 120, 156, 99, 252, 203, 64, 26, 96, 33, 81, 61, 195,
    168, 6, 98, 0, 11, 81, 170, 144, 192, 168, 6, 98, 0, 201, 161, 4, 0, 104, 0, 1, 59, 172, 168,
    65, 130, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];

#[test]
fn bots_get_distinct_pool_portraits_and_custom_avatars_keep_their_own() {
    let mut state = state();
    state.sync_avatars();
    let root = state.snapshot.bots.iter().find(|bot| bot.kind == BotKind::Root)
        .expect("the fixture root bot");
    let ids: Vec<String> = state.snapshot.bots.iter().map(|bot| bot.id.clone()).collect();
    let assigned = avatars::assign_portraits(ids.iter().map(String::as_str));
    let mut distinct = assigned.clone();
    distinct.sort_unstable();
    distinct.dedup();
    assert_eq!(distinct.len(), ids.len(), "fixture bots take distinct pool slots");

    let root_image = state.avatar_image_for(&root.id, false);
    assert_eq!(root_image.wait(), Ok([192, 192]), "the root bot's portrait is a pool GIF");
    assert!(root_image.is_animated(), "the default portrait animates");
    assert!(root_image.frame_count() > 1);

    let custom_id = state.snapshot.bots[1].id.clone();
    state.snapshot.bots[1].avatar = Some(AvatarView {
        at: "v1".into(),
        bytes: Arc::from(PNG),
    });
    state.sync_avatars();
    assert!(state.avatars[&custom_id].1.wait().is_ok());
    let custom = state.avatars[&custom_id].1.id();
    assert_eq!(state.avatar_image(&custom_id).id(), custom);
    assert_eq!(state.avatar_image_for(&custom_id, false).id(), custom);
    assert_eq!(state.avatar_image_for(&custom_id, true).id(), custom);
}

#[test]
fn reduced_motion_selects_a_first_frame_still() {
    let state = state();
    let id = state.snapshot.bots[0].id.clone();
    let animated = state.avatar_image_for(&id, false);
    assert_eq!(animated.wait(), Ok([192, 192]));
    assert!(animated.is_animated());
    assert!(animated.frame_count() > 1);

    let still = state.avatar_image_for(&id, true);
    assert_eq!(still.wait(), Ok([192, 192]));
    assert!(!still.is_animated(), "reduced motion draws a still");
    assert_eq!(still.frame_count(), 1, "the still is the first frame only");
    assert_ne!(still.id(), animated.id(), "the still is its own decode, not the animation");
}

#[test]
fn the_view_passes_the_window_reduced_motion_preference() {
    let state = state();
    let mut runtime = Runtime::new(state, view, (1440.0, 900.0), Env::new(true, 1.0));
    runtime.set_system_reduced_motion(true);
    runtime.frame(0.0);
    assert!(runtime.state.view_reduced_motion(), "the view sees Cx::is_reduced_motion");

    runtime.set_system_reduced_motion(false);
    runtime.frame(0.1);
    assert!(!runtime.state.view_reduced_motion());
}

#[test]
fn the_whole_pool_streams_its_animation_frames() {
    let cache = rune::ImageCache::new(Arc::new(|| {}));
    let limits = rune::ImageLimits::new().with_stream_animations_over(1024 * 1024);
    let mut total = 0usize;
    for (index, bytes) in avatars::PORTRAITS.into_iter().enumerate() {
        let image = cache.load_with_limits(Arc::<[u8]>::from(bytes), limits);
        assert_eq!(image.wait(), Ok([192, 192]));
        assert!(image.is_animated());
        let held = image.decoded_bytes();
        assert!(held < 2 * 1024 * 1024, "portrait {index} retained {held} bytes");
        total += held;
    }
    assert!(total < 20 * 1024 * 1024, "the pool retained {total} bytes");
}

#[test]
fn settings_lists_the_cc_by_credits_in_full() {
    let mut state = state();
    demo::settings_engine_omp_scene(&mut state);
    state.page = Page::Settings;
    let mut runtime = Runtime::new(state, view, (1440.0, 1400.0), Env::new(true, 1.0));
    for _ in 0..10 {
        runtime.frame(0.1);
    }
    let elements = runtime.elements();
    let summary = elements
        .iter()
        .find(|element| element.key.as_deref() == Some("settings-credits-summary"))
        .expect("the credits summary line draws in Settings");
    assert_eq!(
        summary.text.as_deref(),
        Some("Bot portraits: CC-BY assets credited beneath")
    );
    for credit in avatars::CREDITS {
        let key = format!("settings-credits-{}", credit.id);
        let entry = elements
            .iter()
            .find(|element| !element.exiting && element.key.as_deref() == Some(key.as_str()))
            .unwrap_or_else(|| panic!("{key} draws in Settings"));
        assert_eq!(entry.text.as_deref(), Some(credit.line));
        assert!(entry.wrap, "long attribution lines wrap cleanly");
    }
}
