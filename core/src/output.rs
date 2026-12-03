//! Sending the stream (docs/ENCODER.md, Send): one RTMP connection per
//! platform, each on its own thread with a queue of 3 seconds. A full
//! queue drops to the next keyframe and counts what it dropped, so a slow
//! platform never holds up the encoder or another platform. A connection
//! that drops is tried again after 1, 2, 4, 8, then every 15 seconds, and
//! starts again at a keyframe it asks the encoder for. A stream key
//! refused on the very first try with it is the end of that output.
//!
//! The key is in memory only. Errors come from `rtmp`, which names the
//! platform and never the key or the address.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use jiff::Timestamp;
use serde_json::{Value, json};

use crate::flv;
use crate::platform;
use crate::project::Result;
use crate::rtmp::{self, Publisher};
use crate::store;

/// How much an output holds while its connection is slow, in milliseconds.
pub const QUEUE_MS: u32 = 3000;
/// Seconds between tries: 1, 2, 4, 8, then 15 for as long as it's live.
const BACKOFF: [u64; 5] = [1, 2, 4, 8, 15];
/// A connection that held this long starts the waits over.
const HELD: Duration = Duration::from_secs(30);
/// How long closing goes on sending what's queued.
const DRAIN: Duration = Duration::from_secs(1);
/// How often a wait for the outputs to close reports.
const CLOSING_TICK: Duration = Duration::from_secs(1);

/// One FLV tag body for the connections, shared by every output it goes
/// to. `time` is milliseconds since the stream went live.
#[derive(Clone, Debug)]
pub struct Packet {
    pub kind: u8,
    pub time: u32,
    pub body: Arc<Vec<u8>>,
    /// A video keyframe: where a connection may start.
    pub key: bool,
}

impl Packet {
    pub fn new(kind: u8, time: u32, body: Vec<u8>, key: bool) -> Packet {
        Packet {
            kind,
            time,
            body: Arc::new(body),
            key,
        }
    }
}

/// Where one platform's stream goes.
pub struct Target {
    pub platform: String,
    pub url: String,
    pub key: String,
    pub layout: String,
    /// Its chat is read while it's connected.
    pub chat: bool,
    /// An encoder that died may have been sending here: its server can
    /// still hold that session and refuse the key for a while.
    pub restarted: bool,
}

/// Debug builds take `MOCKINGBIRD_STUDIO_INGEST`, an address on 127.0.0.1
/// that every platform is sent to instead of its own, for tests.
pub fn address(url: &str) -> String {
    crate::youtube::test_var("MOCKINGBIRD_STUDIO_INGEST")
        .filter(|u| on_this_mac(u))
        .unwrap_or_else(|| url.to_string())
}

fn on_this_mac(url: &str) -> bool {
    let rest = url
        .strip_prefix("rtmp://127.0.0.1")
        .or_else(|| url.strip_prefix("rtmps://127.0.0.1"));
    rest.is_some_and(|r| r.starts_with(':') || r.starts_with('/'))
}

#[derive(Default)]
struct Queue {
    packets: VecDeque<Packet>,
    /// Dropping everything until the next keyframe.
    skipping: bool,
    /// No keyframe yet: what comes before the first isn't counted as
    /// dropped, since it was never late.
    waiting: bool,
    /// What a new connection is sent first: the metadata and the
    /// sequence headers.
    head: Vec<Packet>,
    /// The URL and key the next try takes, set since the last one.
    next: Option<(String, String)>,
    /// The output has given up: it takes no other URL or key.
    over: bool,
    /// Closing: what's queued is sent until then.
    stop: Option<Instant>,
}

impl Queue {
    /// Adds a packet. Answers the video frames it dropped: past
    /// `QUEUE_MS`, all that's held, and from then every packet up to the
    /// next keyframe, so no frame is sent without the one it depends on.
    fn push(&mut self, p: Packet) -> u64 {
        let mut dropped = 0;
        if self
            .packets
            .front()
            .is_some_and(|f| p.time.saturating_sub(f.time) > QUEUE_MS)
        {
            dropped += self.clear();
        }
        if p.key {
            (self.skipping, self.waiting) = (false, false);
        }
        if self.skipping {
            return dropped + (p.kind == flv::VIDEO && !self.waiting) as u64;
        }
        self.packets.push_back(p);
        dropped
    }

    /// Drops what's held and skips to the next keyframe. Answers the video
    /// frames dropped.
    fn clear(&mut self) -> u64 {
        let n = self
            .packets
            .drain(..)
            .filter(|p| p.kind == flv::VIDEO)
            .count();
        self.skipping = true;
        n as u64
    }
}

struct State {
    state: &'static str,
    since: Option<Timestamp>,
    error: Option<String>,
}

struct Shared {
    queue: Mutex<Queue>,
    ready: Condvar,
    /// The output has just connected and wants a keyframe.
    want_key: AtomicBool,
    /// Video frames offered, and dropped.
    offered: AtomicU64,
    dropped: AtomicU64,
    sent: AtomicU64,
    state: Mutex<State>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Shared {
    fn set(&self, state: &'static str, error: Option<String>) {
        let mut s = lock(&self.state);
        if s.state != state {
            s.since = Some(Timestamp::now());
        }
        s.state = state;
        if error.is_some() || state == "live" {
            s.error = error;
        }
    }

    /// Waits up to `d`, or until there's a new URL or key to try; answers
    /// whether the output was stopped.
    fn sleep(&self, d: Duration) -> bool {
        let end = Instant::now() + d;
        let mut q = lock(&self.queue);
        while q.stop.is_none() && q.next.is_none() {
            let Some(left) = end.checked_duration_since(Instant::now()) else {
                break;
            };
            q = self
                .ready
                .wait_timeout(q, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        q.stop.is_some()
    }

    /// The next thing to send, the head first on a new connection, or
    /// None once stopped and what was queued is sent or out of time.
    fn next(&self, head_sent: &mut bool) -> Option<Vec<Packet>> {
        let mut q = lock(&self.queue);
        loop {
            if let Some(by) = q.stop
                && (q.packets.is_empty() || Instant::now() >= by)
            {
                if let (Some(a), Some(b)) = (q.packets.front(), q.packets.back()) {
                    // Sound and picture interleave: the last can be earlier.
                    let ms = b.time.abs_diff(a.time);
                    eprintln!("encoder: closing with {ms} ms unsent");
                }
                return None;
            }
            if let Some(p) = q.packets.pop_front() {
                if *head_sent {
                    return Some(vec![p]);
                }
                *head_sent = true;
                let mut all: Vec<Packet> = q
                    .head
                    .iter()
                    .map(|h| Packet {
                        time: p.time,
                        ..h.clone()
                    })
                    .collect();
                all.push(p);
                return Some(all);
            }
            q = self.ready.wait(q).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// Sends until the connection fails (its error) or the output stops
    /// (None), then unpublishes. Connected `again`, what was held while
    /// it was down is dropped, and it starts at the next keyframe; the
    /// first time, the queue already starts at one.
    fn publish(&self, t: &Target, mut p: Publisher, again: bool) -> Option<String> {
        if again {
            let dropped = lock(&self.queue).clear();
            self.dropped.fetch_add(dropped, Ordering::Relaxed);
        }
        self.want_key.store(true, Ordering::Relaxed);
        self.set("live", None);
        eprintln!("encoder: {} is live", t.platform);
        let (mut head_sent, mut counted) = (false, 0);
        while let Some(batch) = self.next(&mut head_sent) {
            for b in batch {
                if let Err(e) = p.send(b.kind, b.time, &b.body) {
                    return Some(e);
                }
                self.sent.fetch_add(p.sent() - counted, Ordering::Relaxed);
                counted = p.sent();
            }
        }
        if let Err(e) = p.close() {
            eprintln!("encoder: {e}");
        }
        None
    }
}

fn run(mut t: Target, s: Arc<Shared>) {
    let (mut tries, mut again) = (0, false);
    // No server can hold a session of ours under this URL and key, so a
    // refusal means a bad key. Not so after any try with them, or after an
    // encoder that died: the server may still hold the session of a
    // connection that dropped, or of a try it took and we gave up on.
    let mut fresh = !t.restarted;
    loop {
        let next = lock(&s.queue).next.take();
        if let Some((url, key)) = next
            && (url != t.url || key != t.key)
        {
            (t.url, t.key, tries, fresh) = (url, key, 0, true);
        }
        s.set(
            if tries == 0 {
                "connecting"
            } else {
                "reconnecting"
            },
            None,
        );
        let error = match Publisher::connect(&t.platform, &t.url, &t.key) {
            Err(e) if fresh && e.contains("refused the stream key") => {
                eprintln!("encoder: {e}");
                let mut q = lock(&s.queue);
                // One set during this try is tried instead of giving up.
                if q.next.is_some() {
                    continue;
                }
                q.over = true;
                q.clear();
                s.set("failed", Some(e));
                return;
            }
            Err(e) => e,
            Ok(p) => {
                let began = Instant::now();
                let r = s.publish(&t, p, again);
                again = true;
                if began.elapsed() >= HELD {
                    tries = 0;
                }
                match r {
                    Some(e) => e,
                    None => return,
                }
            }
        };
        fresh = false;
        eprintln!("encoder: {error}");
        s.set("reconnecting", Some(error));
        let wait = BACKOFF[tries.min(BACKOFF.len() - 1)];
        tries += 1;
        if s.sleep(Duration::from_secs(wait)) {
            return;
        }
    }
}

/// One platform's connection.
pub struct Output {
    pub platform: String,
    pub layout: String,
    chat: bool,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
    /// Bytes sent at the last `view`, and when.
    rate: Mutex<(u64, Instant)>,
}

impl Output {
    fn new(platform: &str, layout: &str, chat: bool, state: State) -> Output {
        Output {
            platform: platform.into(),
            layout: layout.into(),
            chat,
            shared: Arc::new(Shared {
                queue: Mutex::new(Queue {
                    skipping: true,
                    waiting: true,
                    ..Queue::default()
                }),
                ready: Condvar::new(),
                want_key: AtomicBool::new(false),
                offered: AtomicU64::new(0),
                dropped: AtomicU64::new(0),
                sent: AtomicU64::new(0),
                state: Mutex::new(state),
            }),
            thread: None,
            rate: Mutex::new((0, Instant::now())),
        }
    }

    /// Starts connecting on a thread of its own.
    pub fn start(t: Target) -> Output {
        if let Err(e) = rtmp::check(&t.url) {
            return Output::failed(&t.platform, &t.layout, &format!("{}: {e}", t.platform));
        }
        let first = State {
            state: "connecting",
            since: Some(Timestamp::now()),
            error: None,
        };
        let mut o = Output::new(&t.platform, &t.layout, t.chat, first);
        let s = o.shared.clone();
        o.thread = Some(std::thread::spawn(move || run(t, s)));
        o
    }

    /// An output that can't start, and why.
    pub fn failed(platform: &str, layout: &str, why: &str) -> Output {
        eprintln!("encoder: {why}");
        let state = State {
            state: "failed",
            since: Some(Timestamp::now()),
            error: Some(why.into()),
        };
        Output::new(platform, layout, false, state)
    }

    /// Whether it has failed and sends nothing more.
    pub fn ended(&self) -> bool {
        self.thread.as_ref().is_none_or(|t| t.is_finished())
    }

    /// Whether it lost its connection, or couldn't make one, and is
    /// trying again.
    pub fn reconnecting(&self) -> bool {
        lock(&self.shared.state).state == "reconnecting"
    }

    /// Has an output that's still trying take `t`'s URL and key, at once if
    /// it's waiting to try again; a live one, when its connection drops. Its
    /// layout stays. `t` comes back from an output that has given up, for a
    /// new one to take.
    pub fn retarget(&self, t: Target) -> Option<Target> {
        let mut q = lock(&self.shared.queue);
        if q.over || self.ended() {
            return Some(t);
        }
        q.next = Some((t.url, t.key));
        self.shared.ready.notify_all();
        None
    }

    /// Queues a packet; never waits on the connection.
    pub fn push(&self, p: Packet) {
        if self.ended() {
            return;
        }
        if p.kind == flv::VIDEO {
            self.shared.offered.fetch_add(1, Ordering::Relaxed);
        }
        let dropped = lock(&self.shared.queue).push(p);
        self.shared.dropped.fetch_add(dropped, Ordering::Relaxed);
        self.shared.ready.notify_all();
    }

    /// What each new connection is sent first.
    pub fn set_head(&self, head: Vec<Packet>) {
        lock(&self.shared.queue).head = head;
    }

    /// Whether it has connected since it was last asked, and so wants a
    /// keyframe.
    pub fn wants_key(&self) -> bool {
        self.shared.want_key.swap(false, Ordering::Relaxed)
    }

    pub fn live(&self) -> bool {
        lock(&self.shared.state).state == "live"
    }

    /// Whether this output's chat is read, and it's connected.
    pub fn chat_live(&self) -> bool {
        self.chat && self.live()
    }

    /// The status's line: state, bitrate since the last call, and the
    /// share of video frames dropped.
    pub fn view(&self) -> Value {
        let sent = self.shared.sent.load(Ordering::Relaxed);
        let mut rate = lock(&self.rate);
        let secs = rate.1.elapsed().as_secs_f64().max(0.001);
        let kbps = ((sent - rate.0) as f64 * 8.0 / 1000.0 / secs).round();
        *rate = (sent, Instant::now());
        let offered = self.shared.offered.load(Ordering::Relaxed).max(1);
        let dropped = self.shared.dropped.load(Ordering::Relaxed);
        let s = lock(&self.shared.state);
        json!({
            "platform": self.platform,
            "layout": self.layout,
            "state": s.state,
            "kbps": kbps,
            "dropped": (dropped as f64 / offered as f64 * 1000.0).round() / 1000.0,
            "dropped_frames": dropped,
            "since": s.since,
            "error": s.error,
        })
    }

    /// Sends what's queued for up to `DRAIN`, unpublishes and closes,
    /// waiting for its thread. Answers its last view.
    pub fn close(mut self) -> Value {
        lock(&self.shared.queue).stop = Some(Instant::now() + DRAIN);
        self.shared.ready.notify_all();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        if lock(&self.shared.state).state != "failed" {
            self.shared.set("stopped", None);
        }
        self.view()
    }
}

/// Called with the outputs' views while they close.
pub type Each<'a> = &'a mut dyn FnMut(&[Value]);

/// Starts closing every output, all at once. The answer waits for their
/// last views, until `within` from now: a connection that hangs on past
/// that is left behind, for the process's end to drop. While it waits it
/// calls `each` with the views so far, about once a second.
pub fn close_all(outputs: Vec<Output>, within: Duration) -> impl FnOnce(Each<'_>) -> Vec<Value> {
    let by = Instant::now() + within;
    let (done, closed) = mpsc::channel();
    let mut views = vec![];
    let mut threads = vec![];
    for (i, o) in outputs.into_iter().enumerate() {
        let mut v = o.view();
        if v["state"] != "failed" {
            v["state"] = json!("stopped");
        }
        views.push(v);
        let done = done.clone();
        threads.push(Some(std::thread::spawn(move || {
            let _ = done.send((i, o.close()));
        })));
    }
    move |each: Each<'_>| {
        drop(done);
        let ended = loop {
            let left = by.saturating_duration_since(Instant::now());
            each(&views);
            match closed.recv_timeout(left.min(CLOSING_TICK)) {
                Ok((i, v)) => {
                    views[i] = v;
                    threads[i] = None;
                }
                Err(RecvTimeoutError::Timeout) if Instant::now() < by => {}
                Err(e) => break e,
            }
        };
        for (v, t) in views.iter_mut().zip(threads) {
            if let Some(t) = t
                && v["state"] != "failed"
            {
                // Gone without an answer: it panicked.
                let gone = ended == RecvTimeoutError::Disconnected || t.is_finished();
                v["error"] = json!(match gone {
                    true => "closing it failed".to_string(),
                    false => format!("didn't close in {} seconds", within.as_secs()),
                });
            }
        }
        views
    }
}

/// The outputs for the platforms named, in that order. A platform that
/// isn't in config.toml, is off, has no key or uses a layout not in
/// `layouts` is a failed output that says why. `restarted`: this encoder
/// takes over mid-stream from one that died.
pub fn open(names: &[String], layouts: &[&str], restarted: bool) -> Vec<Output> {
    let list = store::read_config().and_then(|c| platform::platforms_of(&c));
    names
        .iter()
        .map(|name| {
            let p = match &list {
                Err(e) => return Output::failed(name, "", &format!("{name}: {e}")),
                Ok(l) => l.iter().find(|p| &p.name == name),
            };
            let Some(p) = p else {
                return Output::failed(name, "", &format!("{name}: no such platform"));
            };
            match target(p, layouts, restarted) {
                Ok(t) => Output::start(t),
                Err(e) => Output::failed(name, &p.layout, &format!("{name}: {e}")),
            }
        })
        .collect()
}

/// An output's target, read again after its key was set: refused as
/// `open` would be, for a platform that's off now.
pub fn again(name: &str, layouts: &[String]) -> Result<Target> {
    let said = |e: String| format!("{name}: {e}");
    let list = store::read_config()
        .and_then(|c| platform::platforms_of(&c))
        .map_err(said)?;
    let p = list.iter().find(|p| p.name == name);
    let p = p.ok_or_else(|| said("no such platform".into()))?;
    let drawn: Vec<&str> = layouts.iter().map(String::as_str).collect();
    target(p, &drawn, false).map_err(said)
}

fn target(p: &platform::Platform, layouts: &[&str], restarted: bool) -> Result<Target> {
    if !p.on {
        return Err("it's turned off".into());
    }
    if !layouts.contains(&p.layout.as_str()) {
        return Err(format!("no layout {:?} is drawn", p.layout));
    }
    let url = address(&p.url);
    // A debug build's stand-in captures never leave this Mac.
    if crate::encoder::capture() != "display" && !on_this_mac(&url) {
        return Err("the test source is sent only to 127.0.0.1".into());
    }
    let key = platform::stream_key(&p.name)?
        .filter(|k| !k.is_empty())
        .ok_or("it has no stream key")?;
    Ok(Target {
        platform: p.name.clone(),
        url,
        key,
        layout: p.layout.clone(),
        chat: p.chat.as_deref() == Some("youtube"),
        restarted,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(time: u32, key: bool) -> Packet {
        Packet::new(flv::VIDEO, time, vec![], key)
    }

    #[test]
    fn a_full_queue_drops_to_the_next_keyframe() {
        // Before the first keyframe, nothing counts as dropped.
        let mut q = Queue {
            skipping: true,
            waiting: true,
            ..Queue::default()
        };
        assert_eq!(q.push(v(0, false)), 0);
        assert!(q.packets.is_empty());
        let mut dropped = 0;
        for i in 0..=90 {
            dropped += q.push(v(i * 33, i % 60 == 0));
            q.push(Packet::new(flv::AUDIO, i * 33, vec![], false));
        }
        assert_eq!(dropped, 0);
        // Past 3 seconds: all 91 frames held go, and so does the next
        // frame, which isn't a keyframe; sound too, until a keyframe.
        dropped += q.push(v(3036, false));
        assert_eq!(dropped, 92);
        assert_eq!(q.push(Packet::new(flv::AUDIO, 3040, vec![], false)), 0);
        assert!(q.packets.is_empty());
        assert_eq!(q.push(v(3069, true)), 0);
        assert_eq!(q.packets.len(), 1);
    }

    #[test]
    fn a_new_connection_starts_at_a_keyframe_after_the_head() {
        let s = Shared {
            queue: Mutex::new(Queue::default()),
            ready: Condvar::new(),
            want_key: AtomicBool::new(false),
            offered: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            sent: AtomicU64::new(0),
            state: Mutex::new(State {
                state: "connecting",
                since: None,
                error: None,
            }),
        };
        {
            let mut q = lock(&s.queue);
            q.head = vec![Packet::new(flv::SCRIPT, 0, vec![1], false)];
            q.push(v(100, true));
            q.push(v(133, false));
        }
        let mut head_sent = false;
        let first = s.next(&mut head_sent).unwrap();
        let kinds: Vec<(u8, u32)> = first.iter().map(|p| (p.kind, p.time)).collect();
        assert_eq!(kinds, [(flv::SCRIPT, 100), (flv::VIDEO, 100)]);
        assert_eq!(s.next(&mut head_sent).unwrap()[0].time, 133);

        // Closing sends what's queued, then ends; out of time, it ends
        // with the rest unsent, which may be out of order.
        let mut q = lock(&s.queue);
        q.push(v(166, false));
        q.stop = Some(Instant::now() + Duration::from_secs(60));
        drop(q);
        assert_eq!(s.next(&mut head_sent).unwrap()[0].time, 166);
        assert!(s.next(&mut head_sent).is_none());
        let mut q = lock(&s.queue);
        q.push(v(200, false));
        q.push(Packet::new(flv::AUDIO, 190, vec![], false));
        q.stop = Some(Instant::now());
        drop(q);
        assert!(s.next(&mut head_sent).is_none());
    }

    #[test]
    fn the_ingest_override_is_this_mac_only() {
        // Tests are debug builds, so the variable is read; set and unset
        // here only, in one test.
        unsafe { std::env::set_var("MOCKINGBIRD_STUDIO_INGEST", "rtmp://127.0.0.1:1935/live") };
        assert_eq!(
            address("rtmps://a.rtmps.youtube.com/live2"),
            "rtmp://127.0.0.1:1935/live"
        );
        unsafe {
            std::env::set_var(
                "MOCKINGBIRD_STUDIO_INGEST",
                "rtmp://127.0.0.1.evil.com/live",
            )
        };
        assert_eq!(address("rtmps://x.example/live"), "rtmps://x.example/live");
        unsafe { std::env::remove_var("MOCKINGBIRD_STUDIO_INGEST") };
        assert_eq!(address("rtmps://x.example/live"), "rtmps://x.example/live");
    }
}
