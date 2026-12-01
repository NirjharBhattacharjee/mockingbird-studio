//! Issue #158: the chat reader against the fake Google, on a made-up clock.
//! The Keychain is a folder (`MOCKINGBIRD_STUDIO_KEYCHAIN_DIR`).

use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use studio_core::chat::Reader;

#[path = "common/google.rs"]
mod google;
use google::*;

const BIN: &str = env!("CARGO_BIN_EXE_mockingbird-studio");

/// The environment is the process's, so one test at a time sets it.
static ENV: Mutex<()> = Mutex::new(());

struct World {
    _env: MutexGuard<'static, ()>,
    fake: Arc<Mutex<Fake>>,
    folder: tempfile::TempDir,
    _keychain: tempfile::TempDir,
}

fn world(setup: impl FnOnce(&mut Fake)) -> World {
    let env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let fake = serve(setup);
    let keychain = tempfile::tempdir().unwrap();
    let secret = json!({"client_id": "id", "client_secret": "secret", "refresh_token": REFRESH});
    std::fs::write(keychain.path().join("main"), secret.to_string()).unwrap();
    // SAFETY: only these tests set them, one at a time under ENV.
    unsafe {
        std::env::set_var("MOCKINGBIRD_STUDIO_GOOGLE", &fake.lock().unwrap().base);
        std::env::set_var("MOCKINGBIRD_STUDIO_KEYCHAIN_DIR", keychain.path());
    }
    World {
        _env: env,
        fake,
        folder: tempfile::tempdir().unwrap(),
        _keychain: keychain,
    }
}

impl World {
    /// The calls to YouTube's API so far, without the token's.
    fn calls(&self) -> Vec<String> {
        let f = self.fake.lock().unwrap();
        f.paths
            .iter()
            .filter(|p| !p.contains("/token"))
            .cloned()
            .collect()
    }

    fn lines(&self) -> Vec<Value> {
        std::fs::read_to_string(self.folder.path().join("chat.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }
}

fn secs(t: Instant, s: u64) -> Instant {
    t + Duration::from_secs(s)
}

#[test]
fn messages_are_kept_in_order_once_each_and_the_waits_kept() {
    let w = world(|f| {
        f.live_chat = Some("chat1".into());
        f.chat_pages = vec![
            json!({"items": [message("m1", "UCa", "rifat", "ভাই এটা কিভাবে করলেন?"), message("m2", "UCb", "maya", "2")],
                "nextPageToken": "p1", "pollingIntervalMillis": 2000}),
            json!({"items": [message("m2", "UCb", "maya", "2"), message("m3", "UCa", "rifat", "1")],
                "nextPageToken": "p2", "pollingIntervalMillis": 15000}),
        ];
    });
    let mut r = Reader::new(w.folder.path(), "main", 10);
    let t = Instant::now();

    // Nothing is asked before the YouTube output is connected.
    r.step(t, false);
    assert!(w.calls().is_empty());
    assert_eq!(r.view()["state"], "stopped");

    r.step(t, true);
    r.step(t, true);
    let calls = w.calls();
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert!(calls[0].starts_with("GET /youtube/v3/liveBroadcasts"));
    assert!(calls[1].starts_with("GET /youtube/v3/liveChat/messages"));
    assert!(!calls[1].contains("pageToken"));
    assert_eq!(
        r.view(),
        json!({"state": "reading", "count": 2, "error": null})
    );

    // Google asked for 2 s; the floor is 10.
    r.step(secs(t, 9), true);
    assert_eq!(w.calls().len(), 2);
    r.step(secs(t, 10), true);
    let calls = w.calls();
    assert_eq!(calls.len(), 3);
    assert!(calls[2].contains("pageToken=p1"), "{calls:?}");

    // Google asked for 15 s, over the floor.
    r.step(secs(t, 24), true);
    assert_eq!(w.calls().len(), 3);
    r.step(secs(t, 25), true);
    let calls = w.calls();
    assert_eq!(calls.len(), 4);
    assert!(calls[3].contains("pageToken=p2"), "{calls:?}");

    let lines = w.lines();
    let ids: Vec<&str> = lines.iter().map(|l| l["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["m1", "m2", "m3"]);
    assert_eq!(
        lines[0],
        json!({"at": "2026-12-05T14:00:00Z", "platform": "youtube", "author_id": "UCa",
            "author": "rifat", "text": "ভাই এটা কিভাবে করলেন?", "id": "m1"})
    );
    assert_eq!(lines[2]["author_id"], "UCa");
    assert_eq!(r.view()["count"], 3);

    // A reader started again on the same file adds nothing twice.
    let mut again = Reader::new(w.folder.path(), "main", 10);
    assert_eq!(again.view()["count"], 3);
    w.fake.lock().unwrap().chat_pages =
        vec![json!({"items": [message("m3", "UCa", "rifat", "1")], "pollingIntervalMillis": 0})];
    again.step(t, true);
    again.step(t, true);
    assert_eq!(w.lines().len(), 3);
}

#[test]
fn a_spent_quota_is_tried_again_once_a_minute() {
    let w = world(|f| {
        f.live_chat = Some("chat1".into());
        f.chat_quota = true;
    });
    let mut r = Reader::new(w.folder.path(), "main", 10);
    let t = Instant::now();
    r.step(t, true);
    r.step(t, true);
    let v = r.view();
    assert_eq!(v["state"], "failed");
    assert!(
        v["error"].as_str().unwrap().contains("quotaExceeded"),
        "{v}"
    );
    for s in [1, 10, 30, 59] {
        r.step(secs(t, s), true);
    }
    assert_eq!(w.calls().len(), 2, "hammered: {:?}", w.calls());
    r.step(secs(t, 60), true);
    assert_eq!(w.calls().len(), 3);
}

#[test]
fn an_ended_broadcast_is_left_for_the_next_one() {
    let w = world(|f| {
        f.live_chat = Some("chat1".into());
        f.chat_pages =
            vec![json!({"items": [message("m1", "UCa", "rifat", "hi")], "nextPageToken": "p1"})];
    });
    let mut r = Reader::new(w.folder.path(), "main", 10);
    let t = Instant::now();
    r.step(t, true);
    r.step(t, true);
    assert_eq!(r.view()["count"], 1);

    // The broadcast ends and another starts.
    {
        let mut f = w.fake.lock().unwrap();
        f.live_chat = Some("chat2".into());
        f.chat_pages =
            vec![json!({"items": [message("n1", "UCb", "maya", "back")], "nextPageToken": "q1"})];
    }
    r.step(secs(t, 10), true);
    let v = r.view();
    assert_eq!(v["state"], "failed");
    assert!(
        v["error"].as_str().unwrap().contains("liveChatEnded"),
        "{v}"
    );
    r.step(secs(t, 70), true);
    r.step(secs(t, 70), true);
    assert_eq!(r.view()["state"], "reading");
    let calls = w.calls();
    assert!(
        calls[3].starts_with("GET /youtube/v3/liveBroadcasts"),
        "{calls:?}"
    );
    assert!(calls[4].contains("liveChatId=chat2"), "{calls:?}");
    assert!(!calls[4].contains("pageToken"), "{calls:?}");
    let ids: Vec<String> = w
        .lines()
        .iter()
        .map(|l| l["id"].as_str().unwrap().into())
        .collect();
    assert_eq!(ids, ["m1", "n1"]);

    // A chat that says it went offline is let go too, without an error.
    w.fake.lock().unwrap().chat_pages =
        vec![json!({"items": [], "offlineAt": "2026-12-05T15:00:00Z"})];
    r.step(secs(t, 80), true);
    assert_eq!(r.view()["state"], "waiting");
    r.step(secs(t, 110), true);
    assert!(
        w.calls()
            .last()
            .unwrap()
            .starts_with("GET /youtube/v3/liveBroadcasts")
    );
}

#[test]
fn two_live_broadcasts_are_said_and_neither_read() {
    let w = world(|f| {
        f.live_chat = Some("chat1".into());
        f.two_broadcasts = true;
    });
    let mut r = Reader::new(w.folder.path(), "main", 10);
    r.step(Instant::now(), true);
    let v = r.view();
    assert_eq!(v["state"], "failed");
    assert!(
        v["error"]
            .as_str()
            .unwrap()
            .contains("2 broadcasts are live on main"),
        "{v}"
    );
    assert_eq!(w.calls().len(), 1);
}

#[test]
fn a_half_written_line_is_cut_before_the_next() {
    let w = world(|f| {
        f.live_chat = Some("chat1".into());
        f.chat_pages = vec![json!({"items": [message("m2", "UCb", "maya", "2")]})];
    });
    let file = w.folder.path().join("chat.jsonl");
    let first = json!({"id": "m1", "author_id": "UCa", "author": "rifat", "text": "hi"});
    std::fs::write(&file, format!("{first}\n{{\"id\": \"m")).unwrap();
    let mut r = Reader::new(w.folder.path(), "main", 10);
    assert_eq!(r.view()["count"], 1);
    r.step(Instant::now(), true);
    r.step(Instant::now(), true);
    let ids: Vec<String> = w
        .lines()
        .iter()
        .map(|l| l["id"].as_str().unwrap().into())
        .collect();
    assert_eq!(ids, ["m1", "m2"]);
}

#[test]
fn no_broadcast_is_asked_about_every_30_seconds() {
    let w = world(|_| {});
    let mut r = Reader::new(w.folder.path(), "main", 10);
    let t = Instant::now();
    r.step(t, true);
    assert_eq!(r.view()["state"], "waiting");
    r.step(secs(t, 29), true);
    assert_eq!(w.calls().len(), 1);
    r.step(secs(t, 30), true);
    assert_eq!(w.calls().len(), 2);
}

#[test]
fn the_reader_stops_when_the_output_drops_and_starts_when_it_is_back() {
    let w = world(|f| f.live_chat = Some("chat1".into()));
    let mut r = Reader::new(w.folder.path(), "main", 10);
    let t = Instant::now();
    r.step(t, true);
    r.step(t, true);
    assert_eq!(r.view()["state"], "reading");
    assert_eq!(w.calls().len(), 2);

    // Dropped: nothing asked, however long.
    for s in [10, 60, 600] {
        r.step(secs(t, s), false);
    }
    assert_eq!(r.view()["state"], "stopped");
    assert_eq!(w.calls().len(), 2);

    // Back: it finds the broadcast again at once.
    r.step(secs(t, 601), true);
    r.step(secs(t, 601), true);
    assert_eq!(r.view()["state"], "reading");
    let calls = w.calls();
    assert_eq!(calls.len(), 4);
    assert!(calls[2].starts_with("GET /youtube/v3/liveBroadcasts"));
}

fn cli(home: &Path, args: &[&str]) -> Value {
    let out = Command::new(BIN)
        .args(args)
        .arg("--json")
        .env("MOCKINGBIRD_STUDIO_HOME", home)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn chat_returns_the_messages_after_a_line() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join("s");
    let d = dir.to_str().unwrap();
    let args = [
        "project-new",
        "--dir",
        d,
        "--title",
        "s",
        "--workflow",
        "live",
    ];
    cli(home.path(), &args);
    let none = cli(home.path(), &["chat", "--project", d]);
    assert_eq!(none["last"], 0);
    assert_eq!(none["messages"], json!([]));

    let lines: String = ["a", "b", "c"]
        .iter()
        .map(|id| {
            format!(
                "{}\n",
                json!({"id": id, "author": "x", "author_id": "UCx", "text": id})
            )
        })
        .collect();
    // A line still being written is left out.
    std::fs::write(dir.join("chat.jsonl"), lines + "{\"id\": \"d").unwrap();
    let all = cli(home.path(), &["chat", "--project", d]);
    assert_eq!(all["last"], 3);
    let after = cli(home.path(), &["chat", "--project", d, "--after", "1"]);
    let got: Vec<(u64, &str)> = after["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| (m["n"].as_u64().unwrap(), m["id"].as_str().unwrap()))
        .collect();
    assert_eq!(got, [(2, "b"), (3, "c")]);

    // A backlog comes oldest first, a page at a time, up to `last`.
    let many: String = (0..250)
        .map(|i| format!("{}\n", json!({"id": format!("m{i}"), "text": "x"})))
        .collect();
    std::fs::write(dir.join("chat.jsonl"), many).unwrap();
    let page = cli(home.path(), &["chat", "--project", d, "--after", "0"]);
    assert_eq!(page["messages"][0]["n"], 1);
    assert_eq!(page["last"], 100);
    let page = cli(home.path(), &["chat", "--project", d, "--after", "200"]);
    assert_eq!(page["messages"].as_array().unwrap().len(), 50);
    assert_eq!(page["last"], 250);
    let newest = cli(home.path(), &["chat", "--project", d]);
    assert_eq!(newest["messages"][0]["n"], 151);
}
