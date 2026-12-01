//! A small RTMP ingest on 127.0.0.1 for the tests: it answers the
//! handshake and the commands and keeps what it's sent. Each connection
//! follows rules chosen when it publishes, by its stream key.

#![allow(dead_code)]

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rustls::RootCertStore;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use studio_core::flv::{self, Amf, encode_all};
use studio_core::rtmp::{self, ChunkReader, chunk_message};

#[derive(Default, Clone, Copy)]
pub struct Rules {
    pub refuse: bool,
    /// Drop the connection after this many audio, video or data messages.
    pub cut_after: Option<usize>,
    /// Stop reading after this many, holding the connection open.
    pub stall_after: Option<usize>,
    /// Acknowledge the first message, then never send anything again.
    pub ack_once: bool,
    /// After deleteStream, send pings until the client goes, never closing.
    pub ping_forever: bool,
}

#[derive(Default)]
pub struct Got {
    /// The stream key it published under.
    pub key: String,
    pub commands: Vec<Vec<Amf>>,
    pub tags: Vec<(u8, u32, Vec<u8>)>,
    pub off_stream: usize,
    pub acks: usize,
    pub pongs: usize,
    pub cut_at: Option<Instant>,
    /// The connection has ended.
    pub done: bool,
}

pub fn reply<S: Write>(s: &mut S, kind: u8, payload: &[u8]) {
    let mut out = Vec::new();
    chunk_message(
        &mut out,
        if kind == rtmp::COMMAND { 3 } else { 2 },
        kind,
        0,
        0,
        payload,
        128,
    );
    let _ = s.write_all(&out).and_then(|_| s.flush());
}

fn info(level: &str, code: &str, description: &str) -> Amf {
    Amf::Object(vec![
        ("level".into(), Amf::str(level)),
        ("code".into(), Amf::str(code)),
        ("description".into(), Amf::str(description)),
    ])
}

/// Serves one connection into `got`, with the rules `rules` gives its
/// stream key.
pub fn serve<S: Read + Write>(mut s: S, rules: &dyn Fn(&str) -> Rules, got: &Mutex<Got>) {
    let mut c = vec![0u8; 1537];
    if s.read_exact(&mut c).is_err() {
        return;
    }
    assert_eq!(c[0], 3);
    let s1: Vec<u8> = (0..1536u32).map(|i| (i * 7) as u8).collect();
    let mut out = vec![3];
    out.extend_from_slice(&s1);
    out.extend_from_slice(&c[1..]);
    s.write_all(&out).unwrap();
    s.flush().unwrap();
    let mut c2 = vec![0u8; 1536];
    s.read_exact(&mut c2).unwrap();
    assert_eq!(c2, s1, "C2 echoes S1");

    let mut r = ChunkReader::default();
    let mut buf = vec![0u8; 64 * 1024];
    let mut rule = Rules::default();
    loop {
        let n = match s.read(&mut buf) {
            Ok(0) | Err(_) => return,
            Ok(n) => n,
        };
        r.push(&buf[..n]);
        while let Some(m) = r.message().unwrap() {
            let mut g = got.lock().unwrap();
            let p = &m.payload;
            match m.kind {
                rtmp::SET_CHUNK_SIZE => {
                    r.chunk = u32::from_be_bytes(p[..4].try_into().unwrap()) as usize
                }
                rtmp::ACK => g.acks += 1,
                rtmp::USER_CONTROL if p[..2] == [0, 7] => g.pongs += 1,
                rtmp::COMMAND => {
                    let cmd = Amf::decode_all(p).unwrap();
                    let txn = cmd[1].clone();
                    let result = |v: Vec<Amf>| {
                        let mut all = vec![Amf::str("_result"), txn.clone()];
                        all.extend(v);
                        encode_all(&all)
                    };
                    match cmd[0].as_str().unwrap() {
                        "connect" => {
                            // A small window, so the client has to acknowledge.
                            reply(&mut s, rtmp::WINDOW, &64u32.to_be_bytes());
                            reply(&mut s, rtmp::PEER_BANDWIDTH, &[0, 0x26, 0x25, 0xA0, 2]);
                            reply(&mut s, rtmp::USER_CONTROL, &[0, 6, 0, 0, 1, 2]);
                            let ok = info("status", "NetConnection.Connect.Success", "ok");
                            reply(&mut s, rtmp::COMMAND, &result(vec![Amf::Null, ok]));
                        }
                        "FCPublish" => {
                            let v = [Amf::str("onFCPublish"), Amf::Number(0.0), Amf::Null];
                            reply(&mut s, rtmp::COMMAND, &encode_all(&v));
                        }
                        "createStream" => {
                            let r = result(vec![Amf::Null, Amf::Number(1.0)]);
                            reply(&mut s, rtmp::COMMAND, &r);
                        }
                        "publish" => {
                            let key = cmd[3].as_str().unwrap_or_default().to_string();
                            drop(g);
                            rule = rules(&key);
                            g = got.lock().unwrap();
                            g.key = key.clone();
                            let i = if rule.refuse {
                                let d = format!("Stream key {key} is not valid");
                                info("error", "NetStream.Publish.BadName", &d)
                            } else {
                                info("status", "NetStream.Publish.Start", "publishing")
                            };
                            let v = [Amf::str("onStatus"), Amf::Number(0.0), Amf::Null, i];
                            reply(&mut s, rtmp::COMMAND, &encode_all(&v));
                        }
                        "deleteStream" if rule.ping_forever => {
                            g.commands.push(cmd);
                            drop(g);
                            let mut out = Vec::new();
                            let ping = [0, 6, 0, 0, 0, 1];
                            chunk_message(&mut out, 2, rtmp::USER_CONTROL, 0, 0, &ping, 128);
                            while s.write_all(&out).and_then(|_| s.flush()).is_ok() {
                                thread::sleep(Duration::from_millis(20));
                            }
                            return;
                        }
                        _ => {}
                    }
                    g.commands.push(cmd);
                }
                flv::AUDIO | flv::VIDEO | flv::SCRIPT => {
                    g.off_stream += (m.stream != 1) as usize;
                    g.tags.push((m.kind, m.time, m.payload));
                    let n = g.tags.len();
                    if rule.ack_once && n == 1 {
                        reply(&mut s, rtmp::ACK, &1000u32.to_be_bytes());
                    }
                    if Some(n) == rule.cut_after {
                        g.cut_at = Some(Instant::now());
                        return;
                    }
                    if Some(n) == rule.stall_after {
                        drop(g);
                        thread::sleep(Duration::from_secs(30));
                        return;
                    }
                }
                _ => {}
            }
        }
    }
}

/// An ingest for one connection, every key with the same rules.
pub fn server(rules: Rules) -> (String, JoinHandle<Got>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("rtmp://127.0.0.1:{}/live", l.local_addr().unwrap().port());
    let h = thread::spawn(move || {
        let (s, _) = l.accept().unwrap();
        s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        let got = Mutex::new(Got::default());
        serve(s, &|_| rules, &got);
        got.into_inner().unwrap()
    });
    (url, h)
}

pub fn tls_server() -> (String, RootCertStore, JoinHandle<Got>) {
    let made = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
    let cert = CertificateDer::from(made.cert.der().to_vec());
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(made.signing_key.serialize_der()));
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(vec![cert.clone()], key)
    .unwrap();
    let mut roots = RootCertStore::empty();
    roots.add(cert).unwrap();
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("rtmps://127.0.0.1:{}/live", l.local_addr().unwrap().port());
    let h = thread::spawn(move || {
        let (s, _) = l.accept().unwrap();
        s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        let conn = rustls::ServerConnection::new(Arc::new(config)).unwrap();
        let got = Mutex::new(Got::default());
        serve(
            rustls::StreamOwned::new(conn, s),
            &|_| Rules::default(),
            &got,
        );
        got.into_inner().unwrap()
    });
    (url, roots, h)
}

/// Every connection so far, oldest first.
pub type Conns = Arc<Mutex<Vec<Arc<Mutex<Got>>>>>;

/// An ingest that takes any number of connections. `rules` is given a
/// connection's stream key and how many connections that key made before.
pub fn ingest(rules: fn(&str, usize) -> Rules) -> (String, Conns) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("rtmp://127.0.0.1:{}/live", l.local_addr().unwrap().port());
    let conns: Conns = Arc::default();
    let all = conns.clone();
    thread::spawn(move || {
        for s in l.incoming() {
            let Ok(s) = s else { return };
            s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
            let got = Arc::new(Mutex::new(Got::default()));
            all.lock().unwrap().push(got.clone());
            let all = all.clone();
            thread::spawn(move || {
                let pick = |key: &str| {
                    let before = all
                        .lock()
                        .unwrap()
                        .iter()
                        .filter(|g| !Arc::ptr_eq(g, &got) && g.lock().unwrap().key == key)
                        .count();
                    rules(key, before)
                };
                serve(s, &pick, &got);
                got.lock().unwrap().done = true;
            });
        }
    });
    (url, conns)
}

/// The connections that published under `key`, oldest first.
pub fn of(conns: &Conns, key: &str) -> Vec<Arc<Mutex<Got>>> {
    conns
        .lock()
        .unwrap()
        .iter()
        .filter(|g| g.lock().unwrap().key == key)
        .cloned()
        .collect()
}
