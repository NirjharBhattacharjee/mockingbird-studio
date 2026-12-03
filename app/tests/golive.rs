//! Issue #155: going live with the real binary and the encoder process,
//! against the test ingest on 127.0.0.1. Nothing is captured
//! (`MOCKINGBIRD_STUDIO_CAPTURE=none`), so the outputs connect and close and
//! send no picture; outputs.rs in core and encoder.rs cover what's sent.

mod common;
#[path = "../../core/tests/ingest/mod.rs"]
mod ingest;

use std::fs;
use std::io::Write;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use common::{BIN, Client};
use ingest::{Conns, Rules, ingest, of};
use serde_json::{Value, json};

const A: &str = "key-A-SECRET";
const B: &str = "key-B-SECRET";

/// A home with Studio as the encoder, platforms `a` and `b` on with keys,
/// `c` on with none and `off` turned off, all sent to the ingest.
struct Home {
    root: PathBuf,
    project: String,
    url: String,
}

impl Home {
    fn new(name: &str, url: &str) -> Home {
        let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("golive-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let keys = root.join("keychain/mockingbird-studio-stream-key");
        fs::create_dir_all(&keys).unwrap();
        let mut config = String::from(
            "[tool.nap]\ncommand = [\"/bin/sh\", \"-c\", \"true\"]\n[live]\nencoder = \"studio\"\n",
        );
        for (p, on) in [("a", true), ("b", true), ("c", true), ("off", false)] {
            config += &format!(
                "[[platform]]\nname = \"{p}\"\nurl = \"rtmps://{p}.example/live\"\non = {on}\n"
            );
        }
        fs::write(root.join("config.toml"), config).unwrap();
        fs::write(keys.join("a"), A).unwrap();
        fs::write(keys.join("b"), B).unwrap();
        let project = root.join("s").to_str().unwrap().to_string();
        let h = Home {
            root,
            project,
            url: url.into(),
        };
        let d = h.project.clone();
        h.cli(&[
            "project-new",
            "--dir",
            &d,
            "--title",
            "s",
            "--workflow",
            "live",
        ])
        .unwrap();
        h
    }

    fn env(&self) -> Vec<(&str, String)> {
        let path = |p: &str| self.root.join(p).to_str().unwrap().to_string();
        vec![
            ("MOCKINGBIRD_STUDIO_HOME", path("")),
            ("MOCKINGBIRD_STUDIO_CAPTURE", "none".into()),
            ("MOCKINGBIRD_STUDIO_KEYCHAIN_DIR", path("keychain")),
            ("MOCKINGBIRD_STUDIO_INGEST", self.url.clone()),
        ]
    }

    fn cli(&self, args: &[&str]) -> Result<Value, String> {
        let out = Command::new(BIN)
            .args(args)
            .arg("--json")
            .envs(self.env())
            .output()
            .unwrap();
        for text in [&out.stdout, &out.stderr] {
            assert!(!String::from_utf8_lossy(text).contains("SECRET"));
        }
        if out.status.success() {
            Ok(serde_json::from_slice(&out.stdout).unwrap())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).into_owned())
        }
    }

    /// Sets a platform's key, from stdin as the CLI takes it.
    fn key(&self, name: &str, key: &str) {
        let mut c = Command::new(BIN)
            .args(["platform-key-set", "--name", name, "--json"])
            .envs(self.env())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        c.stdin.take().unwrap().write_all(key.as_bytes()).unwrap();
        let out = c.wait_with_output().unwrap();
        for text in [&out.stdout, &out.stderr] {
            assert!(!String::from_utf8_lossy(text).contains("SECRET"));
        }
        assert!(out.status.success());
    }

    fn start(&self, more: &[&str]) -> Result<Value, String> {
        let mut args = vec!["stream-start", "--project", &self.project];
        args.extend(more);
        self.cli(&args)
    }

    fn mcp(&self) -> Client {
        let env = self.env();
        let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
        Client::start_env(&self.root, &env)
    }

    fn status(&self) -> Value {
        self.cli(&["stream-status", "--project", &self.project])
            .unwrap()
    }

    fn toml(&self) -> String {
        fs::read_to_string(self.root.join("s/project.toml")).unwrap()
    }

    /// Holds the lock that starts, restarts and ends take turns with.
    fn turn(&self) -> fs::File {
        let f = fs::File::create(self.root.join("encoder/restart.lock")).unwrap();
        f.lock().unwrap();
        f
    }

    fn end(&self) -> Value {
        self.cli(&["stream-end", "--project", &self.project])
            .unwrap()
    }

    fn encoder(&self) -> Value {
        self.status()["encoder"].clone()
    }

    /// Waits for the platforms named to be live.
    fn live(&self, names: &[&str]) -> Value {
        wait_for("the outputs live", || {
            let e = self.encoder();
            names.iter().all(|n| output(&e, n)["state"] == "live")
        });
        self.encoder()
    }

    fn lock_free(&self) -> bool {
        let lock = self.root.join("encoder/lock");
        !lock.exists() || fs::File::open(lock).is_ok_and(|f| f.try_lock().is_ok())
    }

    /// Kills the encoder, only while its lock is held.
    fn kill(&self) {
        if !self.lock_free()
            && let Ok(pid) = fs::read_to_string(self.root.join("encoder/lock"))
        {
            let _ = Command::new("kill")
                .args(["-9", pid.trim()])
                .stderr(Stdio::null())
                .status();
        }
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        self.kill();
    }
}

fn output(encoder: &Value, name: &str) -> Value {
    encoder["outputs"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|o| o["platform"] == name)
        .cloned()
        .unwrap_or_default()
}

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(15);
    while !done() {
        assert!(Instant::now() < end, "waited 15 s for {what}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn count(conns: &Conns) -> usize {
    conns.lock().unwrap().len()
}

#[test]
fn the_platforms_that_are_on_go_live_and_close_at_the_end() {
    let (url, conns) = ingest(|_, _| Rules::default());
    let h = Home::new("all", &url);
    h.cli(&["preview", "--on", "yes"]).unwrap();
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(count(&conns), 0, "nothing is sent before stream_start");

    let v = h.start(&[]).unwrap();
    assert!(v["record_only"].is_null(), "{v}");
    let warned = v["warnings"].as_array().unwrap();
    assert!(
        warned
            .iter()
            .any(|w| w.as_str().unwrap().starts_with("c has no stream key")),
        "{v}"
    );
    let e = h.live(&["a", "b"]);
    assert_eq!(output(&e, "c")["state"], "failed", "{e}");
    assert_eq!(output(&e, "c")["error"], "c: it has no stream key");
    assert!(output(&e, "off").is_null(), "{e}");
    // A preview's stop isn't the stream's.
    let no = h.cli(&["preview", "--on", "no"]).unwrap_err();
    assert!(no.contains("stream_end stops it"), "{no}");
    let job = h
        .cli(&["job-start", "--kind", "tool", "--tool", "nap"])
        .unwrap();
    std::thread::sleep(Duration::from_secs(2));
    let jobs = h.cli(&["jobs"]).unwrap();
    assert_eq!(jobs["jobs"][0]["id"], job["id"], "{jobs}");
    assert_eq!(jobs["jobs"][0]["state"], "queued", "{jobs}");

    let v = h.end();
    assert_eq!(v["encoder"]["state"], "stopped", "{v}");
    for n in ["a", "b"] {
        let o = output(&v["encoder"], n);
        assert_eq!(o["state"], "stopped", "{o}");
        assert!(o["error"].is_null(), "{o}");
    }
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(count(&conns), 2, "nothing is sent after stream_end");
    for key in [A, B] {
        let c = of(&conns, key);
        assert_eq!(c.len(), 1);
        wait_for("the ingest to see the close", || c[0].lock().unwrap().done);
        let g = c[0].lock().unwrap();
        let last = g.commands.last().unwrap();
        assert_eq!(last[0].as_str(), Some("deleteStream"));
    }
    for f in ["encoder/status.json", "encoder/log.txt", "s/project.toml"] {
        let text = fs::read_to_string(h.root.join(f)).unwrap();
        assert!(!text.contains("SECRET"), "{f}");
    }
}

#[test]
fn over_mcp_a_stream_records_only_even_when_started_again() {
    let (url, conns) = ingest(|_, _| Rules::default());
    let h = Home::new("mcp", &url);
    let mut c = h.mcp();
    let args = json!({"project": h.project, "platforms": ["a"]});
    for again in [false, true] {
        let (v, _) = c.call("stream_start", args.clone());
        assert_eq!(v["encoder"]["state"], "live", "{v}");
        assert_eq!(v["restarted"] == true, again, "{v}");
        let why = v["record_only"].as_str().unwrap();
        assert!(why.contains("records only: over MCP"), "{why}");
        std::thread::sleep(Duration::from_secs(2));
        assert_eq!(h.encoder()["outputs"], json!([]));
        assert_eq!(h.status()["record_only"], why);
        if !again {
            h.kill();
            wait_for("the encoder to die", || h.lock_free());
        }
    }
    h.end();
    assert_eq!(count(&conns), 0);
}

/// A stream that was on air isn't started again over MCP: the user does it,
/// and it goes where it went before.
#[test]
fn over_mcp_a_stream_that_was_on_air_isnt_started_again() {
    let (url, conns) = ingest(|_, _| Rules::default());
    let h = Home::new("mcp-air", &url);
    h.start(&["--platforms", "a"]).unwrap();
    h.live(&["a"]);
    h.kill();
    wait_for("the encoder to die", || h.lock_free());
    let r = h.mcp().request(
        "tools/call",
        json!({"name": "stream_start", "arguments": {"project": h.project}}),
    );
    assert_eq!(r["isError"], true, "{r}");
    assert!(r.to_string().contains("this stream was on air"), "{r}");
    assert!(h.lock_free(), "no encoder was started");
    assert_eq!(count(&conns), 1);
    h.start(&[]).unwrap();
    h.live(&["a"]);
    h.end();
}

#[test]
fn platforms_names_fewer_and_record_only_none() {
    let (url, conns) = ingest(|_, _| Rules::default());
    let h = Home::new("some", &url);
    let e = h.start(&["--platforms", "off"]).unwrap_err();
    assert!(
        e.contains("\"off\" isn't a platform that's on; there's a, b, c"),
        "{e}"
    );
    let e = h.start(&["--platforms", "a", "--record-only"]).unwrap_err();
    assert!(e.contains("leave platforms out"), "{e}");
    assert!(h.lock_free(), "no encoder was started");
    h.start(&["--platforms", "b"]).unwrap();
    let e = h.live(&["b"]);
    assert_eq!(e["outputs"].as_array().unwrap().len(), 1, "{e}");
    h.end();
    assert!(of(&conns, A).is_empty());
    assert_eq!(count(&conns), 1);

    let h = Home::new("none", &url);
    let v = h.start(&["--record-only"]).unwrap();
    assert!(
        v["record_only"].as_str().unwrap().contains("as asked"),
        "{v}"
    );
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(h.encoder()["outputs"], json!([]));
    h.end();
    assert_eq!(count(&conns), 1);
}

/// A killed encoder's outputs are said as stopped. Started again, it sends
/// to the same platforms, though the server still holds the dead one's
/// session and refuses the key at first.
#[test]
fn a_killed_encoders_outputs_stop_and_start_again_past_a_refusal() {
    let (url, conns) = ingest(|_, before| Rules {
        refuse: before == 1,
        ..Rules::default()
    });
    let h = Home::new("again", &url);
    h.start(&["--platforms", "a"]).unwrap();
    h.live(&["a"]);
    h.kill();
    wait_for("the encoder to die", || h.lock_free());
    let e = h.encoder();
    assert_eq!(e["state"], "failed", "{e}");
    assert_eq!(output(&e, "a")["state"], "stopped", "{e}");
    assert_eq!(output(&e, "a")["kbps"], 0.0, "{e}");

    let v = h.start(&[]).unwrap();
    assert_eq!(v["restarted"], true, "{v}");
    let e = h.live(&["a"]);
    assert_eq!(e["outputs"].as_array().unwrap().len(), 1, "{e}");
    assert_eq!(of(&conns, A).len(), 3);
    h.end();
}

/// While an output that hangs is given up on, the status is kept fresh: a
/// second stream_end doesn't take the encoder for one that hangs.
#[test]
fn the_status_stays_fresh_while_the_outputs_close() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let slow = format!("rtmp://127.0.0.1:{}/live", l.local_addr().unwrap().port());
    std::thread::spawn(move || {
        for s in l.incoming() {
            let mut s = s.unwrap();
            std::thread::spawn(move || {
                while s.write_all(&[3]).is_ok() {
                    std::thread::sleep(Duration::from_secs(1));
                }
            });
        }
    });
    let h = Home::new("slow", &slow);
    h.start(&["--platforms", "a"]).unwrap();
    wait_for("the output connecting", || {
        output(&h.encoder(), "a")["state"] == "connecting"
    });
    std::thread::scope(|t| {
        let end = t.spawn(|| h.end());
        std::thread::sleep(Duration::from_secs(8));
        let s = h.cli(&["preview"]).unwrap();
        assert!(!h.lock_free(), "it's still closing");
        assert_eq!(s["state"], "stopped", "{s}");
        assert_eq!(output(&s, "a")["state"], "stopped", "{s}");
        let v = end.join().unwrap();
        assert_eq!(v["encoder"]["state"], "stopped", "{v}");
        assert!(v["encoder"]["warning"].is_null(), "{v}");
        assert_eq!(
            output(&v["encoder"], "a")["error"],
            "didn't close in 10 seconds"
        );
    });
}

/// A stream's live file is there before its encoder says it's live: a
/// preview's stop is refused from then.
#[test]
fn a_stop_is_refused_once_the_live_file_is_there() {
    let (url, _conns) = ingest(|_, _| Rules::default());
    let h = Home::new("stop", &url);
    h.cli(&["preview", "--on", "yes"]).unwrap();
    fs::write(h.root.join("live"), &h.project).unwrap();
    let e = h.cli(&["preview", "--on", "no"]).unwrap_err();
    assert!(e.contains("stream_end stops it"), "{e}");
    fs::remove_file(h.root.join("live")).unwrap();
    h.cli(&["preview", "--on", "no"]).unwrap();
    assert!(h.lock_free());
}

/// A stop that no live file answers for: an encoder left live can always be
/// stopped.
#[test]
fn a_live_encoder_without_a_live_file_can_be_stopped() {
    let (url, conns) = ingest(|_, _| Rules::default());
    let h = Home::new("orphan", &url);
    h.start(&["--platforms", "a"]).unwrap();
    h.live(&["a"]);
    fs::remove_file(h.root.join("live")).unwrap();
    let v = h.cli(&["preview", "--on", "no"]).unwrap();
    assert_eq!(v["state"], "stopped", "{v}");
    assert!(h.lock_free());
    wait_for("the close", || of(&conns, A)[0].lock().unwrap().done);
}

fn ended(h: &Home, conns: &Conns) {
    assert!(h.toml().contains("state = \"ended\""), "{}", h.toml());
    assert!(!h.root.join("live").exists());
    assert!(h.lock_free(), "an encoder is left");
    wait_for("every connection closed", || {
        conns.lock().unwrap().iter().all(|g| g.lock().unwrap().done)
    });
    let before = count(conns);
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(count(conns), before, "connected after the end");
}

/// A restart that comes while the stream ends finds it ended, and one that
/// came first is ended: no encoder and no connection are left either way.
#[test]
fn a_stream_end_and_a_restart_take_turns() {
    // The end first: the restart waits behind it.
    let (url, conns) = ingest(|_, _| Rules::default());
    let h = Home::new("end-first", &url);
    h.start(&["--platforms", "a"]).unwrap();
    h.live(&["a"]);
    h.kill();
    wait_for("the encoder to die", || h.lock_free());
    let turn = h.turn();
    std::thread::scope(|t| {
        let restart = t.spawn(|| h.start(&[]));
        std::thread::sleep(Duration::from_secs(1));
        // What the end wrote in its turn.
        let toml = h.toml().replace("state = \"live\"", "state = \"ended\"");
        fs::write(h.root.join("s/project.toml"), toml).unwrap();
        fs::remove_file(h.root.join("live")).unwrap();
        drop(turn);
        let e = restart.join().unwrap().unwrap_err();
        assert!(e.contains("has ended"), "{e}");
    });
    ended(&h, &conns);

    // The restart first: the end waits for it, then stops what it started.
    let (url, conns) = ingest(|_, _| Rules::default());
    let h = Home::new("restart-first", &url);
    h.start(&["--platforms", "a"]).unwrap();
    h.live(&["a"]);
    h.kill();
    wait_for("the encoder to die", || h.lock_free());
    std::thread::scope(|t| {
        let restart = t.spawn(|| h.start(&[]));
        wait_for("the encoder to start", || !h.lock_free());
        let end = t.spawn(|| h.end());
        assert_eq!(restart.join().unwrap().unwrap()["restarted"], true);
        assert_eq!(end.join().unwrap()["live"]["state"], "ended");
    });
    ended(&h, &conns);

    // And the end takes its turn too.
    let h = Home::new("end-waits", &url);
    h.start(&["--record-only"]).unwrap();
    let turn = h.turn();
    std::thread::scope(|t| {
        let end = t.spawn(|| h.end());
        std::thread::sleep(Duration::from_secs(2));
        assert!(h.root.join("live").exists(), "it didn't wait");
        assert!(!h.lock_free(), "it stopped the encoder before its turn");
        drop(turn);
        end.join().unwrap();
    });
    ended(&h, &conns);
}

/// A restart that fails changes nothing: the platforms are those it was
/// started with. One that comes up late, in its preview, is taken over.
/// `stream_status` says whether it records only, as the encoder was told.
#[test]
fn a_failed_restart_keeps_the_platforms_and_a_late_encoder_is_taken_over() {
    let (url, _conns) = ingest(|_, _| Rules::default());
    let h = Home::new("late", &url);
    h.start(&["--platforms", "a"]).unwrap();
    h.live(&["a"]);
    assert!(h.status()["record_only"].is_null());
    h.kill();
    wait_for("the encoder to die", || h.lock_free());
    // Real capture is refused outside the app's bundle: nothing starts.
    let out = Command::new(BIN)
        .args(["stream-start", "--record-only", "--project", &h.project])
        .envs(h.env())
        .env("MOCKINGBIRD_STUDIO_CAPTURE", "display")
        .output()
        .unwrap();
    let e = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(!out.status.success() && e.contains("stays live"), "{e}");
    assert!(h.toml().contains("platforms = [\"a\"]"), "{}", h.toml());

    let mut late = Command::new(BIN)
        .arg("encoder")
        .envs(h.env())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    wait_for("the late encoder's preview", || {
        h.encoder()["state"] == "preview"
    });
    let v = h.start(&["--record-only"]).unwrap();
    assert_eq!(v["encoder"]["pid"], late.id(), "{v}");
    let why = h.status()["record_only"].clone();
    assert!(why.as_str().unwrap().contains("as asked"), "{why}");
    h.kill();
    late.wait().unwrap();
    wait_for("the encoder to die", || h.lock_free());
    h.start(&["--platforms", "a"]).unwrap();
    h.live(&["a"]);
    assert!(h.status()["record_only"].is_null());
    h.end();
}

#[test]
fn a_start_with_no_key_for_any_platform_is_refused() {
    let (url, _conns) = ingest(|_, _| Rules::default());
    let h = Home::new("keyless", &url);
    let e = h.start(&["--platforms", "c"]).unwrap_err();
    assert!(e.contains("no stream key for c"), "{e}");
    assert!(h.lock_free(), "no encoder was started");
    assert!(!h.root.join("live").exists());
    // Record only says nothing of keys.
    let v = h.start(&["--record-only"]).unwrap();
    assert!(!v["warnings"].to_string().contains("key"), "{v}");
    h.end();
}

/// A key set while live has a failed output try again, and nothing else:
/// not one that's live, one turned off, or one the stream isn't sent to.
#[test]
fn a_key_set_while_live_tries_a_failed_output_again() {
    let (url, conns) = ingest(|key, _| Rules {
        refuse: key == A,
        ..Rules::default()
    });
    let h = Home::new("retry", &url);
    h.start(&[]).unwrap();
    h.live(&["b"]);
    wait_for("the refusal", || {
        output(&h.encoder(), "a")["state"] == "failed"
    });
    h.key("a", "key-A2-SECRET");
    h.key("b", "key-B2-SECRET");
    h.live(&["a", "b"]);
    assert_eq!(of(&conns, "key-A2-SECRET").len(), 1);
    assert_eq!(of(&conns, B).len(), 1);
    assert_eq!(of(&conns, "key-B2-SECRET").len(), 0);

    h.cli(&["platform-set", "--name", "c", "--on", "no"])
        .unwrap();
    h.key("c", "key-C-SECRET");
    h.key("off", "key-OFF-SECRET");
    wait_for("c to say why", || {
        output(&h.encoder(), "c")["error"] == "c: it's turned off"
    });
    let e = h.encoder();
    assert!(output(&e, "off").is_null(), "{e}");
    h.cli(&["platform-set", "--name", "c", "--on", "yes"])
        .unwrap();
    h.key("c", "key-C-SECRET");
    h.live(&["a", "b", "c"]);
    h.end();
    assert_eq!(of(&conns, "key-OFF-SECRET").len(), 0);
    for f in ["encoder/status.json", "encoder/log.txt", "s/project.toml"] {
        let text = fs::read_to_string(h.root.join(f)).unwrap();
        assert!(!text.contains("SECRET"), "{f}");
    }
}

/// Nothing goes on air by its key alone: in a preview, record only, or for
/// a platform the stream was started without.
#[test]
fn a_key_set_puts_nothing_new_on_air() {
    let (url, conns) = ingest(|_, _| Rules::default());
    let h = Home::new("key-only", &url);
    h.cli(&["preview", "--on", "yes"]).unwrap();
    h.key("a", A);
    h.start(&["--record-only"]).unwrap();
    for p in ["a", "b", "c"] {
        h.key(p, A);
    }
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(h.encoder()["outputs"], json!([]));
    h.end();
    h.key("a", A);
    assert_eq!(count(&conns), 0);

    let h = Home::new("key-some", &url);
    h.start(&["--platforms", "b"]).unwrap();
    h.live(&["b"]);
    h.key("a", A);
    std::thread::sleep(Duration::from_secs(2));
    h.end();
    assert!(of(&conns, A).is_empty());
    assert_eq!(count(&conns), 1);
}

/// Started again with no key for any platform, a stream says it records
/// only, until a key puts it on air.
#[test]
fn a_key_that_puts_a_stream_on_air_ends_record_only() {
    let (url, _conns) = ingest(|_, _| Rules::default());
    let h = Home::new("keyless-again", &url);
    h.start(&["--platforms", "a"]).unwrap();
    h.live(&["a"]);
    h.kill();
    wait_for("the encoder to die", || h.lock_free());
    fs::remove_file(h.root.join("keychain/mockingbird-studio-stream-key/a")).unwrap();
    let v = h.start(&[]).unwrap();
    assert!(
        v["record_only"]
            .as_str()
            .unwrap()
            .contains("has a stream key"),
        "{v}"
    );
    h.key("a", "key-A2-SECRET");
    h.live(&["a"]);
    wait_for("record_only gone", || h.status()["record_only"].is_null());
    h.end();
}

/// A key set while the one before is being tried is tried next, once that
/// one is refused.
#[test]
fn a_second_key_set_during_a_try_isnt_lost() {
    let (url, conns) = ingest(|key, _| {
        if key == "key-A2-SECRET" {
            std::thread::sleep(Duration::from_secs(3));
        }
        Rules {
            refuse: key == A || key == "key-A2-SECRET",
            ..Rules::default()
        }
    });
    let h = Home::new("second", &url);
    h.start(&["--platforms", "a"]).unwrap();
    wait_for("the refusal", || {
        output(&h.encoder(), "a")["state"] == "failed"
    });
    h.key("a", "key-A2-SECRET");
    wait_for("the try", || {
        output(&h.encoder(), "a")["state"] == "connecting"
    });
    h.key("a", "key-A3-SECRET");
    h.live(&["a"]);
    assert_eq!(of(&conns, "key-A2-SECRET").len(), 1);
    assert_eq!(of(&conns, "key-A3-SECRET").len(), 1);
    h.end();
}

/// Issue #229: a key set while an output is reconnecting is used on its
/// next try. One turned off since goes on with the key it had.
#[test]
fn a_key_set_while_reconnecting_is_used_on_the_next_try() {
    // Both keys are taken once, then refused: after the encoder that
    // replaces a dead one, that's a reconnect, tried again and again.
    let (url, conns) = ingest(|key, before| Rules {
        refuse: (key == A || key == B) && before > 0,
        ..Rules::default()
    });
    let h = Home::new("rekey", &url);
    h.start(&[]).unwrap();
    h.live(&["a", "b"]);
    h.kill();
    wait_for("the encoder to die", || h.lock_free());
    h.start(&[]).unwrap();
    wait_for("both reconnecting", || {
        let e = h.encoder();
        ["a", "b"]
            .iter()
            .all(|n| output(&e, n)["state"] == "reconnecting")
    });
    h.cli(&["platform-set", "--name", "b", "--on", "no"])
        .unwrap();
    h.key("b", "key-B2-SECRET");
    h.key("a", "key-A2-SECRET");
    h.live(&["a"]);
    assert_eq!(of(&conns, "key-A2-SECRET").len(), 1);
    let tried = of(&conns, B).len();
    wait_for("b's next try", || of(&conns, B).len() > tried);
    assert!(of(&conns, "key-B2-SECRET").is_empty());
    assert_eq!(output(&h.encoder(), "b")["state"], "reconnecting");
    h.end();
    let log = fs::read_to_string(h.root.join("encoder/log.txt")).unwrap();
    assert!(!log.contains("SECRET"), "{log}");
}

/// Issue #240: a new key that's refused while its output is reconnecting
/// fails it, with the reason. The next one starts it again.
#[test]
fn a_new_key_refused_while_reconnecting_fails_the_output() {
    // A is taken once: after the encoder that replaces a dead one, its
    // refusals are tried again and again.
    let (url, conns) = ingest(|key, before| Rules {
        refuse: (key == A && before > 0) || key == "key-A2-SECRET",
        ..Rules::default()
    });
    let h = Home::new("rekey-refused", &url);
    h.start(&["--platforms", "a"]).unwrap();
    h.live(&["a"]);
    h.kill();
    wait_for("the encoder to die", || h.lock_free());
    h.start(&[]).unwrap();
    wait_for("reconnecting", || {
        output(&h.encoder(), "a")["state"] == "reconnecting"
    });
    h.key("a", "key-A2-SECRET");
    wait_for("the new key to fail", || {
        output(&h.encoder(), "a")["state"] == "failed"
    });
    let error = output(&h.encoder(), "a")["error"].to_string();
    assert!(error.contains("refused the stream key"), "{error}");
    assert_eq!(of(&conns, "key-A2-SECRET").len(), 1);
    h.key("a", "key-A3-SECRET");
    h.live(&["a"]);
    h.end();
    for f in ["encoder/status.json", "encoder/log.txt", "s/project.toml"] {
        let text = fs::read_to_string(h.root.join(f)).unwrap();
        assert!(!text.contains("SECRET"), "{f}");
    }
}

/// Issue #225: mid-stream, a key the Keychain can't read doesn't stop the
/// encoder starting again. Its output fails and says why; the stream records.
#[test]
fn an_unreadable_key_doesnt_stop_a_restart() {
    let (url, _conns) = ingest(|_, _| Rules::default());
    let h = Home::new("unreadable", &url);
    h.start(&["--platforms", "a"]).unwrap();
    h.live(&["a"]);
    h.kill();
    wait_for("the encoder to die", || h.lock_free());
    // A read that fails, not one that finds nothing.
    let key = h.root.join("keychain/mockingbird-studio-stream-key/a");
    fs::remove_file(&key).unwrap();
    fs::create_dir(&key).unwrap();
    let v = h.start(&[]).unwrap();
    assert_eq!(v["restarted"], true, "{v}");
    wait_for("the output to fail", || {
        output(&h.encoder(), "a")["state"] == "failed"
    });
    h.end();
}

/// Issue #225: an encoder that goes live just after the restart stopped
/// waiting for it is kept: it's listed, the platforms are saved, and it's
/// never sent a stop. A stand-in holds the encoder's lock, stays in its
/// preview through record's 5 second wait, and goes live a moment after.
#[test]
fn an_encoder_live_just_after_the_wait_is_kept() {
    let (url, _conns) = ingest(|_, _| Rules::default());
    let h = Home::new("just-after", &url);
    h.start(&["--platforms", "a"]).unwrap();
    h.live(&["a"]);
    h.kill();
    wait_for("the encoder to die", || h.lock_free());

    let dir = h.root.join("encoder");
    let lock = fs::File::create(dir.join("lock")).unwrap();
    lock.lock().unwrap();
    fs::write(dir.join("lock"), std::process::id().to_string()).unwrap();
    let sent = |name: &str| {
        fs::read_dir(dir.join("commands")).is_ok_and(|d| {
            d.flatten()
                .any(|e| e.file_name().to_string_lossy().ends_with(name))
        })
    };
    // In its preview before the restart looks: until it has said so, it's an
    // encoder still starting, which a restart leaves alone.
    let preview = json!({
        "state": "preview", "pid": std::process::id(), "updated": jiff::Timestamp::now(),
    });
    fs::write(dir.join("status.json"), preview.to_string()).unwrap();
    let done = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|t| {
        t.spawn(|| {
            let mut recorded: Option<std::time::Instant> = None;
            while !done.load(std::sync::atomic::Ordering::Relaxed) {
                if recorded.is_none() && sent("-record.json") {
                    recorded = Some(std::time::Instant::now());
                }
                let live = recorded.is_some_and(|r| r.elapsed() > Duration::from_millis(5600));
                let mut s = json!({
                    "state": if live { "live" } else { "preview" },
                    "pid": std::process::id(),
                    "updated": jiff::Timestamp::now(),
                });
                if live {
                    s["recording"] = json!({"folder": h.project, "path": "late.mp4"});
                    s["outputs"] = json!([{"platform": "b", "state": "connecting"}]);
                }
                fs::write(dir.join("status.json.tmp"), s.to_string()).unwrap();
                fs::rename(dir.join("status.json.tmp"), dir.join("status.json")).unwrap();
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        let v = h.start(&["--platforms", "b"]);
        done.store(true, std::sync::atomic::Ordering::Relaxed);
        let v = v.unwrap();
        assert_eq!(v["restarted"], true, "{v}");
        assert!(!sent("-stop.json"), "a stop was sent");
        assert!(h.toml().contains("platforms = [\"b\"]"), "{}", h.toml());
        assert!(h.toml().contains("late.mp4"), "{}", h.toml());
    });
    drop(lock);
    h.end();
}
