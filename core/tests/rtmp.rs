//! The RTMP client against a small ingest server on 127.0.0.1 that answers
//! the handshake and the commands and keeps the tags it's sent. One
//! ignored test publishes to `ffmpeg -listen 1` instead.

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::Command;
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rustls::RootCertStore;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use studio_core::flv::{self, Amf, Metadata, encode_all};
use studio_core::rtmp::{self, ChunkReader, Publisher, chunk_message};

const KEY: &str = "abcd-SECRET-key-1234";

#[derive(Default, Clone, Copy)]
struct Rules {
    refuse: bool,
    /// Drop the connection after this many audio, video or data messages.
    cut_after: Option<usize>,
    /// After deleteStream, send pings until the client goes, never closing.
    ping_forever: bool,
}

#[derive(Default)]
struct Got {
    commands: Vec<Vec<Amf>>,
    tags: Vec<(u8, u32, Vec<u8>)>,
    off_stream: usize,
    acks: usize,
    pongs: usize,
    cut_at: Option<Instant>,
}

fn reply<S: Write>(s: &mut S, kind: u8, payload: &[u8]) {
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
    s.write_all(&out).unwrap();
    s.flush().unwrap();
}

fn info(level: &str, code: &str, description: &str) -> Amf {
    Amf::Object(vec![
        ("level".into(), Amf::str(level)),
        ("code".into(), Amf::str(code)),
        ("description".into(), Amf::str(description)),
    ])
}

fn serve<S: Read + Write>(mut s: S, rules: Rules) -> Got {
    let mut c = vec![0u8; 1537];
    s.read_exact(&mut c).unwrap();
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

    let mut got = Got::default();
    let mut r = ChunkReader::default();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = match s.read(&mut buf) {
            Ok(0) | Err(_) => return got,
            Ok(n) => n,
        };
        r.push(&buf[..n]);
        while let Some(m) = r.message().unwrap() {
            let p = &m.payload;
            match m.kind {
                rtmp::SET_CHUNK_SIZE => {
                    r.chunk = u32::from_be_bytes(p[..4].try_into().unwrap()) as usize
                }
                rtmp::ACK => got.acks += 1,
                rtmp::USER_CONTROL if p[..2] == [0, 7] => got.pongs += 1,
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
                            let i = if rules.refuse {
                                let d = format!("Stream key {KEY} is not valid");
                                info("error", "NetStream.Publish.BadName", &d)
                            } else {
                                info("status", "NetStream.Publish.Start", "publishing")
                            };
                            let v = [Amf::str("onStatus"), Amf::Number(0.0), Amf::Null, i];
                            reply(&mut s, rtmp::COMMAND, &encode_all(&v));
                        }
                        "deleteStream" if rules.ping_forever => {
                            got.commands.push(cmd);
                            let mut out = Vec::new();
                            let ping = [0, 6, 0, 0, 0, 1];
                            chunk_message(&mut out, 2, rtmp::USER_CONTROL, 0, 0, &ping, 128);
                            while s.write_all(&out).and_then(|_| s.flush()).is_ok() {
                                thread::sleep(Duration::from_millis(20));
                            }
                            return got;
                        }
                        _ => {}
                    }
                    got.commands.push(cmd);
                }
                flv::AUDIO | flv::VIDEO | flv::SCRIPT => {
                    got.off_stream += (m.stream != 1) as usize;
                    got.tags.push((m.kind, m.time, m.payload));
                    if Some(got.tags.len()) == rules.cut_after {
                        got.cut_at = Some(Instant::now());
                        return got;
                    }
                }
                _ => {}
            }
        }
    }
}

fn server(rules: Rules) -> (String, JoinHandle<Got>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("rtmp://127.0.0.1:{}/live", l.local_addr().unwrap().port());
    let h = thread::spawn(move || {
        let (s, _) = l.accept().unwrap();
        s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        serve(s, rules)
    });
    (url, h)
}

fn tls_server() -> (String, RootCertStore, JoinHandle<Got>) {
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
        serve(rustls::StreamOwned::new(conn, s), Rules::default())
    });
    (url, roots, h)
}

fn meta() -> Metadata {
    Metadata {
        width: 640,
        height: 360,
        fps: 30.0,
        video_kbps: 1500,
        audio_kbps: 128,
        sample_rate: 48000,
        stereo: false,
    }
}

/// Metadata, both sequence headers, then frames of many sizes: some fit
/// one chunk, some need several. The last has a time past 24 bits, which
/// needs the extended timestamp.
fn tags() -> Vec<(u8, u32, Vec<u8>)> {
    let mut t = vec![
        (flv::SCRIPT, 0, flv::metadata(&meta())),
        (
            flv::VIDEO,
            0,
            flv::avc_sequence_header(&[1, 0x64, 0, 0x1F, 0xFF]),
        ),
        (flv::AUDIO, 0, flv::aac_sequence_header(&[0x11, 0x90])),
    ];
    for i in 0..200u32 {
        let frame: Vec<u8> = (0..i * 97 % 20_000).map(|b| (b ^ i) as u8).collect();
        t.push((flv::VIDEO, i * 33, flv::avc_frame(i % 30 == 0, 66, &frame)));
        t.push((flv::AUDIO, i * 33 + 5, flv::aac_frame(&[i as u8; 300])));
    }
    t.push((
        flv::VIDEO,
        0x0100_0005,
        flv::avc_frame(false, 0, &[3; 9000]),
    ));
    t
}

#[test]
fn tags_arrive_whole_and_in_order() {
    let (url, srv) = server(Rules::default());
    let mut p = Publisher::connect("YouTube", &url, KEY).unwrap();
    let sent = tags();
    for (kind, time, body) in &sent {
        p.send(*kind, *time, body).unwrap();
    }
    p.close().unwrap();
    let got = srv.join().unwrap();
    assert!(got.tags == sent, "tags differ");
    assert_eq!(got.off_stream, 0, "every tag on the published stream");
    let names: Vec<&str> = got
        .commands
        .iter()
        .map(|c| c[0].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "connect",
            "releaseStream",
            "FCPublish",
            "createStream",
            "publish",
            "deleteStream"
        ]
    );
    assert_eq!(got.commands[0][2].get("app"), Some(&Amf::str("live")));
    assert_eq!(got.commands[4][3], Amf::str(KEY));
    assert_eq!(got.commands[5][3], Amf::Number(1.0));
    assert!(got.acks > 0, "acknowledged the server's bytes");
    assert_eq!(got.pongs, 1, "answered the ping");
}

#[test]
fn publishes_over_tls_with_a_certificate_made_here() {
    let (url, roots, srv) = tls_server();
    let mut p = Publisher::connect_with("YouTube", &url, KEY, roots).unwrap();
    let sent = tags();
    for (kind, time, body) in &sent {
        p.send(*kind, *time, body).unwrap();
    }
    p.close().unwrap();
    assert!(srv.join().unwrap().tags == sent, "tags differ");

    // Without the test's certificate, the server isn't trusted.
    let (url, _, srv) = tls_server();
    let e = Publisher::connect("YouTube", &url, KEY).err().unwrap();
    assert!(
        e.starts_with("YouTube: ") && e.contains("certificate"),
        "{e}"
    );
    let _ = srv.join();
}

#[test]
fn close_gives_up_on_a_server_that_never_stops_sending() {
    let (url, srv) = server(Rules {
        ping_forever: true,
        ..Rules::default()
    });
    let p = Publisher::connect("YouTube", &url, KEY).unwrap();
    let start = Instant::now();
    p.close().unwrap();
    let took = start.elapsed();
    assert!(took < Duration::from_secs(3), "{took:?}");
    let got = srv.join().unwrap();
    assert_eq!(got.commands.last().unwrap()[0], Amf::str("deleteStream"));
}

#[test]
fn a_refused_publish_names_the_platform_and_never_the_key() {
    let (url, srv) = server(Rules {
        refuse: true,
        ..Rules::default()
    });
    let e = Publisher::connect("YouTube", &url, KEY).err().unwrap();
    assert!(e.starts_with("YouTube: refused the stream key"), "{e}");
    assert!(e.ends_with("NetStream.Publish.BadName"), "{e}");
    assert!(!e.contains(KEY) && !e.contains("SECRET"), "{e}");
    srv.join().unwrap();
}

#[test]
fn a_cut_connection_errors_within_5_seconds() {
    let (url, srv) = server(Rules {
        cut_after: Some(10),
        ..Rules::default()
    });
    let mut p = Publisher::connect("YouTube", &url, KEY).unwrap();
    let frame = flv::avc_frame(false, 0, &[7; 1000]);
    let start = Instant::now();
    let mut time = 0;
    let e = loop {
        if let Err(e) = p.send(flv::VIDEO, time, &frame) {
            break e;
        }
        assert!(start.elapsed() < Duration::from_secs(30), "no error");
        time += 33;
        thread::sleep(Duration::from_millis(10));
    };
    let cut = srv.join().unwrap().cut_at.unwrap();
    assert!(
        cut.elapsed() < Duration::from_secs(5),
        "{:?}",
        cut.elapsed()
    );
    assert!(e.starts_with("YouTube: "), "{e}");
}

/// Rebuilds a tag ffmpeg wrote with `flv`'s functions.
fn rebuild(t: &flv::Tag) -> Vec<u8> {
    let b = &t.body;
    match (t.kind, b.get(1)) {
        (flv::VIDEO, Some(0)) => flv::avc_sequence_header(&b[5..]),
        (flv::VIDEO, Some(1)) => {
            let cts = i32::from_be_bytes([b[2], b[3], b[4], 0]) >> 8;
            flv::avc_frame(b[0] >> 4 == 1, cts, &b[5..])
        }
        (flv::AUDIO, Some(0)) => flv::aac_sequence_header(&b[2..]),
        (flv::AUDIO, Some(1)) => flv::aac_frame(&b[2..]),
        _ => b.clone(),
    }
}

#[test]
#[ignore = "needs ffmpeg; publishes for 20 seconds"]
fn publishes_to_ffmpeg_in_real_time() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("in.flv");
    let dst = dir.path().join("out.flv");
    let made = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=640x360:rate=30",
        ])
        .args([
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000",
            "-t",
            "20",
        ])
        .args([
            "-c:v", "libx264", "-preset", "veryfast", "-g", "60", "-pix_fmt", "yuv420p",
        ])
        .args(["-c:a", "aac", "-b:a", "128k", "-f", "flv"])
        .arg(&src)
        .status()
        .unwrap();
    assert!(made.success());

    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let url = format!("rtmp://127.0.0.1:{port}/live");
    let mut ffmpeg = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-listen", "1", "-i"])
        .arg(format!("{url}/{KEY}"))
        .args(["-c", "copy", "-f", "flv"])
        .arg(&dst)
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut p = loop {
        match Publisher::connect("ffmpeg", &url, KEY) {
            Ok(p) => break p,
            Err(e) if e.contains("couldn't connect") && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(100))
            }
            Err(e) => panic!("{e}"),
        }
    };

    let tags = flv::read_tags(&fs::read(&src).unwrap()).unwrap();
    p.send(flv::SCRIPT, 0, &flv::metadata(&meta())).unwrap();
    let start = Instant::now();
    for t in tags.iter().filter(|t| t.kind != flv::SCRIPT) {
        let body = rebuild(t);
        assert!(body == t.body, "flv rebuilt a tag differently");
        let at = start + Duration::from_millis(t.time.into());
        if let Some(wait) = at.checked_duration_since(Instant::now()) {
            thread::sleep(wait);
        }
        p.send(t.kind, t.time, &body).unwrap();
    }
    p.close().unwrap();
    println!("published {} tags in {:?}", tags.len(), start.elapsed());
    assert!(ffmpeg.wait().unwrap().success());

    let probe = Command::new("ffprobe")
        .args(["-v", "error", "-show_entries"])
        .args([
            "stream=codec_type,codec_name:format=duration",
            "-of",
            "json",
        ])
        .arg(&dst)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&probe.stdout);
    println!("{text}");
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    let streams: Vec<(&str, &str)> = v["streams"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            (
                s["codec_type"].as_str().unwrap(),
                s["codec_name"].as_str().unwrap(),
            )
        })
        .collect();
    assert!(streams.contains(&("video", "h264")), "{streams:?}");
    assert!(streams.contains(&("audio", "aac")), "{streams:?}");
    let length: f64 = v["format"]["duration"].as_str().unwrap().parse().unwrap();
    assert!((length - 20.0).abs() < 0.5, "{length}");
}
