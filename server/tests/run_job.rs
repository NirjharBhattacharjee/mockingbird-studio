//! `run-job` with a stand-in agent and a stand-in mockingbird: shell
//! scripts, no footage, no account, no network.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use studio_harness::making::LookSetting;
use studio_harness::video::{State, Video};

struct Job {
    _tmp: tempfile::TempDir,
    root: PathBuf,
}

impl Job {
    /// A job's folder with a brief, the look setting `look`, and an agent
    /// that runs `agent`, a shell script's body.
    fn new(look: bool, agent: &str) -> Job {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let own = root.join("job").join("own");
        fs::create_dir_all(&own).unwrap();
        fs::create_dir_all(root.join("job").join("in")).unwrap();
        let recording = root.join("job").join("in").join("recording.mov");
        fs::write(&recording, b"").unwrap();
        let brief = serde_json::json!({"line": "a short demo", "recording": recording,
            "length": {"min_s": 30.0, "max_s": 60.0}, "layout": "16:9"});
        fs::write(own.join("brief.json"), brief.to_string()).unwrap();
        LookSetting::save(&own.join("look.json"), look).unwrap();
        // Answers the greeting, then waits.
        let mockingbird = script(
            &root,
            "mockingbird",
            "read l\necho '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{}}'\nexec cat >/dev/null",
        );
        let agent = script(
            &root,
            "agent",
            &agent.replace("ROOT", &root.display().to_string()),
        );
        let conf = format!(
            "[make]\nagent = [{agent:?}]\nplugin = {plugin:?}\nmockingbird = {mockingbird:?}\nminutes = 1\n",
            plugin = root.display().to_string(),
        );
        fs::write(root.join("server.toml"), conf).unwrap();
        Job { _tmp: tmp, root }
    }

    fn start(&self) -> std::process::Child {
        Command::new(env!("CARGO_BIN_EXE_mockingbird-studio-server"))
            .arg("run-job")
            .arg(self.root.join("job"))
            .arg("--config")
            .arg(self.root.join("server.toml"))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    }

    fn run(&self) -> (bool, String) {
        let out: Output = self.start().wait_with_output().unwrap();
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stderr).into(),
        )
    }

    fn video(&self) -> Video {
        Video::open(&self.root.join("job").join("video")).unwrap()
    }

    fn ran(&self) -> bool {
        self.root.join("agent-ran").exists()
    }
}

fn script(dir: &Path, name: &str, body: &str) -> String {
    let path = dir.join(name);
    fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path.display().to_string()
}

/// Marks that the agent ran. `ROOT` in `body` is the folder above the job.
fn agent(body: &str) -> String {
    format!("touch ROOT/agent-ran\n{body}")
}

fn alive(pid: i32) -> bool {
    // SAFETY: signal 0 only asks whether the process exists.
    unsafe { libc::kill(pid, 0) == 0 }
}

/// Waits up to ten seconds for `done`.
fn within(mut done: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(10) {
        if done() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

#[test]
fn a_folder_with_no_brief_is_refused() {
    let job = Job::new(true, &agent(""));
    fs::remove_file(job.root.join("job/own/brief.json")).unwrap();
    let (ok, err) = job.run();
    assert!(!ok);
    assert!(err.starts_with("There's no brief in "), "{err}");
    assert!(
        err.trim_end().ends_with("so there's nothing to make."),
        "{err}"
    );
    assert!(!job.root.join("job/video").exists());
    assert!(!job.ran());
}

#[test]
fn the_look_setting_off_is_refused_before_any_agent_runs() {
    let job = Job::new(false, &agent(""));
    let (ok, err) = job.run();
    assert!(!ok);
    assert!(err.starts_with("\"Studio picks the look\" is off"), "{err}");
    let video = job.video();
    assert_eq!(video.state(), State::Failed);
    assert!(
        video
            .fix()
            .unwrap()
            .starts_with("\"Studio picks the look\" is off")
    );
    assert!(!job.ran());
}

#[test]
fn a_failing_agent_leaves_the_video_failed_with_its_sentence() {
    let job = Job::new(true, &agent("echo 'Not logged in.' >&2\nexit 3"));
    let (ok, err) = job.run();
    assert!(!ok);
    assert!(job.ran());
    let says = "The agent CLI stopped with exit code 3 (Not logged in.)";
    assert!(err.starts_with(says), "{err}");
    let video = job.video();
    assert_eq!(video.state(), State::Failed);
    assert!(video.fix().unwrap().starts_with(says), "{:?}", video.fix());
}

#[test]
fn sigterm_cancels_a_hanging_agent_and_stops_its_child() {
    let job = Job::new(true, &agent("sleep 600 &\necho $! > ROOT/child\nwait"));
    let mut run = job.start();
    let pid_file = job.root.join("child");
    assert!(
        within(|| fs::read_to_string(&pid_file).is_ok_and(|p| p.ends_with('\n'))),
        "the agent never started its child"
    );
    let child: i32 = fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(alive(child));
    // SAFETY: a signal to the run-job this test started.
    unsafe { libc::kill(run.id() as i32, libc::SIGTERM) };
    let mut status = None;
    assert!(
        within(|| {
            status = run.try_wait().unwrap();
            status.is_some()
        }),
        "run-job didn't stop"
    );
    let out = run.wait_with_output().unwrap();
    assert!(!status.unwrap().success());
    assert_eq!(String::from_utf8_lossy(&out.stderr).trim(), "Cancelled.");
    assert_eq!(job.video().state(), State::Cancelled);
    assert!(within(|| !alive(child)), "the agent's child outlived it");
}

#[test]
fn a_recording_outside_the_jobs_in_folder_is_refused() {
    let job = Job::new(true, &agent(""));
    let outside = job.root.join("elsewhere.mov");
    fs::write(&outside, b"").unwrap();
    // Also through a link in in/ that leads out of it.
    let link = job.root.join("job/in/link.mov");
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    // And in/ itself, or a folder under it.
    let folder = job.root.join("job/in/sub");
    fs::create_dir(&folder).unwrap();
    for recording in [&outside, &link, &job.root.join("job/in"), &folder] {
        let brief = serde_json::json!({"line": "a short demo", "recording": recording,
            "length": {"min_s": 30.0, "max_s": 60.0}, "layout": "16:9"});
        fs::write(job.root.join("job/own/brief.json"), brief.to_string()).unwrap();
        let (ok, err) = job.run();
        assert!(!ok);
        assert!(err.starts_with("The brief's recording "), "{err}");
        assert!(err.trim_end().ends_with("so nothing was made."), "{err}");
        assert!(!job.root.join("job/video").exists());
        assert!(!job.ran());
    }
}

#[cfg(not(feature = "fake-ai"))]
#[test]
fn a_build_without_the_feature_has_no_fake_agent() {
    let out = Command::new(env!("CARGO_BIN_EXE_mockingbird-studio-server"))
        .arg("fake-agent")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).starts_with("usage: "));
}
