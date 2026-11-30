//! The player against real files made with ffmpeg. AVPlayer only moves while
//! the main thread's run loop turns, and libtest runs tests on other
//! threads, so this binary has its own `main` (`harness = false`). Like an
//! `#[ignore]` test, it runs only with `cargo test -- --ignored`.

use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use mockingbird_studio::media::player::{Player, thumbnail};
use objc2::MainThreadMarker;
use objc2_foundation::{NSDate, NSRunLoop};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if !args
        .iter()
        .any(|a| a == "--ignored" || a == "--include-ignored")
    {
        println!("player: ignored, needs ffmpeg (cargo test --test player -- --ignored)");
        return;
    }
    let mtm = MainThreadMarker::new().expect("main thread");
    plays_seeks_to_two_seconds_and_reads_a_frame(mtm);
    plays_audio_through_the_same_player(mtm);
    reports_a_file_that_is_not_media(mtm);
    println!("player: 3 passed");
}

fn plays_seeks_to_two_seconds_and_reads_a_frame(mtm: MainThreadMarker) {
    let dir = tempfile::tempdir().unwrap();
    // Two seconds of red, then one of blue.
    let clip = dir.path().join("clip.mp4");
    ffmpeg(
        "-f lavfi -i color=red:s=320x240:r=30:d=2 -f lavfi -i color=blue:s=320x240:r=30:d=1 \
         -filter_complex [0][1]concat=n=2 -c:v libx264 -pix_fmt yuv420p",
        &clip,
    );
    let mut player = Player::open(&clip, mtm).unwrap();
    let length = wait_for(|| player.duration());
    assert!((length - 3.0).abs() < 0.05, "length {length}");

    player.play();
    wait_for(|| (player.current_time() > 0.2).then_some(()));
    assert!(player.is_playing());
    player.pause();

    player.seek(2.0);
    let frame = wait_for(|| player.frame());
    assert_eq!(player.current_time(), 2.0);
    assert_eq!(frame.size, [320, 240]);
    let px = frame.pixels[120 * 320 + 160];
    assert!(px.b() > 200 && px.r() < 60, "not blue at 2.0 s: {px:?}");

    let first = thumbnail(&clip, 160.0).unwrap();
    assert_eq!(first.size, [160, 120]);
    let px = first.pixels[60 * 160 + 80];
    assert!(px.r() > 200 && px.b() < 60, "not red: {px:?}");
}

fn plays_audio_through_the_same_player(mtm: MainThreadMarker) {
    let dir = tempfile::tempdir().unwrap();
    let tone = dir.path().join("tone.m4a");
    ffmpeg("-f lavfi -i sine=d=2 -c:a aac", &tone);
    let player = Player::open(&tone, mtm).unwrap();
    let length = wait_for(|| player.duration());
    assert!((length - 2.0).abs() < 0.05, "length {length}");
    player.play();
    wait_for(|| (player.current_time() > 0.2).then_some(()));
    assert!(player.frame().is_none());
    assert!(player.error().is_none());
    assert!(Player::open(Path::new("/nowhere/clip.mp4"), mtm).is_err());
}

fn reports_a_file_that_is_not_media(mtm: MainThreadMarker) {
    let dir = tempfile::tempdir().unwrap();
    let clip = dir.path().join("clip.mp4");
    std::fs::write(&clip, "not a video, just text\n").unwrap();
    let player = Player::open(&clip, mtm).unwrap();
    let error = wait_for(|| player.error());
    assert!(!error.is_empty());
}

fn ffmpeg(args: &str, out: &Path) {
    let status = Command::new("ffmpeg")
        .args(["-v", "error", "-y"])
        .args(args.split_whitespace())
        .arg(out)
        .status()
        .expect("ffmpeg on PATH");
    assert!(status.success());
}

/// Turns the main run loop until `f` gives a value, for up to five seconds.
fn wait_for<T>(mut f: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(start.elapsed() < Duration::from_secs(5), "timed out");
        NSRunLoop::mainRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.01));
    }
}
