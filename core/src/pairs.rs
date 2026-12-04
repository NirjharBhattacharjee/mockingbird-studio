//! `pairs`: two made videos side by side with which is which hidden, the
//! person's choice and why, and what the choices come to (L2).
//!
//! `next` serves the two as `pairs/<pair>/A.mp4` and `B.mp4` in Studio's
//! home, in a shuffled order, and keeps which is which in
//! `pairs/open.json` until `choose`. Each choice is a line of
//! `pairs.jsonl`, with each side's video and the prompt version each of its
//! roles ran with, so the report doesn't change when a video is fixed later.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::hash::{BuildHasher, RandomState};
use std::io::Write;
use std::path::{Path, PathBuf};

use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use studio_harness::video::{Event, LOG, read_log};

use crate::ops::{self, Args};
use crate::project::{Result, Via};
use crate::store;

/// A random number, from the hasher std seeds per instance.
fn random() -> u64 {
    RandomState::new().hash_one(0u8)
}

fn dir() -> PathBuf {
    store::home().join("pairs")
}

fn open_file() -> PathBuf {
    dir().join("open.json")
}

fn choices_file() -> PathBuf {
    store::home().join("pairs.jsonl")
}

/// One side of a pair: its video, and each role's prompt version.
#[derive(Serialize, Deserialize, Clone)]
struct Side {
    video: String,
    #[serde(default)]
    prompts: BTreeMap<String, String>,
}

/// The pair waiting for a choice.
#[derive(Serialize, Deserialize)]
struct Open {
    pair: String,
    a: Side,
    b: Side,
    /// The served copies, A then B.
    files: [PathBuf; 2],
}

/// One saved choice: `pick` is A, B or tie.
#[derive(Serialize, Deserialize)]
struct Choice {
    at: Timestamp,
    pair: String,
    pick: String,
    reason: String,
    by: String,
    a: Side,
    b: Side,
}

/// The `pairs` operation.
pub(crate) fn pairs(a: &Args, via: Via) -> Result<Value> {
    match a.text("action").as_str() {
        "next" => next(via),
        "choose" => choose(a),
        "report" => report(),
        other => Err(format!("action: next, choose or report, not {other:?}")),
    }
}

/// What the person sees: the pair and its two files, and nothing of which
/// video each is.
fn shown(o: &Open) -> Value {
    json!({"pair": o.pair, "a": o.files[0], "b": o.files[1]})
}

/// The last prompt version each role ran with, from video `id`'s log.
fn prompts(id: &str) -> BTreeMap<String, String> {
    let log = store::home().join("videos").join(id).join(LOG);
    let (entries, _) = read_log(&log).unwrap_or_default();
    let mut out = BTreeMap::new();
    for e in entries {
        if let Event::Progress {
            role: Some(r),
            prompt: Some(p),
            ..
        }
        | Event::Usage {
            role: Some(r),
            prompt: Some(p),
            ..
        } = e.event
        {
            out.insert(r, p);
        }
    }
    out
}

/// The pair waiting for a choice, else a new one of two made videos.
fn next(via: Via) -> Result<Value> {
    if let Ok(o) = store::read_json::<Open>(&open_file())
        && o.files.iter().all(|f| f.is_file())
    {
        return Ok(shown(&o));
    }
    let list = ops::dispatch("make_list", &json!({}), via)?;
    let made: Vec<(String, PathBuf)> = list["videos"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| {
            let id = v["id"].as_str()?;
            let path = PathBuf::from(v["video"].as_str()?);
            path.is_file().then(|| (id.to_string(), path))
        })
        .collect();
    // Not a refusal: there's nothing to compare yet.
    if made.len() < 2 {
        return Ok(json!({"pair": null, "made": made.len()}));
    }
    let n = made.len() as u64;
    let r = random();
    let first = (r % n) as usize;
    // Any other one, so the two are never the same video.
    let second = (first + 1 + ((r / n) % (n - 1)) as usize) % made.len();
    // ponytail: random pairs; pick the least-judged pairs if some never come up.
    let (x, y) = if random() % 2 == 0 {
        (&made[first], &made[second])
    } else {
        (&made[second], &made[first])
    };
    let _ = fs::remove_dir_all(dir());
    let pair = format!("{:016x}", random());
    let folder = dir().join(&pair);
    fs::create_dir_all(&folder).map_err(|e| format!("can't make {}: {e}", folder.display()))?;
    let serve = |from: &Path, name: &str| -> Result<PathBuf> {
        let ext = from.extension().and_then(|e| e.to_str()).unwrap_or("mp4");
        let to = folder.join(format!("{name}.{ext}"));
        // A link: nothing is copied, so nothing heavy runs, live or not.
        fs::hard_link(from, &to).map_err(|e| {
            format!(
                "can't link {} into {} ({e}): Studio's home and its videos need to be on the same disk",
                from.display(),
                folder.display()
            )
        })?;
        Ok(to)
    };
    let o = Open {
        files: [serve(&x.1, "A")?, serve(&y.1, "B")?],
        pair,
        a: Side {
            video: x.0.clone(),
            prompts: prompts(&x.0),
        },
        b: Side {
            video: y.0.clone(),
            prompts: prompts(&y.0),
        },
    };
    store::write_json(&open_file(), &o)?;
    Ok(shown(&o))
}

/// Saves the choice on the open pair, then says which was which.
fn choose(a: &Args) -> Result<Value> {
    let pick = match a.text("pick").to_lowercase().as_str() {
        "a" => "A",
        "b" => "B",
        "tie" => "tie",
        _ => return Err("pick: A, B or tie".into()),
    };
    let reason = a.text("reason").trim().to_string();
    let by = a.text("by").trim().to_string();
    if reason.is_empty() || by.is_empty() {
        return Err("a choice needs its reason and the name of who chose".into());
    }
    let o: Open = store::read_json(&open_file())
        .map_err(|_| "no pair is open: ask for the next one first".to_string())?;
    if o.pair != a.text("pair") {
        return Err(format!(
            "pair {} isn't the one open, {}: ask for the next one",
            a.text("pair"),
            o.pair
        ));
    }
    // Claimed by a rename, so two choices on one pair can't both be saved.
    let claimed = dir().join(format!("{}.chosen", o.pair));
    fs::rename(open_file(), &claimed)
        .map_err(|_| "this pair was just chosen: ask for the next one".to_string())?;
    let c = Choice {
        at: Timestamp::now(),
        pair: o.pair,
        pick: pick.into(),
        reason,
        by,
        a: o.a,
        b: o.b,
    };
    let path = choices_file();
    let line = serde_json::to_string(&c).map_err(|e| e.to_string())? + "\n";
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .and_then(|mut f| f.write_all(line.as_bytes()))
        .map_err(|e| format!("can't write {}: {e}", path.display()))?;
    let _ = fs::remove_dir_all(dir());
    Ok(json!({"saved": c}))
}

/// Wins, losses and ties of one thing compared.
#[derive(Serialize, Default)]
struct Tally {
    wins: u32,
    losses: u32,
    ties: u32,
}

impl Tally {
    fn add(&mut self, won: Option<bool>) {
        match won {
            Some(true) => self.wins += 1,
            Some(false) => self.losses += 1,
            None => self.ties += 1,
        }
    }
}

/// Every choice, tallied per video and per role's prompt version. A
/// version counts only in pairs whose two sides ran that role with
/// different versions, so the difference is what's judged.
fn report() -> Result<Value> {
    let text = fs::read_to_string(choices_file()).unwrap_or_default();
    let choices: Vec<Choice> = text
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    Ok(tally(&choices))
}

fn tally(choices: &[Choice]) -> Value {
    let mut videos: BTreeMap<&str, Tally> = BTreeMap::new();
    let mut versions: BTreeMap<(&str, &str), Tally> = BTreeMap::new();
    let mut people = BTreeSet::new();
    let mut total = Tally::default();
    for c in choices {
        people.insert(c.by.as_str());
        let a_won = match c.pick.as_str() {
            "A" => Some(true),
            "B" => Some(false),
            _ => None,
        };
        total.add(a_won);
        let sides = [(&c.a, a_won), (&c.b, a_won.map(|w| !w))];
        for (side, won) in sides {
            videos.entry(&side.video).or_default().add(won);
        }
        let other = |s: &Side| if std::ptr::eq(s, &c.a) { &c.b } else { &c.a };
        for (side, won) in sides {
            for (role, version) in &side.prompts {
                // Only where both ran the role, with different versions.
                if matches!(other(side).prompts.get(role), Some(v) if v != version) {
                    versions.entry((role, version)).or_default().add(won);
                }
            }
        }
    }
    let row = |t: &Tally| json!({"wins": t.wins, "losses": t.losses, "ties": t.ties});
    json!({
        "pairs": choices.len(),
        "people": people.len(),
        "a_wins": total.wins,
        "b_wins": total.losses,
        "ties": total.ties,
        "videos": videos.iter().map(|(v, t)| {
            let mut r = row(t);
            r["video"] = json!(v);
            r
        }).collect::<Vec<_>>(),
        "prompts": versions.iter().map(|((role, version), t)| {
            let mut r = row(t);
            r["role"] = json!(role);
            r["version"] = json!(version);
            r
        }).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn side(video: &str, prompts: &[(&str, &str)]) -> Side {
        Side {
            video: video.into(),
            prompts: prompts
                .iter()
                .map(|(r, v)| (r.to_string(), v.to_string()))
                .collect(),
        }
    }

    #[test]
    fn a_version_counts_only_against_another_version_of_its_role() {
        let c = Choice {
            at: Timestamp::UNIX_EPOCH,
            pair: "p".into(),
            pick: "A".into(),
            reason: "r".into(),
            by: "Sam".into(),
            // Only A logged sound; both logged story, with different versions.
            a: side("x", &[("story", "s1"), ("sound", "m1")]),
            b: side("y", &[("story", "s2")]),
        };
        let r = tally(&[c]);
        assert_eq!(
            r["prompts"],
            json!([
                {"role": "story", "version": "s1", "wins": 1, "losses": 0, "ties": 0},
                {"role": "story", "version": "s2", "wins": 0, "losses": 1, "ties": 0},
            ])
        );
        assert_eq!(
            (r["pairs"].clone(), r["a_wins"].clone()),
            (json!(1), json!(1))
        );
    }
}
