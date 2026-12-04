//! From outside the crate, the only way to the shots is a mix the crate
//! measured and passed: the log can't be written to directly, and a check's
//! result can't be made up.

use std::fs;
use std::path::Path;

use studio_harness::checks::{Blank, LIMITS, Meter, Picture, Planned, Sound, Word};
use studio_harness::video::{MIX, SOUND, STORY, Spent, State, Video};

/// Answers one measurement of the whole mix.
struct Fake(f64);

impl Meter for Fake {
    fn sound(&mut self, _: &Path, _: Option<(f64, f64)>) -> Result<Sound, String> {
        Ok(Sound {
            lufs: Some(self.0),
            true_peak: -2.0,
            sample_peak: -2.0,
            under_voice: Some(20.0),
        })
    }
    fn picture(&mut self, _: &Path) -> Result<Picture, String> {
        Err("not asked".into())
    }
    fn cuts(&mut self, _: &Path) -> Result<Vec<f64>, String> {
        Err("not asked".into())
    }
    fn words(&mut self, _: &Path, _: f64, _: f64) -> Result<Vec<Word>, String> {
        Err("not asked".into())
    }
    fn blanks(&mut self, _: &Path) -> Result<Vec<Blank>, String> {
        Err("not asked".into())
    }
}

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
    v.usage(State::Sound, None, 1.0, Spent::default()).unwrap();
    v.check(STORY, true).unwrap();
    v.check(MIX, false).unwrap();
    for to in [State::Shots, State::Making, State::Checking, State::Ready] {
        assert!(v.go(to).is_err(), "reached {to}");
    }
    assert!(v.new_try().is_ok(), "a try alone opens no door");
    assert!(v.go(State::Shots).is_err());
    // Passed by hand is refused; a measured fail doesn't open it.
    assert!(v.check(MIX, true).is_err());
    let plan = Planned::default();
    let loud = v.check_mix(&mut Fake(-8.0), &plan, &LIMITS).unwrap();
    assert!(!loud[0].passed() && loud[0].measured() == Some(-8.0));
    assert!(v.go(State::Shots).is_err());
    let good = v.check_mix(&mut Fake(-14.0), &plan, &LIMITS).unwrap();
    assert!(good.iter().all(|o| o.passed()), "{good:?}");
    v.go(State::Shots).unwrap();
    fs::remove_dir_all(&dir).unwrap();
}
