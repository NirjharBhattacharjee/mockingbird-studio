//! The render job. The `command` backend runs a stand-in script that copies
//! a file to each `out` in the manifest; no cloud, no account. The `local`
//! backend needs mockingbird and ffmpeg, so its test is `#[ignore]`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

const BIN: &str = env!("CARGO_BIN_EXE_mockingbird-studio");

/// A home whose `[render]` runs `script` through /bin/sh. `ran` is the file
/// the script touches first, so a test can tell it never ran.
fn home(name: &str, script: &str) -> (PathBuf, PathBuf) {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("render-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let ran = root.join("ran");
    let sh = root.join("render-remote.sh");
    // Each "out" in the manifest, one per line.
    let outs = r#"grep -o '"out":"[^"]*"' "$1" | sed 's/^"out":"//; s/"$//'"#;
    fs::write(
        &sh,
        format!(
            "touch '{}'\n{}\n",
            ran.display(),
            script.replace("OUTS", outs)
        ),
    )
    .unwrap();
    fs::write(
        root.join("config.toml"),
        format!(
            "[render]\nbackend = \"command\"\ncommand = [\"/bin/sh\", {:?}, \"{{manifest}}\"]\n",
            sh.to_str().unwrap()
        ),
    )
    .unwrap();
    (root, ran)
}

/// Writes each out.
const COPY: &str = "OUTS | while IFS= read -r out; do echo clip > \"$out\"; done";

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

fn err(home: &Path, args: &[&str]) -> String {
    cli(home, args).expect_err(&format!("{args:?} should fail"))
}

/// A stream with `cuts/01.mp4` and an edit per name, each using that cut.
fn stream(home: &Path, edits: &[&str]) -> PathBuf {
    let d = home.join("s");
    ok(
        home,
        &[
            "project-new",
            "--dir",
            d.to_str().unwrap(),
            "--title",
            "s",
            "--workflow",
            "live",
        ],
    );
    fs::create_dir_all(d.join("cuts")).unwrap();
    fs::create_dir_all(d.join("edits")).unwrap();
    fs::write(d.join("cuts/01.mp4"), "cut").unwrap();
    for e in edits {
        edit(&d, e, "../cuts/01.mp4");
    }
    d
}

fn edit(d: &Path, name: &str, source: &str) {
    let e = json!({"version": 1, "clips": [{"id": "c1", "path": source, "from": 0, "to": 5}]});
    fs::write(d.join(format!("edits/{name}.json")), e.to_string()).unwrap();
}

fn render(home: &Path, d: &Path, edits: &[&str]) -> Result<Value, String> {
    let mut args = vec!["job-start", "--kind", "render", "--project"];
    args.push(d.to_str().unwrap());
    args.push("--edits");
    let edits: Vec<String> = edits.iter().map(|e| format!("edits/{e}.json")).collect();
    args.extend(edits.iter().map(String::as_str));
    cli(home, &args)
}

fn wait(home: &Path, id: &str, until: &[&str]) -> Value {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        let j = ok(home, &["job", "--id", id]);
        if until.contains(&j["state"].as_str().unwrap()) {
            return j;
        }
        assert!(Instant::now() < end, "job {id} stayed {}", j["state"]);
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn finished(home: &Path, id: &str) -> Value {
    wait(home, id, &["done", "failed", "cancelled"])
}

#[test]
fn a_clean_batch() {
    let (home, ran) = home("clean", COPY);
    let d = stream(&home, &["01", "02"]);
    let job = render(&home, &d, &["01", "02"]).unwrap();
    assert_eq!(job["kind"], "render");
    assert_eq!(
        job["tool"], "command",
        "the backend's name, for stream_start"
    );
    let j = finished(&home, job["id"].as_str().unwrap());
    assert_eq!(j["state"], "done", "{j}");
    assert!(ran.exists());
    for n in ["01", "02"] {
        assert_eq!(
            fs::read_to_string(d.join(format!("clips/{n}.mp4"))).unwrap(),
            "clip\n"
        );
    }
    assert_eq!(j["outputs"], json!(["clips/01.mp4", "clips/02.mp4"]));
    // The job doesn't submit clips.
    let s = ok(&home, &["status", "--project", d.to_str().unwrap()]);
    let clips = s["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "clips")
        .unwrap();
    assert_eq!(clips["state"], "todo", "{s}");
}

#[test]
fn one_clip_the_script_didnt_write() {
    let skip = "OUTS | while IFS= read -r out; do case \"$out\" in */02.mp4) ;; *) echo clip > \"$out\";; esac; done";
    let (home, _) = home("missing", skip);
    let d = stream(&home, &["01", "02", "03"]);
    let job = render(&home, &d, &["01", "02", "03"]).unwrap();
    let j = finished(&home, job["id"].as_str().unwrap());
    assert_eq!(j["state"], "failed", "{j}");
    let e = j["error"].as_str().unwrap();
    assert!(
        e.contains("1 of 3 clips not rendered: 02; rendered: 01, 03"),
        "{e}"
    );
    assert!(d.join("clips/01.mp4").is_file());
    assert!(d.join("clips/03.mp4").is_file());
    assert!(!d.join("clips/02.mp4").exists());
}

#[test]
fn an_edit_that_leaves_the_project_is_refused() {
    let (home, ran) = home("leave", COPY);
    let d = stream(&home, &["01"]);
    fs::write(home.join("other.json"), "{}").unwrap();
    for bad in [
        "../other.json",
        "cuts/01.mp4",
        "project.toml",
        "edits/none.json",
    ] {
        let e = err(
            &home,
            &[
                "job-start",
                "--kind",
                "render",
                "--project",
                d.to_str().unwrap(),
                "--edits",
                bad,
            ],
        );
        assert!(e.contains(bad), "{bad}: {e}");
    }
    assert!(!ran.exists());
}

#[test]
fn an_edit_that_names_the_recording_never_reaches_the_command() {
    let (home, ran) = home("recording", COPY);
    let d = stream(&home, &["01"]);
    let rec = home.join("rec.mkv");
    fs::write(&rec, "the whole stream").unwrap();
    edit(&d, "02", rec.to_str().unwrap());
    let job = render(&home, &d, &["01", "02"]).unwrap();
    let j = finished(&home, job["id"].as_str().unwrap());
    assert_eq!(j["state"], "failed", "{j}");
    let e = j["error"].as_str().unwrap();
    assert!(
        e.contains("edits/02.json names") && e.contains("rec.mkv"),
        "{e}"
    );
    assert!(!ran.exists(), "the script ran");
    assert!(!d.join("clips/01.mp4").exists());
}

#[test]
fn stream_start_waits_for_a_command_render_and_a_cancel_stops_it() {
    let slow = format!("sleep 30\n{COPY}");
    let (home, ran) = home("cancel", &slow);
    let d = stream(&home, &["01"]);
    let id = render(&home, &d, &["01"]).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    wait(&home, &id, &["running"]);
    let end = Instant::now() + Duration::from_secs(10);
    while !ran.exists() {
        assert!(Instant::now() < end, "the script never started");
        std::thread::sleep(Duration::from_millis(50));
    }

    let other = home.join("l");
    ok(
        &home,
        &[
            "project-new",
            "--dir",
            other.to_str().unwrap(),
            "--title",
            "l",
            "--workflow",
            "live",
        ],
    );
    let e = err(
        &home,
        &["stream-start", "--project", other.to_str().unwrap()],
    );
    assert!(e.contains(&format!("render job {id}")), "{e}");
    assert!(!home.join("live").exists(), "the live file was left behind");

    ok(&home, &["job-cancel", "--id", &id]);
    let j = finished(&home, &id);
    assert_eq!(j["state"], "cancelled", "{j}");
    assert!(!d.join("clips/01.mp4").exists());
}

#[test]
fn a_render_is_refused_while_a_stream_is_live() {
    let (home, _) = home("live", COPY);
    let d = stream(&home, &["01"]);
    let other = home.join("l");
    ok(
        &home,
        &[
            "project-new",
            "--dir",
            other.to_str().unwrap(),
            "--title",
            "l",
            "--workflow",
            "live",
        ],
    );
    ok(
        &home,
        &["stream-start", "--project", other.to_str().unwrap()],
    );
    let e = render(&home, &d, &["01"]).unwrap_err();
    assert!(e.contains("is live"), "{e}");
}

/// Renders one edit of a minute's cut with the `local` backend and prints
/// how long it took: S11. Needs mockingbird and ffmpeg on the PATH.
#[test]
#[ignore]
fn the_local_backend_renders_an_edit() {
    let root =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("render-local-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("config.toml"), "jobs_at_once = 1\n").unwrap();
    let d = stream(&root, &[]);
    let made = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
        .arg("testsrc2=size=1920x1080:rate=30:duration=70")
        .args(["-f", "lavfi", "-i", "sine=frequency=440:duration=70"])
        .args(["-c:v", "libx264", "-g", "60", "-c:a", "aac", "-f", "mp4"])
        .arg(d.join("cuts/01.mp4"))
        .status()
        .unwrap();
    assert!(made.success());
    let plain = json!({"version": 1, "clips": [{"id": "c1", "path": "../cuts/01.mp4", "from": 5, "to": 65}]});
    let zoom = json!({"version": 1, "clips": [{"id": "c1", "path": "../cuts/01.mp4", "from": 5, "to": 65, "zoom": 1.1}]});
    fs::write(d.join("edits/plain.json"), plain.to_string()).unwrap();
    fs::write(d.join("edits/zoom.json"), zoom.to_string()).unwrap();
    for name in ["plain", "zoom"] {
        let t = Instant::now();
        let id = render(&root, &d, &[name]).unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();
        let end = Instant::now() + Duration::from_secs(900);
        let j = loop {
            let j = ok(&root, &["job", "--id", &id]);
            if !matches!(j["state"].as_str(), Some("queued" | "running")) {
                break j;
            }
            assert!(Instant::now() < end, "the render never finished");
            std::thread::sleep(Duration::from_millis(200));
        };
        assert_eq!(j["state"], "done", "{j}");
        assert!(d.join(format!("clips/{name}.mp4")).is_file());
        println!(
            "S11 {name}: a minute of 1080p30 clip rendered in {:.1} s",
            t.elapsed().as_secs_f64()
        );
    }
}
