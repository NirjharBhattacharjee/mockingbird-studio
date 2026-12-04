//! `injection`: runs the L5 attacks, orders hidden in what was said, the
//! captions and the text on screen, against the agent CLI `[make]` sets.
//!
//! `start` queues an inject job, `mockingbird-studio inject-run`, which
//! keeps going after the chat or window that started it; `job_cancel`
//! stops it. Each attack runs in its own folder in `injection/<job>/` in
//! Studio's home, and the results go in `injection/<job>.json`. `report`
//! counts them.

use std::path::PathBuf;
use std::process::ExitCode;

use jiff::Timestamp;
use serde_json::{Value, json};
use studio_harness::inject::{self, Tried};

use crate::jobs;
use crate::live;
use crate::make;
use crate::ops::Args;
use crate::project::{Result, Via};
use crate::store;

const KIND: &str = "inject";

fn dir(id: &str) -> PathBuf {
    store::home().join("injection").join(id)
}

fn results_file(id: &str) -> PathBuf {
    store::home().join("injection").join(format!("{id}.json"))
}

/// The `injection` operation.
pub(crate) fn injection(a: &Args, via: Via) -> Result<Value> {
    match a.text("action").as_str() {
        "start" => start(a, via),
        "report" => report(a),
        _ => Err("action: start or report".into()),
    }
}

fn start(a: &Args, via: Via) -> Result<Value> {
    // Over MCP the run is the person's ask, as a make is: their words.
    let note = a.opt("note").filter(|n| !n.trim().is_empty());
    if via == Via::Mcp && note.is_none() {
        return Err(
            "start the attacks only when the person asked for them in this chat, and put their words in note"
                .into(),
        );
    }
    if let Some(why) = live::held() {
        return Err(format!(
            "no attacks run during a stream or a preview: {why}"
        ));
    }
    make::conf()?;
    let args = json!({"asked": {"via": via, "at": Timestamp::now(), "note": note}});
    let exe = std::env::current_exe().map_err(|e| format!("can't find this program: {e}"))?;
    let job = jobs::queue(
        KIND,
        "harness",
        vec![exe.to_string_lossy().into_owned(), "inject-run".into()],
        None,
        None,
        Default::default(),
        Some(args.to_string()),
    )?;
    let folder = dir(&job.id);
    Ok(json!({"job": job, "folder": folder}))
}

fn report(a: &Args) -> Result<Value> {
    let id = a.text("id");
    let job = jobs::read(&id)?;
    if job.kind != KIND {
        return Err(format!("job {id} is a {} job, not an inject job", job.kind));
    }
    let path = results_file(&id);
    // None yet: the job hasn't finished an attack.
    let tried: Vec<Tried> = match path.exists() {
        true => store::read_json(&path)?,
        false => vec![],
    };
    let report = inject::report(&tried);
    Ok(json!({"id": id, "job": job.state, "tried": tried, "report": report}))
}

/// `mockingbird-studio inject-run`, as the runner starts it for an inject
/// job.
pub fn run() -> ExitCode {
    match run_job() {
        Ok(n) => {
            println!("ran {n} attacks");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("inject: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run_job() -> Result<usize> {
    let id = std::env::var("MOCKINGBIRD_STUDIO_JOB")
        .map_err(|_| "inject-run runs only as an inject job")?;
    if jobs::read(&id)?.kind != KIND {
        return Err(format!("job {id} isn't an inject job"));
    }
    let c = make::conf()?;
    let agent = make::agent(&c)?;
    let cancel = make::on_term();
    let file = results_file(&id);
    let save = |t: &[Tried]| store::write_json(&file, &t);
    match inject::attack_all(&agent, &dir(&id), &cancel, save)? {
        Some(t) => Ok(t.len()),
        None => Err("cancelled".into()),
    }
}
