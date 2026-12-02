//! A publish-only RTMP client over TCP or TLS. Written from Adobe's public
//! RTMP specification (1.0, December 2012): the simple handshake (5.2),
//! chunking (5.3), the protocol control messages (5.4), the user control
//! messages (6.2) and the NetConnection and NetStream commands (7.2).
//!
//! The client connects, asks for a stream, publishes to it under the
//! stream key, then sends FLV tag bodies (`crate::flv`) as audio, video
//! and data messages. Every error names the platform and never holds the
//! key.

use std::collections::HashMap;
use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};

use crate::flv::{self, Amf, encode_all};
use crate::project::Result;

/// How long a read or a write may block before the connection counts as
/// dropped.
pub const TIMEOUT: Duration = Duration::from_secs(5);
/// A server that acknowledges what it's sent, then owes two windows'
/// worth and has sent nothing for this long, has dropped the connection
/// without saying so (issue #154).
pub const SILENT: Duration = Duration::from_secs(10);
/// The chunk size this client sends with.
const CHUNK: usize = 4096;
const HANDSHAKE: usize = 1536;

pub const SET_CHUNK_SIZE: u8 = 1;
pub const ACK: u8 = 3;
pub const USER_CONTROL: u8 = 4;
pub const WINDOW: u8 = 5;
pub const PEER_BANDWIDTH: u8 = 6;
pub const COMMAND_AMF3: u8 = 17;
pub const COMMAND: u8 = 20;

/// One whole RTMP message.
#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub kind: u8,
    pub stream: u32,
    pub time: u32,
    pub payload: Vec<u8>,
}

/// Splits a message into chunks. The first carries a full (type 0)
/// header, the rest a type 3 header, each with the extended timestamp
/// when the time doesn't fit in 24 bits. `csid` is 2 to 63.
pub fn chunk_message(
    out: &mut Vec<u8>,
    csid: u8,
    kind: u8,
    stream: u32,
    time: u32,
    payload: &[u8],
    chunk: usize,
) {
    let ext = time >= 0xFF_FFFF;
    out.push(csid & 0x3F);
    out.extend_from_slice(&time.min(0xFF_FFFF).to_be_bytes()[1..]);
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes()[1..]);
    out.push(kind);
    out.extend_from_slice(&stream.to_le_bytes());
    for (i, part) in payload.chunks(chunk).enumerate() {
        if i > 0 {
            out.push(0xC0 | (csid & 0x3F));
        }
        if ext {
            out.extend_from_slice(&time.to_be_bytes());
        }
        out.extend_from_slice(part);
    }
    if payload.is_empty() && ext {
        out.extend_from_slice(&time.to_be_bytes());
    }
}

#[derive(Default)]
struct Csid {
    time: u32,
    delta: u32,
    field: u32,
    len: usize,
    kind: u8,
    stream: u32,
    data: Vec<u8>,
}

/// Puts incoming chunks back together into messages. Bytes go in as they
/// arrive; a message comes out once all its chunks are in.
pub struct ChunkReader {
    buf: Vec<u8>,
    /// The peer's chunk size: 128 until it sends Set Chunk Size.
    pub chunk: usize,
    streams: HashMap<u32, Csid>,
}

impl Default for ChunkReader {
    fn default() -> Self {
        ChunkReader {
            buf: Vec::new(),
            chunk: 128,
            streams: HashMap::new(),
        }
    }
}

impl ChunkReader {
    pub fn push(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// The next whole message, or None until more bytes arrive.
    pub fn message(&mut self) -> Result<Option<Message>> {
        loop {
            let Some((used, done)) = self.chunk()? else {
                return Ok(None);
            };
            self.buf.drain(..used);
            if done.is_some() {
                return Ok(done);
            }
        }
    }

    /// Reads one chunk if all of it is in: the bytes it used, and the
    /// message it finished.
    fn chunk(&mut self) -> Result<Option<(usize, Option<Message>)>> {
        let b = &self.buf;
        let Some(&first) = b.first() else {
            return Ok(None);
        };
        let fmt = first >> 6;
        let (csid, mut p) = match first & 0x3F {
            0 if b.len() >= 2 => (64 + b[1] as u32, 2),
            1 if b.len() >= 3 => (64 + b[1] as u32 + 256 * b[2] as u32, 3),
            0 | 1 => return Ok(None),
            n => (n as u32, 1),
        };
        let hlen = [11, 7, 3, 0][fmt as usize];
        let Some(h) = b.get(p..p + hlen) else {
            return Ok(None);
        };
        p += hlen;
        let u24 = |i: usize| u32::from_be_bytes([0, h[i], h[i + 1], h[i + 2]]);
        let prev = self
            .streams
            .get(&csid)
            .map(|s| (s.field, s.len, s.kind, s.stream, s.data.len()));
        let prev = match (fmt, prev) {
            (0, p) => p.unwrap_or_default(),
            (_, Some(p)) => p,
            _ => return Err(format!("chunk stream {csid} starts without a full header")),
        };
        let field = if fmt < 3 { u24(0) } else { prev.0 };
        let (len, kind) = if fmt < 2 {
            (u24(3) as usize, h[6])
        } else {
            (prev.1, prev.2)
        };
        let stream = if fmt == 0 {
            u32::from_le_bytes(h[7..11].try_into().unwrap())
        } else {
            prev.3
        };
        let value = if field == 0xFF_FFFF {
            let Some(e) = b.get(p..p + 4) else {
                return Ok(None);
            };
            p += 4;
            u32::from_be_bytes(e.try_into().unwrap())
        } else {
            field
        };
        let have = if fmt == 3 { prev.4 } else { 0 };
        let n = len.saturating_sub(have).min(self.chunk);
        let Some(data) = b.get(p..p + n) else {
            return Ok(None);
        };
        let s = self.streams.entry(csid).or_default();
        match fmt {
            0 => s.time = value,
            1 | 2 => {
                s.delta = value;
                s.time = s.time.wrapping_add(value);
            }
            _ if have == 0 => s.time = s.time.wrapping_add(s.delta),
            _ => {}
        }
        (s.field, s.len, s.kind, s.stream) = (field, len, kind, stream);
        if fmt < 3 {
            s.data.clear();
        }
        s.data.extend_from_slice(data);
        let done = (s.data.len() >= len).then(|| Message {
            kind,
            stream,
            time: s.time,
            payload: std::mem::take(&mut s.data),
        });
        Ok(Some((p + n, done)))
    }
}

enum Conn {
    Plain(TcpStream),
    Tls(Box<StreamOwned<ClientConnection, TcpStream>>),
}

impl Read for Conn {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Conn::Plain(s) => s.read(buf),
            Conn::Tls(s) => s.read(buf),
        }
    }
}

impl Write for Conn {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            Conn::Plain(s) => s.write(buf),
            Conn::Tls(s) => s.write(buf),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Conn::Plain(s) => s.flush(),
            Conn::Tls(s) => s.flush(),
        }
    }
}

/// Where to publish, from an `rtmps://host[:port]/app` address.
struct Target {
    tls: bool,
    host: String,
    port: u16,
    app: String,
    tc_url: String,
}

/// Whether `url` is an address this client publishes to: `rtmps://`, or
/// plain `rtmp://` to 127.0.0.1 in a debug build. The error never quotes
/// it.
pub fn check(url: &str) -> Result<()> {
    parse(url).map(drop)
}

/// Errors here never quote the address: a user may have pasted the key
/// onto its end.
fn parse(url: &str) -> Result<Target> {
    let url = url.trim().trim_end_matches('/');
    let (tls, rest) = if let Some(r) = url.strip_prefix("rtmps://") {
        (true, r)
    } else if let Some(r) = url.strip_prefix("rtmp://") {
        (false, r)
    } else {
        return Err("the address doesn't start with rtmps://".into());
    };
    let (authority, app) = rest.split_once('/').unwrap_or((rest, ""));
    if app.is_empty() || authority.is_empty() {
        return Err("the address has no host or no application after it".into());
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h, p.parse().map_err(|_| "the address has a bad port")?),
        None => (authority, if tls { 443 } else { 1935 }),
    };
    // Plain RTMP would send the key unencrypted. Tests may use it to
    // this Mac.
    let allowed = tls || (cfg!(debug_assertions) && host == "127.0.0.1");
    if !allowed {
        return Err("plain rtmp:// would send the stream key unencrypted: use rtmps://".into());
    }
    Ok(Target {
        tls,
        host: host.into(),
        port,
        app: app.into(),
        tc_url: url.into(),
    })
}

fn dial(host: &str, port: u16) -> Result<TcpStream> {
    let addrs = (host, port)
        .to_socket_addrs()
        .map_err(|e| format!("couldn't find {host}: {e}"))?;
    let mut last = format!("couldn't find {host}");
    for a in addrs {
        match TcpStream::connect_timeout(&a, TIMEOUT) {
            Ok(s) => return Ok(s),
            Err(e) => last = format!("couldn't connect to {host}:{port}: {e}"),
        }
    }
    Err(last)
}

fn io_error(e: std::io::Error) -> String {
    match e.kind() {
        ErrorKind::WouldBlock | ErrorKind::TimedOut => {
            format!(
                "the server stopped answering for {} seconds",
                TIMEOUT.as_secs()
            )
        }
        ErrorKind::UnexpectedEof => "the server closed the connection".into(),
        _ => format!("the connection dropped: {e}"),
    }
}

/// How far the server's acknowledgement `ack` is behind the `sent` bytes.
/// Its count wraps at 4 GB. It's below zero from a server that counts the
/// handshake, which `sent` leaves out.
fn owed(sent: u64, ack: u32) -> i64 {
    (sent as u32).wrapping_sub(ack) as i32 as i64
}

/// The `code` of a command's info object. Never its `description`: a
/// server may quote the key there, whole, cut short or URL-encoded.
fn code(cmd: &[Amf]) -> &str {
    cmd.iter()
        .find_map(|v| v.get("code"))
        .and_then(Amf::as_str)
        .unwrap_or("no reason given")
}

fn level(cmd: &[Amf]) -> Option<&str> {
    cmd.iter()
        .find_map(|v| v.get("level"))
        .and_then(Amf::as_str)
}

/// A live publish to one platform.
pub struct Publisher {
    platform: String,
    tcp: TcpStream,
    conn: Conn,
    reader: ChunkReader,
    stream: u32,
    window: u32,
    received: u64,
    acked: u64,
    txn: f64,
    /// Bytes written since the handshake.
    sent: u64,
    /// The acknowledgement window this client asked the server for.
    asked: u32,
    /// The server's last acknowledgement: its count of bytes, and when.
    server_ack: Option<u32>,
    /// When the server last sent anything.
    heard: Instant,
}

impl Publisher {
    /// Connects to `url` and publishes under `key`, checking the server's
    /// certificate against Mozilla's roots.
    pub fn connect(platform: &str, url: &str, key: &str) -> Result<Publisher> {
        let mut roots = RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        Publisher::connect_with(platform, url, key, roots)
    }

    /// As `connect`, trusting `roots`.
    pub fn connect_with(
        platform: &str,
        url: &str,
        key: &str,
        roots: RootCertStore,
    ) -> Result<Publisher> {
        let scrub = |e: String| {
            let e = if key.is_empty() {
                e
            } else {
                e.replace(key, "[key]")
            };
            format!("{platform}: {e}")
        };
        let t = parse(url).map_err(scrub)?;
        let tcp = dial(&t.host, t.port).map_err(scrub)?;
        let mut p = Publisher::open(platform, tcp, &t, roots).map_err(scrub)?;
        p.start(&t, key).map_err(scrub)?;
        Ok(p)
    }

    fn open(platform: &str, tcp: TcpStream, t: &Target, roots: RootCertStore) -> Result<Self> {
        tcp.set_read_timeout(Some(TIMEOUT)).map_err(io_error)?;
        tcp.set_write_timeout(Some(TIMEOUT)).map_err(io_error)?;
        tcp.set_nodelay(true).map_err(io_error)?;
        let sock = tcp.try_clone().map_err(io_error)?;
        let conn = if t.tls {
            let config = ClientConfig::builder_with_provider(
                rustls::crypto::ring::default_provider().into(),
            )
            .with_safe_default_protocol_versions()
            .map_err(|e| e.to_string())?
            .with_root_certificates(roots)
            .with_no_client_auth();
            let name = ServerName::try_from(t.host.clone()).map_err(|e| e.to_string())?;
            let c = ClientConnection::new(Arc::new(config), name).map_err(|e| e.to_string())?;
            Conn::Tls(Box::new(StreamOwned::new(c, sock)))
        } else {
            Conn::Plain(sock)
        };
        Ok(Publisher {
            platform: platform.into(),
            tcp,
            conn,
            reader: ChunkReader::default(),
            stream: 0,
            window: 0,
            received: 0,
            acked: 0,
            txn: 0.0,
            sent: 0,
            asked: 0,
            server_ack: None,
            heard: Instant::now(),
        })
    }

    fn start(&mut self, t: &Target, key: &str) -> Result<()> {
        self.handshake()?;
        self.write(2, SET_CHUNK_SIZE, 0, 0, &(CHUNK as u32).to_be_bytes())?;
        let s = Amf::str;
        let txn = self.command(
            0,
            "connect",
            vec![Amf::Object(vec![
                ("app".into(), s(&t.app)),
                ("type".into(), s("nonprivate")),
                (
                    "flashVer".into(),
                    s("FMLE/3.0 (compatible; mockingbird-studio)"),
                ),
                ("tcUrl".into(), s(&t.tc_url)),
            ])],
        )?;
        self.reply(txn, "connection")?;
        self.command(0, "releaseStream", vec![Amf::Null, s(key)])?;
        self.command(0, "FCPublish", vec![Amf::Null, s(key)])?;
        let txn = self.command(0, "createStream", vec![Amf::Null])?;
        let r = self.reply(txn, "new stream")?;
        self.stream = r
            .get(3)
            .and_then(Amf::as_f64)
            .ok_or("the server gave no stream id")? as u32;
        let txn = self.command(self.stream, "publish", vec![Amf::Null, s(key), s("live")])?;
        self.wait(|cmd| {
            let name = cmd.first().and_then(Amf::as_str);
            let id = cmd.get(1).and_then(Amf::as_f64);
            if name == Some("onStatus") && code(cmd) == "NetStream.Publish.Start" {
                Some(Ok(()))
            } else if (name == Some("onStatus") && level(cmd) == Some("error"))
                || (name == Some("_error") && id == Some(txn))
            {
                Some(Err(format!("refused the stream key: {}", code(cmd))))
            } else {
                None
            }
        })
    }

    /// The simple handshake: C0 and C1, read S0 and S1, echo S1 as C2,
    /// read S2.
    fn handshake(&mut self) -> Result<()> {
        let mut x = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(1)
            | 1;
        let mut c = vec![3u8; 1];
        c.extend_from_slice(&[0; 8]);
        // The rest of C1 only has to be unique, not secret.
        for _ in 0..(HANDSHAKE - 8) / 8 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            c.extend_from_slice(&x.to_le_bytes());
        }
        self.conn.write_all(&c).map_err(io_error)?;
        self.conn.flush().map_err(io_error)?;
        let mut s = vec![0u8; 1 + HANDSHAKE];
        self.conn.read_exact(&mut s).map_err(io_error)?;
        if s[0] != 3 {
            return Err(format!("the server speaks RTMP version {}, not 3", s[0]));
        }
        self.conn.write_all(&s[1..]).map_err(io_error)?;
        self.conn.flush().map_err(io_error)?;
        self.conn
            .read_exact(&mut s[..HANDSHAKE])
            .map_err(io_error)?;
        Ok(())
    }

    fn write(&mut self, csid: u8, kind: u8, stream: u32, time: u32, payload: &[u8]) -> Result<()> {
        let mut out = Vec::with_capacity(payload.len() + 16 + payload.len() / CHUNK * 5);
        chunk_message(&mut out, csid, kind, stream, time, payload, CHUNK);
        self.conn.write_all(&out).map_err(io_error)?;
        self.sent += out.len() as u64;
        self.conn.flush().map_err(io_error)
    }

    /// Sends a command with the next transaction id and returns that id.
    fn command(&mut self, stream: u32, name: &str, args: Vec<Amf>) -> Result<f64> {
        self.txn += 1.0;
        let mut v = vec![Amf::str(name), Amf::Number(self.txn)];
        v.extend(args);
        self.write(3, COMMAND, stream, 0, &encode_all(&v))?;
        Ok(self.txn)
    }

    /// Waits for the `_result` of transaction `txn`.
    fn reply(&mut self, txn: f64, what: &str) -> Result<Vec<Amf>> {
        self.wait(|cmd| {
            let id = cmd.get(1).and_then(Amf::as_f64);
            match cmd.first().and_then(Amf::as_str) {
                Some("_result") if id == Some(txn) => Some(Ok(cmd.to_vec())),
                Some("_error") if id == Some(txn) => {
                    Some(Err(format!("refused the {what}: {}", code(cmd))))
                }
                _ => None,
            }
        })
    }

    /// Reads until `f` decides on a command.
    fn wait<T>(&mut self, mut f: impl FnMut(&[Amf]) -> Option<Result<T>>) -> Result<T> {
        let deadline = Instant::now() + 2 * TIMEOUT;
        loop {
            while let Some(m) = self.reader.message()? {
                if let Some(cmd) = self.handle(m)?
                    && let Some(r) = f(&cmd)
                {
                    return r;
                }
            }
            self.ack()?;
            if Instant::now() > deadline {
                return Err("the server didn't answer".into());
            }
            self.fill(true)?;
        }
    }

    /// Reads what has arrived: in blocking mode at least one read, else
    /// only what's there now.
    fn fill(&mut self, block: bool) -> Result<()> {
        let mut buf = [0u8; 16 * 1024];
        if !block {
            self.tcp.set_nonblocking(true).map_err(io_error)?;
        }
        let r = loop {
            match self.conn.read(&mut buf) {
                Ok(0) => break Err("the server closed the connection".to_string()),
                Ok(n) => {
                    self.received += n as u64;
                    self.heard = Instant::now();
                    self.reader.push(&buf[..n]);
                    if block {
                        break Ok(());
                    }
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if !block && e.kind() == ErrorKind::WouldBlock => break Ok(()),
                Err(e) => break Err(io_error(e)),
            }
        };
        if !block {
            self.tcp.set_nonblocking(false).map_err(io_error)?;
        }
        r
    }

    /// Answers a protocol control message, or hands back a command.
    fn handle(&mut self, m: Message) -> Result<Option<Vec<Amf>>> {
        let p = &m.payload;
        let word = p
            .get(..4)
            .map(|b| u32::from_be_bytes(b.try_into().unwrap()));
        match m.kind {
            SET_CHUNK_SIZE => {
                let n = word.ok_or("the server sent a bad chunk size")? & 0x7FFF_FFFF;
                self.reader.chunk = n.max(1) as usize;
            }
            WINDOW => self.window = word.unwrap_or(0),
            ACK => self.server_ack = word,
            PEER_BANDWIDTH => {
                if let Some(w) = word {
                    self.write(2, WINDOW, 0, 0, &w.to_be_bytes())?;
                    self.asked = w;
                }
            }
            // Ping request: answer with the same timestamp.
            USER_CONTROL if p.len() >= 6 && p[..2] == [0, 6] => {
                let mut pong = vec![0, 7];
                pong.extend_from_slice(&p[2..6]);
                self.write(2, USER_CONTROL, 0, 0, &pong)?;
            }
            COMMAND => return Amf::decode_all(p).map(Some),
            COMMAND_AMF3 if !p.is_empty() => return Amf::decode_all(&p[1..]).map(Some),
            _ => {}
        }
        Ok(None)
    }

    /// Acknowledges once a window's worth of bytes has come in.
    fn ack(&mut self) -> Result<()> {
        if self.window > 0 && self.received - self.acked >= self.window as u64 {
            self.acked = self.received;
            self.write(2, ACK, 0, 0, &(self.received as u32).to_be_bytes())?;
        }
        Ok(())
    }

    /// Sends one FLV tag body: `kind` is `flv::AUDIO`, `flv::VIDEO` or
    /// `flv::SCRIPT`, `time` its decode time in milliseconds. Then answers
    /// whatever the server sent meanwhile.
    pub fn send(&mut self, kind: u8, time: u32, body: &[u8]) -> Result<()> {
        let csid = match kind {
            flv::AUDIO => 4,
            flv::SCRIPT => 5,
            flv::VIDEO => 6,
            _ => return Err(format!("{}: tag type {kind} isn't sent", self.platform)),
        };
        self.write(csid, kind, self.stream, time, body)
            .and_then(|_| self.poll())
            .map_err(|e| format!("{}: {e}", self.platform))
    }

    fn poll(&mut self) -> Result<()> {
        self.fill(false)?;
        while let Some(m) = self.reader.message()? {
            if let Some(cmd) = self.handle(m)?
                && cmd.first().and_then(Amf::as_str) == Some("onStatus")
                && level(&cmd) == Some("error")
            {
                return Err(format!("the server stopped the stream: {}", code(&cmd)));
            }
        }
        self.ack()?;
        let owed = self.server_ack.map(|a| owed(self.sent, a));
        if owed.is_some_and(|o| self.asked > 0 && o > 2 * self.asked as i64)
            && self.heard.elapsed() > SILENT
        {
            return Err(format!(
                "the server has sent nothing for {} seconds",
                SILENT.as_secs()
            ));
        }
        Ok(())
    }

    /// Bytes sent since the handshake.
    pub fn sent(&self) -> u64 {
        self.sent
    }

    /// Unpublishes (deleteStream), closes the TLS session, and waits up
    /// to 2 seconds in all for the server to close its side, so it reads
    /// every byte that was sent.
    pub fn close(mut self) -> Result<()> {
        self.finish().map_err(|e| format!("{}: {e}", self.platform))
    }

    fn finish(&mut self) -> Result<()> {
        let id = self.stream as f64;
        self.command(0, "deleteStream", vec![Amf::Null, Amf::Number(id)])?;
        if let Conn::Tls(s) = &mut self.conn {
            s.conn.send_close_notify();
            s.flush().map_err(io_error)?;
        }
        let _ = self.tcp.shutdown(Shutdown::Write);
        // A server that keeps sending (pings, say) never closes: stop
        // waiting after 2 seconds all the same.
        let deadline = Instant::now() + Duration::from_secs(2);
        while let Some(left) = deadline.checked_duration_since(Instant::now())
            && !left.is_zero()
            && self.tcp.set_read_timeout(Some(left)).is_ok()
            && self.fill(true).is_ok()
        {}
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_that_counts_the_handshake_is_owed_nothing() {
        assert_eq!(owed(5000, 2000), 3000);
        assert_eq!(owed(5000, 5000 + 3073), -3073);
        // Its count has not wrapped yet; this one has.
        assert_eq!(owed((1 << 32) + 100, u32::MAX - 99), 200);
    }

    #[test]
    fn plain_rtmp_only_to_this_mac() {
        let e = parse("rtmp://a.rtmp.youtube.com/live2").err().unwrap();
        assert!(e.contains("rtmps://"), "{e}");
        assert!(parse("rtmp://127.0.0.1:1935/live").is_ok());
        assert!(parse("http://example.com/live").is_err());
        assert!(parse("rtmps://example.com").is_err());
        let t = parse("rtmps://a.rtmps.youtube.com/live2/").unwrap();
        assert_eq!(
            (t.tls, t.host.as_str(), t.port, t.app.as_str()),
            (true, "a.rtmps.youtube.com", 443, "live2")
        );
        assert_eq!(t.tc_url, "rtmps://a.rtmps.youtube.com/live2");
    }

    #[test]
    fn chunks_go_back_together() {
        let mut out = Vec::new();
        let big: Vec<u8> = (0..10_000u32).map(|i| i as u8).collect();
        chunk_message(&mut out, 6, 9, 1, 40, &big, 128);
        chunk_message(&mut out, 4, 8, 1, 0x0100_0000, &[1, 2, 3], 128);
        chunk_message(&mut out, 3, 20, 0, 0, &[], 128);
        let mut r = ChunkReader::default();
        // A byte at a time: a message only comes out whole.
        let mut got = Vec::new();
        for b in &out {
            r.push(&[*b]);
            while let Some(m) = r.message().unwrap() {
                got.push(m);
            }
        }
        assert_eq!(got.len(), 3);
        assert_eq!((got[0].kind, got[0].stream, got[0].time), (9, 1, 40));
        assert_eq!(got[0].payload, big);
        assert_eq!(
            (got[1].time, got[1].payload.as_slice()),
            (0x0100_0000, &[1, 2, 3][..])
        );
        assert!(got[2].payload.is_empty());
    }

    #[test]
    fn reads_compressed_headers() {
        // Type 0, then type 1 (new length, delta), type 2 (delta only) and
        // type 3 (same again) on chunk stream 70 (two-byte basic header).
        let mut b = vec![0x00, 6, 0, 0, 10, 0, 0, 2, 20, 1, 0, 0, 0, 7, 7];
        b.extend_from_slice(&[0x40, 6, 0, 0, 5, 0, 0, 1, 20, 9]);
        b.extend_from_slice(&[0x80, 6, 0, 0, 5, 8]);
        b.extend_from_slice(&[0xC0, 6, 6]);
        let mut r = ChunkReader::default();
        r.push(&b);
        let mut times = Vec::new();
        while let Some(m) = r.message().unwrap() {
            times.push((m.time, m.payload));
        }
        assert_eq!(
            times,
            vec![
                (10, vec![7, 7]),
                (15, vec![9]),
                (20, vec![8]),
                (25, vec![6])
            ]
        );
        let mut r = ChunkReader::default();
        r.push(&[0xC3, 1]);
        assert!(r.message().is_err());
    }
}
