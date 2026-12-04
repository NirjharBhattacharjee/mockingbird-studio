//! `feedback`: the person's notes, accepts, rejections and redos, one per
//! line of `feedback.jsonl` in Studio's home, outside the repo and every
//! video's folder (L13). `make` puts the rejections into each new brief,
//! and the harness refuses a proposal that repeats one.

use std::io::Write;
use std::path::PathBuf;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use studio_harness::prompts;
use studio_harness::story::Rejected;

use crate::ops::Args;
use crate::project::{Result, Via};
use crate::store;

/// The longest an entry's text may be, in characters.
const TEXT: usize = 500;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Note,
    Accept,
    Reject,
    Redo,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Entry {
    pub id: u64,
    pub kind: Kind,
    /// The harness role the choice was the agent's in, such as story.
    pub role: String,
    /// The choice, in the person's words.
    pub text: String,
    pub at: Timestamp,
    pub via: Via,
    /// The video it was given on, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video: Option<String>,
}

pub fn file() -> PathBuf {
    store::home().join("feedback.jsonl")
}

/// Every entry, oldest first; none while the file is missing.
fn read() -> Result<Vec<Entry>> {
    let path = file();
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Ok(vec![]);
    };
    text.lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty())
        .map(|(n, l)| {
            serde_json::from_str(l)
                .map_err(|e| format!("{} line {} is not valid: {e}", path.display(), n + 1))
        })
        .collect()
}

/// Saves a new entry with the time, under the file's lock.
pub(crate) fn add(
    kind: Kind,
    role: &str,
    text: &str,
    via: Via,
    video: Option<&str>,
) -> Result<Entry> {
    let text = text.trim();
    if text.is_empty() {
        return Err("text: the choice, in the person's words".into());
    }
    if text.chars().count() > TEXT {
        return Err(format!("text: at most {TEXT} characters"));
    }
    if prompts::step(role).is_none() {
        let roles: Vec<&str> = prompts::STEPS.iter().map(|s| s.role).collect();
        return Err(format!("role: one of {}", roles.join(", ")));
    }
    let path = file();
    std::fs::create_dir_all(store::home())
        .map_err(|e| format!("can't make {}: {e}", store::home().display()))?;
    store::locked(&path, || {
        let entry = Entry {
            id: read()?.iter().map(|e| e.id + 1).max().unwrap_or(1),
            kind,
            role: role.into(),
            text: text.into(),
            at: Timestamp::now(),
            via,
            video: video.map(str::to_string),
        };
        let line = serde_json::to_string(&entry).map_err(|e| e.to_string())?;
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .and_then(|mut f| writeln!(f, "{line}"))
            .map_err(|e| format!("can't write {}: {e}", path.display()))?;
        Ok(entry)
    })
}

/// The saved rejections, as a brief carries them.
pub(crate) fn rejected() -> Result<Vec<Rejected>> {
    Ok(read()?
        .into_iter()
        .filter(|e| e.kind == Kind::Reject)
        .map(|e| Rejected {
            role: e.role,
            text: e.text,
        })
        .collect())
}

/// The `feedback` operation: lists the saved feedback, after adding an
/// entry or removing one.
pub(crate) fn feedback(a: &Args, via: Via) -> Result<Value> {
    match a.text("action").as_str() {
        "" | "list" => {}
        "add" => {
            let kind = serde_json::from_value(json!(a.text("kind")))
                .map_err(|_| "kind: note, accept, reject or redo")?;
            let video = a.opt("video");
            add(
                kind,
                &a.text("role"),
                &a.text("text"),
                via,
                video.as_deref(),
            )?;
        }
        "remove" => {
            let gone = a
                .number("id")
                .filter(|g| g.fract() == 0.0 && *g >= 1.0)
                .ok_or("id: an entry's id")? as u64;
            let path = file();
            store::locked(&path, || {
                let mut all = read()?;
                let before = all.len();
                all.retain(|e| e.id != gone);
                if all.len() == before {
                    return Err(format!("no feedback {gone}"));
                }
                let mut text = String::new();
                for e in &all {
                    text += &serde_json::to_string(e).map_err(|e| e.to_string())?;
                    text.push('\n');
                }
                // Through a temp file and a rename, so a reader sees the old
                // list or the new one.
                let tmp = path.with_extension("jsonl.tmp");
                std::fs::write(&tmp, text)
                    .and_then(|()| std::fs::rename(&tmp, &path))
                    .map_err(|e| format!("can't write {}: {e}", path.display()))
            })?;
        }
        other => return Err(format!("{other:?}: list, add or remove")),
    }
    Ok(json!({"feedback": read()?}))
}
