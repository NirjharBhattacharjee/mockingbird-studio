//! `serve`: the HTTP API (docs/CLOUD.md, "The API"). Every route needs
//! `Authorization: Bearer <token>`. The log, on stderr, has the method, the
//! route, the status and the person's id, and never a token, a brief or a
//! file's content.

use std::fs;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Extension, MatchedPath, Path as Id, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use studio_harness::making::LookSetting;
use studio_harness::story::Brief;

use crate::conf;
use crate::store::Store;

/// The recording's extensions taken; it's saved as `in/recording.<ext>`.
const EXTENSIONS: &[&str] = &["mov", "mp4", "m4v", "mkv", "webm"];

struct Shared {
    store: Mutex<Store>,
    recording_mb: u64,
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
    });
    let routes = Router::new()
        .route("/v1/videos", get(list).post(create))
        .route("/v1/videos/{id}", get(status))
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
