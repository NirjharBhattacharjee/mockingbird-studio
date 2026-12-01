//! OBS through its own WebSocket server (docs/LIVE.md, "OBS"): one blocking
//! connection per call, to 127.0.0.1 and never another host. The port and
//! the password come from OBS's own settings file each time. The password
//! is never stored, logged or returned.

use std::fs;
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use jiff::Timestamp;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tungstenite::{Message, WebSocket};

use crate::ops::Args;
use crate::project::{Result, Via};
use crate::youtube::test_var;

const HOST: &str = "127.0.0.1";
/// How long each step waits for OBS, so a mark never hangs.
const TIMEOUT: Duration = Duration::from_secs(2);
/// obs-websocket's close code for a wrong password.
const AUTH_FAILED: u16 = 4009;

/// obs-websocket's `config.json`. No Debug, so the password can't be
/// printed by accident.
#[derive(Deserialize)]
struct Settings {
    #[serde(default)]
    server_enabled: bool,
    server_port: u16,
    #[serde(default)]
    server_password: String,
}

/// OBS's settings file, or the test's in a debug build.
fn settings_file() -> PathBuf {
    test_var("MOCKINGBIRD_STUDIO_OBS")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(
                "Library/Application Support/obs-studio/plugin_config/obs-websocket/config.json",
            )
        })
}

fn settings() -> Result<Settings> {
    let path = settings_file();
    let text = fs::read_to_string(&path).map_err(|e| {
        format!(
            "can't read OBS's WebSocket settings in {}: {e}",
            path.display()
        )
    })?;
    // Only where it failed: serde's message can quote a value.
    let s: Settings = serde_json::from_str(&text).map_err(|e| {
        format!(
            "OBS's WebSocket settings in {} don't read, at line {} column {}",
            path.display(),
            e.line(),
            e.column()
        )
    })?;
    if !s.server_enabled {
        return Err(
            "OBS isn't running, or its WebSocket server is off: turn it on in OBS under Tools, WebSocket Server Settings"
                .into(),
        );
    }
    Ok(s)
}

/// obs-websocket's answer to the hello's challenge.
fn auth(password: &str, salt: &str, challenge: &str) -> String {
    let secret = STANDARD.encode(Sha256::digest(format!("{password}{salt}")));
    STANDARD.encode(Sha256::digest(format!("{secret}{challenge}")))
}

pub struct Obs {
    ws: WebSocket<TcpStream>,
    next: u64,
}

impl Obs {
    /// Connects and identifies, with the port and password in OBS's settings.
    pub fn connect() -> Result<Obs> {
        let s = settings()?;
        let mut obs = Obs::open(HOST, s.server_port)?;
        obs.identify(&s.server_password)?;
        Ok(obs)
    }

    fn open(host: &str, port: u16) -> Result<Obs> {
        if host != HOST {
            return Err(format!("OBS is reached on {HOST} only, not {host}"));
        }
        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        let down = |e: &dyn std::fmt::Display| {
            format!("OBS isn't running or can't be reached on {addr}: {e}")
        };
        let tcp = TcpStream::connect_timeout(&addr, TIMEOUT).map_err(|e| down(&e))?;
        tcp.set_read_timeout(Some(TIMEOUT)).map_err(|e| down(&e))?;
        tcp.set_write_timeout(Some(TIMEOUT)).map_err(|e| down(&e))?;
        let (ws, _) = tungstenite::client(format!("ws://{addr}"), tcp).map_err(|e| down(&e))?;
        Ok(Obs { ws, next: 1 })
    }

    fn send(&mut self, v: Value) -> Result<()> {
        self.ws
            .send(Message::text(v.to_string()))
            .map_err(|e| format!("OBS stopped answering: {e}"))
    }

    fn recv(&mut self) -> Result<Value> {
        loop {
            match self.ws.read() {
                Ok(Message::Text(t)) => {
                    return serde_json::from_str(&t).map_err(|e| format!("OBS sent bad JSON: {e}"));
                }
                Ok(Message::Close(Some(f))) if u16::from(f.code) == AUTH_FAILED => {
                    return Err("OBS refused the password in its own settings: check Tools, WebSocket Server Settings".into());
                }
                Ok(Message::Close(f)) => {
                    let why = f.map(|f| f.reason.to_string()).unwrap_or_default();
                    return Err(format!("OBS closed the connection: {why}"));
                }
                Ok(_) => {}
                Err(e) => return Err(format!("OBS stopped answering: {e}")),
            }
        }
    }

    fn identify(&mut self, password: &str) -> Result<()> {
        let hello = self.recv()?;
        if hello["op"] != 0 {
            return Err("OBS didn't say hello".into());
        }
        let mut d = json!({"rpcVersion": 1, "eventSubscriptions": 0});
        if let Some(a) = hello["d"].get("authentication") {
            let field = |k: &str| a[k].as_str().unwrap_or_default().to_string();
            d["authentication"] = json!(auth(password, &field("salt"), &field("challenge")));
        }
        self.send(json!({"op": 1, "d": d}))?;
        match self.recv()? {
            v if v["op"] == 2 => Ok(()),
            _ => Err("OBS didn't accept the connection".into()),
        }
    }

    /// One request with no data; its `responseData`.
    fn request(&mut self, kind: &str) -> Result<Value> {
        let id = self.next.to_string();
        self.next += 1;
        self.send(json!({"op": 6, "d": {"requestType": kind, "requestId": id}}))?;
        loop {
            let v = self.recv()?;
            if v["op"] != 7 || v["d"]["requestId"] != id.as_str() {
                continue;
            }
            let status = &v["d"]["requestStatus"];
            if status["result"] != true {
                let why = status["comment"].as_str().unwrap_or("no reason given");
                return Err(format!("OBS refused {kind}: {why}"));
            }
            return Ok(v["d"]["responseData"].clone());
        }
    }

    /// Whether OBS is recording, and the seconds recorded so far.
    pub fn record(&mut self) -> Result<(bool, f64)> {
        let d = self.request("GetRecordStatus")?;
        let ms = d["outputDuration"].as_f64().unwrap_or_default();
        Ok((d["outputActive"] == true, ms / 1000.0))
    }

    /// Whether OBS is broadcasting.
    pub fn streaming(&mut self) -> Result<bool> {
        Ok(self.request("GetStreamStatus")?["outputActive"] == true)
    }

    pub fn start_record(&mut self) -> Result<()> {
        self.request("StartRecord").map(drop)
    }

    /// Stops the recording; the file OBS wrote.
    pub fn stop_record(&mut self) -> Result<String> {
        self.request("StopRecord")?["outputPath"]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| "OBS stopped recording but didn't say where the file is".into())
    }

    pub fn record_dir(&mut self) -> Result<PathBuf> {
        self.request("GetRecordDirectory")?["recordDirectory"]
            .as_str()
            .map(PathBuf::from)
            .ok_or_else(|| "OBS didn't say where it records".into())
    }
}

/// `obs_check`: connects once and says what OBS is doing, or why it can't
/// be reached. The password stays out of the reply.
pub(crate) fn obs_check(_: &Args, _: Via) -> Result<Value> {
    let s = match settings() {
        Ok(s) => s,
        Err(e) => return Ok(json!({"reachable": false, "port": null, "error": e})),
    };
    let port = s.server_port;
    let check = || -> Result<Value> {
        let mut obs = Obs::open(HOST, port)?;
        obs.identify(&s.server_password)?;
        let version = obs.request("GetVersion")?["obsVersion"].clone();
        let (recording, _) = obs.record()?;
        let streaming = obs.streaming()?;
        Ok(json!({
            "reachable": true,
            "port": port,
            "version": version,
            "recording": recording,
            "streaming": streaming,
        }))
    };
    Ok(check().unwrap_or_else(|e| json!({"reachable": false, "port": port, "error": e})))
}

impl Drop for Obs {
    fn drop(&mut self) {
        let _ = self.ws.close(None);
        let _ = self.ws.flush();
    }
}

/// The newest file in `dir` changed since `since`: OBS's recording once it
/// has stopped.
pub fn newest(dir: &Path, since: Timestamp) -> Option<String> {
    fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            let at = Timestamp::try_from(m.modified().ok()?).ok()?;
            (m.is_file() && at >= since).then(|| (at, e.path()))
        })
        .max()
        .map(|(_, p)| p.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_answer_matches_obs_websockets_example() {
        // From obs-websocket's protocol document.
        assert_eq!(
            auth(
                "supersecretpassword",
                "lM1GncleQOaCu9lT1yeUZhFYnqhsLLP1G5lAGo3ixaI=",
                "+IxH4CnCiqpX1rM9scsNynZzbOe4KhDeYcTNS3PDaeY="
            ),
            "1Ct943GAT+6YQUUX47Ia/ncufilbe6+oD6lY+5kaCu4="
        );
    }

    #[test]
    fn another_host_is_refused() {
        for host in ["192.168.1.2", "localhost", "0.0.0.0", "obs.example.com"] {
            let e = Obs::open(host, 4455).err().unwrap();
            assert!(e.contains("127.0.0.1 only"), "{e}");
        }
    }
}
