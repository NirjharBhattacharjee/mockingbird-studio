//! Polls (docs/ENCODER.md, Polls): `[[poll]]` in a stream's `project.toml`,
//! voted in chat with `1` to `4`.
//!
//! A poll is planned with `poll_set`, or started on the spot. `poll_start`
//! opens one while the stream is live, one at a time. `poll_end` counts
//! `chat.jsonl` with [`count`] and writes `closed` and `votes` under the
//! project's lock. Studio's encoder calls [`tick`] once a second: it opens
//! a poll when its section becomes current and closes one whose seconds
//! are up. The end of the stream closes an open poll and counts every
//! closed one again, as the chat reader writes the last votes late.

use std::collections::HashMap;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::chat;
use crate::live::{self, Live, LiveState, PlanItem, get, list, one_line, opt_time, put_list};
use crate::ops::{self, Args};
use crate::project::{Project, Result, Via};
use crate::store;

const KEY: &str = "poll";
const MIN_OPTIONS: usize = 2;
const MAX_OPTIONS: usize = 4;
/// How long an open poll runs, a day at most.
const MAX_SECONDS: u64 = 24 * 60 * 60;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Poll {
    pub id: u64,
    pub question: String,
    pub options: Vec<String>,
    /// The plan item it opens with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<u64>,
    /// How long it stays open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seconds: Option<u64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "opt_time"
    )]
    pub opened: Option<Timestamp>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "opt_time"
    )]
    pub closed: Option<Timestamp>,
    /// The final count, one per option, written when it closes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub votes: Vec<u64>,
    #[serde(flatten)]
    pub rest: toml::Table,
}

impl Poll {
    pub fn is_open(&self) -> bool {
        self.opened.is_some() && self.closed.is_none()
    }

    /// When its seconds are up, if it has opened and has seconds.
    pub fn ends(&self) -> Option<Timestamp> {
        let secs = SignedDuration::from_secs(self.seconds? as i64);
        Some(self.opened? + secs)
    }

    /// Closes it at `at`, or when its seconds were up if that was sooner,
    /// and counts `chat`.
    fn close(&mut self, chat: &str, at: Timestamp) {
        let at = self.ends().map_or(at, |e| e.min(at));
        self.recount(chat, at);
        self.closed = Some(at);
    }

    fn recount(&mut self, chat: &str, closed: Timestamp) {
        let opened = self.opened.expect("a closed poll has opened");
        self.votes = count(chat, self.options.len(), opened, Some(closed));
    }
}

/// A project's polls; none in a `project.toml` written before polls.
pub fn polls(p: &Project) -> Result<Vec<Poll>> {
    list(p, KEY)
}

/// The votes for each of `options` options in `chat` (the text of
/// `chat.jsonl`), from messages sent from `opened` until `closed`. A vote
/// is a message that is exactly `1` to `options` once trimmed. One vote per
/// author per platform, and the author's latest counts. The author is
/// `author_id`, never the display name. `opened` and `closed` are this
/// Mac's clock; a message's `at` is the platform's (YouTube's
/// `publishedAt`), so a vote sent within a clock's error of either end
/// may fall on the wrong side.
pub fn count(chat: &str, options: usize, opened: Timestamp, closed: Option<Timestamp>) -> Vec<u64> {
    let mut latest: HashMap<(&str, &str), usize> = HashMap::new();
    let lines: Vec<Value> = chat
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    for m in &lines {
        let Some(at) = m["at"].as_str().and_then(|t| t.parse::<Timestamp>().ok()) else {
            continue;
        };
        if at < opened || closed.is_some_and(|c| at > c) {
            continue;
        }
        let (Some(platform), Some(author)) = (m["platform"].as_str(), m["author_id"].as_str())
        else {
            continue;
        };
        // Not `parse`, which takes "+1" and "01".
        let choice = match m["text"].as_str().map(str::trim) {
            Some("1") => 1,
            Some("2") => 2,
            Some("3") => 3,
            Some("4") => 4,
            _ => continue,
        };
        if choice <= options {
            latest.insert((platform, author), choice);
        }
    }
    let mut votes = vec![0; options];
    for choice in latest.values() {
        votes[choice - 1] += 1;
    }
    votes
}

fn question(text: &str) -> Result<String> {
    one_line("a poll's question", text)
}

fn options(list: &[String]) -> Result<Vec<String>> {
    if !(MIN_OPTIONS..=MAX_OPTIONS).contains(&list.len()) {
        return Err(format!(
            "a poll has {MIN_OPTIONS} to {MAX_OPTIONS} options, not {}",
            list.len()
        ));
    }
    list.iter().map(|o| one_line("an option", o)).collect()
}

fn seconds(s: Option<u64>) -> Result<Option<u64>> {
    match s {
        Some(s) if s == 0 || s > MAX_SECONDS => {
            Err(format!("a poll runs 1 to {MAX_SECONDS} seconds, not {s}"))
        }
        s => Ok(s),
    }
}

fn next_id(polls: &[Poll]) -> u64 {
    polls.iter().map(|p| p.id).max().unwrap_or(0) + 1
}

fn polls_of(dir: &Path) -> Result<Value> {
    let p: Project = store::read(&dir.join(store::PROJECT_FILE))?;
    Ok(json!({"project": dir, "polls": polls(&p)?}))
}

/// A planned poll as `poll_set` takes it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PollIn {
    id: Option<u64>,
    question: String,
    options: Vec<String>,
    section: Option<u64>,
    seconds: Option<u64>,
}

/// `poll_set`: replaces the planned polls, as `plan_set` does the plan. A
/// poll that has opened is a result: it stays, and can't be changed.
pub(crate) fn poll_set(a: &Args, _: Via) -> Result<Value> {
    let dir = ops::project_dir(&a.text("project"))?;
    let given: Vec<PollIn> = a
        .objects("polls")
        .iter()
        .map(|v| serde_json::from_value(v.clone()).map_err(|e| format!("polls: {e}")))
        .collect::<Result<_>>()?;
    store::update_project(&dir, |p| {
        let plan: Vec<PlanItem> = list(p, "plan")?;
        let old = polls(p)?;
        let mut all: Vec<Poll> = old.iter().filter(|o| o.opened.is_some()).cloned().collect();
        let mut next = old
            .iter()
            .map(|o| o.id)
            .chain(given.iter().filter_map(|g| g.id))
            .max()
            .unwrap_or(0)
            + 1;
        for g in given {
            let id = g.id.unwrap_or_else(|| {
                next += 1;
                next - 1
            });
            if all.iter().any(|o| o.id == id && o.opened.is_some()) {
                return Err(format!("poll {id} has already run, so it can't change"));
            }
            if all.iter().any(|o| o.id == id) {
                return Err(format!("polls: id {id} is listed twice"));
            }
            if let Some(s) = g.section.filter(|s| !plan.iter().any(|i| i.id == *s)) {
                return Err(format!("no plan item {s} for poll {id} to open with"));
            }
            all.push(Poll {
                id,
                question: question(&g.question)?,
                options: options(&g.options)?,
                section: g.section,
                seconds: seconds(g.seconds)?,
                opened: None,
                closed: None,
                votes: vec![],
                rest: old
                    .iter()
                    .find(|o| o.id == id)
                    .map(|o| o.rest.clone())
                    .unwrap_or_default(),
            });
        }
        all.sort_by_key(|o| o.id);
        put_list(p, KEY, &all)
    })?;
    polls_of(&dir)
}

/// `poll_start`: opens a planned poll, or a new one with its question and
/// options. Only while the stream is live, and one at a time.
pub(crate) fn poll_start(a: &Args, _: Via) -> Result<Value> {
    let dir = live::project(a)?;
    let id = a.number("id").map(|i| i as u64);
    if id.is_some() && a.opt("question").is_some() {
        return Err("give the id of a planned poll, or a question and options, not both".into());
    }
    let new = match id {
        Some(_) => None,
        None => {
            let Some(q) = a.opt("question") else {
                return Err("give the id of a planned poll, or a question and options".into());
            };
            Some((question(&q)?, options(&a.list("options"))?))
        }
    };
    let seconds = seconds(a.number("seconds").map(|s| s as u64))?;
    let poll = store::update_project(&dir, |p| {
        let live: Option<Live> = get(p, "live")?;
        if live.is_none_or(|l| l.state != LiveState::Live) {
            return Err("a poll opens only while the stream is live".into());
        }
        let mut all = polls(p)?;
        if let Some(open) = all.iter().find(|o| o.is_open()) {
            return Err(format!("poll {} is still open: poll_end first", open.id));
        }
        let i = match (id, new) {
            (Some(id), _) => {
                let i = all
                    .iter()
                    .position(|o| o.id == id)
                    .ok_or(format!("no poll {id}"))?;
                if all[i].opened.is_some() {
                    return Err(format!("poll {id} has already run"));
                }
                if seconds.is_some() {
                    all[i].seconds = seconds;
                }
                i
            }
            (None, Some((question, options))) => {
                all.push(Poll {
                    id: next_id(&all),
                    question,
                    options,
                    section: None,
                    seconds,
                    opened: None,
                    closed: None,
                    votes: vec![],
                    rest: Default::default(),
                });
                all.len() - 1
            }
            (None, None) => unreachable!("checked above"),
        };
        all[i].opened = Some(Timestamp::now());
        let poll = all[i].clone();
        put_list(p, KEY, &all)?;
        Ok(poll)
    })?;
    wake();
    Ok(json!({"project": dir, "poll": poll}))
}

/// `poll_end`: closes the open poll and writes its count.
pub(crate) fn poll_end(a: &Args, _: Via) -> Result<Value> {
    let dir = live::project(a)?;
    let poll = store::update_project(&dir, |p| {
        let mut all = polls(p)?;
        let poll = all
            .iter_mut()
            .find(|o| o.is_open())
            .ok_or("no poll is open")?;
        // Read under the lock, after the close time, so every vote sent
        // before it that the reader has written is in.
        poll.close(&chat_of(&dir)?, Timestamp::now());
        let poll = poll.clone();
        put_list(p, KEY, &all)?;
        Ok(poll)
    })?;
    wake();
    Ok(json!({"project": dir, "poll": poll}))
}

/// Has Studio's encoder look at the polls now, not at its next second.
fn wake() {
    if crate::encoder::running().is_some() {
        let _ = crate::encoder::command("poll");
    }
}

/// The text of the stream's `chat.jsonl`; empty before the first message.
fn chat_of(dir: &Path) -> Result<String> {
    let path = dir.join(chat::FILE);
    match fs::read_to_string(&path) {
        Ok(t) => Ok(t),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(format!("can't read {}: {e}", path.display())),
    }
}

/// What's due at `now`: the open poll closed if its seconds are up, then,
/// while live with none open, the current section's first poll opened, if
/// none of its polls has run yet.
/// Answers whether anything changed.
fn step(p: &mut Project, dir: &Path, now: Timestamp) -> Result<bool> {
    let mut all = polls(p)?;
    let mut changed = false;
    if let Some(o) = all.iter_mut().find(|o| o.is_open())
        && o.ends().is_some_and(|e| e <= now)
    {
        o.close(&chat_of(dir)?, now);
        changed = true;
    }
    let live: Option<Live> = get(p, "live")?;
    if let Some(l) = live.filter(|l| l.state == LiveState::Live)
        && !all.iter().any(Poll::is_open)
    {
        let plan: Vec<PlanItem> = list(p, "plan")?;
        let section = live::section(&plan, &l, now)["id"].as_u64();
        let of_section = |o: &Poll| o.section.is_some() && o.section == section;
        // One poll opens by itself per section: the first. Once it has run,
        // ending it by hand doesn't open the next; that's started by hand.
        let ran = all.iter().any(|o| of_section(o) && o.opened.is_some());
        if !ran && let Some(o) = all.iter_mut().find(|o| of_section(o) && o.opened.is_none()) {
            o.opened = Some(now);
            changed = true;
        }
    }
    if changed {
        put_list(p, KEY, &all)?;
    }
    Ok(changed)
}

/// For Studio's encoder, once a second while live: does what's due at
/// `now` (see [`step`]) and answers the polls. Takes the project's lock
/// only when something is due.
pub fn tick(dir: &Path, now: Timestamp) -> Result<Vec<Poll>> {
    let p: Project = store::read(&dir.join(store::PROJECT_FILE))?;
    if step(&mut p.clone(), dir, now)? {
        return store::update_project(dir, |p| {
            step(p, dir, now)?;
            polls(p)
        });
    }
    polls(&p)
}

/// Counts the closed poll `id` again, with the chat the reader has written
/// since it closed: the reader writes every `[chat] poll_seconds`, so the
/// last votes come in after the close. Still only those sent by `closed`.
pub fn recount(dir: &Path, id: u64) -> Result<()> {
    store::update_project(dir, |p| {
        let mut all = polls(p)?;
        if let Some(o) = all.iter_mut().find(|o| o.id == id)
            && let Some(closed) = o.closed
        {
            o.recount(&chat_of(dir)?, closed);
            put_list(p, KEY, &all)?;
        }
        Ok(())
    })
}

/// At the stream's end, under the project's lock: the open poll is closed
/// and every closed one counted again, now that the reader has written all
/// it will. With a chat that can't be read, the counts stay as they are.
pub(crate) fn settle(p: &mut Project, dir: &Path, now: Timestamp) -> Result<()> {
    let mut all = polls(p)?;
    if all.iter().all(|o| o.opened.is_none()) {
        return Ok(());
    }
    let Ok(chat) = chat_of(dir) else {
        return Ok(());
    };
    for o in &mut all {
        match o.closed {
            Some(c) => o.recount(&chat, c),
            None if o.opened.is_some() => o.close(&chat, now),
            None => {}
        }
    }
    put_list(p, KEY, &all)
}

/// For `plan_set`: a poll whose section is no longer in `plan` opens with
/// none. It stays, to be started by hand, and a result keeps its count.
pub(crate) fn unplan(p: &mut Project, plan: &[PlanItem]) -> Result<()> {
    let mut all = polls(p)?;
    let gone = |s: &u64| !plan.iter().any(|i| i.id == *s);
    if !all.iter().any(|o| o.section.as_ref().is_some_and(gone)) {
        return Ok(());
    }
    for o in &mut all {
        if o.section.as_ref().is_some_and(gone) {
            o.section = None;
        }
    }
    put_list(p, KEY, &all)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(at: &str, platform: &str, id: &str, name: &str, text: &str) -> String {
        json!({"at": at, "platform": platform, "author_id": id, "author": name, "text": text})
            .to_string()
    }

    fn t(s: &str) -> Timestamp {
        s.parse().unwrap()
    }

    #[test]
    fn counts_one_latest_vote_per_author_per_platform() {
        let chat = [
            // Before the poll opened.
            line("2026-12-05T14:20:59Z", "youtube", "UCa", "Rifat", "1"),
            line("2026-12-05T14:21:01Z", "youtube", "UCa", "Rifat", "2"),
            // Changed vote: the latest counts.
            line("2026-12-05T14:21:02Z", "youtube", "UCb", "Mim", "1"),
            line("2026-12-05T14:21:03Z", "youtube", "UCb", "Mim", "3"),
            // Same display name, another author: two votes.
            line("2026-12-05T14:21:04Z", "youtube", "UCc", "Rifat", "2"),
            // Renamed mid-poll: still one author.
            line("2026-12-05T14:21:05Z", "youtube", "UCd", "Old name", "1"),
            line("2026-12-05T14:21:06Z", "youtube", "UCd", "New name", "1"),
            // The same id on another platform counts again.
            line("2026-12-05T14:21:07Z", "tiktok", "UCa", "Rifat", "1"),
            // Not votes: not exact, too high, not a number.
            line("2026-12-05T14:21:08Z", "youtube", "UCe", "Sam", "1!"),
            line("2026-12-05T14:21:09Z", "youtube", "UCf", "Ana", "4"),
            line("2026-12-05T14:21:09Z", "youtube", "UCf", "Ana", "+1"),
            line("2026-12-05T14:21:09Z", "youtube", "UCf", "Ana", "01"),
            // Talking after voting doesn't take the vote back.
            line(
                "2026-12-05T14:21:10Z",
                "youtube",
                "UCb",
                "Mim",
                "great poll",
            ),
            line("2026-12-05T14:21:10Z", "youtube", "UCg", "Jo", " 2 "),
            // After it closed.
            line("2026-12-05T14:22:01Z", "youtube", "UCh", "Late", "1"),
            "not json".into(),
        ]
        .join("\n");
        let v = count(
            &chat,
            3,
            t("2026-12-05T14:21:00Z"),
            Some(t("2026-12-05T14:22:00Z")),
        );
        assert_eq!(v, [2, 3, 1]);
    }

    /// A live stream started at 14:00 with two 10-minute sections, a poll
    /// for the second that runs 60 s, and `chat` as its chat.
    fn stream(chat: &[String]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join(store::PROJECT_FILE),
            "schema = 1\ntitle = \"S\"\nworkflow = \"live\"\ncreated = \"2026-12-05T13:00:00Z\"\nnext_note = 1\n\n\
             [live]\nstate = \"live\"\nstarted = \"2026-12-05T14:00:00Z\"\nnext_marker = 1\n\n\
             [[plan]]\nid = 1\ntitle = \"Intro\"\nminutes = 10\n\n[[plan]]\nid = 2\ntitle = \"Q&A\"\nminutes = 10\n\n\
             [[poll]]\nid = 1\nquestion = \"What next?\"\noptions = [\"Shorts\", \"Chat replay\"]\nsection = 2\nseconds = 60\n",
        )
        .unwrap();
        fs::write(dir.path().join(chat::FILE), chat.join("\n") + "\n").unwrap();
        dir
    }

    fn read(dir: &Path) -> Project {
        store::read(&dir.join(store::PROJECT_FILE)).unwrap()
    }

    #[test]
    fn a_poll_opens_with_its_section_and_closes_by_itself() {
        let chat = [
            line("2026-12-05T14:10:10Z", "youtube", "UCa", "a", "1"),
            line("2026-12-05T14:10:20Z", "youtube", "UCb", "b", "2"),
            line("2026-12-05T14:10:30Z", "youtube", "UCc", "c", "2"),
            // After its 60 s: not counted.
            line("2026-12-05T14:11:30Z", "youtube", "UCd", "d", "1"),
        ];
        let d = stream(&chat);
        let dir = d.path();
        // Still the first section: nothing opens, nothing is written.
        let before = fs::read_to_string(dir.join(store::PROJECT_FILE)).unwrap();
        let all = tick(dir, t("2026-12-05T14:09:59Z")).unwrap();
        assert!(all[0].opened.is_none());
        assert_eq!(
            fs::read_to_string(dir.join(store::PROJECT_FILE)).unwrap(),
            before
        );
        // The second section's start opens it.
        let all = tick(dir, t("2026-12-05T14:10:00Z")).unwrap();
        assert_eq!(all[0].opened, Some(t("2026-12-05T14:10:00Z")));
        assert_eq!(all[0].ends(), Some(t("2026-12-05T14:11:00Z")));
        // Looked at late, it closes when its seconds were up.
        let all = tick(dir, t("2026-12-05T14:11:05Z")).unwrap();
        assert_eq!(all[0].closed, Some(t("2026-12-05T14:11:00Z")));
        assert_eq!(all[0].votes, [1, 2]);
        assert_eq!(polls(&read(dir)).unwrap(), all);
        // Run, it never opens again.
        assert_eq!(tick(dir, t("2026-12-05T14:12:00Z")).unwrap(), all);

        // A vote sent before the close that the reader wrote late is
        // counted again; one sent after still isn't.
        let late = line("2026-12-05T14:10:59Z", "youtube", "UCe", "e", "1");
        let mut text = fs::read_to_string(dir.join(chat::FILE)).unwrap();
        text.push_str(&(late + "\n"));
        fs::write(dir.join(chat::FILE), text).unwrap();
        recount(dir, 1).unwrap();
        assert_eq!(polls(&read(dir)).unwrap()[0].votes, [2, 2]);
    }

    /// A section with two polls opens only the first by itself: the second
    /// waits for a hand, even once the first has closed.
    #[test]
    fn only_a_sections_first_poll_opens_by_itself() {
        let d = stream(&[]);
        let dir = d.path();
        let mut p = read(dir);
        let mut all = polls(&p).unwrap();
        let mut second = all[0].clone();
        second.id = 2;
        all.push(second);
        put_list(&mut p, KEY, &all).unwrap();
        store::write(&dir.join(store::PROJECT_FILE), &p).unwrap();
        let all = tick(dir, t("2026-12-05T14:10:00Z")).unwrap();
        assert!(all[0].opened.is_some() && all[1].opened.is_none());
        // Closed by its seconds, then looked at again: the second stays.
        let all = tick(dir, t("2026-12-05T14:11:00Z")).unwrap();
        assert!(all[0].closed.is_some());
        let all = tick(dir, t("2026-12-05T14:11:01Z")).unwrap();
        assert!(all[1].opened.is_none(), "{all:?}");
    }

    #[test]
    fn the_streams_end_closes_the_open_poll_and_counts_them_all_again() {
        let chat = [
            line("2026-12-05T14:10:10Z", "youtube", "UCa", "a", "1"),
            line("2026-12-05T14:20:10Z", "youtube", "UCa", "a", "2"),
        ];
        let d = stream(&chat);
        let mut p = read(d.path());
        let mut all = polls(&p).unwrap();
        // One closed with a count missing the late vote, one open by hand.
        all[0].opened = Some(t("2026-12-05T14:10:00Z"));
        all[0].closed = Some(t("2026-12-05T14:11:00Z"));
        all[0].votes = vec![0, 0];
        let mut by_hand = all[0].clone();
        (by_hand.id, by_hand.section, by_hand.seconds) = (2, None, None);
        by_hand.opened = Some(t("2026-12-05T14:20:00Z"));
        by_hand.closed = None;
        all.push(by_hand);
        put_list(&mut p, KEY, &all).unwrap();
        settle(&mut p, d.path(), t("2026-12-05T14:30:00Z")).unwrap();
        let all = polls(&p).unwrap();
        assert_eq!(all[0].votes, [1, 0]);
        assert_eq!(all[1].closed, Some(t("2026-12-05T14:30:00Z")));
        assert_eq!(all[1].votes, [0, 1]);
    }

    #[test]
    fn a_section_taken_out_of_the_plan_leaves_its_poll_without_one() {
        let d = stream(&[]);
        let mut p = read(d.path());
        let plan: Vec<PlanItem> = list(&p, "plan").unwrap();
        unplan(&mut p, &plan).unwrap();
        assert_eq!(polls(&p).unwrap()[0].section, Some(2));
        unplan(&mut p, &plan[..1]).unwrap();
        let all = polls(&p).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].section, None);
    }

    #[test]
    fn a_project_written_before_polls_has_none() {
        let p: Project = toml::from_str(
            "schema = 1\ntitle = \"S\"\nworkflow = \"live\"\ncreated = \"2026-12-01T10:00:00Z\"\nnext_note = 1\n\n[[plan]]\nid = 1\ntitle = \"Intro\"\n",
        )
        .unwrap();
        assert!(polls(&p).unwrap().is_empty());
    }
}
