//! Signing in to the owner's own YouTube channel: the browser, PKCE, a
//! loopback redirect on 127.0.0.1, the `youtube.upload` scope (and
//! `youtube.readonly` only when the user turns chat on), and the refresh
//! token in the macOS Keychain. No function here returns a token, prints one
//! or writes one to a file.
//!
//! Three variables exist for the tests, which touch neither Google nor the
//! Keychain. Only debug builds read them; a release build always uses
//! Google, `open` and the Keychain: `MOCKINGBIRD_STUDIO_GOOGLE` points the endpoints, and
//! the upload job's API host, at a server on 127.0.0.1, `MOCKINGBIRD_STUDIO_BROWSER` is run with the consent address
//! instead of `open`, and `MOCKINGBIRD_STUDIO_KEYCHAIN_DIR` keeps each item in
//! a file in that folder instead of the Keychain.

use std::fs::{self, File};
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::keychain;
use crate::project::Result;
use crate::store;

const AUTH: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const TOKEN: &str = "https://oauth2.googleapis.com/token";
const REVOKE: &str = "https://oauth2.googleapis.com/revoke";
/// Uploads and thumbnails. With the token address, the only hosts posting talks to.
const API: &str = "https://www.googleapis.com";
pub const SCOPE: &str = "https://www.googleapis.com/auth/youtube.upload";
/// Reading live chat. Asked for only when the user turns chat on.
pub const CHAT_SCOPE: &str = "https://www.googleapis.com/auth/youtube.readonly";
const WAIT: Duration = Duration::from_secs(5 * 60);

/// A `[[channel]]` in config.toml. Nothing secret: the token is in the Keychain.
#[derive(Serialize, Deserialize, Default, Debug, Clone)]
pub struct Channel {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The scopes Google granted at the last sign-in. Empty for a channel
    /// signed in before they were kept: upload only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scopes: Vec<String>,
}

impl Channel {
    pub fn chat(&self) -> bool {
        self.scopes.iter().any(|s| s == CHAT_SCOPE)
    }
}

/// What the Keychain holds under a label. No `Debug`, so it can't be logged
/// by accident.
#[derive(Serialize, Deserialize)]
struct Secret {
    client_id: String,
    client_secret: String,
    refresh_token: String,
}

/// A variable the tests set. A release build never reads one.
pub(crate) fn test_var(name: &str) -> Option<String> {
    #[cfg(debug_assertions)]
    {
        std::env::var(name).ok().filter(|v| !v.is_empty())
    }
    #[cfg(not(debug_assertions))]
    {
        let _ = name;
        None
    }
}

/// The test server on 127.0.0.1, in a debug build that names one.
fn test_google() -> Option<String> {
    test_var("MOCKINGBIRD_STUDIO_GOOGLE").filter(|b| b.starts_with("http://127.0.0.1:"))
}

/// Google's address, or the test server's.
fn endpoint(real: &str) -> String {
    match test_google() {
        Some(base) => format!("{base}/{}", real.rsplit('/').next().unwrap_or_default()),
        None => real.to_string(),
    }
}

/// YouTube's API host, or the test server.
pub(crate) fn api() -> String {
    test_google().unwrap_or_else(|| API.to_string())
}

pub(crate) fn check_label(label: &str) -> Result<()> {
    let ok = !label.is_empty()
        && label
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if ok {
        Ok(())
    } else {
        Err(format!("label {label:?} should be letters, digits, - or _"))
    }
}

fn save(label: &str, secret: &Secret) -> Result<()> {
    let bytes = serde_json::to_vec(secret).map_err(|e| e.to_string())?;
    keychain::save(keychain::TOKENS, label, &bytes)
}

fn load(label: &str) -> Result<Option<Secret>> {
    let Some(bytes) = keychain::load(keychain::TOKENS, label)? else {
        return Ok(None);
    };
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|_| format!("the Keychain item for {label} is not one this app wrote"))
}

fn delete(label: &str) -> Result<()> {
    keychain::delete(keychain::TOKENS, label)
}

/// An absolute path, or `~/` and the rest under HOME. Anything else is
/// refused: an MCP server's working folder is nobody's guess.
fn client_path(path: &str) -> Result<PathBuf> {
    if let Some(rest) = path.strip_prefix("~/") {
        let home = std::env::var_os("HOME").ok_or("HOME isn't set, so ~/ can't be expanded")?;
        Ok(PathBuf::from(home).join(rest))
    } else if Path::new(path).is_absolute() {
        Ok(PathBuf::from(path))
    } else {
        Err(format!(
            "client_file should be an absolute path or start with ~/, not {path:?}"
        ))
    }
}

/// The client id and secret from the JSON file Google gives for a Desktop
/// app client. Errors never quote the file.
fn read_client(path: &str) -> Result<(String, String)> {
    let path = &client_path(path)?.display().to_string();
    let text = fs::read_to_string(path).map_err(|e| format!("can't read {path}: {e}"))?;
    let v: Value = serde_json::from_str(&text).map_err(|_| format!("{path} is not a JSON file"))?;
    let c = &v["installed"];
    match (c["client_id"].as_str(), c["client_secret"].as_str()) {
        (Some(id), Some(secret)) => Ok((id.to_string(), secret.to_string())),
        _ => Err(format!(
            "{path} is not a Desktop app client's file. Make the OAuth client with the type Desktop app (docs/YOUTUBE.md)"
        )),
    }
}

fn random(n: usize) -> Result<String> {
    let mut bytes = vec![0; n];
    File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .map_err(|e| format!("can't read random bytes: {e}"))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

/// A form POST to Google. An error carries only Google's `error` fields,
/// never the body, which could hold a token.
fn post(url: &str, form: &[(&str, &str)]) -> Result<Value> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(30)))
        .build()
        .into();
    let mut resp = agent
        .post(endpoint(url))
        .send_form(form.iter().copied())
        .map_err(|e| format!("can't reach Google: {e}"))?;
    let status = resp.status();
    let body: Value = resp
        .body_mut()
        .read_to_string()
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null);
    if status.is_success() {
        Ok(body)
    } else {
        Err(format!(
            "Google answered {status}: {} {}",
            body["error"].as_str().unwrap_or_default(),
            body["error_description"].as_str().unwrap_or_default()
        )
        .trim_end()
        .to_string())
    }
}

fn open_browser(url: &str) -> Result<()> {
    // The address holds no secret: the PKCE challenge and the state only.
    eprintln!("Opening Google's sign-in page. If no browser opens, go to:\n{url}");
    let program = test_var("MOCKINGBIRD_STUDIO_BROWSER").unwrap_or_else(|| "open".into());
    let mut child = Command::new(&program)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("can't run {program}: {e}"))?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// Waits up to five minutes for the browser to come back with the code.
/// Requests without the right state are turned away and the wait goes on.
fn wait_for_code(listener: &TcpListener, state: &str) -> Result<String> {
    let io = |e: std::io::Error| format!("the sign-in listener failed: {e}");
    listener.set_nonblocking(true).map_err(io)?;
    let deadline = Instant::now() + WAIT;
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                if let Some(r) = answer(stream, state) {
                    return r;
                }
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                if Instant::now() > deadline {
                    return Err("no sign-in came back within five minutes".into());
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(e) => return Err(io(e)),
        }
    }
}

/// Reads a connection until a deadline: each read gets only the time left,
/// so a client sending a byte at a time can't hold the wait open.
struct Deadline<'a>(&'a TcpStream, Instant);

impl Read for Deadline<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let left = self.1.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(ErrorKind::TimedOut.into());
        }
        self.0.set_read_timeout(Some(left))?;
        self.0.read(buf)
    }
}

fn answer(mut stream: TcpStream, state: &str) -> Option<Result<String>> {
    stream.set_nonblocking(false).ok()?;
    // 5 s and 8 KiB for the whole request: a browser's GET is far smaller.
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut reader = BufReader::new(Deadline(&stream, deadline).take(8 * 1024));
    let mut first = String::new();
    reader.read_line(&mut first).ok()?;
    // Read the headers too, so closing doesn't reset the connection.
    let mut line = String::new();
    while reader.read_line(&mut line).is_ok_and(|n| n > 0) && line.trim_end() != "" {
        line.clear();
    }
    let target = first.split_whitespace().nth(1).unwrap_or_default();
    let query = target.split_once('?').map_or("", |(_, q)| q);
    let (mut code, mut got, mut error) = (None, None, None);
    for (k, v) in form_urlencoded::parse(query.as_bytes()) {
        match &*k {
            "code" => code = Some(v.into_owned()),
            "state" => got = Some(v.into_owned()),
            "error" => error = Some(v.into_owned()),
            _ => {}
        }
    }
    let (status, body, result) = match (got.as_deref() == Some(state), error, code) {
        (false, _, _) => (
            "404 Not Found",
            "Not the sign-in mockingbird-studio started.",
            None,
        ),
        (true, Some(e), _) => (
            "200 OK",
            "Not signed in. You can close this tab.",
            Some(Err(format!("Google didn't sign you in: {e}"))),
        ),
        (true, None, Some(c)) => (
            "200 OK",
            "Signed in. You can close this tab and go back to mockingbird-studio.",
            Some(Ok(c)),
        ),
        (true, None, None) => ("400 Bad Request", "No code came back.", None),
    };
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    result
}

/// `youtube_connect`: signs in through the browser and keeps the refresh
/// token in the Keychain under `label`. With `chat` it also asks to read the
/// channel. Without a client file it signs in again with the label's client.
pub fn connect(label: &str, client_file: Option<&str>, chat: bool) -> Result<Value> {
    check_label(label)?;
    let (client_id, client_secret) = match client_file {
        Some(f) => read_client(f)?,
        None => load(label)?
            .map(|s| (s.client_id, s.client_secret))
            .ok_or_else(|| format!("{label} isn't signed in yet, so give client_file"))?,
    };
    let scope = if chat {
        format!("{SCOPE} {CHAT_SCOPE}")
    } else {
        SCOPE.to_string()
    };
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| format!("can't listen: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let redirect = format!("http://127.0.0.1:{port}");
    let verifier = random(32)?;
    let state = random(16)?;
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let query = form_urlencoded::Serializer::new(String::new())
        .extend_pairs([
            ("client_id", client_id.as_str()),
            ("redirect_uri", &redirect),
            ("response_type", "code"),
            ("scope", &scope),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
            ("state", &state),
            // A refresh token comes back only with these two.
            ("access_type", "offline"),
            ("prompt", "consent"),
        ])
        .finish();
    open_browser(&format!("{}?{query}", endpoint(AUTH)))?;
    let code = wait_for_code(&listener, &state)?;
    let tokens = post(
        TOKEN,
        &[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("client_id", &client_id),
            ("client_secret", &client_secret),
            ("redirect_uri", &redirect),
            ("code_verifier", &verifier),
        ],
    )?;
    let granted: Vec<String> = tokens["scope"]
        .as_str()
        .unwrap_or_default()
        .split(' ')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    if !granted.iter().any(|s| s == SCOPE) {
        return Err("Google didn't grant the upload permission. Sign in again and allow it".into());
    }
    let refresh_token = tokens["refresh_token"]
        .as_str()
        .ok_or("Google sent no refresh token")?
        .to_string();
    let secret = Secret {
        client_id,
        client_secret,
        refresh_token,
    };
    // A label signing in again keeps its earlier sign-in if this one fails.
    // Its new token isn't revoked then: revoking ends the app's whole grant
    // on that account, the earlier token with it.
    let earlier = load(label).ok().flatten();
    let undo = |e: String| {
        match &earlier {
            Some(old) => {
                let _ = save(label, old);
            }
            None => {
                let _ = post(REVOKE, &[("token", &secret.refresh_token)]);
                let _ = delete(label);
            }
        }
        Err(e)
    };
    if let Err(e) = save(label, &secret) {
        return undo(e);
    }
    let listed = store::update_config(|c| {
        match c.channel.iter_mut().find(|ch| ch.label == label) {
            Some(ch) => ch.scopes = granted.clone(),
            None => c.channel.push(Channel {
                label: label.to_string(),
                scopes: granted.clone(),
                ..Channel::default()
            }),
        }
        Ok(())
    });
    // A token with no [[channel]] would be signed in but never listed, so
    // it doesn't stay.
    if let Err(e) = listed {
        return undo(e);
    }
    let can_chat = granted.iter().any(|s| s == CHAT_SCOPE);
    let mut out = json!({"label": label, "signed_in": true, "scopes": granted, "chat": can_chat});
    if chat && !can_chat {
        out["note"] = "Google didn't grant reading the channel, so chat stays off. Uploads work. Sign in again with chat and allow it to read chat".into();
    }
    Ok(out)
}

pub(crate) fn signed_in(label: &str) -> Result<bool> {
    Ok(load(label)?.is_some())
}

/// A fresh access token for `label`. It lives only in the caller's memory.
pub(crate) fn access_token(label: &str) -> Result<String> {
    let s = load(label)?
        .ok_or_else(|| format!("{label} isn't signed in. Sign in with youtube_connect"))?;
    let tokens = post(
        TOKEN,
        &[
            ("grant_type", "refresh_token"),
            ("refresh_token", &s.refresh_token),
            ("client_id", &s.client_id),
            ("client_secret", &s.client_secret),
        ],
    )
    .map_err(|e| {
        if e.contains("invalid_grant") {
            format!(
                "the sign-in for {label} has expired or was revoked ({e}). Sign in again with youtube_connect, then run the job again"
            )
        } else {
            e
        }
    })?;
    tokens["access_token"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| "Google sent no access token".into())
}

/// `youtube_status`: each channel's label, whether it has a token, whether
/// it may read chat, and its id and title once an upload has told the app.
pub fn status() -> Result<Value> {
    let config = store::read_config()?;
    let channels = config
        .channel
        .iter()
        .map(|c| {
            let mut entry =
                json!({"label": c.label, "id": c.id, "title": c.title, "chat": c.chat()});
            // One unreadable item doesn't hide the other channels.
            match load(&c.label) {
                Ok(s) => entry["signed_in"] = s.is_some().into(),
                Err(e) => {
                    entry["signed_in"] = false.into();
                    entry["error"] = e.into();
                }
            }
            entry
        })
        .collect::<Vec<_>>();
    Ok(json!({"channels": channels}))
}

/// `youtube_disconnect`: revokes the token at Google, deletes it, and takes
/// the label out of config.toml. It's deleted even when Google can't be
/// reached, and the label goes even when the token is already gone; the
/// reply says which happened.
pub fn disconnect(label: &str) -> Result<Value> {
    check_label(label)?;
    let secret = load(label)?;
    let listed = store::update_config(|c| {
        let before = c.channel.len();
        c.channel.retain(|ch| ch.label != label);
        Ok(c.channel.len() != before)
    })?;
    let Some(secret) = secret else {
        return if listed {
            Ok(json!({"label": label, "signed_in": false, "revoked": false,
                "note": "There was no token to revoke; the label is removed."}))
        } else {
            Err(format!("{label} isn't signed in"))
        };
    };
    let revoked = post(REVOKE, &[("token", &secret.refresh_token)]);
    delete(label)?;
    let mut out = json!({"label": label, "signed_in": false, "revoked": revoked.is_ok()});
    if let Err(e) = revoked {
        out["note"] = format!(
            "{e}. The token is deleted here; remove the app's access at myaccount.google.com/permissions"
        )
        .into();
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_plain_names() {
        assert!(check_label("main").is_ok());
        assert!(check_label("ai-news_2").is_ok());
        for bad in ["", "../x", "a b", "a/b"] {
            assert!(check_label(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_web_client_file_is_refused_without_quoting_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("client.json");
        fs::write(
            &path,
            r#"{"web":{"client_id":"id","client_secret":"hush"}}"#,
        )
        .unwrap();
        let e = read_client(path.to_str().unwrap()).unwrap_err();
        assert!(e.contains("Desktop app") && !e.contains("hush"), "{e}");
    }

    #[test]
    fn a_client_path_is_absolute_or_under_home() {
        let home = std::env::var("HOME").unwrap();
        assert_eq!(
            client_path("~/Downloads/c.json").unwrap(),
            Path::new(&home).join("Downloads/c.json")
        );
        assert_eq!(client_path("/a/c.json").unwrap(), Path::new("/a/c.json"));
        for bad in ["c.json", "./c.json", "~other/c.json"] {
            assert!(client_path(bad).is_err(), "{bad:?}");
        }
    }

    /// Writes, reads and deletes a real Keychain item.
    #[test]
    #[ignore = "touches the login Keychain"]
    fn the_keychain_round_trip() {
        let label = "studio-test-keychain";
        let s = Secret {
            client_id: "id".into(),
            client_secret: "secret".into(),
            refresh_token: "refresh".into(),
        };
        save(label, &s).unwrap();
        assert_eq!(load(label).unwrap().unwrap().refresh_token, "refresh");
        delete(label).unwrap();
        assert!(load(label).unwrap().is_none());
    }
}
