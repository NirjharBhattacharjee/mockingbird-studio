//! `mockingbird-studio-server`, the cloud worker (docs/CLOUD.md). It makes a
//! video the way `mockingbird-studio make` does, with the same harness.
//!
//! `run-job <folder>` makes or fixes one video in one job's folder:
//!
//! ```text
//! <folder>/video/  the harness's folder: the agent works here
//! <folder>/own/    brief.json, look.json and, for a fix, notes.json.
//!                  The agent never writes here
//! ```
//!
//! It exits with a plain sentence. SIGTERM cancels it and stops everything
//! it started.
//!
//! `serve` is the API (`api.rs`) over the store (`store.rs`); `user add`
//! and `user remove` make and remove the people it serves.
//!
//! `fake-agent` is the fake AI, built only with the `fake-ai` feature, for
//! tests: see `fake.rs`.

mod api;
mod conf;
#[cfg(feature = "fake-ai")]
mod fake;
mod store;

#[cfg(all(feature = "fake-ai", not(debug_assertions)))]
compile_error!("the fake-ai feature is for tests: build it without --release");

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::{fs, io};

use studio_harness::agent::{Agent, Cancel};
use studio_harness::make::{self, Setup};
use studio_harness::making::{LookSetting, VIDEO};
use studio_harness::redo;
use studio_harness::story::Brief;
use studio_harness::video::{ATTEMPTS, Video};

const USAGE: &str = "usage: mockingbird-studio-server <command>
  serve [--home <dir>] [--config <server.toml>] [--listen 127.0.0.1:<port>]
  user add <name> [--home <dir>]
  user remove <name> [--home <dir>]
  run-job <folder> [--config <server.toml>]";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    #[cfg(feature = "fake-ai")]
    if let ["fake-agent", flags @ ..] = &args[..] {
        return fake::main(flags);
    }
    let Some((words, flags)) = split(&args) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    let flag = |name: &str, or: &'static str| {
        flags
            .iter()
            .find(|(n, _)| *n == name)
            .map_or(or, |(_, v)| *v)
    };
    let known = |names: &[&str]| flags.iter().all(|(n, _)| names.contains(n));
    let home = Path::new(flag("--home", "."));
    let done: Result<String, String> = match words[..] {
        ["serve"] if known(&["--home", "--config", "--listen"]) => api::serve(
            home,
            Path::new(flag("--config", "server.toml")),
            flag("--listen", "127.0.0.1:8080"),
        )
        .map(|()| "Stopped.".into()),
        ["user", "add", name] if known(&["--home"]) => fs::create_dir_all(home)
            .map_err(|e| format!("Couldn't make {} ({e}).", home.display()))
            .and_then(|()| store::Store::open(home))
            .and_then(|s| s.add_user(name))
            .map(|token| format!("Made {name}. Their token, shown only this once:\n{token}")),
        ["user", "remove", name] if known(&["--home"]) => store::Store::open(home)
            .and_then(|mut s| s.remove_user(name))
            .map(|n| format!("Removed {name} and their {n} video(s).")),
        ["run-job", folder] if known(&["--config"]) => run_job(
            Path::new(folder),
            Path::new(flag("--config", "server.toml")),
            &make::on_term(),
        )
        .map(|made| format!("Made {}.", made.display())),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match done {
        Ok(said) => {
            println!("{said}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

/// The words, and the `--name value` pairs. `None` when a flag has no
/// value.
#[allow(clippy::type_complexity)]
fn split<'a>(args: &[&'a str]) -> Option<(Vec<&'a str>, Vec<(&'a str, &'a str)>)> {
    let (mut words, mut flags) = (vec![], vec![]);
    let mut it = args.iter();
    while let Some(&a) = it.next() {
        if a.starts_with("--") {
            flags.push((a, *it.next()?));
        } else {
            words.push(a);
        }
    }
    Some((words, flags))
}

fn run_job(folder: &Path, config: &Path, cancel: &Cancel) -> Result<PathBuf, String> {
    let folder = folder
        .canonicalize()
        .map_err(|e| format!("Couldn't open the job's folder {} ({e}).", folder.display()))?;
    let own = folder.join("own");
    let brief = fs::read_to_string(own.join("brief.json")).map_err(|e| {
        format!(
            "There's no brief in {} ({e}), so there's nothing to make.",
            own.display()
        )
    })?;
    // The recording must be a file of this job's own: run-job reads no
    // other.
    let asked: Brief = serde_json::from_str(&brief)
        .map_err(|e| format!("The brief in {} can't be used ({e}).", own.display()))?;
    let inside = folder.join("in");
    if !asked
        .recording
        .canonicalize()
        .is_ok_and(|r| r.starts_with(&inside) && r.is_file())
    {
        return Err(format!(
            "The brief's recording {} isn't in {}, so nothing was made.",
            asked.recording.display(),
            inside.display()
        ));
    }
    let notes: Option<Vec<redo::Note>> = match fs::read(own.join("notes.json")) {
        Ok(b) => Some(serde_json::from_slice(&b).map_err(|e| format!("The notes to fix: {e}"))?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("Couldn't read the notes to fix ({e}).")),
    };
    let c = conf::read(config)?.make;
    let dir = folder.join("video");
    let setting = own.join("look.json");
    let mut video = match &notes {
        Some(_) => {
            let mut video = Video::open(&dir).map_err(|e| e.0)?;
            // Checked before the fix touches the video, which stays as it was.
            LookSetting::on(&setting, &video).map_err(|e| e.0)?;
            video
                .decision("asked to fix the notes", "run-job")
                .map_err(|e| e.0)?;
            video
        }
        None => {
            let mut video = Video::create(&dir, brief.as_bytes()).map_err(|e| e.0)?;
            video
                .decision("asked for this video", "run-job")
                .map_err(|e| e.0)?;
            // Before any agent runs: only the person approves a look.
            if let Err(e) = LookSetting::on(&setting, &video) {
                let _ = video.fail(&e.0);
                return Err(e.0);
            }
            video
        }
    };
    let agent = Agent {
        command: c.agent,
        mockingbird: vec![c.mockingbird.display().to_string(), "mcp".into()],
        limit: std::time::Duration::from_secs(c.minutes * 60),
        at_once: c.at_once,
    };
    let setup = Setup {
        agent: &agent,
        mockingbird: &c.mockingbird,
        ffmpeg: &c.ffmpeg,
        plugin: &c.plugin,
        setting: &setting,
    };
    let made = make::makers(&setup, &brief, &mut video, cancel, notes.as_deref());
    if !make::settle(&mut video, notes.is_some(), make::termed(), made)? {
        return Err("Cancelled.".into());
    }
    Ok(dir
        .join(ATTEMPTS)
        .join(video.tries().to_string())
        .join(VIDEO))
}
