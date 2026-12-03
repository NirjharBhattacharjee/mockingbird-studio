//! Issue #162: polls on Studio's encoder, driven through the CLI with no
//! capture (`MOCKINGBIRD_STUDIO_CAPTURE=none`). The fake Google sends the
//! votes, read into the stream's `chat.jsonl` by core's chat reader in this
//! process, as the encoder's reader does while YouTube's output is
//! connected. One test in this file: it sets the process's environment.

#[path = "common/google.rs"]
mod google;

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use jiff::Timestamp;
use serde_json::{Value, json};
use studio_core::chat::Reader;
use studio_core::poll::Poll;
use studio_core::project::Project;

const BIN: &str = env!("CARGO_BIN_EXE_mockingbird-studio");

/// Kills the test's encoder however the test ends.
struct Cleanup(PathBuf);

impl Drop for Cleanup {
    fn drop(&mut self) {
        let lock = self.0.join("encoder/lock");
        let held = File::open(&lock).is_ok_and(|f| f.try_lock().is_err());
        if held && let Ok(pid) = fs::read_to_string(&lock) {
            let _ = Command::new("kill")
                .args(["-9", pid.trim()])
                .stderr(Stdio::null())
                .status();
        }
    }
}

fn cli(home: &Path, args: &[&str]) -> Value {
    let out = Command::new(BIN)
        .args(args)
        .arg("--json")
        .env("MOCKINGBIRD_STUDIO_HOME", home)
        .env("MOCKINGBIRD_STUDIO_CAPTURE", "none")
        .env("MOCKINGBIRD_STUDIO_OBS", home.join("no-obs.json"))
        .output()
        .unwrap();
    assert!(out.status.success(), "{args:?}: {out:?}");
    serde_json::from_slice(&out.stdout).unwrap()
}

fn wait_for(what: &str, secs: u64, mut ready: impl FnMut() -> bool) {
    let began = Instant::now();
    while !ready() {
        assert!(
            began.elapsed() < Duration::from_secs(secs),
            "{what} took over {secs} s"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn polls(dir: &Path) -> Vec<Poll> {
    let p: Project = studio_core::store::read(&dir.join("project.toml")).unwrap();
    studio_core::poll::polls(&p).unwrap()
}

/// A vote as `liveChatMessages.list` gives it, sent now.
fn vote(id: &str, author: &str, text: &str) -> Value {
    json!({
        "id": id,
        "snippet": {"type": "textMessageEvent", "publishedAt": Timestamp::now().to_string(),
            "displayMessage": text},
        "authorDetails": {"channelId": author, "displayName": author},
    })
}

/// A poll planned under the second section opens when that section
/// starts, the status counts the votes the fake Google sends (one per
/// author, the latest), and it closes by itself after its seconds with
/// `votes` in `project.toml`.
#[test]
fn a_sections_poll_opens_counts_and_closes_by_itself() {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("polls-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("config.toml"), "[live]\nencoder = \"studio\"\n").unwrap();
    let _cleanup = Cleanup(root.clone());
    let dir = root.join("s");
    let d = dir.to_str().unwrap();
    cli(
        &root,
        &[
            "project-new",
            "--dir",
            d,
            "--title",
            "s",
            "--workflow",
            "live",
        ],
    );
    let items = r#"[{"title": "Intro", "minutes": 10}, {"title": "Q&A", "minutes": 10}]"#;
    let v = cli(&root, &["plan-set", "--project", d, "--items", items]);
    let (first, second) = (&v["plan"][0]["id"], &v["plan"][1]["id"]);
    let set = json!([{"question": "What next?", "options": ["Shorts", "Chat replay", "Thumbnails"],
        "section": second, "seconds": 8}]);
    cli(
        &root,
        &["poll-set", "--project", d, "--polls", &set.to_string()],
    );

    let v = cli(&root, &["stream-start", "--project", d]);
    assert_eq!(v["encoder"]["state"], "live", "{v}");
    // Two of the encoder's seconds in the first section: nothing opens.
    std::thread::sleep(Duration::from_millis(2500));
    let s = cli(&root, &["stream-status"]);
    assert!(s["encoder"]["poll"].is_null(), "{s}");
    assert!(polls(&dir)[0].opened.is_none());

    // The second section starts: its poll opens.
    cli(
        &root,
        &["plan-tick", "--project", d, "--id", &first.to_string()],
    );
    wait_for("the poll to open", 5, || {
        cli(&root, &["stream-status"])["encoder"]["poll"]["id"] == 1
    });
    let s = cli(&root, &["stream-status"]);
    let p = &s["encoder"]["poll"];
    assert_eq!(p["question"], "What next?", "{p}");
    assert_eq!(p["votes"], json!([0, 0, 0]), "{p}");
    assert_eq!(p["ends"], json!(polls(&dir)[0].ends()));

    // The fake Google sends the votes; the reader writes them to chat.jsonl.
    let fake = google::serve(|f| {
        f.live_chat = Some("chat1".into());
        f.chat_pages = vec![json!({"items": [
            vote("m1", "UCa", "2"),
            vote("m2", "UCb", "1"),
            vote("m3", "UCb", "2"),
            vote("m4", "UCc", "3"),
            vote("m5", "UCd", "hello"),
        ], "pollingIntervalMillis": 0})];
    });
    let keys = root.join("keys");
    fs::create_dir_all(&keys).unwrap();
    let secret = json!({"client_id": "id", "client_secret": "s", "refresh_token": google::REFRESH});
    fs::write(keys.join("main"), secret.to_string()).unwrap();
    // SAFETY: the only test in this file, and nothing else reads them.
    unsafe {
        std::env::set_var("MOCKINGBIRD_STUDIO_GOOGLE", &fake.lock().unwrap().base);
        std::env::set_var("MOCKINGBIRD_STUDIO_KEYCHAIN_DIR", &keys);
    }
    let mut reader = Reader::new(&dir, "main", 10);
    let t = Instant::now();
    reader.step(t, true);
    reader.step(t, true);
    assert_eq!(reader.view()["count"], 5, "{}", reader.view());

    wait_for("the votes counted", 5, || {
        cli(&root, &["stream-status"])["encoder"]["poll"]["votes"] == json!([0, 2, 1])
    });
    // Its 8 seconds up, it closes by itself, with its count written.
    wait_for("the poll to close", 12, || polls(&dir)[0].closed.is_some());
    let p = &polls(&dir)[0];
    assert_eq!(p.closed, p.ends(), "{p:?}");
    assert_eq!(p.votes, [0, 2, 1]);
    wait_for("the status without it", 3, || {
        cli(&root, &["stream-status"])["encoder"]["poll"].is_null()
    });

    cli(&root, &["stream-end", "--project", d]);
    assert_eq!(polls(&dir)[0].votes, [0, 2, 1]);
    fs::remove_dir_all(&root).unwrap();
}
