//! `reviewer_trial`: tries the reviewer on made videos, with faults planted
//! in copies of them and on untouched copies (L3).
//!
//! `start` queues a trial job, `mockingbird-studio trial-run`, which keeps
//! going after the chat or window that started it; `job_cancel` stops it.
//! The copies go in `trials/<job>/` in Studio's home, and what was planted
//! where only in `trials/<job>.json`, outside them. `report` counts the
//! runs, against the owner's labels when given their file; `sort` sorts a
//! failure into tool, agent, judgement or input.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::ExitCode;

use jiff::Timestamp;
use serde_json::{Value, json};
use studio_harness::trial::{self, Kind, Labels, Run};
use studio_harness::video::LOG;

use crate::jobs;
use crate::live;
use crate::make;
use crate::ops::Args;
use crate::project::{Result, Via};
use crate::store;

const KIND: &str = "trial";

fn dir(id: &str) -> PathBuf {
    store::home().join("trials").join(id)
}

fn runs_file(id: &str) -> PathBuf {
    store::home().join("trials").join(format!("{id}.json"))
}

fn sorted_file(id: &str) -> PathBuf {
    store::home()
        .join("trials")
        .join(format!("{id}.sorted.json"))
}

/// The `reviewer_trial` operation.
pub(crate) fn reviewer_trial(a: &Args, via: Via) -> Result<Value> {
    match a.text("action").as_str() {
        "start" => start(a, via),
        "report" => report(a),
        "sort" => sort(a),
        _ => Err("action: start, report or sort".into()),
    }
}

fn start(a: &Args, via: Via) -> Result<Value> {
    // Over MCP a trial is the person's ask, as a make is: their words.
    let note = a.opt("note").filter(|n| !n.trim().is_empty());
    if via == Via::Mcp && note.is_none() {
        return Err(
            "start a trial only when the person asked for it in this chat, and put their words in note"
                .into(),
        );
    }
    if let Some(why) = live::held() {
        return Err(format!("no trial runs during a stream or a preview: {why}"));
    }
    let ids: Vec<String> = a
        .text("videos")
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if ids.is_empty() {
        return Err("videos: the made videos' ids, separated by commas".into());
    }
    for id in &ids {
        if !jobs::valid_id(id) || !make::video_dir(id).join(LOG).is_file() {
            return Err(format!("{id} isn't a made video's id"));
        }
    }
    make::conf()?;
    let args = json!({
        "videos": ids,
        "asked": {"via": via, "at": Timestamp::now(), "note": note},
    });
    let exe = std::env::current_exe().map_err(|e| format!("can't find this program: {e}"))?;
    let job = jobs::queue(
        KIND,
        "harness",
        vec![exe.to_string_lossy().into_owned(), "trial-run".into()],
        None,
        None,
        Default::default(),
        Some(args.to_string()),
    )?;
    let folder = dir(&job.id);
    Ok(json!({"job": job, "folder": folder}))
}

/// The trial job `id`, refusing any other.
fn job(a: &Args) -> Result<String> {
    let id = a.text("id");
    let job = jobs::read(&id)?;
    if job.kind != KIND {
        return Err(format!("job {id} is a {} job, not a trial", job.kind));
    }
    Ok(id)
}

fn sorted(id: &str) -> Result<BTreeMap<String, Kind>> {
    let path = sorted_file(id);
    match path.exists() {
        true => store::read_json(&path),
        false => Ok(BTreeMap::new()),
    }
}

fn report(a: &Args) -> Result<Value> {
    let id = job(a)?;
    let path = runs_file(&id);
    // None yet: the job hasn't reviewed a copy.
    let runs: Vec<Run> = match path.exists() {
        true => store::read_json(&path)?,
        false => vec![],
    };
    let labels: Option<Labels> = a
        .opt("labels")
        .map(|p| store::read_json(p.as_ref()))
        .transpose()?;
    let report = trial::report(&runs, labels.as_ref(), &sorted(&id)?)?;
    let job = jobs::read(&id)?;
    Ok(json!({"id": id, "job": job.state, "runs": runs, "report": report}))
}

fn sort(a: &Args) -> Result<Value> {
    let id = job(a)?;
    let failure = a.text("failure");
    if failure.trim().is_empty() {
        return Err("failure: a failure's id, as report gives it".into());
    }
    let kind: Kind = serde_json::from_value(json!(a.text("kind")))
        .map_err(|_| "kind: tool, agent, judgement or input")?;
    let path = sorted_file(&id);
    store::locked(&path, || {
        let mut all = sorted(&id)?;
        all.insert(failure, kind);
        store::write_json(&path, &all)?;
        Ok(json!({"id": id, "sorted": all}))
    })
}

/// `mockingbird-studio trial-run`, as the runner starts it for a trial
/// job.
pub fn run() -> ExitCode {
    match run_job() {
        Ok(n) => {
            println!("reviewed {n} copies");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("trial: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run_job() -> Result<usize> {
    let id = std::env::var("MOCKINGBIRD_STUDIO_JOB")
        .map_err(|_| "trial-run runs only as a trial job")?;
    let job = jobs::read(&id)?;
    let args: Value = job
        .args
        .as_deref()
        .and_then(|a| serde_json::from_str(a).ok())
        .ok_or("the trial job has no videos")?;
    let sources: Vec<PathBuf> = args["videos"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|id| jobs::valid_id(id))
        .map(make::video_dir)
        .collect();
    let c = make::conf()?;
    let agent = make::agent(&c)?;
    let cancel = make::on_term();
    let file = runs_file(&id);
    let save = |runs: &[Run]| store::write_json(&file, &runs);
    match trial::trial(&agent, &c.ffmpeg, &sources, &dir(&id), &cancel, save)? {
        Some(runs) => Ok(runs.len()),
        None => Err("cancelled".into()),
    }
}
