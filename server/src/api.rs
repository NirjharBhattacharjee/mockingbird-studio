//! `serve`: the HTTP API (docs/CLOUD.md, "The API"). Every route needs
//! `Authorization: Bearer <token>`. The log, on stderr, has the method, the
//! route, the status and the person's id, and never a token, a brief or a
//! file's content.

use std::fs;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Extension, MatchedPath, Path as Id, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, put};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use studio_harness::making::{LookSetting, VIDEO};
use studio_harness::story::Brief;
use studio_harness::video::{ATTEMPTS, LOG, MIX, Video};

use crate::conf;
use crate::store::{FAILED, Store, UPLOADED, UPLOADING, Upload};

const MB: u64 = 1024 * 1024;

/// The recording's extensions taken; it's saved as `in/recording.<ext>`.
const EXTENSIONS: &[&str] = &["mov", "mp4", "m4v", "mkv", "webm"];

struct Shared {
    store: Mutex<Store>,
    recording_mb: u64,
    /// The most one request to a file route carries, in bytes.
    part: u64,
}

type App = Arc<Shared>;

impl Shared {
    /// The store. A handler that panicked holding it left nothing half
    /// written that SQLite didn't roll back, so the lock is taken anyway.
    fn store(&self) -> std::sync::MutexGuard<'_, Store> {
        self.store.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The person a request came from, as the gate found them.
#[derive(Clone, Copy)]
struct Me(i64);

/// Serves the API on `listen` until killed. Refuses a second `serve` on the
/// same home, and any address but `127.0.0.1`: jobs aren't wrapped yet.
pub fn serve(home: &Path, config: &Path, listen: &str) -> Result<(), String> {
    let c = conf::read(config)?;
    let addr: SocketAddr = listen
        .parse()
        .map_err(|_| format!("{listen} isn't an address, such as 127.0.0.1:8080."))?;
    if addr.ip() != Ipv4Addr::LOCALHOST {
        return Err(format!(
            "serve listens only on 127.0.0.1, not {}: a job isn't kept apart from the server yet.",
            addr.ip()
        ));
    }
    fs::create_dir_all(home)
        .map_err(|e| format!("Couldn't make the server's home {} ({e}).", home.display()))?;
    let lock = fs::File::create(home.join("serve.lock"))
        .map_err(|e| format!("Couldn't open {} ({e}).", home.join("serve.lock").display()))?;
    if lock.try_lock().is_err() {
        return Err(format!(
            "Another serve is using {}. Stop it first, or give this one another home.",
            home.display()
        ));
    }
    let store = Store::open(home)?;
    let app: App = Arc::new(Shared {
        store: Mutex::new(store),
        recording_mb: c.limits.recording_mb,
        part: c.limits.part_mb * MB,
    });
    let routes = Router::new()
        .route("/v1/videos", get(list).post(create))
        .route("/v1/videos/{id}", get(status))
        .route("/v1/videos/{id}/recording", put(recording))
        .route("/v1/videos/{id}/files/{*name}", get(file))
        .route_layer(middleware::from_fn_with_state(app.clone(), gate))
        .with_state(app);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .build()
        .map_err(|e| format!("Couldn't start the server ({e})."))?;
    rt.block_on(async {
        let listener = tokio::net::TcpListener::bind(addr)
            .await
            .map_err(|e| format!("Couldn't listen on {addr} ({e})."))?;
        let at = listener.local_addr().map_err(|e| e.to_string())?;
        println!("Listening on http://{at}");
        axum::serve(listener, routes)
            .await
            .map_err(|e| format!("The server stopped ({e})."))
    })?;
    drop(lock);
    Ok(())
}

/// `{"error": sentence}` with `status`.
fn refuse(status: StatusCode, sentence: impl Into<String>) -> Response {
    (status, axum::Json(json!({ "error": sentence.into() }))).into_response()
}

/// The same answer for another person's video and one that never was.
fn not_found() -> Response {
    refuse(
        StatusCode::NOT_FOUND,
        "There's no such video. Check its id with GET /v1/videos.",
    )
}

fn failed(e: String) -> Response {
    refuse(StatusCode::INTERNAL_SERVER_ERROR, e)
}

/// Checks the bearer token, then logs the request without it.
async fn gate(State(app): State<App>, mut req: Request, next: Next) -> Response {
    let route = req
        .extensions()
        .get::<MatchedPath>()
        .map_or_else(String::new, |m| m.as_str().to_string());
    let method = req.method().clone();
    let me = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .and_then(|token| app.store().user_of(token.trim()));
    let res = match me {
        Some(id) => {
            req.extensions_mut().insert(Me(id));
            next.run(req).await
        }
        None => refuse(
            StatusCode::UNAUTHORIZED,
            "Send your token as \"Authorization: Bearer <token>\". The server's operator gives it with `user add`.",
        ),
    };
    let who = me.map_or_else(|| "-".to_string(), |id| id.to_string());
    eprintln!("{method} {route} {} person={who}", res.status().as_u16());
    res
}

async fn list(State(app): State<App>, Extension(Me(me)): Extension<Me>) -> Response {
    match app.store().videos(me) {
        Ok(videos) => axum::Json(json!({ "videos": videos })).into_response(),
        Err(e) => failed(e),
    }
}

async fn status(
    State(app): State<App>,
    Extension(Me(me)): Extension<Me>,
    Id(id): Id<String>,
) -> Response {
    match app.store().video(me, &id) {
        Ok(Some(video)) => axum::Json(video).into_response(),
        Ok(None) => not_found(),
        Err(e) => failed(e),
    }
}

/// `POST /v1/videos`'s body.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ask {
    /// The harness's brief, without `recording`: the server names it.
    brief: Map<String, Value>,
    /// Where the person asked: the window, the command line or their MCP
    /// client, with their words when it was MCP.
    asked_via: String,
    #[serde(default)]
    asked_note: Option<String>,
    /// When they asked, in milliseconds since 1970, UTC.
    asked_at_ms: u64,
    /// Their "Studio picks the look" setting, as they saved it.
    look: LookSetting,
    recording: Recording,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Recording {
    size: u64,
    sha256: String,
    /// Its file's extension, such as "mov".
    ext: String,
}

async fn create(State(app): State<App>, Extension(Me(me)): Extension<Me>, body: Bytes) -> Response {
    let bad = |sentence: String| refuse(StatusCode::BAD_REQUEST, sentence);
    let ask: Ask = match serde_json::from_slice(&body) {
        Ok(ask) => ask,
        Err(e) => {
            return bad(format!(
                "The request can't be used ({e}). Send brief, asked_via, asked_at_ms, look and recording."
            ));
        }
    };
    match (ask.asked_via.as_str(), ask.asked_note.as_deref()) {
        ("window" | "cli", _) => {}
        ("mcp", Some(note)) if !note.trim().is_empty() => {}
        ("mcp", _) => {
            return bad("A video asked for over MCP needs asked_note: the person's words.".into());
        }
        (via, _) => {
            return bad(format!(
                "asked_via is {via:?}; send \"window\", \"cli\" or \"mcp\"."
            ));
        }
    }
    if !ask.look.studio_picks {
        return bad("\"Studio picks the look\" is off, and only you approve a video's look, so nothing was made. Switch it on in Studio's settings, then ask again.".into());
    }
    let r = &ask.recording;
    if r.size == 0 {
        return bad("The recording is empty. Send its size in bytes.".into());
    }
    if r.size > app.recording_mb.saturating_mul(1024 * 1024) {
        return bad(format!(
            "The recording is {} MB, over this server's limit of {} MB. Send a shorter one.",
            r.size.div_ceil(1024 * 1024),
            app.recording_mb
        ));
    }
    if r.sha256.len() != 64 || !r.sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return bad("The recording's sha256 should be 64 hex digits.".into());
    }
    let ext = r.ext.to_ascii_lowercase();
    if !EXTENSIONS.contains(&ext.as_str()) {
        return bad(format!(
            "A recording ending .{} isn't taken. Send one of: {}.",
            r.ext,
            EXTENSIONS.join(", ")
        ));
    }
    // The brief is checked before anything is made; its recording is
    // named once the video has an id.
    let mut brief = ask.brief;
    brief.insert("recording".into(), json!("/"));
    let mut brief: Brief = match serde_json::from_value(Value::Object(brief)) {
        Ok(brief) => brief,
        Err(e) => {
            return bad(format!(
                "The brief can't be used: {e}. Fix it, then ask again."
            ));
        }
    };
    if let Some(why) = brief.problem() {
        return bad(format!(
            "The brief can't be used: {why}. Fix it, then ask again."
        ));
    }
    let asked = json!({"via": ask.asked_via, "note": ask.asked_note, "at_ms": ask.asked_at_ms});
    let store = app.store();
    let made = store.add_video(me, r.size, &r.sha256.to_ascii_lowercase(), |folder| {
        brief.recording = folder.join("in").join(format!("recording.{ext}"));
        let own = folder.join("own");
        for (name, value) in [
            ("brief.json", json!(brief)),
            ("look.json", json!(ask.look)),
            ("asked.json", asked),
        ] {
            let bytes = serde_json::to_vec_pretty(&value).expect("plain data serialises");
            fs::write(own.join(name), bytes)
                .map_err(|e| format!("Couldn't save the video's {name} ({e})."))?;
        }
        Ok(())
    });
    match made {
        Ok(id) => (StatusCode::CREATED, axum::Json(json!({ "id": id }))).into_response(),
        Err(e) => failed(e),
    }
}

/// `308` with how much of the recording arrived, as YouTube's resumable
/// upload answers: `Range: bytes=0-<last>`, or no `Range` before any byte.
fn arrived(have: u64) -> Response {
    let mut res = StatusCode::PERMANENT_REDIRECT.into_response();
    if have > 0 {
        let range = format!("bytes=0-{}", have - 1);
        res.headers_mut()
            .insert(header::RANGE, range.parse().expect("ASCII"));
    }
    res
}

/// The recording's path, as the server wrote it into the brief.
fn recording_path(folder: &Path) -> Result<PathBuf, String> {
    let brief = fs::read(folder.join("own").join("brief.json"))
        .map_err(|e| format!("Couldn't read the video's brief ({e})."))?;
    let brief: Brief = serde_json::from_slice(&brief)
        .map_err(|e| format!("The video's brief can't be used ({e})."))?;
    Ok(brief.recording)
}

/// `PUT /v1/videos/{id}/recording`: one part, where the file ends. The
/// file's length on disk is how much arrived. Once it's all there it must
/// match the declared SHA-256, or the video fails.
async fn recording(
    State(app): State<App>,
    Extension(Me(me)): Extension<Me>,
    Id(id): Id<String>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let bad = |sentence: String| refuse(StatusCode::BAD_REQUEST, sentence);
    let found = app.store().upload(me, &id);
    let up = match found {
        Ok(Some(up)) => up,
        Ok(None) => return not_found(),
        Err(e) => return failed(e),
    };
    let folder = app.store().folder(&up.id);
    let path = match recording_path(&folder) {
        Ok(path) => path,
        Err(e) => return failed(e),
    };
    let Some((span, total)) = headers
        .get(header::CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("bytes "))
        .and_then(|v| v.split_once('/'))
    else {
        return bad("Send one part with \"Content-Range: bytes <first>-<last>/<size>\", or \"bytes */<size>\" to ask how much arrived.".into());
    };
    if total.parse::<u64>().ok() != Some(up.size) {
        return bad(format!(
            "This recording was declared as {} bytes, not {total}. Send the size given when the video was asked for.",
            up.size
        ));
    }
    if up.state != UPLOADING {
        return finished(&app.store(), me, &up);
    }
    let have = fs::metadata(&path).map_or(0, |m| m.len());
    if span == "*" {
        return arrived(have);
    }
    let Some((first, last)) = span
        .split_once('-')
        .and_then(|(a, b)| Some((a.parse::<u64>().ok()?, b.parse::<u64>().ok()?)))
    else {
        return bad(format!(
            "Content-Range \"bytes {span}/{total}\" can't be used. Send \"bytes <first>-<last>/{total}\"."
        ));
    };
    if first > last || last >= up.size {
        return bad(format!(
            "Bytes {first} to {last} aren't inside the {} declared, so none were kept.",
            up.size
        ));
    }
    let len = last - first + 1;
    if len > app.part {
        return bad(format!(
            "A part is at most {} MB here. Send this one in smaller parts.",
            app.part / MB
        ));
    }
    // A part must start where the file ends: anything else writes nothing
    // and is told where to go on.
    if first != have {
        return arrived(have);
    }
    let bytes = match axum::body::to_bytes(body, len as usize).await {
        Ok(b) if b.len() as u64 == len => b,
        _ => {
            return bad(format!(
                "The part didn't arrive as {len} bytes, so none of it was kept. Ask how much arrived with \"bytes */{}\".",
                up.size
            ));
        }
    };
    // No await from here on, so no other request touches the file
    // meanwhile; the store's lock is held to the end anyway.
    let store = app.store();
    match store.upload(me, &id) {
        Ok(Some(now)) if now.state == UPLOADING => {}
        Ok(Some(now)) => return finished(&store, me, &now),
        Ok(None) => return not_found(),
        Err(e) => return failed(e),
    }
    let have = fs::metadata(&path).map_or(0, |m| m.len());
    if first != have {
        return arrived(have);
    }
    let wrote = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .and_then(|mut f| {
            f.write_all(&bytes).inspect_err(|_| {
                // A part is kept whole or not at all.
                let _ = f.set_len(have);
            })
        });
    if let Err(e) = wrote {
        return failed(format!("Couldn't save the part ({e}). Send it again."));
    }
    if last + 1 < up.size {
        return arrived(last + 1);
    }
    // ponytail: hashed in the request, which holds up other requests for a
    // few seconds per GB; hash as parts arrive if recordings get big.
    let sum = fs::File::open(&path).and_then(|mut f| {
        let mut h = Sha256::new();
        io::copy(&mut f, &mut h)?;
        Ok(crate::store::hex(&h.finalize()))
    });
    let (state, failure) = match sum {
        Ok(sum) if sum == up.sha256 => (UPLOADED, None),
        Ok(_) => {
            let _ = fs::remove_file(&path);
            (
                FAILED,
                Some(
                    "The recording that arrived doesn't match the SHA-256 sent with it, so it was thrown away and nothing will be made. Ask for the video again.",
                ),
            )
        }
        Err(e) => return failed(format!("Couldn't read the recording back ({e}).")),
    };
    if let Err(e) = store.set_state(&up.id, state, failure) {
        return failed(e);
    }
    match failure {
        Some(why) => refuse(StatusCode::BAD_REQUEST, why),
        None => match store.video(me, &up.id) {
            Ok(Some(video)) => axum::Json(video).into_response(),
            Ok(None) => not_found(),
            Err(e) => failed(e),
        },
    }
}

/// The answer to a part for a video whose recording isn't being taken: its
/// status once it all arrived, or why it failed.
fn finished(store: &Store, me: i64, up: &Upload) -> Response {
    if let Some(why) = &up.failure {
        return refuse(StatusCode::CONFLICT, why.clone());
    }
    match store.video(me, &up.id) {
        Ok(Some(video)) => axum::Json(video).into_response(),
        Ok(None) => not_found(),
        Err(e) => failed(e),
    }
}

/// `GET /v1/videos/{id}/files/{name}`: `video`, `mix` or `log`, with
/// `Range: bytes=<first>-[<last>]`. One answer carries at most `[limits]
/// part_mb`; `Content-Range` says which bytes it holds.
async fn file(
    State(app): State<App>,
    Extension(Me(me)): Extension<Me>,
    Id((id, name)): Id<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let found = app.store().video(me, &id);
    match found {
        Ok(Some(_)) => {}
        Ok(None) => return not_found(),
        Err(e) => return failed(e),
    }
    let dir = app.store().folder(&id).join("video");
    // Only these names: nothing of the request goes into the path.
    let none_yet = || {
        refuse(
            StatusCode::NOT_FOUND,
            format!("The video has no {name} yet. Ask again once its status says it's made."),
        )
    };
    let path = match name.as_str() {
        "log" => dir.join(LOG),
        "mix" => dir.join(MIX),
        "video" => match Video::peek(&dir) {
            Ok(v) => dir.join(ATTEMPTS).join(v.on().to_string()).join(VIDEO),
            Err(_) => return none_yet(),
        },
        _ => return not_found(),
    };
    let Ok(mut f) = fs::File::open(&path) else {
        return none_yet();
    };
    let size = match f.metadata() {
        Ok(m) => m.len(),
        Err(e) => return failed(format!("Couldn't read the {name} ({e}).")),
    };
    let asked = headers.get(header::RANGE).map(|v| {
        v.to_str()
            .ok()
            .and_then(|v| v.strip_prefix("bytes="))
            .and_then(|v| v.split_once('-'))
            .and_then(|(a, b)| {
                let first = a.parse::<u64>().ok()?;
                let last = match b {
                    "" => u64::MAX,
                    b => b.parse::<u64>().ok()?,
                };
                (first <= last && first < size).then_some((first, last))
            })
    });
    let (first, last) = match asked {
        None => (0, u64::MAX),
        Some(Some(range)) => range,
        Some(None) => {
            let mut res = refuse(
                StatusCode::RANGE_NOT_SATISFIABLE,
                format!(
                    "The {name} is {size} bytes. Ask for \"Range: bytes=<first>-[<last>]\" inside them."
                ),
            );
            let all = format!("bytes */{size}");
            res.headers_mut()
                .insert(header::CONTENT_RANGE, all.parse().expect("ASCII"));
            return res;
        }
    };
    let len = (last.min(size.saturating_sub(1)) + 1)
        .saturating_sub(first)
        .min(app.part);
    let mut bytes = Vec::with_capacity(len as usize);
    if let Err(e) = f
        .seek(SeekFrom::Start(first))
        .and_then(|_| f.take(len).read_to_end(&mut bytes))
    {
        return failed(format!("Couldn't read the {name} ({e})."));
    }
    if asked.is_none() && len == size {
        return ([(header::ACCEPT_RANGES, "bytes")], bytes).into_response();
    }
    let range = format!("bytes {first}-{}/{size}", first + len - 1);
    (
        StatusCode::PARTIAL_CONTENT,
        [
            (header::ACCEPT_RANGES, "bytes".to_string()),
            (header::CONTENT_RANGE, range),
        ],
        bytes,
    )
        .into_response()
}
