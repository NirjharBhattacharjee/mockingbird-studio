//! From outside the crate, the only way to the shots is a mix passed by its
//! measured sound checks: the log can't be written to directly.

use std::fs;

use studio_harness::checks::{Outcome, SOUND_CHECKS};
use studio_harness::video::{MIX, SOUND, STORY, State, Video};

#[test]
fn the_public_api_cant_reach_the_shots_without_a_passed_mix() {
    let dir = std::env::temp_dir().join(format!("studio-harness-gate-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let mut v = Video::create(&dir, b"{}").unwrap();
    v.go(State::Story).unwrap();
    v.write(STORY, b"{}").unwrap();
    v.go(State::Sound).unwrap();
    v.write(SOUND, b"{}").unwrap();
    v.write(MIX, b"RIFF").unwrap();
    v.decision("skip the checks", "in a hurry").unwrap();
    v.usage(State::Sound, 1.0, 1, 1).unwrap();
    v.check(STORY, true).unwrap();
    v.check(MIX, false).unwrap();
    for to in [State::Shots, State::Making, State::Checking, State::Ready] {
        assert!(v.go(to).is_err(), "reached {to}");
    }
    assert!(v.new_try().is_ok(), "a try alone opens no door");
    assert!(v.go(State::Shots).is_err());
    // Passed by hand is refused; only measured sound checks pass it.
    assert!(v.check(MIX, true).is_err());
    let passed: Vec<Outcome> = SOUND_CHECKS
        .iter()
        .map(|n| Outcome {
            name: n.to_string(),
            passed: true,
            measured: Some(0.0),
            limit: Some(0.0),
            detail: String::new(),
        })
        .collect();
    assert!(v.check_measured(MIX, &passed).unwrap());
    v.go(State::Shots).unwrap();
    fs::remove_dir_all(&dir).unwrap();
}
