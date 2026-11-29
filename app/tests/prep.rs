//! After the stream: `stream_end` queues the prep job, and the morning scan
//! waits while a stream is live. The prep job's own run needs `ffmpeg` and
//! mockingbird, so that test is `#[ignore]`.

use std::fs;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_mockingbird-studio");

fn home(name: &str, config: &str) -> PathBuf {
    let root =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("prep-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("config.toml"), config).unwrap();
    root
}

fn cli(home: &Path, args: &[&str]) -> Result<Value, String> {
    let out = Command::new(BIN)
        .args(args)
        .arg("--json")
        .env("MOCKINGBIRD_STUDIO_HOME", home)
        .output()
        .unwrap();
    if out.status.success() {
        Ok(serde_json::from_slice(&out.stdout).unwrap())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).into_owned())
    }
}

fn ok(home: &Path, args: &[&str]) -> Value {
    cli(home, args).unwrap_or_else(|e| panic!("{args:?}: {e}"))
}

fn new_stream(home: &Path, name: &str) -> String {
    let d = home.join(name).to_str().unwrap().to_string();
    ok(
        home,
        &[
            "project-new",
            "--dir",
            &d,
            "--title",
            name,
            "--workflow",
            "live",
        ],
    );
    d
}

#[test]
fn stream_end_queues_the_prep_job() {
    let home = home("queue", "");
    let d = new_stream(&home, "s");
    ok(&home, &["stream-start", "--project", &d]);
    ok(&home, &["mark", "--minutes", "1"]);
    let rec = home.join("rec.mkv");
    fs::write(&rec, "not video").unwrap();
    let v = ok(
        &home,
        &[
            "stream-end",
            "--project",
            &d,
            "--recording",
            rec.to_str().unwrap(),
        ],
    );
    assert_eq!(v["prep"]["kind"], "prep", "{v}");
    assert_eq!(v["prep"]["step"], "cuts");
    let jobs = ok(&home, &["jobs", "--project", &d]);
    let prep: Vec<&Value> = jobs["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|j| j["kind"] == "prep")
        .collect();
    assert_eq!(prep.len(), 1, "{jobs}");
}

#[test]
fn the_scan_waits_while_a_stream_is_live() {
    // A feed that would answer, and a command that would leave a file.
    let feed = TcpListener::bind("127.0.0.1:0").unwrap();
    feed.set_nonblocking(true).unwrap();
    let ran = std::env::temp_dir().join(format!("prep-scan-ran-{}", std::process::id()));
    let _ = fs::remove_file(&ran);
    let config = format!(
        "[scan]\ncommand = [\"/usr/bin/touch\", {:?}]\n",
        ran.to_str().unwrap()
    );
    let home = home("scan", &config);
    let url = format!("http://{}/feed.xml", feed.local_addr().unwrap());
    ok(&home, &["niche-add", "--name", "N", "--feeds", &url]);
    let d = new_stream(&home, "s");
    ok(&home, &["stream-start", "--project", &d]);

    let v = ok(&home, &["scan"]);
    let why = v["waited"].as_str().unwrap_or_default();
    assert!(why.contains("stream is live"), "{v}");
    assert_eq!(v["scans"].as_array().unwrap().len(), 0);
    assert!(feed.accept().is_err(), "the feed was fetched");
    assert!(!ran.exists(), "the scan command ran");
}

/// Makes a recording with ffmpeg and `say`, marks it three times, ends the
/// stream and waits for the prep job: three cuts, three transcripts, `cuts`
/// submitted. Needs ffmpeg and mockingbird on the PATH.
#[test]
#[ignore]
fn the_prep_job_cuts_and_transcribes_each_marker() {
    let home = home("run", "jobs_at_once = 1\n");
    let speech = home.join("speech.aiff");
    let said = Command::new("say")
        .args(["-o", speech.to_str().unwrap()])
        .arg(
            "This is a test of the prep job. It cuts each marked stretch and transcribes it. "
                .repeat(4),
        )
        .status()
        .unwrap();
    assert!(said.success());
    let rec = home.join("rec.mkv");
    let made = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
        .arg("testsrc=size=640x360:rate=30:duration=40")
        .args(["-i", speech.to_str().unwrap()])
        .args(["-t", "40", "-c:v", "libx264", "-g", "60", "-c:a", "aac"])
        .arg(&rec)
        .status()
        .unwrap();
    assert!(made.success());

    let d = new_stream(&home, "s");
    ok(&home, &["stream-start", "--project", &d]);
    for m in ["1", "3", "5"] {
        ok(&home, &["mark", "--minutes", m]);
    }
    let v = ok(
        &home,
        &[
            "stream-end",
            "--project",
            &d,
            "--recording",
            rec.to_str().unwrap(),
        ],
    );
    let id = v["prep"]["id"].as_str().unwrap().to_string();
    let end = Instant::now() + Duration::from_secs(600);
    let job = loop {
        let j = ok(&home, &["job", "--id", &id]);
        if !matches!(j["state"].as_str(), Some("queued" | "running")) {
            break j;
        }
        assert!(Instant::now() < end, "the prep job never finished");
        std::thread::sleep(Duration::from_millis(500));
    };
    assert_eq!(job["state"], "done", "{job}");
    let cuts = Path::new(&d).join("cuts");
    for n in ["01", "02", "03"] {
        assert!(cuts.join(format!("{n}.mp4")).is_file(), "{n}.mp4");
        let text = fs::read_to_string(cuts.join(format!("{n}.txt"))).unwrap();
        assert!(!text.trim().is_empty(), "{n}.txt is empty");
    }
    let s = ok(&home, &["status", "--project", &d]);
    let step = &s["steps"][0];
    assert_eq!(step["id"], "cuts");
    assert_eq!(step["state"], "done", "{s}");
    assert_eq!(step["output"].as_array().unwrap().len(), 6);
    assert_eq!(step["output"][0]["segments"][0]["label"], "marked");
}
