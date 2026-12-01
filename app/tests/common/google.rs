//! A stand-in Google on 127.0.0.1 that speaks enough of the token
//! exchange, the resumable upload, `thumbnails.set`, `liveBroadcasts.list`
//! and `liveChatMessages.list`, for the upload, posting-panel and chat tests. Point `MOCKINGBIRD_STUDIO_GOOGLE` at its `base`.
// Not every test file that uses it reads every field.
#![allow(dead_code)]

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

pub const ACCESS: &str = "ya29.upload-access-token-never-shown";
pub const REFRESH: &str = "1//upload-refresh-token-never-shown";
/// More than one 8 MiB chunk, and not a multiple of 256 KiB.
pub const FILM: usize = (10 << 20) + 123;

#[derive(Default)]
pub struct Fake {
    // How this Google behaves.
    pub expired: bool,
    pub quota: bool,
    pub lock_private: bool,
    pub refuse_thumbnail: bool,
    pub break_once: bool,
    /// Every chunk is answered 308 with nothing taken.
    pub stall: bool,
    /// Made read-only once the film has all arrived, so the post row can't
    /// be written.
    pub lock_on_done: Option<PathBuf>,
    // What it saw.
    pub base: String,
    pub meta: Value,
    pub got: Vec<u8>,
    pub breaks: u32,
    pub thumbnail: Vec<u8>,
    pub paths: Vec<String>,
    pub inserts: u32,
    /// Content-Range of each PUT to an earlier job's session, `upload_id=old`.
    pub old: Vec<String>,
    // Live chat.
    /// The active broadcast's liveChatId; none is active without one.
    pub live_chat: Option<String>,
    /// `liveChatMessages.list`'s answers, one per call; then empty pages.
    pub chat_pages: Vec<Value>,
    pub chat_quota: bool,
    /// A second broadcast is live beside `live_chat`'s.
    pub two_broadcasts: bool,
}

struct Request {
    method: String,
    path: String,
    headers: HashMap<String, String>,
}

fn read_head(r: &mut BufReader<&TcpStream>) -> Request {
    let mut first = String::new();
    r.read_line(&mut first).unwrap();
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or_default().to_string();
    let path = parts.next().unwrap_or_default().to_string();
    let mut headers = HashMap::new();
    loop {
        let mut h = String::new();
        r.read_line(&mut h).unwrap();
        if h.trim().is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    Request {
        method,
        path,
        headers,
    }
}

fn reply(mut s: &TcpStream, status: &str, extra: &str, body: &str) {
    let _ = write!(
        s,
        "HTTP/1.1 {status}\r\n{extra}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

fn handle(s: TcpStream, fake: &Mutex<Fake>) {
    let mut r = BufReader::new(&s);
    let req = read_head(&mut r);
    let len: usize = req
        .headers
        .get("content-length")
        .map_or(0, |v| v.parse().unwrap());
    let mut f = fake.lock().unwrap();
    f.paths.push(format!("{} {}", req.method, req.path));
    let path = req.path.split('?').next().unwrap().to_string();
    if path != "/token" {
        assert_eq!(req.headers["authorization"], format!("Bearer {ACCESS}"));
    }
    // A chunk that breaks: half of it arrives, then the connection drops.
    if req.method == "PUT"
        && f.break_once
        && f.breaks == 0
        && !req.headers["content-range"].contains('*')
    {
        let mut half = vec![0; len / 2];
        r.read_exact(&mut half).unwrap();
        f.got.extend_from_slice(&half);
        f.breaks += 1;
        let _ = s.shutdown(Shutdown::Both);
        return;
    }
    let mut body = vec![0; len];
    r.read_exact(&mut body).unwrap();
    // An earlier job's session that never finished.
    if req.path.contains("upload_id=old") {
        f.old.push(req.headers["content-range"].clone());
        reply(&s, "308 Resume Incomplete", "", "");
        return;
    }
    match (req.method.as_str(), path.as_str()) {
        ("POST", "/token") => {
            let form: HashMap<String, String> =
                form_urlencoded::parse(&body).into_owned().collect();
            assert_eq!(form["grant_type"], "refresh_token");
            assert_eq!(form["refresh_token"], REFRESH);
            if f.expired {
                let e = json!({"error": "invalid_grant", "error_description": "Token has been expired or revoked."});
                reply(&s, "400 Bad Request", "", &e.to_string());
            } else {
                let t = json!({"access_token": ACCESS, "expires_in": 3599, "token_type": "Bearer"});
                reply(&s, "200 OK", "", &t.to_string());
            }
        }
        ("POST", "/upload/youtube/v3/videos") => {
            assert!(req.path.contains("uploadType=resumable"), "{}", req.path);
            assert_eq!(req.headers["x-upload-content-length"], FILM.to_string());
            if f.quota {
                let e = json!({"error": {"code": 403, "message": "The request cannot be completed because you have exceeded your quota.", "errors": [{"reason": "quotaExceeded", "domain": "youtube.quota"}]}});
                reply(&s, "403 Forbidden", "", &e.to_string());
                return;
            }
            f.inserts += 1;
            f.got.clear();
            f.meta = serde_json::from_slice(&body).unwrap();
            let at = format!(
                "Location: {}/upload/youtube/v3/videos?uploadType=resumable&upload_id=s1\r\n",
                f.base
            );
            reply(&s, "200 OK", &at, "");
        }
        ("PUT", "/upload/youtube/v3/videos") => {
            let range = req.headers["content-range"].clone();
            let (span, total) = range.trim_start_matches("bytes ").split_once('/').unwrap();
            assert_eq!(total, FILM.to_string());
            if span != "*" && !f.stall {
                let start: usize = span.split('-').next().unwrap().parse().unwrap();
                assert_eq!(start, f.got.len(), "a chunk starts where Google left off");
                f.got.extend_from_slice(&body);
                if f.got.len() == FILM
                    && let Some(dir) = f.lock_on_done.take()
                {
                    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o555)).unwrap();
                }
            }
            if f.got.len() == FILM {
                let asked = f.meta["status"]["privacyStatus"].as_str().unwrap();
                let set = if f.lock_private { "private" } else { asked };
                let v = json!({"id": "vid_123-A",
                    "snippet": {"channelId": "UCtest", "channelTitle": "Test channel"},
                    "status": {"privacyStatus": set}});
                reply(&s, "200 OK", "", &v.to_string());
            } else {
                let has = match f.got.len() {
                    0 => String::new(),
                    n => format!("Range: bytes=0-{}\r\n", n - 1),
                };
                reply(&s, "308 Resume Incomplete", &has, "");
            }
        }
        ("POST", "/upload/youtube/v3/thumbnails/set") => {
            assert!(req.path.contains("videoId=vid_123-A"), "{}", req.path);
            if f.refuse_thumbnail {
                let e = json!({"error": {"code": 403, "message": "The authenticated user doesn't have permissions to upload and set custom video thumbnails.", "errors": [{"reason": "forbidden"}]}});
                reply(&s, "403 Forbidden", "", &e.to_string());
            } else {
                f.thumbnail = body;
                reply(&s, "200 OK", "", "{}");
            }
        }
        ("GET", "/youtube/v3/liveBroadcasts") => {
            assert!(req.path.contains("broadcastStatus=active"), "{}", req.path);
            let mut items: Vec<Value> = f
                .live_chat
                .iter()
                .map(|c| json!({"id": "b1", "snippet": {"liveChatId": c}}))
                .collect();
            if f.two_broadcasts {
                items.push(json!({"id": "b2", "snippet": {"liveChatId": "other"}}));
            }
            reply(&s, "200 OK", "", &json!({ "items": items }).to_string());
        }
        ("GET", "/youtube/v3/liveChat/messages") => {
            let current = f
                .live_chat
                .as_ref()
                .is_some_and(|c| req.path.contains(&format!("liveChatId={c}&")));
            if !current {
                let e = json!({"error": {"code": 403, "message": "The live chat is no longer live.", "errors": [{"reason": "liveChatEnded"}]}});
                reply(&s, "403 Forbidden", "", &e.to_string());
            } else if f.chat_quota {
                let e = json!({"error": {"code": 403, "message": "The request cannot be completed because you have exceeded your quota.", "errors": [{"reason": "quotaExceeded"}]}});
                reply(&s, "403 Forbidden", "", &e.to_string());
            } else if f.chat_pages.is_empty() {
                let v = json!({"items": [], "pollingIntervalMillis": 1000});
                reply(&s, "200 OK", "", &v.to_string());
            } else {
                let v = f.chat_pages.remove(0);
                reply(&s, "200 OK", "", &v.to_string());
            }
        }
        _ => reply(&s, "404 Not Found", "", "{}"),
    }
}

/// A chat message as `liveChatMessages.list` gives it.
pub fn message(id: &str, author_id: &str, name: &str, text: &str) -> Value {
    json!({
        "id": id,
        "snippet": {"type": "textMessageEvent", "publishedAt": "2026-12-05T14:00:00Z", "displayMessage": text},
        "authorDetails": {"channelId": author_id, "displayName": name},
    })
}

pub fn film() -> Vec<u8> {
    (0..FILM).map(|i| (i * 7 % 251) as u8).collect()
}

/// Starts the fake on a free port, set up by `setup`.
pub fn serve(setup: impl FnOnce(&mut Fake)) -> Arc<Mutex<Fake>> {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut f = Fake {
        base: format!("http://{}", listener.local_addr().unwrap()),
        ..Fake::default()
    };
    setup(&mut f);
    let fake = Arc::new(Mutex::new(f));
    let fake2 = fake.clone();
    std::thread::spawn(move || {
        for s in listener.incoming() {
            handle(s.unwrap(), &fake2);
        }
    });
    fake
}
