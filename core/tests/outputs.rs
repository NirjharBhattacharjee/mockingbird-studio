//! Issue #154: the outputs against the test ingest on 127.0.0.1. A stream
//! is fed in real time: a frame every 33 ms, a keyframe every 2 seconds or
//! when an output asks, and a sound packet with each frame.

mod ingest;

use std::fs;
use std::io::Write;
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use ingest::{Rules, ingest, of};
use studio_core::flv::{self, Metadata};
use studio_core::output::{self, Output, Packet, Target};

const A: &str = "key-A-SECRET";
const B: &str = "key-B-SECRET";

fn target(url: &str, platform: &str, key: &str) -> Target {
    Target {
        platform: platform.into(),
        url: url.into(),
        key: key.into(),
        layout: "horizontal".into(),
        chat: false,
        restarted: false,
    }
}

fn head() -> Vec<Packet> {
    let meta = Metadata {
        width: 640,
        height: 360,
        fps: 30.0,
        video_kbps: 1500,
        audio_kbps: 128,
        sample_rate: 48000,
        stereo: true,
    };
    vec![
        Packet::new(flv::SCRIPT, 0, flv::metadata(&meta), false),
        Packet::new(flv::VIDEO, 0, flv::avc_sequence_header(&[1, 0x64]), false),
        Packet::new(
            flv::AUDIO,
            0,
            flv::aac_sequence_header(&[0x11, 0x90]),
            false,
        ),
    ]
}

/// Feeds `outs` the same packets for `secs` seconds, frames of `bytes`.
fn feed(outs: &[&Output], secs: f64, bytes: usize) {
    for o in outs {
        o.set_head(head());
    }
    let start = Instant::now();
    let mut n = 0u32;
    while start.elapsed().as_secs_f64() < secs {
        let asked = outs.iter().fold(false, |any, o| o.wants_key() || any);
        let key = n % 60 == 0 || asked;
        let v = Packet::new(
            flv::VIDEO,
            n * 33,
            flv::avc_frame(key, 0, &vec![n as u8; bytes]),
            key,
        );
        let a = Packet::new(
            flv::AUDIO,
            n * 33 + 1,
            flv::aac_frame(&[n as u8; 300]),
            false,
        );
        for o in outs {
            o.push(v.clone());
            o.push(a.clone());
        }
        n += 1;
        let due = start + Duration::from_millis(33 * n as u64);
        if let Some(wait) = due.checked_duration_since(Instant::now()) {
            thread::sleep(wait);
        }
    }
}

/// The video frames a connection got, as (time, body), without the
/// sequence header.
fn frames(tags: &[(u8, u32, Vec<u8>)]) -> Vec<(u32, Vec<u8>)> {
    tags.iter()
        .filter(|(k, _, b)| *k == flv::VIDEO && b[1] == 1)
        .map(|(_, t, b)| (*t, b.clone()))
        .collect()
}

fn no_gap(frames: &[(u32, Vec<u8>)]) {
    for w in frames.windows(2) {
        assert_eq!(w[1].0 - w[0].0, 33, "a gap after {} ms", w[0].0);
    }
}

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < end, "waited 10 s for {what}");
        thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn two_platforms_share_packets_and_one_reconnects_without_holding_the_other() {
    let (url, conns) = ingest(|key, before| Rules {
        cut_after: (key == A && before == 0).then_some(40),
        ..Rules::default()
    });
    let a = Output::start(target(&url, "youtube", A));
    let b = Output::start(target(&url, "instagram", B));
    feed(&[&a, &b], 5.0, 2000);
    assert_eq!(a.view()["state"], "live", "{}", a.view());
    assert_eq!(a.close()["state"], "stopped");
    b.close();
    wait_for("both to close", || {
        conns.lock().unwrap().iter().all(|g| g.lock().unwrap().done)
    });

    let (ga, gb) = (of(&conns, A), of(&conns, B));
    assert!(ga.len() >= 2, "A connected again");
    assert_eq!(gb.len(), 1, "B never dropped");
    let gb = gb[0].lock().unwrap();
    let fb = frames(&gb.tags);
    assert!(fb.len() > 120, "{} frames", fb.len());
    no_gap(&fb);
    // A's first connection got the very packets B got.
    let first = frames(&ga[0].lock().unwrap().tags);
    assert!(first.len() > 5);
    assert!(first.iter().all(|f| fb.contains(f)), "different packets");
    // The second starts with the metadata, both sequence headers, then a
    // keyframe, and runs without a gap from there.
    let again = ga[1].lock().unwrap();
    let kinds: Vec<(u8, u8)> = again.tags[..4].iter().map(|t| (t.0, t.2[1])).collect();
    assert_eq!(
        kinds,
        [
            (flv::SCRIPT, 0),
            (flv::VIDEO, 0),
            (flv::AUDIO, 0),
            (flv::VIDEO, 1)
        ]
    );
    assert_eq!(again.tags[3].2[0], 0x17, "a keyframe first");
    no_gap(&frames(&again.tags));
    // Closing unpublishes.
    for g in [&gb, &again] {
        let last = g.commands.last().unwrap();
        assert_eq!(last[0].as_str(), Some("deleteStream"));
    }
}

/// A server that still holds the dropped session refuses the key for a
/// while: the output waits and connects again.
#[test]
fn a_refusal_on_a_reconnect_is_tried_again() {
    let (url, conns) = ingest(|_, before| Rules {
        cut_after: (before == 0).then_some(10),
        refuse: before == 1,
        ..Rules::default()
    });
    let a = Output::start(target(&url, "youtube", A));
    feed(&[&a], 6.0, 2000);
    assert_eq!(a.view()["state"], "live", "{}", a.view());
    assert!(of(&conns, A).len() >= 3);
    a.close();
}

/// After an encoder that died, or a try that was given up on, the server
/// may hold a session: a first refusal is then tried again.
#[test]
fn a_first_refusal_after_a_lost_session_is_tried_again() {
    let (url, conns) = ingest(|_, before| Rules {
        refuse: before == 0,
        ..Rules::default()
    });
    let a = Output::start(Target {
        restarted: true,
        ..target(&url, "youtube", A)
    });
    // The second server takes the first try and never answers it.
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let lost = format!("rtmp://127.0.0.1:{}/live", l.local_addr().unwrap().port());
    thread::spawn(move || {
        drop(l.accept().unwrap());
        for refuse in [true, false] {
            let s = l.accept().unwrap().0;
            let rules = Rules {
                refuse,
                ..Rules::default()
            };
            ingest::serve(s, &|_| rules, &Default::default());
        }
    });
    let b = Output::start(target(&lost, "instagram", B));
    wait_for("both to be live", || a.live() && b.live());
    assert_eq!(of(&conns, A).len(), 2);
    a.close();
    b.close();
}

/// A server that accepts and then drops is dialled after 1, 2 and 4
/// seconds, not every second.
#[test]
fn a_server_that_accepts_then_drops_is_backed_off() {
    let (url, conns) = ingest(|_, _| Rules {
        cut_after: Some(10),
        ..Rules::default()
    });
    let a = Output::start(target(&url, "youtube", A));
    feed(&[&a], 6.0, 2000);
    let n = of(&conns, A).len();
    assert!((2..=3).contains(&n), "{n} connections in 6 seconds");
    a.close();
}

/// A server that answers the handshake a byte at a time keeps a connect
/// going: closing gives up on it, and the other output closes as it would.
#[test]
fn closing_isnt_held_up_by_a_connect_that_hangs() {
    let (url, _conns) = ingest(|_, _| Rules::default());
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let slow = format!("rtmp://127.0.0.1:{}/live", l.local_addr().unwrap().port());
    thread::spawn(move || {
        let mut s = l.accept().unwrap().0;
        for _ in 0..8 {
            let _ = s.write_all(&[3]);
            thread::sleep(Duration::from_secs(1));
        }
    });
    let a = Output::start(target(&slow, "youtube", A));
    let b = Output::start(target(&url, "instagram", B));
    feed(&[&a, &b], 1.0, 2000);
    let began = Instant::now();
    let mut ticks = 0;
    let last = output::close_all(vec![a, b], Duration::from_secs(2))(&mut |views| {
        ticks += 1;
        assert_eq!(views[0]["state"], "stopped");
        assert!(views[0]["error"].is_null(), "{}", views[0]);
    });
    assert!(ticks >= 2, "{ticks} reports while it waited");
    assert!(began.elapsed() < Duration::from_secs(4));
    assert_eq!(last[0]["state"], "stopped", "{}", last[0]);
    assert_eq!(last[0]["error"], "didn't close in 2 seconds");
    assert_eq!(last[1]["state"], "stopped", "{}", last[1]);
    assert!(last[1]["error"].is_null(), "{}", last[1]);
}

#[test]
fn an_ingest_that_stops_reading_drops_frames_and_holds_up_nobody() {
    let (url, conns) = ingest(|key, before| Rules {
        stall_after: (key == A && before == 0).then_some(20),
        ..Rules::default()
    });
    let a = Output::start(target(&url, "youtube", A));
    let b = Output::start(target(&url, "instagram", B));
    feed(&[&a, &b], 7.0, 60_000);
    let (va, vb) = (a.view(), b.view());
    assert!(va["dropped_frames"].as_u64().unwrap() > 30, "{va}");
    assert!(va["dropped"].as_f64().unwrap() > 0.1, "{va}");
    assert_eq!(vb["dropped_frames"], 0, "{vb}");
    assert_eq!(vb["state"], "live", "{vb}");
    a.close();
    b.close();
    let gb = of(&conns, B);
    no_gap(&frames(&gb[0].lock().unwrap().tags));
}

#[test]
fn outputs_open_from_config_and_say_why_one_cant() {
    let (url, conns) = ingest(|key, _| Rules {
        refuse: key.contains("refused"),
        ..Rules::default()
    });
    let root = tempfile::tempdir().unwrap();
    let (home, keys) = (root.path().join("home"), root.path().join("keychain"));
    fs::create_dir_all(keys.join("mockingbird-studio-stream-key")).unwrap();
    fs::create_dir_all(&home).unwrap();
    fs::write(
        home.join("config.toml"),
        r#"
[[platform]]
name = "youtube"
url = "rtmps://a.rtmps.youtube.com/live2"

[[platform]]
name = "tiktok"
url = "rtmps://example.com/live"
on = false

[[platform]]
name = "x"
url = "rtmps://example.com/x"

[[platform]]
name = "instagram"
url = "rtmps://example.com/ig"
layout = "vertical"
"#,
    )
    .unwrap();
    for (name, key) in [("youtube", "refused-SECRET"), ("instagram", "ig-SECRET")] {
        fs::write(keys.join("mockingbird-studio-stream-key").join(name), key).unwrap();
    }
    // SAFETY: no other test in this file reads these.
    unsafe {
        std::env::set_var("MOCKINGBIRD_STUDIO_HOME", &home);
        std::env::set_var("MOCKINGBIRD_STUDIO_KEYCHAIN_DIR", &keys);
        std::env::set_var("MOCKINGBIRD_STUDIO_INGEST", &url);
    }
    let names = ["youtube", "tiktok", "x", "instagram", "nope"].map(String::from);
    let outs = output::open(&names, &["horizontal"], false);
    // YouTube's address is the ingest's: the override reached it.
    wait_for("youtube to fail", || outs[0].view()["state"] == "failed");
    let errors: Vec<String> = outs
        .iter()
        .map(|o| {
            let v = o.view();
            assert!(!v.to_string().contains("SECRET"), "{v}");
            assert_eq!(v["state"], "failed", "{v}");
            v["error"].as_str().unwrap().to_string()
        })
        .collect();
    assert_eq!(
        errors,
        [
            "youtube: refused the stream key: NetStream.Publish.BadName",
            "tiktok: it's turned off",
            "x: it has no stream key",
            "instagram: no layout \"vertical\" is drawn",
            "nope: no such platform",
        ]
    );
    assert_eq!(
        of(&conns, "refused-SECRET").len(),
        1,
        "a refusal isn't retried"
    );
    let last: Vec<_> = outs.into_iter().map(Output::close).collect();
    assert_eq!(last[0]["state"], "failed", "{}", last[0]);
}

/// Issue #240: an output waiting to try again takes a new key at once, and
/// a refusal of it is a bad key, though one of the key before wasn't.
#[test]
fn a_new_key_is_tried_at_once_and_refused_it_fails() {
    let (url, conns) = ingest(|key, _| Rules {
        refuse: key != "key-GOOD-SECRET",
        ..Rules::default()
    });
    // Started again mid-stream, so the old key's refusals are tried again.
    let waiting = || {
        let o = Output::start(Target {
            restarted: true,
            ..target(&url, "youtube", A)
        });
        // Three tries in, the next is 4 seconds off.
        let seen = of(&conns, A).len();
        wait_for("three refusals", || of(&conns, A).len() == seen + 3);
        thread::sleep(Duration::from_millis(500));
        o
    };
    let within = |o: &Output, state: &str| {
        let began = Instant::now();
        wait_for(state, || o.view()["state"] == state);
        let took = began.elapsed();
        assert!(took < Duration::from_secs(2), "{state} took {took:?}");
    };

    // The same key set again is tried at once, and is still no bad key.
    let o = waiting();
    let seen = of(&conns, A).len();
    assert!(o.retarget(target(&url, "youtube", A)).is_none());
    wait_for("the try", || of(&conns, A).len() > seen);
    thread::sleep(Duration::from_millis(500));
    assert_eq!(o.view()["state"], "reconnecting");

    assert!(o.retarget(target(&url, "youtube", B)).is_none());
    within(&o, "failed");
    let error = o.view()["error"].to_string();
    assert!(error.contains("refused the stream key"), "{error}");
    assert!(!error.contains("SECRET"), "{error}");
    assert_eq!(of(&conns, B).len(), 1);
    // Given up, it hands the next one back.
    assert!(o.retarget(target(&url, "youtube", A)).is_some());
    o.close();

    let o = waiting();
    assert!(
        o.retarget(target(&url, "youtube", "key-GOOD-SECRET"))
            .is_none()
    );
    within(&o, "live");
    o.close();
}

/// A key set while the new one before it is being tried isn't lost when
/// that one is refused.
#[test]
fn a_key_set_during_a_try_that_is_refused_is_tried_next() {
    static TRYING: AtomicBool = AtomicBool::new(false);
    let (url, _conns) = ingest(|key, _| {
        if key == B {
            TRYING.store(true, Ordering::Relaxed);
            thread::sleep(Duration::from_secs(1));
        }
        Rules {
            refuse: key != "key-GOOD-SECRET",
            ..Rules::default()
        }
    });
    let o = Output::start(Target {
        restarted: true,
        ..target(&url, "youtube", A)
    });
    wait_for("reconnecting", || o.reconnecting());
    assert!(o.retarget(target(&url, "youtube", B)).is_none());
    wait_for("the try", || TRYING.load(Ordering::Relaxed));
    assert!(
        o.retarget(target(&url, "youtube", "key-GOOD-SECRET"))
            .is_none()
    );
    wait_for("live", || o.view()["state"] == "live");
    o.close();
}
