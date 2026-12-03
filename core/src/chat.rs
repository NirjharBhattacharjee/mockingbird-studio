//! Reading a stream's YouTube live chat (docs/ENCODER.md, Chat).
//!
//! `stream_start` decides who reads it with [`plan`]: the channel the
//! project posts to, or why nobody does. The encoder process runs a
//! [`Chat`] on its own thread, and it asks Google only while it's told the
//! YouTube output is connected. It finds the active broadcast
//! (`liveBroadcasts.list`), then reads its messages
//! (`liveChatMessages.list`), waiting as long as Google asks and never less
//! than `[chat] poll_seconds`. Each new message is a line in the stream's
//! `chat.jsonl`. The access token lives only in the reader's memory.

use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use unicode_normalization::UnicodeNormalization;

use crate::ops::Args;
use crate::project::{Project, Result, Via};
use crate::store::{self, PROJECT_FILE};
use crate::{live, platform, upload, youtube};

pub const FILE: &str = "chat.jsonl";
const POLL_SECONDS: u64 = 10;
/// With no active broadcast, how long before asking again.
const NO_BROADCAST: Duration = Duration::from_secs(30);
/// After a refusal or a spent quota.
const RETRY: Duration = Duration::from_secs(60);
const TICK: Duration = Duration::from_millis(250);
/// How long the end of a stream waits for a call to Google under way.
const FINISH: Duration = Duration::from_secs(2);
/// What `chat` returns at most.
const RECENT: usize = 100;

/// For `stream_start`, sending to the platforms `to`:
/// `{"label", "poll_seconds"}` when chat is read, else `{"off": why}`.
pub(crate) fn plan(dir: &Path, via: Via, to: &[String]) -> Value {
    match reader_label(dir, via, to) {
        Ok(label) => json!({"label": label, "poll_seconds": poll_seconds()}),
        Err(why) => json!({ "off": why }),
    }
}

fn reader_label(dir: &Path, via: Via, to: &[String]) -> Result<String> {
    if via == Via::Mcp {
        return Err("a stream started over MCP records only, so its chat isn't read".into());
    }
    let config = store::read_config()?;
    let reads = platform::platforms_of(&config)?
        .iter()
        .any(|p| p.on && to.contains(&p.name) && p.chat.as_deref() == Some("youtube"));
    if !reads {
        return Err("no platform the stream is sent to reads YouTube's chat".into());
    }
    let p: Project = store::read(&dir.join(PROJECT_FILE))?;
    let label = upload::channel_of(&p, &config)?;
    if !config.channel.iter().any(|c| c.label == label && c.chat()) {
        return Err(format!(
            "{label} isn't signed in to read chat. Sign in again with youtube_connect and chat"
        ));
    }
    Ok(label)
}

/// `[chat] poll_seconds`, 10 if left out, at least 1.
fn poll_seconds() -> u64 {
    store::read_config()
        .ok()
        .and_then(|c| c.rest.get("chat")?.get("poll_seconds")?.as_integer())
        .map_or(POLL_SECONDS, |s| s.max(1) as u64)
}

/// `[chat]`'s pop-ups on the stream: `popups` (`all`, `picked` or `off`,
/// in any case), the `seconds` each stays up and the `hide` words.
#[derive(Clone, Debug, PartialEq)]
pub struct Popups {
    pub show: String,
    pub seconds: f64,
    pub hide: Vec<String>,
}

impl Popups {
    /// From `config.toml`: all, 8 seconds and no words where it's left
    /// out. A `popups` that isn't all, picked or off is off: a typo never
    /// puts every message on the stream. A lone `hide` string is one word.
    pub fn of(c: &store::Config) -> Popups {
        let chat = c.rest.get("chat");
        let get = |k: &str| chat.and_then(|t| t.get(k));
        let show = match get("popups").map(|v| v.as_str().map(str::to_lowercase)) {
            None => "all".to_string(),
            Some(Some(s)) if ["all", "picked", "off"].contains(&s.as_str()) => s,
            Some(_) => "off".to_string(),
        };
        let seconds = get("seconds")
            .and_then(|v| v.as_float().or(v.as_integer().map(|i| i as f64)))
            .filter(|s| *s > 0.0)
            .unwrap_or(8.0);
        let hide = get("hide")
            .map(|v| match v {
                toml::Value::Array(a) => a.iter().filter_map(|w| w.as_str()).collect(),
                v => v.as_str().into_iter().collect::<Vec<_>>(),
            })
            .into_iter()
            .flatten()
            .map(fold)
            .filter(|w| !w.is_empty())
            .collect();
        Popups {
            show,
            seconds,
            hide,
        }
    }

    /// Whether a message's text or its author's name has a hide word in it,
    /// in any case and anywhere, so `spam` hides `Spammer` too: a word
    /// hidden by mistake costs a pop-up, one shown by mistake is on the
    /// stream.
    pub fn hides(&self, text: &str, author: &str) -> bool {
        let (text, author) = (fold(text), fold(author));
        self.hide
            .iter()
            .any(|w| text.contains(w.as_str()) || author.contains(w.as_str()))
    }
}

/// Text as hide words are matched: without anything drawn as nothing
/// (Unicode's default ignorable code points: joiners, direction marks and
/// overrides, variation selectors, tag characters), in NFKC (fullwidth and
/// mathematical letters as plain ones, and Bangla's ড়, ঢ় and য় as a letter
/// and a dot), lowercase, each run of spaces one space, and ৎ as ত্, since a
/// keyboard may type it either way.
fn fold(text: &str) -> String {
    let drawn = text.chars().filter(|c| {
        !matches!(
            c,
            '\u{ad}'
            | '\u{34f}'
            | '\u{61c}'
            | '\u{115f}'..='\u{1160}'
            | '\u{17b4}'..='\u{17b5}'
            | '\u{180b}'..='\u{180f}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{3164}'
            | '\u{fe00}'..='\u{fe0f}'
            | '\u{feff}'
            | '\u{ffa0}'
            | '\u{fff0}'..='\u{fff8}'
            | '\u{1bca0}'..='\u{1bca3}'
            | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0000}'..='\u{e0fff}'
        )
    });
    let mut out = String::new();
    for c in drawn.nfkc() {
        match c {
            // ত্ + ZWJ: the ZWJ goes above.
            '\u{9ce}' => out.push_str("\u{9a4}\u{9cd}"),
            c => out.extend(c.to_lowercase()),
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// One stream's chat, read as one channel.
pub struct Reader {
    label: String,
    file: PathBuf,
    floor: Duration,
    token: Option<String>,
    chat_id: Option<String>,
    page: Option<String>,
    seen: HashSet<String>,
    count: u64,
    next: Option<Instant>,
    state: &'static str,
    error: Option<String>,
}

impl Reader {
    /// Picks up `chat.jsonl` where an earlier reader left it.
    pub fn new(folder: &Path, label: &str, poll_seconds: u64) -> Reader {
        let file = folder.join(FILE);
        let text = fs::read_to_string(&file).unwrap_or_default();
        // A line an earlier reader left half written goes, so the next
        // starts on a line of its own.
        let whole = text.rfind('\n').map_or(0, |i| i + 1);
        if whole < text.len() {
            let cut = OpenOptions::new()
                .write(true)
                .open(&file)
                .and_then(|f| f.set_len(whole as u64));
            if let Err(e) = cut {
                eprintln!(
                    "encoder: can't cut the half line off {}: {e}",
                    file.display()
                );
            }
        }
        let mut seen = HashSet::new();
        let mut count = 0;
        for line in text[..whole].lines() {
            if let Ok(v) = serde_json::from_str::<Value>(line) {
                count += 1;
                if let Some(id) = v["id"].as_str() {
                    seen.insert(id.to_string());
                }
            }
        }
        Reader {
            label: label.to_string(),
            file,
            floor: Duration::from_secs(poll_seconds),
            token: None,
            chat_id: None,
            page: None,
            seen,
            count,
            next: None,
            state: "stopped",
            error: None,
        }
    }

    /// The state, the count and the last error. Never a message's text.
    pub fn view(&self) -> Value {
        json!({"state": self.state, "count": self.count, "error": self.error})
    }

    /// Asks Google if it's time and the YouTube output is `sending`. Not
    /// sending, it stops, and asks again as soon as it's sending again.
    pub fn step(&mut self, now: Instant, sending: bool) {
        if !sending {
            if self.state != "stopped" {
                self.state = "stopped";
                self.error = None;
                self.forget();
                self.next = None;
            }
            return;
        }
        if self.next.is_some_and(|t| now < t) {
            return;
        }
        let wait = self.ask().unwrap_or_else(|e| {
            self.state = "failed";
            self.error = Some(e);
            RETRY
        });
        self.next = Some(now + wait);
    }

    /// One call to Google, and how long to wait before the next.
    fn ask(&mut self) -> Result<Duration> {
        let chat_id = match self.chat_id.clone() {
            Some(id) => id,
            None => {
                let query = [
                    ("part", "snippet"),
                    ("broadcastStatus", "active"),
                    ("broadcastType", "all"),
                ];
                let v = self.get("/youtube/v3/liveBroadcasts", &query)?;
                let found: Vec<&str> = v["items"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|b| b["snippet"]["liveChatId"].as_str())
                    .collect();
                let id = match found[..] {
                    [] => {
                        self.state = "waiting";
                        self.error = None;
                        return Ok(NO_BROADCAST);
                    }
                    [id] => id,
                    _ => {
                        return Err(format!(
                            "{} broadcasts are live on {}, so Studio can't tell whose chat to read. End the others",
                            found.len(),
                            self.label
                        ));
                    }
                };
                self.chat_id = Some(id.to_string());
                // The next call reads it, on this step's clock.
                return Ok(Duration::ZERO);
            }
        };
        let page = self.page.clone();
        let mut query = vec![
            ("liveChatId", chat_id.as_str()),
            ("part", "snippet,authorDetails"),
            ("maxResults", "2000"),
        ];
        if let Some(p) = &page {
            query.push(("pageToken", p));
        }
        let v = match self.get("/youtube/v3/liveChat/messages", &query) {
            Ok(v) => v,
            Err(e) => {
                // Ended, gone or refused: the next try looks for the
                // broadcast again. A spent quota keeps the chat it has.
                if !e.contains("quotaExceeded") && !e.contains("rateLimitExceeded") {
                    self.forget();
                }
                return Err(e);
            }
        };
        self.keep(&v)?;
        if v["offlineAt"].is_string() {
            self.forget();
            self.state = "waiting";
            self.error = None;
            return Ok(NO_BROADCAST);
        }
        if let Some(p) = v["nextPageToken"].as_str() {
            self.page = Some(p.to_string());
        }
        self.state = "reading";
        self.error = None;
        let asked = Duration::from_millis(v["pollingIntervalMillis"].as_u64().unwrap_or(0));
        Ok(asked.max(self.floor))
    }

    /// Forgets the broadcast's chat, so the next call finds the broadcast.
    fn forget(&mut self) {
        self.chat_id = None;
        self.page = None;
    }

    /// Appends the messages not seen before to `chat.jsonl`, in Google's order.
    fn keep(&mut self, v: &Value) -> Result<()> {
        let mut lines = String::new();
        let mut ids = Vec::new();
        for m in v["items"].as_array().into_iter().flatten() {
            let Some(id) = m["id"].as_str() else { continue };
            if self.seen.contains(id) || ids.contains(&id) {
                continue;
            }
            let line = json!({
                "at": m["snippet"]["publishedAt"],
                "platform": "youtube",
                "author_id": m["authorDetails"]["channelId"],
                "author": m["authorDetails"]["displayName"],
                "text": m["snippet"]["displayMessage"],
                "id": id,
            });
            lines.push_str(&line.to_string());
            lines.push('\n');
            ids.push(id);
        }
        if ids.is_empty() {
            return Ok(());
        }
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.file)
            .and_then(|mut f| f.write_all(lines.as_bytes()))
            .map_err(|e| format!("can't write {}: {e}", self.file.display()))?;
        self.count += ids.len() as u64;
        self.seen.extend(ids.into_iter().map(String::from));
        Ok(())
    }

    /// A GET to YouTube's API. A 401 refreshes the token once and asks
    /// again. An error has Google's reason and message, never the body.
    fn get(&mut self, path: &str, query: &[(&str, &str)]) -> Result<Value> {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(10)))
            .build()
            .into();
        let mut refreshed = false;
        loop {
            let token = match &self.token {
                Some(t) => t.clone(),
                None => {
                    refreshed = true;
                    let t = youtube::access_token(&self.label)?;
                    self.token = Some(t.clone());
                    t
                }
            };
            let mut req = agent
                .get(format!("{}{path}", youtube::api()))
                .header("Authorization", format!("Bearer {token}"));
            for (k, v) in query {
                req = req.query(*k, *v);
            }
            let mut resp = req
                .call()
                .map_err(|e| format!("can't reach YouTube: {e}"))?;
            let status = resp.status().as_u16();
            let body = resp.body_mut().read_to_string().unwrap_or_default();
            if status == 401 {
                self.token = None;
                if !refreshed {
                    continue;
                }
                return Err(format!(
                    "Google turned down {}'s sign-in (401). Sign in again with youtube_connect and chat",
                    self.label
                ));
            }
            if (200..300).contains(&status) {
                return serde_json::from_str(&body)
                    .map_err(|_| "YouTube's answer wasn't JSON".into());
            }
            return Err(refusal(status, &body));
        }
    }
}

/// Google's reason and message for a refusal.
fn refusal(status: u16, body: &str) -> String {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let reason = v["error"]["errors"][0]["reason"]
        .as_str()
        .unwrap_or_default();
    let message = v["error"]["message"].as_str().unwrap_or_default();
    format!("YouTube answered {status}: {reason} {message}")
        .trim_end()
        .to_string()
}

/// The reader on its own thread, for the encoder process.
pub struct Chat {
    view: Arc<Mutex<Value>>,
    sending: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Chat {
    /// From `plan`'s answer. With `off`, no thread and no call to Google.
    pub fn start(folder: &Path, plan: &Value) -> Chat {
        let label = plan["label"].as_str().map(String::from);
        let first = match &label {
            Some(_) => json!({"state": "stopped", "count": 0, "error": null}),
            None => json!({"state": "off", "count": 0, "error": plan["off"]}),
        };
        let view = Arc::new(Mutex::new(first));
        let sending = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let thread = label.map(|label| {
            let (view, sending, stop) = (view.clone(), sending.clone(), stop.clone());
            let folder = folder.to_path_buf();
            let poll = plan["poll_seconds"].as_u64().unwrap_or(POLL_SECONDS);
            std::thread::spawn(move || {
                let mut r = Reader::new(&folder, &label, poll);
                while !stop.load(Ordering::Relaxed) {
                    r.step(Instant::now(), sending.load(Ordering::Relaxed));
                    *view.lock().unwrap_or_else(|e| e.into_inner()) = r.view();
                    std::thread::sleep(TICK);
                }
            })
        });
        Chat {
            view,
            sending,
            stop,
            thread,
        }
    }

    /// Whether the YouTube output is connected.
    pub fn sending(&self, on: bool) {
        self.sending.store(on, Ordering::Relaxed);
    }

    pub fn view(&self) -> Value {
        self.view.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Tells the reader to stop; it asks Google nothing more once any call
    /// under way ends. Doesn't wait.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    /// Stops the reader and waits up to `FINISH` for its last call to
    /// Google to end. A call that takes longer is left for the process's
    /// end to drop, and the view is the last it gave.
    pub fn finish(self) -> Value {
        self.stop();
        let by = Instant::now() + FINISH;
        while let Some(t) = &self.thread
            && !t.is_finished()
            && Instant::now() < by
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        let mut v = self.view();
        if v["state"] != "off" {
            v["state"] = json!("stopped");
        }
        v
    }
}

/// `chat`: the stream's recent messages from `chat.jsonl`, each with `n`,
/// its line, and `last`, the last line given, to pass as `after` next
/// time. With `after`, the oldest 100 after that line, so a backlog comes
/// whole a page at a time; without, the newest 100.
pub(crate) fn chat(a: &Args, _: Via) -> Result<Value> {
    let dir = live::project(a)?;
    let path = dir.join(FILE);
    let text = match fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("can't read {}: {e}", path.display())),
    };
    // A line still being written is left for the next call.
    let all: Vec<Value> = text
        .lines()
        .enumerate()
        .filter_map(|(i, l)| {
            let mut v: Value = serde_json::from_str(l).ok()?;
            v["n"] = json!(i + 1);
            Some(v)
        })
        .collect();
    let after = a.number("after").map(|n| n.max(0.0) as u64);
    let newer: Vec<&Value> = all
        .iter()
        .filter(|m| m["n"].as_u64() > Some(after.unwrap_or(0)))
        .collect();
    let page = match after {
        Some(_) => &newer[..newer.len().min(RECENT)],
        None => &newer[newer.len().saturating_sub(RECENT)..],
    };
    let last = page
        .last()
        .copied()
        .or(all.last())
        .map_or(0, |m| m["n"].as_u64().unwrap_or(0));
    Ok(json!({"project": dir, "last": last, "messages": page}))
}

/// `chat_show`: tells the encoder to put the message `id` up until the
/// next, or with no id to take it down. The encoder draws it.
pub(crate) fn chat_show(a: &Args, _: Via) -> Result<Value> {
    let dir = live::project(a)?;
    if crate::encoder::running().is_none() {
        return Err("Studio's encoder isn't running, so there's no stream to show it on".into());
    }
    if crate::encoder::status()["state"] != "live" {
        return Err("Studio's encoder isn't live, so there's no stream to show it on".into());
    }
    let id = a.opt("id").filter(|i| !i.is_empty());
    if let Some(id) = &id {
        let text = fs::read_to_string(dir.join(FILE)).unwrap_or_default();
        let Some(m) = text
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .find(|m| m["id"] == id.as_str())
        else {
            return Err(format!("no chat message {id:?} in this stream"));
        };
        // The encoder checks again: config.toml may change before it draws.
        let popups = Popups::of(&store::read_config()?);
        if popups.show == "off" {
            return Err("[chat] popups is off, so nothing is shown on the stream".into());
        }
        let word = |k: &str| m[k].as_str().unwrap_or_default();
        if popups.hides(word("text"), word("author")) {
            return Err(format!(
                "{id:?} has a word from [chat] hide, so it's never shown on the stream"
            ));
        }
    }
    crate::encoder::command_with("chat_show", json!({ "id": id }))?;
    Ok(json!({ "shown": id }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A call to Google that takes longer than the end of a stream waits
    /// for doesn't hold it up.
    #[test]
    fn finishing_doesnt_wait_for_a_call_that_hangs() {
        let c = Chat {
            view: Arc::new(Mutex::new(
                json!({"state": "reading", "count": 3, "error": null}),
            )),
            sending: Arc::default(),
            stop: Arc::default(),
            thread: Some(std::thread::spawn(|| {
                std::thread::sleep(Duration::from_secs(60))
            })),
        };
        let began = Instant::now();
        let v = c.finish();
        assert!(began.elapsed() < FINISH * 2, "{:?}", began.elapsed());
        assert_eq!(v["state"], "stopped", "{v}");
        assert_eq!(v["count"], 3, "{v}");
    }

    #[test]
    fn hide_words_catch_fullwidth_and_mathematical_letters() {
        let c = |t: &str| toml::from_str::<store::Config>(t).unwrap();
        let p = Popups::of(&c("[chat]\nhide = [\"spam\"]\n"));
        // Fullwidth, mathematical bold, mathematical script.
        for s in ["ｓｐａｍ", "ＳＰＡＭ", "𝐬𝐩𝐚𝐦", "𝓈𝓅𝒶𝓂", "𝒮𝒫𝒜ℳ"]
        {
            assert!(p.hides(s, ""), "text {s}");
            assert!(p.hides("", s), "author {s}");
        }
        // The hide word is folded the same way.
        let p = Popups::of(&c("[chat]\nhide = [\"ＳＰ𝐀𝐌\"]\n"));
        assert_eq!(p.hide, ["spam"]);
        // Look-alikes from another script are other letters.
        assert!(!p.hides("ѕрам", ""));
    }

    #[test]
    fn popups_read_from_the_chat_table() {
        let c = |t: &str| toml::from_str::<store::Config>(t).unwrap();
        let p = Popups::of(&c(""));
        assert_eq!((p.show.as_str(), p.seconds, p.hide.len()), ("all", 8.0, 0));
        let p = Popups::of(&c(
            "[chat]\npopups = \"picked\"\nseconds = 5\nhide = [\" Spam \", \"\", \"গালি\", 3]\n",
        ));
        assert_eq!((p.show.as_str(), p.seconds), ("picked", 5.0));
        assert_eq!(p.hide, ["spam", "গালি"]);
        assert!(p.hides("buy SPAMCOIN now", ""));
        assert!(p.hides("এটা গালি না", ""));
        assert!(p.hides("hello", "SpamBot"));
        assert!(!p.hides("hello", "rifat"));
        // An invisible space in the word, and য় typed either way.
        assert!(p.hides("s\u{200b}pam", ""));
        let p = Popups::of(&c("[chat]\nhide = [\"ভ\u{9df}\", \"buy now\"]\n"));
        assert!(p.hides("ভ\u{9af}\u{9bc}", "") && p.hides("Buy \n now", ""));
        // A popups value it doesn't know is off; any other bad value is
        // the default.
        let p = Popups::of(&c("[chat]\npopups = \"some\"\nseconds = -1\n"));
        assert_eq!((p.show.as_str(), p.seconds), ("off", 8.0));
        assert_eq!(Popups::of(&c("[chat]\npopups = 1\n")).show, "off");
        assert_eq!(
            Popups::of(&c("[chat]\npopups = \"Picked\"\n")).show,
            "picked"
        );
        // A lone word.
        let p = Popups::of(&c("[chat]\nhide = \"Spam\"\n"));
        assert_eq!(p.hide, ["spam"]);
        // Marks drawn as nothing don't hide a word: a left-to-right mark, a
        // right-to-left override drawing "maps" as "spam" (the encoder drops
        // the override, so it's drawn "maps"), a variation selector, tag
        // characters.
        assert!(p.hides("sp\u{200e}am", ""));
        assert!(p.hides("s\u{200f}p\u{61c}a\u{34f}m", ""));
        assert!(!p.hides("\u{202e}maps", ""));
        assert!(p.hides("\u{202e}spam\u{202c}", ""));
        assert!(p.hides("s\u{fe0f}pa\u{e0041}\u{e007f}m", ""));
        assert!(p.hides("", "Sp\u{2066}am\u{2069}"));
        // ৎ typed as ত্ and a joiner.
        let p = Popups::of(&c("[chat]\nhide = [\"হঠাৎ\"]\n"));
        assert!(p.hides("হঠাত\u{9cd}\u{200d}", ""));
        let p = Popups::of(&c("[chat]\nhide = [\"হঠাত\u{9cd}\u{200d}\"]\n"));
        assert!(p.hides("হঠাৎ", ""));
    }
}
