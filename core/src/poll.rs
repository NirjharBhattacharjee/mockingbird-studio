//! Polls (docs/ENCODER.md, Polls): `[[poll]]` in a stream's `project.toml`,
//! voted in chat with `1` to `4`.
//!
//! A poll is planned with `poll_set`, or started on the spot. `poll_start`
//! opens one while the stream is live, one at a time. `poll_end` counts
//! `chat.jsonl` with [`count`] and writes `closed` and `votes` under the
//! project's lock.

use std::collections::HashMap;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use jiff::Timestamp;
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
}

/// A project's polls; none in a `project.toml` written before polls.
pub fn polls(p: &Project) -> Result<Vec<Poll>> {
    list(p, KEY)
}

/// The votes for each of `options` options in `chat` (the text of
/// `chat.jsonl`), from messages sent from `opened` until `closed`. A vote
/// is a message that is exactly `1` to `options` once trimmed. One vote per
/// author per platform, and the author's latest counts. The author is
/// `author_id`, never the display name.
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
    Ok(json!({"project": dir, "poll": poll}))
}

/// `poll_end`: closes the open poll and writes its count.
pub(crate) fn poll_end(a: &Args, _: Via) -> Result<Value> {
    let dir = live::project(a)?;
    let path = dir.join(chat::FILE);
    let poll = store::update_project(&dir, |p| {
        let mut all = polls(p)?;
        let poll = all
            .iter_mut()
            .find(|o| o.is_open())
            .ok_or("no poll is open")?;
        let closed = Timestamp::now();
        // Read under the lock, after the close time, so every vote sent
        // before it that the reader has written is in.
        let text = match fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == ErrorKind::NotFound => String::new(),
            Err(e) => return Err(format!("can't read {}: {e}", path.display())),
        };
        let opened = poll.opened.expect("an open poll has opened");
        poll.votes = count(&text, poll.options.len(), opened, Some(closed));
        poll.closed = Some(closed);
        let poll = poll.clone();
        put_list(p, KEY, &all)?;
        Ok(poll)
    })?;
    Ok(json!({"project": dir, "poll": poll}))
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

    #[test]
    fn a_project_written_before_polls_has_none() {
        let p: Project = toml::from_str(
            "schema = 1\ntitle = \"S\"\nworkflow = \"live\"\ncreated = \"2026-12-01T10:00:00Z\"\nnext_note = 1\n\n[[plan]]\nid = 1\ntitle = \"Intro\"\n",
        )
        .unwrap();
        assert!(polls(&p).unwrap().is_empty());
    }
}
