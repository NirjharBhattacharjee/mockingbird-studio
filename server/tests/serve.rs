//! `serve` on a free port of 127.0.0.1, `user add` and the first routes. No
//! footage, no account, no network beyond 127.0.0.1.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use serde_json::{Value, json};

const BIN: &str = env!("CARGO_BIN_EXE_mockingbird-studio-server");

/// A server's home with a server.toml taking recordings up to 2 MB, in
/// parts of at most 1 MB.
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
            "[make]\nagent = [\"agent\"]\nplugin = \"/opt/mb\"\n[limits]\nrecording_mb = 2\npart_mb = 1\n",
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
        let body = body.map(Value::to_string).unwrap_or_default();
        let (status, _, body) = self.raw(
            method,
            path,
            token,
            "Content-Type: application/json\r\n",
            body.as_bytes(),
        );
        (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
    }

    /// Sends `body` after the `headers` lines; returns the status, the
    /// headers and the body. A body waits for `100 Continue`, so a request
    /// refused before its body is read gets its answer.
    fn raw(
        &self,
        method: &str,
        path: &str,
        token: Option<&str>,
        headers: &str,
        body: &[u8],
    ) -> (u16, String, Vec<u8>) {
        let expect = if body.is_empty() {
            headers.to_string()
        } else {
            format!("{headers}Expect: 100-continue\r\n")
        };
        let mut s = self.head(method, path, token, &expect, body.len());
        let mut out = vec![];
        if !body.is_empty() {
            let mut byte = [0];
            while !out.ends_with(b"\r\n\r\n") {
                s.read_exact(&mut byte).unwrap();
                out.push(byte[0]);
            }
            if out.starts_with(b"HTTP/1.1 100") {
                out.clear();
                s.write_all(body).unwrap();
            }
        }
        s.read_to_end(&mut out).unwrap();
        let at = out.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let head = String::from_utf8(out[..at].to_vec()).unwrap();
        let status = head[9..12].parse().unwrap();
        (status, head, out[at + 4..].to_vec())
    }

    /// A request's head, saying the body is `len` bytes long.
    fn head(
        &self,
        method: &str,
        path: &str,
        token: Option<&str>,
        headers: &str,
        len: usize,
    ) -> TcpStream {
        let mut s = TcpStream::connect(&self.addr).unwrap();
        let auth = token.map_or_else(String::new, |t| format!("Authorization: Bearer {t}\r\n"));
        write!(
            s,
            "{method} {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n{auth}{headers}Content-Length: {len}\r\n\r\n",
            self.addr,
        )
        .unwrap();
        s
    }

    /// Sends a part of the recording: bytes `first..` of `data` as `body`.
    fn part(&self, id: &str, token: &str, range: &str, body: &[u8]) -> (u16, String, Vec<u8>) {
        self.raw(
            "PUT",
            &format!("/v1/videos/{id}/recording"),
            Some(token),
            &format!("Content-Range: bytes {range}\r\n"),
            body,
        )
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
    too_big["recording"]["size"] = json!(3 * 1024 * 1024);
    let mut odd_ext = ask();
    odd_ext["recording"]["ext"] = json!("../x");
    let mut no_look = ask();
    no_look.as_object_mut().unwrap().remove("look");
    let mut odd_via = ask();
    odd_via["asked_via"] = json!("email");
    let mut mcp_no_note = ask();
    mcp_no_note["asked_via"] = json!("mcp");
    let mut mcp_blank_note = mcp_no_note.clone();
    mcp_blank_note["asked_note"] = json!("  ");
    for (bad, says) in [
        (no_line, "missing field `line`"),
        (empty_line, "its line is empty"),
        (look_off, "\"Studio picks the look\" is off"),
        (too_big, "over this server's limit of 2 MB"),
        (odd_ext, "isn't taken"),
        (no_look, "missing field `look`"),
        (odd_via, "send \"window\", \"cli\" or \"mcp\""),
        (mcp_no_note, "needs asked_note"),
        (mcp_blank_note, "needs asked_note"),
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

/// `n` bytes that don't repeat in any short stretch.
fn bytes(n: usize) -> Vec<u8> {
    let mut x: u32 = 2_463_534_242;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        })
        .collect()
}

fn sha256(data: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Asks for a video whose recording is `data`, with `sha` as its SHA-256.
fn create(s: &Server, token: &str, data: &[u8], sha: &str) -> String {
    let mut a = ask();
    a["recording"]["size"] = json!(data.len());
    a["recording"]["sha256"] = json!(sha);
    let (code, made) = s.call("POST", "/v1/videos", Some(token), Some(&a));
    assert_eq!(code, 201, "{made}");
    made["id"].as_str().unwrap().to_string()
}

/// The `Range` header of a `308`, or `None` when it has none.
fn range_of(head: &str) -> Option<&str> {
    head.lines().find_map(|l| {
        l.strip_prefix("range: ")
            .or_else(|| l.strip_prefix("Range: "))
    })
}

#[test]
fn an_upload_in_three_parts_broken_inside_one_resumes_byte_for_byte() {
    let home = Home::new();
    let ann = home.user("ann");
    let s = home.serve();
    let data = bytes(1_500_000);
    let id = create(&s, &ann, &data, &sha256(&data));
    let total = data.len();
    let ask_how_much = |s: &Server| {
        let (code, head, _) = s.part(&id, &ann, &format!("*/{total}"), b"");
        assert_eq!(code, 308, "{head}");
        range_of(&head).map(str::to_string)
    };
    assert_eq!(ask_how_much(&s), None, "nothing arrived yet");
    // More than a part may carry is refused before a byte is read, so
    // none is sent.
    let mut big = s.head(
        "PUT",
        &format!("/v1/videos/{id}/recording"),
        Some(&ann),
        &format!("Content-Range: bytes 0-1100000/{total}\r\n"),
        1_100_001,
    );
    let mut out = String::new();
    big.read_to_string(&mut out).unwrap();
    assert!(out.starts_with("HTTP/1.1 400"), "{out}");
    assert!(out.contains("at most 1 MB"), "{out}");

    let (code, head, _) = s.part(&id, &ann, &format!("0-499999/{total}"), &data[..500_000]);
    assert_eq!((code, range_of(&head)), (308, Some("bytes=0-499999")));
    // The second part's connection drops after 200,000 of its bytes.
    let mut cut = s.head(
        "PUT",
        &format!("/v1/videos/{id}/recording"),
        Some(&ann),
        &format!("Content-Range: bytes 500000-999999/{total}\r\n"),
        500_000,
    );
    cut.write_all(&data[500_000..700_000]).unwrap();
    cut.shutdown(std::net::Shutdown::Both).unwrap();
    drop(cut);
    assert_eq!(ask_how_much(&s).as_deref(), Some("bytes=0-499999"));
    let (code, head, _) = s.part(
        &id,
        &ann,
        &format!("500000-999999/{total}"),
        &data[500_000..1_000_000],
    );
    assert_eq!((code, range_of(&head)), (308, Some("bytes=0-999999")));
    // A part sent again, or past the end, writes nothing.
    for range in ["0-9/1500000", "1000001-1000010/1500000"] {
        let (code, head, _) = s.part(&id, &ann, range, &data[..10]);
        assert_eq!((code, range_of(&head)), (308, Some("bytes=0-999999")));
    }
    let (code, _, body) = s.part(
        &id,
        &ann,
        &format!("1000000-1499999/{total}"),
        &data[1_000_000..],
    );
    let video: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(code, 200, "{video}");
    assert_eq!(video["state"], "uploaded");
    let kept = home.dir.join("videos").join(&id).join("in/recording.mov");
    assert!(fs::read(&kept).unwrap() == data, "equal byte for byte");
    // Once it's all there, asking says so, and a part changes nothing.
    let (code, _, _) = s.part(&id, &ann, &format!("*/{total}"), b"");
    assert_eq!(code, 200);
    let (code, _, _) = s.part(&id, &ann, &format!("0-9/{total}"), &data[..10]);
    assert_eq!(code, 200);
    assert!(fs::read(&kept).unwrap() == data);
    s.stop();
}

#[test]
fn a_wrong_sha256_fails_the_video_with_a_sentence() {
    let home = Home::new();
    let ann = home.user("ann");
    let s = home.serve();
    let data = bytes(1000);
    let id = create(&s, &ann, &data, &sha256(b"something else"));
    let (code, _, body) = s.part(&id, &ann, "0-999/1000", &data);
    assert_eq!(code, 400);
    let said: Value = serde_json::from_slice(&body).unwrap();
    assert!(error(&said).contains("doesn't match the SHA-256"), "{said}");
    let (_, video) = s.call("GET", &format!("/v1/videos/{id}"), Some(&ann), None);
    assert_eq!(video["state"], "failed");
    assert_eq!(video["failure"], said["error"]);
    let kept = home.dir.join("videos").join(&id).join("in/recording.mov");
    assert!(!kept.exists(), "the wrong recording is thrown away");
    let (code, _, _) = s.part(&id, &ann, "0-999/1000", &data);
    assert_eq!(code, 409);
    assert!(!kept.exists());
    s.stop();
}

#[test]
fn more_bytes_than_declared_are_refused_and_write_nothing() {
    let home = Home::new();
    let ann = home.user("ann");
    let s = home.serve();
    let data = bytes(1000);
    let id = create(&s, &ann, &data, &sha256(&data));
    let long = bytes(1001);
    for (range, body, says) in [
        ("0-1000/1001", &long[..], "declared as 1000 bytes"),
        ("0-1000/1000", &long[..], "aren't inside the 1000 declared"),
        (
            "990-1009/1000",
            &long[..20],
            "aren't inside the 1000 declared",
        ),
        ("0-18446744073709551616/1000", &long[..], "can't be used"),
        ("9-0/1000", &long[..10], "aren't inside"),
        ("0-9/1000", &long[..11], "didn't arrive as 10 bytes"),
    ] {
        let (code, _, out) = s.part(&id, &ann, range, body);
        assert_eq!(code, 400, "{range}");
        assert!(String::from_utf8_lossy(&out).contains(says), "{range}");
    }
    let kept = home.dir.join("videos").join(&id).join("in/recording.mov");
    assert!(!kept.exists(), "nothing written");
    s.stop();
}

#[test]
fn another_persons_video_takes_no_part_and_gives_no_file() {
    let home = Home::new();
    let ann = home.user("ann");
    let bob = home.user("bob");
    let s = home.serve();
    let data = bytes(1000);
    let id = create(&s, &ann, &data, &sha256(&data));
    let log = home.dir.join("videos").join(&id).join("video/log.jsonl");
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    fs::write(&log, "{}\n").unwrap();
    let (_, _, made_up) = s.part(&"f".repeat(32), &bob, "0-999/1000", &data);
    for range in ["0-999/1000", "*/1000"] {
        let (code, _, body) = s.part(&id, &bob, range, &data);
        assert_eq!(code, 404);
        assert_eq!(body, made_up);
    }
    let (code, body) = s.call(
        "GET",
        &format!("/v1/videos/{id}/files/log"),
        Some(&bob),
        None,
    );
    assert_eq!(code, 404);
    assert_eq!(serde_json::to_vec(&body).unwrap(), made_up);
    let kept = home.dir.join("videos").join(&id).join("in/recording.mov");
    assert!(!kept.exists(), "nothing written");
    s.stop();
}

#[test]
fn a_download_resumed_mid_file_equals_the_file() {
    let home = Home::new();
    let ann = home.user("ann");
    let s = home.serve();
    let id = create(&s, &ann, b"x", &sha256(b"x"));
    let path = format!("/v1/videos/{id}/files/mix");
    let (code, _, _) = s.raw("GET", &path, Some(&ann), "", b"");
    assert_eq!(code, 404, "no mix yet");
    // Bigger than one answer's 1 MB.
    let mix = bytes(1_500_000);
    let dir = home.dir.join("videos").join(&id).join("video");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("mix.wav"), &mix).unwrap();

    let (code, head, first) = s.raw("GET", &path, Some(&ann), "", b"");
    assert_eq!(code, 206, "{head}");
    assert!(
        head.to_ascii_lowercase()
            .contains("content-range: bytes 0-1048575/1500000")
    );
    let (code, head, rest) = s.raw(
        "GET",
        &path,
        Some(&ann),
        &format!("Range: bytes={}-\r\n", first.len()),
        b"",
    );
    assert_eq!(code, 206, "{head}");
    assert!([first, rest].concat() == mix);

    let (code, _, middle) = s.raw("GET", &path, Some(&ann), "Range: bytes=10-19\r\n", b"");
    assert_eq!((code, &middle[..]), (206, &mix[10..20]));
    for bad in ["bytes=1500000-", "bytes=20-10", "bytes=-5", "lines=0-1"] {
        let (code, head, _) = s.raw("GET", &path, Some(&ann), &format!("Range: {bad}\r\n"), b"");
        assert_eq!(code, 416, "{bad}");
        assert!(
            head.to_ascii_lowercase()
                .contains("content-range: bytes */1500000")
        );
    }
    // A small file comes whole.
    fs::write(dir.join("log.jsonl"), b"{}\n").unwrap();
    let (code, _, log) = s.raw(
        "GET",
        &format!("/v1/videos/{id}/files/log"),
        Some(&ann),
        "",
        b"",
    );
    assert_eq!((code, &log[..]), (200, &b"{}\n"[..]));
    s.stop();
}

#[test]
fn a_name_outside_the_list_gets_404() {
    let home = Home::new();
    let ann = home.user("ann");
    let s = home.serve();
    let id = create(&s, &ann, b"x", &sha256(b"x"));
    let (_, made_up) = s.call("GET", "/v1/videos/nope", Some(&ann), None);
    for name in [
        "../../../server.db",
        "..%2F..%2F..%2Fserver.db",
        "%2e%2e%2f%2e%2e%2f%2e%2e%2fserver.db",
        "%252e%252e%252fserver.db",
        "..%5C..%5Cserver.db",
        "log/../../../../server.db",
        "own/brief.json",
        "LOG",
        "video.mp4",
        "frames/..",
    ] {
        let (code, body) = s.call(
            "GET",
            &format!("/v1/videos/{id}/files/{name}"),
            Some(&ann),
            None,
        );
        assert_eq!(code, 404, "{name}");
        assert_eq!(body, made_up, "{name}");
    }
    s.stop();
}
