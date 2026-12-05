//! `serve` on a free port of 127.0.0.1, `user add` and the first routes. No
//! footage, no account, no network beyond 127.0.0.1.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use serde_json::{Value, json};

const BIN: &str = env!("CARGO_BIN_EXE_mockingbird-studio-server");

/// A server's home with a server.toml taking recordings up to 1 MB.
struct Home {
    _tmp: tempfile::TempDir,
    dir: PathBuf,
}

impl Home {
    fn new() -> Home {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        fs::write(
            dir.join("server.toml"),
            "[make]\nagent = [\"agent\"]\nplugin = \"/opt/mb\"\n[limits]\nrecording_mb = 1\n",
        )
        .unwrap();
        Home { _tmp: tmp, dir }
    }

    fn cmd(&self, args: &[&str]) -> Command {
        let mut c = Command::new(BIN);
        c.args(args).arg("--home").arg(&self.dir);
        c
    }

    /// Makes a person and returns their token.
    fn user(&self, name: &str) -> String {
        let out = self.cmd(&["user", "add", name]).output().unwrap();
        assert!(out.status.success(), "{out:?}");
        let said = String::from_utf8(out.stdout).unwrap();
        said.lines().last().unwrap().to_string()
    }

    fn serve_cmd(&self) -> Command {
        let mut c = self.cmd(&["serve", "--listen", "127.0.0.1:0"]);
        c.arg("--config").arg(self.dir.join("server.toml"));
        c.stdout(Stdio::piped()).stderr(Stdio::piped());
        c
    }

    fn serve(&self) -> Server {
        let mut child = self.serve_cmd().spawn().unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let addr = line
            .trim()
            .strip_prefix("Listening on http://")
            .unwrap_or_else(|| panic!("{line:?}"))
            .to_string();
        Server { child, addr }
    }

    /// The folders under videos/.
    fn folders(&self) -> usize {
        fs::read_dir(self.dir.join("videos")).map_or(0, |d| d.count())
    }
}

struct Server {
    child: Child,
    addr: String,
}

impl Server {
    fn call(
        &self,
        method: &str,
        path: &str,
        token: Option<&str>,
        body: Option<&Value>,
    ) -> (u16, Value) {
        let mut s = TcpStream::connect(&self.addr).unwrap();
        let body = body.map(Value::to_string).unwrap_or_default();
        let auth = token.map_or_else(String::new, |t| format!("Authorization: Bearer {t}\r\n"));
        write!(
            s,
            "{method} {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n{auth}Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            self.addr,
            body.len()
        )
        .unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        let status = out[9..12].parse().unwrap();
        let body = out.split_once("\r\n\r\n").unwrap().1;
        (status, serde_json::from_str(body).unwrap_or(Value::Null))
    }

    /// Stops it and returns its log.
    fn stop(mut self) -> String {
        self.child.kill().unwrap();
        let mut log = String::new();
        self.child
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut log)
            .unwrap();
        self.child.wait().unwrap();
        log
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn ask() -> Value {
    json!({
        "brief": {"line": "a short demo", "length": {"min_s": 30.0, "max_s": 60.0}, "layout": "16:9"},
        "asked_via": "window",
        "asked_at_ms": 1_764_900_000_000u64,
        "look": {"studio_picks": true, "at_ms": 1_764_800_000_000u64, "via": "window"},
        "recording": {"size": 1000, "sha256": "ab".repeat(32), "ext": "MOV"},
    })
}

fn error(body: &Value) -> &str {
    body["error"].as_str().unwrap_or_else(|| panic!("{body}"))
}

#[test]
fn create_list_and_status() {
    let home = Home::new();
    let ann = home.user("ann");
    let s = home.serve();
    let (code, made) = s.call("POST", "/v1/videos", Some(&ann), Some(&ask()));
    assert_eq!(code, 201, "{made}");
    let id = made["id"].as_str().unwrap();
    assert_eq!(id.len(), 32);
    assert!(id.bytes().all(|b| b.is_ascii_hexdigit()));

    let (code, list) = s.call("GET", "/v1/videos", Some(&ann), None);
    assert_eq!(code, 200);
    assert_eq!(list["videos"].as_array().unwrap().len(), 1);
    assert_eq!(list["videos"][0]["id"], id);

    let (code, video) = s.call("GET", &format!("/v1/videos/{id}"), Some(&ann), None);
    assert_eq!(code, 200);
    assert_eq!(video["state"], "uploading");
    assert_eq!(video["size"], 1000);

    // The brief's recording is named by the server, inside the video's own
    // folder.
    let folder = home.dir.join("videos").join(id);
    let own = folder.join("own");
    let brief: Value = serde_json::from_slice(&fs::read(own.join("brief.json")).unwrap()).unwrap();
    assert_eq!(
        Path::new(brief["recording"].as_str().unwrap()),
        folder.join("in").join("recording.mov")
    );
    assert_eq!(brief["line"], "a short demo");
    let look: Value = serde_json::from_slice(&fs::read(own.join("look.json")).unwrap()).unwrap();
    assert_eq!(look["studio_picks"], true);
    let asked: Value = serde_json::from_slice(&fs::read(own.join("asked.json")).unwrap()).unwrap();
    assert_eq!(asked["via"], "window");
    s.stop();
}

#[test]
fn no_token_and_a_wrong_token_get_401() {
    let home = Home::new();
    let ann = home.user("ann");
    let s = home.serve();
    let (_, made) = s.call("POST", "/v1/videos", Some(&ann), Some(&ask()));
    let one = format!("/v1/videos/{}", made["id"].as_str().unwrap());
    let wrong = "0".repeat(64);
    for token in [None, Some(wrong.as_str()), Some("")] {
        for (method, path, body) in [
            ("GET", "/v1/videos", None),
            ("POST", "/v1/videos", Some(ask())),
            ("GET", one.as_str(), None),
        ] {
            let (code, body) = s.call(method, path, token, body.as_ref());
            assert_eq!(code, 401, "{method} {path} {token:?}");
            assert!(error(&body).contains("Bearer"));
        }
    }
    assert_eq!(home.folders(), 1, "a refused create made nothing");
    s.stop();
}

#[test]
fn another_persons_video_is_the_same_404_as_a_made_up_one() {
    let home = Home::new();
    let ann = home.user("ann");
    let bob = home.user("bob");
    let s = home.serve();
    let (_, made) = s.call("POST", "/v1/videos", Some(&ann), Some(&ask()));
    let id = made["id"].as_str().unwrap();
    let theirs = s.call("GET", &format!("/v1/videos/{id}"), Some(&bob), None);
    let made_up = s.call(
        "GET",
        &format!("/v1/videos/{}", "f".repeat(32)),
        Some(&bob),
        None,
    );
    let nonsense = s.call("GET", "/v1/videos/..%2Fserver.db", Some(&bob), None);
    assert_eq!(theirs.0, 404);
    assert_eq!(theirs, made_up);
    assert_eq!(theirs, nonsense);
    let (_, list) = s.call("GET", "/v1/videos", Some(&bob), None);
    assert_eq!(list["videos"], json!([]));
    s.stop();
}

#[test]
fn a_bad_ask_is_refused_with_a_sentence_and_makes_nothing() {
    let home = Home::new();
    let ann = home.user("ann");
    let s = home.serve();
    let mut no_line = ask();
    no_line["brief"].as_object_mut().unwrap().remove("line");
    let mut empty_line = ask();
    empty_line["brief"]["line"] = json!(" ");
    let mut look_off = ask();
    look_off["look"]["studio_picks"] = json!(false);
    let mut too_big = ask();
    too_big["recording"]["size"] = json!(2 * 1024 * 1024);
    let mut odd_ext = ask();
    odd_ext["recording"]["ext"] = json!("../x");
    let mut no_look = ask();
    no_look.as_object_mut().unwrap().remove("look");
    for (bad, says) in [
        (no_line, "missing field `line`"),
        (empty_line, "its line is empty"),
        (look_off, "\"Studio picks the look\" is off"),
        (too_big, "over this server's limit of 1 MB"),
        (odd_ext, "isn't taken"),
        (no_look, "missing field `look`"),
    ] {
        let (code, body) = s.call("POST", "/v1/videos", Some(&ann), Some(&bad));
        assert_eq!(code, 400, "{body}");
        assert!(error(&body).contains(says), "{body}");
    }
    assert_eq!(home.folders(), 0);
    let (_, list) = s.call("GET", "/v1/videos", Some(&ann), None);
    assert_eq!(list["videos"], json!([]));
    s.stop();
}

#[test]
fn the_data_survives_a_restart_and_a_second_serve_is_refused() {
    let home = Home::new();
    let ann = home.user("ann");
    let s = home.serve();
    let (_, made) = s.call("POST", "/v1/videos", Some(&ann), Some(&ask()));
    let one = format!("/v1/videos/{}", made["id"].as_str().unwrap());

    let second = home.serve_cmd().output().unwrap();
    assert!(!second.status.success());
    assert!(
        String::from_utf8_lossy(&second.stderr).contains("Another serve is using"),
        "{second:?}"
    );

    let before = s.call("GET", &one, Some(&ann), None);
    s.stop();
    let s = home.serve();
    assert_eq!(s.call("GET", &one, Some(&ann), None), before);
    assert_eq!(before.0, 200);
    s.stop();
}

#[test]
fn the_token_is_nowhere_in_the_database_or_the_log() {
    let home = Home::new();
    let ann = home.user("ann");
    let s = home.serve();
    let (_, made) = s.call("POST", "/v1/videos", Some(&ann), Some(&ask()));
    let id = made["id"].as_str().unwrap().to_string();
    s.call("GET", "/v1/videos", Some(&ann), None);
    s.call("GET", &format!("/v1/videos/{id}"), Some(&ann), None);
    let log = s.stop();
    assert!(log.contains("POST /v1/videos 201 person="), "{log}");
    assert!(log.contains("GET /v1/videos/{id} 200 person="), "{log}");
    assert!(!log.contains(&ann));
    assert!(!log.contains("a short demo"), "no brief in the log");

    let raw: Vec<u8> = (0..ann.len() / 2)
        .map(|i| u8::from_str_radix(&ann[2 * i..2 * i + 2], 16).unwrap())
        .collect();
    let mut seen = 0;
    for entry in fs::read_dir(&home.dir).unwrap() {
        let path = entry.unwrap().path();
        if path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("server.db")
        {
            let bytes = fs::read(&path).unwrap();
            assert!(!contains(&bytes, ann.as_bytes()), "{}", path.display());
            assert!(!contains(&bytes, &raw), "{}", path.display());
            seen += 1;
        }
    }
    assert!(seen >= 1);
    // The files of the video hold no token either.
    for name in ["brief.json", "look.json", "asked.json"] {
        let bytes = fs::read(home.dir.join("videos").join(&id).join("own").join(name)).unwrap();
        assert!(!contains(&bytes, ann.as_bytes()));
    }
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

#[test]
fn serve_listens_only_on_127_0_0_1() {
    let home = Home::new();
    let out = home
        .cmd(&["serve", "--listen", "0.0.0.0:0"])
        .arg("--config")
        .arg(home.dir.join("server.toml"))
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("only on 127.0.0.1"));
}

#[test]
fn user_remove_takes_their_videos_and_their_token() {
    let home = Home::new();
    let ann = home.user("ann");
    let bob = home.user("bob");
    let s = home.serve();
    s.call("POST", "/v1/videos", Some(&ann), Some(&ask()));
    s.call("POST", "/v1/videos", Some(&bob), Some(&ask()));
    let out = home.cmd(&["user", "remove", "ann"]).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(home.folders(), 1);
    assert_eq!(s.call("GET", "/v1/videos", Some(&ann), None).0, 401);
    let (_, list) = s.call("GET", "/v1/videos", Some(&bob), None);
    assert_eq!(list["videos"].as_array().unwrap().len(), 1);
    s.stop();
}
