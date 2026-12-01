//! The stream operations against a stand-in OBS: a WebSocket server on
//! 127.0.0.1 that speaks obs-websocket's hello, password check and the six
//! requests the app sends.

use std::fs;
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, Once};
use std::thread;
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use studio_core::ops::dispatch;
use studio_core::project::Via;
use tungstenite::protocol::CloseFrame;
use tungstenite::protocol::frame::coding::CloseCode;
use tungstenite::{Message, WebSocket};

const PASSWORD: &str = "hunter2-not-in-any-file";
const SALT: &str = "c2FsdA==";
const CHALLENGE: &str = "Y2hhbGxlbmdl";

#[derive(Default)]
struct State {
    recording: Option<Instant>,
    streaming: bool,
    dir: PathBuf,
    asked: Vec<String>,
}

type Shared = Arc<Mutex<State>>;

fn answer(ws: &mut WebSocket<TcpStream>, v: Value) {
    ws.send(Message::text(v.to_string())).unwrap();
}

fn serve(tcp: TcpStream, s: Shared) {
    let mut ws = tungstenite::accept(tcp).unwrap();
    answer(
        &mut ws,
        json!({"op": 0, "d": {"rpcVersion": 1, "authentication": {"challenge": CHALLENGE, "salt": SALT}}}),
    );
    let secret = STANDARD.encode(Sha256::digest(format!("{PASSWORD}{SALT}")));
    let good = STANDARD.encode(Sha256::digest(format!("{secret}{CHALLENGE}")));
    let Ok(Message::Text(t)) = ws.read() else {
        return;
    };
    let id: Value = serde_json::from_str(&t).unwrap();
    if id["d"]["authentication"] != good.as_str() {
        let _ = ws.close(Some(CloseFrame {
            code: CloseCode::from(4009),
            reason: "Authentication failed.".into(),
        }));
        while ws.read().is_ok() {}
        return;
    }
    answer(&mut ws, json!({"op": 2, "d": {"negotiatedRpcVersion": 1}}));
    while let Ok(m) = ws.read() {
        let Message::Text(t) = m else { continue };
        let r: Value = serde_json::from_str(&t).unwrap();
        let kind = r["d"]["requestType"].as_str().unwrap().to_string();
        let mut st = s.lock().unwrap();
        st.asked.push(kind.clone());
        let data = match kind.as_str() {
            "GetRecordStatus" => json!({
                "outputActive": st.recording.is_some(),
                "outputDuration": st.recording.map_or(0, |t| t.elapsed().as_millis() as u64),
            }),
            "GetStreamStatus" => json!({"outputActive": st.streaming}),
            "StartRecord" => {
                st.recording = Some(Instant::now());
                fs::write(st.dir.join("rec.mkv"), "frames").unwrap();
                json!({})
            }
            "StopRecord" => {
                st.recording = None;
                json!({"outputPath": st.dir.join("rec.mkv")})
            }
            "GetRecordDirectory" => json!({"recordDirectory": st.dir}),
            "GetVersion" => json!({"obsVersion": "31.0.2", "obsWebSocketVersion": "5.5.4"}),
            _ => panic!("unexpected request {kind}"),
        };
        drop(st);
        answer(
            &mut ws,
            json!({"op": 7, "d": {
                "requestType": kind,
                "requestId": r["d"]["requestId"],
                "requestStatus": {"result": true, "code": 100},
                "responseData": data,
            }}),
        );
    }
}

/// A stand-in OBS; its port.
fn fake(s: &Shared) -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let s = s.clone();
    thread::spawn(move || {
        for tcp in l.incoming().flatten() {
            let s = s.clone();
            thread::spawn(move || serve(tcp, s));
        }
    });
    port
}

/// A port nothing listens on.
fn dead_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn root() -> &'static Path {
    static ROOT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    ROOT.get_or_init(|| tempfile::tempdir().unwrap().keep())
}

fn settings_file() -> PathBuf {
    root().join("obs-websocket.json")
}

/// OBS's settings as the app reads them.
fn settings(port: u16, password: &str) {
    let v = json!({"server_enabled": true, "server_port": port, "auth_required": true, "server_password": password});
    fs::write(settings_file(), v.to_string()).unwrap();
}

/// One test at a time: they share the home, the live file and the settings.
fn setup() -> MutexGuard<'static, ()> {
    static ENV: Once = Once::new();
    static ONE: Mutex<()> = Mutex::new(());
    ENV.call_once(|| {
        // SAFETY: set once, before any test reads the environment.
        unsafe {
            std::env::set_var("MOCKINGBIRD_STUDIO_HOME", root().join("home"));
            std::env::set_var("MOCKINGBIRD_STUDIO_OBS", settings_file());
        }
    });
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

fn run(name: &str, args: Value, replies: &mut Vec<String>) -> Result<Value, String> {
    let r = dispatch(name, &args, Via::Cli);
    replies.push(format!("{r:?}"));
    r
}

/// A new stream's project, and a stand-in OBS whose recordings go in it.
fn stream(name: &str) -> (String, Shared) {
    let dir = root().join(name);
    dispatch(
        "project_new",
        &json!({"dir": dir, "title": "S", "workflow": "live"}),
        Via::Cli,
    )
    .unwrap();
    let rec = root().join(format!("{name}-recordings"));
    fs::create_dir_all(&rec).unwrap();
    let s = Arc::new(Mutex::new(State {
        dir: rec,
        ..State::default()
    }));
    settings(fake(&s), PASSWORD);
    (dir.to_str().unwrap().to_string(), s)
}

fn asked(s: &Shared) -> Vec<String> {
    s.lock().unwrap().asked.clone()
}

#[test]
fn stream_start_records_and_marks_get_timecodes() {
    let _one = setup();
    let mut r = vec![];
    let (d, s) = stream("timecodes");
    let v = run("stream_start", json!({"project": d}), &mut r).unwrap();
    assert_eq!(v["obs"]["recording"], true, "{v}");
    assert!(asked(&s).contains(&"StartRecord".to_string()));
    assert!(v["live"]["record_zero"].is_string());

    thread::sleep(Duration::from_millis(300));
    let m = run("mark", json!({"minutes": 3}), &mut r).unwrap();
    let tc = m["marker"]["timecode"].as_f64().unwrap();
    assert!((0.25..2.0).contains(&tc), "{m}");
    assert!(m.get("warning").is_none());

    // Case one: OBS still records, so stream_end stops it and takes its file.
    let v = run("stream_end", json!({"project": d}), &mut r).unwrap();
    assert_eq!(v["live"]["state"], "ended");
    let rec = s.lock().unwrap().dir.join("rec.mkv");
    assert_eq!(v["live"]["recording"], rec.to_str().unwrap());
    assert!(s.lock().unwrap().recording.is_none());
}

#[test]
fn a_wrong_password_or_no_obs_still_writes_the_marker() {
    let _one = setup();
    let mut r = vec![];
    let (d, s) = stream("no-obs");
    let port = fake(&s);
    settings(port, "wrong");
    let v = run("stream_start", json!({"project": d}), &mut r).unwrap();
    assert!(
        v["obs"]["error"].as_str().unwrap().contains("password"),
        "{v}"
    );
    assert!(v["live"]["record_zero"].is_null());
    let m = run("mark", json!({"minutes": 1}), &mut r).unwrap();
    assert!(m["marker"]["timecode"].is_null());
    assert!(m["warning"].as_str().unwrap().contains("password"), "{m}");

    settings(dead_port(), PASSWORD);
    let m = run("mark", json!({"minutes": 5}), &mut r).unwrap();
    assert!(m["marker"]["timecode"].is_null());
    assert!(
        m["warning"]
            .as_str()
            .unwrap()
            .contains("isn't running or can't be reached"),
        "{m}"
    );

    // stream_status never ends a stream on a guess.
    let v = run("stream_status", json!({}), &mut r).unwrap();
    assert_eq!(v["live"]["state"], "live");
    assert!(v["obs"]["error"].as_str().unwrap().contains("stays live"));

    // Case three: OBS doesn't answer, so the file is named by hand.
    let e = run("stream_end", json!({"project": d}), &mut r).unwrap_err();
    assert!(e.contains("give recording"), "{e}");
    let rec = root().join("by-hand.mkv");
    fs::write(&rec, "frames").unwrap();
    let v = run(
        "stream_end",
        json!({"project": d, "recording": rec}),
        &mut r,
    )
    .unwrap();
    assert_eq!(v["live"]["recording"], rec.to_str().unwrap());
    assert_eq!(v["markers"].as_array().unwrap().len(), 2);

    // The password is in no reply, and in no file the app wrote.
    for reply in &r {
        assert!(!reply.contains(PASSWORD), "{reply}");
    }
    let mut files = vec![root().join("home"), PathBuf::from(&d)];
    while let Some(p) = files.pop() {
        if p.is_dir() {
            files.extend(fs::read_dir(&p).unwrap().map(|e| e.unwrap().path()));
        } else if let Ok(text) = fs::read_to_string(&p) {
            assert!(!text.contains(PASSWORD), "{}", p.display());
        }
    }
}

#[test]
fn stream_end_refuses_a_broadcast_and_finds_a_stopped_recording() {
    let _one = setup();
    let mut r = vec![];
    let (d, s) = stream("stopped");
    run("stream_start", json!({"project": d}), &mut r).unwrap();

    s.lock().unwrap().streaming = true;
    let e = run("stream_end", json!({"project": d}), &mut r).unwrap_err();
    assert!(e.contains("broadcasting"), "{e}");
    assert!(!asked(&s).contains(&"StopRecord".to_string()));

    // Case two: OBS stopped both; the newest file in its folder is taken.
    {
        let mut st = s.lock().unwrap();
        st.streaming = false;
        st.recording = None;
    }
    let v = run("stream_end", json!({"project": d}), &mut r).unwrap();
    let rec = s.lock().unwrap().dir.join("rec.mkv");
    assert_eq!(v["live"]["recording"], rec.to_str().unwrap());
    assert!(asked(&s).contains(&"GetRecordDirectory".to_string()));
}

#[test]
fn stream_status_ends_the_stream_once_obs_stops_both() {
    let _one = setup();
    let mut r = vec![];
    let (d, s) = stream("status");
    run("stream_start", json!({"project": d}), &mut r).unwrap();
    s.lock().unwrap().streaming = true;

    let v = run("stream_status", json!({}), &mut r).unwrap();
    assert_eq!(v["live"]["state"], "live");
    assert_eq!(v["obs"]["recording"], true);
    assert_eq!(v["obs"]["streaming"], true);

    {
        let mut st = s.lock().unwrap();
        st.streaming = false;
        st.recording = None;
    }
    let v = run("stream_status", json!({"project": d}), &mut r).unwrap();
    assert_eq!(v["obs"]["ended"], true, "{v}");
    assert_eq!(
        v["obs"]["prep"]["kind"], "prep",
        "an end through OBS queues prep: {v}"
    );
    assert_eq!(v["live"]["state"], "ended");
    let rec = s.lock().unwrap().dir.join("rec.mkv");
    assert_eq!(v["live"]["recording"], rec.to_str().unwrap());
    let v = run("stream_status", json!({}), &mut r).unwrap();
    assert!(v["live"].is_null(), "{v}");
}

#[test]
fn a_file_is_never_taken_when_obs_never_recorded_this_stream() {
    let _one = setup();
    let mut r = vec![];
    let (d, s) = stream("unrelated");
    let port = fake(&s);
    // OBS refuses the password at the start, so no record_zero.
    settings(port, "wrong");
    run("stream_start", json!({"project": d}), &mut r).unwrap();
    // Now OBS answers, has stopped both, and a fresh file sits in its folder.
    settings(port, PASSWORD);
    fs::write(s.lock().unwrap().dir.join("screenshot.png"), "x").unwrap();

    let v = run("stream_status", json!({}), &mut r).unwrap();
    assert_eq!(v["live"]["state"], "live", "{v}");
    assert!(v["obs"]["warning"].is_string(), "{v}");
    let e = run("stream_end", json!({"project": d}), &mut r).unwrap_err();
    assert!(e.contains("give recording"), "{e}");

    let rec = root().join("unrelated-by-hand.mkv");
    fs::write(&rec, "frames").unwrap();
    run(
        "stream_end",
        json!({"project": d, "recording": rec}),
        &mut r,
    )
    .unwrap();
}

#[test]
fn obs_check_says_what_obs_is_doing_and_never_the_password() {
    let _one = setup();
    let mut r = vec![];
    let s = Arc::new(Mutex::new(State::default()));
    let port = fake(&s);
    settings(port, PASSWORD);
    let v = run("obs_check", json!({}), &mut r).unwrap();
    assert_eq!(v["reachable"], true, "{v}");
    assert_eq!(v["port"], port);
    assert_eq!(v["version"], "31.0.2");
    assert_eq!(v["recording"], false);
    assert_eq!(v["streaming"], false);

    {
        let mut st = s.lock().unwrap();
        st.recording = Some(Instant::now());
        st.streaming = true;
    }
    let v = run("obs_check", json!({}), &mut r).unwrap();
    assert_eq!(v["recording"], true, "{v}");
    assert_eq!(v["streaming"], true, "{v}");

    settings(port, "wrong");
    let v = run("obs_check", json!({}), &mut r).unwrap();
    assert_eq!(v["reachable"], false, "{v}");
    assert_eq!(v["port"], port);
    let e = v["error"].as_str().unwrap();
    assert!(e.contains("refused the password"), "{e}");

    let dead = dead_port();
    settings(dead, PASSWORD);
    let v = run("obs_check", json!({}), &mut r).unwrap();
    assert_eq!(v["reachable"], false, "{v}");
    assert_eq!(v["port"], dead);
    assert!(
        v["error"]
            .as_str()
            .unwrap()
            .contains("isn't running or can't be reached"),
        "{v}"
    );

    for reply in &r {
        assert!(!reply.contains(PASSWORD), "{reply}");
        assert!(!reply.contains("wrong"), "{reply}");
    }
}
