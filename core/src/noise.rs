//! `noise`: the same brief made several times, to see how much the results
//! vary by chance (L4).
//!
//! `start` queues one noise job, `mockingbird-studio noise-run`, which
//! makes the videos one after another as `make-run` makes one, in
//! `videos/<job id>-<n>/`. `job_cancel` and the batch's time limit stop all
//! of it. `report` and `compare` read the videos' logs.

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use jiff::Timestamp;
use serde_json::{Value, json};
use studio_harness::noise::{self, Run, Stopped};

use crate::jobs::{self, Job};
use crate::make;
use crate::ops::Args;
use crate::project::{Result, Via};

const KIND: &str = "noise";
const RUNS: u64 = 3;
const MOST: u64 = 20;
/// A run's share of the batch's time limit unless `minutes` says.
const MINUTES: u64 = 120;

/// The `noise` operation.
pub(crate) fn noise(a: &Args, via: Via) -> Result<Value> {
    match a.text("action").as_str() {
        "start" => start(a, via),
        "report" => Ok(report(&a.text("id"))?.0),
        "compare" => compare(a),
        _ => Err("action: start, report or compare".into()),
    }
}

/// The whole number `key` gives, from 1 to `most`.
fn whole(a: &Args, key: &str, unset: u64, most: u64) -> Result<u64> {
    match a.number(key) {
        None => Ok(unset),
        Some(n) if n.fract() == 0.0 && (1.0..=most as f64).contains(&n) => Ok(n as u64),
        Some(_) => Err(format!("{key}: a whole number from 1 to {most}")),
    }
}

fn start(a: &Args, via: Via) -> Result<Value> {
    // Over MCP the runs are the person's ask, as a make is: their words.
    let note = a.opt("note").filter(|n| !n.trim().is_empty());
    if via == Via::Mcp && note.is_none() {
        return Err(
            "start noise runs only when the person asked for them in this chat, and put their words in note"
                .into(),
        );
    }
    let runs = whole(a, "runs", RUNS, MOST)?;
    let minutes = whole(a, "minutes", runs * MINUTES, 100_000)?;
    let args = json!({
        "brief": make::brief(a)?,
        "runs": runs,
        "minutes": minutes,
        "asked": {"via": via, "at": Timestamp::now(), "note": note},
    });
    let exe = std::env::current_exe().map_err(|e| format!("can't find this program: {e}"))?;
    let job = jobs::queue(
        KIND,
        "harness",
        vec![exe.to_string_lossy().into_owned(), "noise-run".into()],
        None,
        None,
        Default::default(),
        Some(args.to_string()),
    )?;
    let folders = folders(&job.id, runs);
    Ok(json!({"job": job, "folders": folders}))
}

fn folders(id: &str, runs: u64) -> Vec<PathBuf> {
    (1..=runs)
        .map(|n| make::video_dir(&format!("{id}-{n}")))
        .collect()
}

/// The noise job `id`, refusing any other, and its arguments.
fn job(id: &str) -> Result<(Job, Value)> {
    let job = jobs::read(id)?;
    if job.kind != KIND {
        return Err(format!("job {id} is a {} job, not a noise job", job.kind));
    }
    let args = job
        .args
        .as_deref()
        .and_then(|a| serde_json::from_str(a).ok())
        .ok_or("the noise job has no brief")?;
    Ok((job, args))
}

fn report(id: &str) -> Result<(Value, Value, Vec<Run>)> {
    let (job, args) = job(id)?;
    jobs::wake(std::slice::from_ref(&job));
    let runs: Vec<Run> = folders(id, args["runs"].as_u64().unwrap_or(0))
        .iter()
        .map(|d| noise::run_of(d))
        .collect();
    let report = json!({
        "id": id,
        "job": job.state,
        "error": job.error,
        "brief": args["brief"],
        "runs": runs,
        "tally": noise::tally(&runs),
    });
    Ok((report, args, runs))
}

fn compare(a: &Args) -> Result<Value> {
    let (x, x_args, x_runs) = report(&a.text("id"))?;
    let (y, y_args, y_runs) = report(&a.text("other"))?;
    for key in ["recording", "line", "length", "layout"] {
        if x_args["brief"][key] != y_args["brief"][key] {
            return Err(format!(
                "the two sets differ in their {key}: compare runs of the same brief"
            ));
        }
    }
    Ok(json!({"a": x, "b": y, "compared": noise::compare(&x_runs, &y_runs)}))
}

/// `mockingbird-studio noise-run`, as the runner starts it for a noise job.
pub fn run() -> ExitCode {
    match run_job() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("noise: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run_job() -> Result<()> {
    let id = std::env::var("MOCKINGBIRD_STUDIO_JOB")
        .map_err(|_| "noise-run runs only as a noise job")?;
    let (_, args) = job(&id)?;
    let brief = args["brief"].to_string();
    let asked = args["asked"].to_string();
    let minutes = args["minutes"].as_u64().unwrap_or(MINUTES);
    let folders = folders(&id, args["runs"].as_u64().unwrap_or(0));
    let limit = Duration::from_secs(minutes * 60);
    noise::batch(&folders, limit, &make::on_term(), |dir, cancel| {
        let made = make::fresh(dir, &brief, &asked)
            .and_then(|mut v| make::produce(&mut v, &brief, cancel, None));
        match &made {
            Ok(true) => println!("made {}", dir.display()),
            Ok(false) => println!("cancelled {}", dir.display()),
            Err(e) => println!("failed {}: {e}", dir.display()),
        }
        made
    })
    .map_err(|stopped| match stopped {
        Stopped::Cancelled => "cancelled".into(),
        Stopped::TimeLimit => format!("the batch's time limit of {minutes} minutes ran out"),
    })
}
