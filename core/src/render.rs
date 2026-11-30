//! The `render` job (docs/LIVE.md, "The render job"): each of a stream's
//! `edits/<name>.json` becomes `clips/<name>.mp4`, through the backend set
//! in `[render]` in config.toml. `local` calls mockingbird's `render` once
//! per edit on this Mac. `command` writes a manifest and runs the program
//! the user set, once for the batch, with no shell. The app holds no cloud
//! credentials and contacts no cloud machine: the command does that (D12).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use serde_json::{Value, json};

use crate::jobs::{self, Job};
use crate::project::{Project, Result};
use crate::store::{self, PROJECT_FILE};
use crate::{live, mockingbird};

const CLIPS: &str = "clips";
const EDITS: &str = "edits";
const CUTS: &str = "cuts";

/// Where a stream's clips are rendered.
#[derive(Debug, PartialEq)]
pub enum RenderBackend {
    Local,
    /// The program and its arguments, `{manifest}` among them.
    Command(Vec<String>),
}

impl RenderBackend {
    pub(crate) fn name(&self) -> &'static str {
        match self {
            RenderBackend::Local => "local",
            RenderBackend::Command(_) => "command",
        }
    }

    /// `[render]` in config.toml. No table, or no `backend`: local.
    pub fn from_config() -> Result<Self> {
        let config = store::read_config()?;
        let Some(r) = config.rest.get("render") else {
            return Ok(RenderBackend::Local);
        };
        let where_ = || format!("[render] in {}", store::config_path().display());
        match r.get("backend").map(|b| b.as_str()) {
            None | Some(Some("local")) => Ok(RenderBackend::Local),
            Some(Some("command")) => {
                let command: Option<Vec<String>> = r
                    .get("command")
                    .and_then(|c| c.as_array())
                    .and_then(|c| c.iter().map(|p| p.as_str().map(str::to_string)).collect());
                match command {
                    Some(c) if !c.is_empty() && Path::new(&c[0]).is_absolute() => {
                        Ok(RenderBackend::Command(c))
                    }
                    _ => Err(format!(
                        "{}: the command backend needs command = [\"/absolute/program\", \"{{manifest}}\"]",
                        where_()
                    )),
                }
            }
            _ => Err(format!("{}: backend is local or command", where_())),
        }
    }

    /// Renders each `(edit, out)` and returns the outs it didn't write, each
    /// with why. A clip that fails doesn't stop the rest.
    fn render(&self, dir: &Path, batch: &[(PathBuf, PathBuf)]) -> Result<Vec<(String, String)>> {
        let mut missing = vec![];
        match self {
            RenderBackend::Local => {
                let program = mockingbird::program()?;
                for (edit, out) in batch {
                    let args = json!({"project": edit, "out": out});
                    if let Err(e) = mockingbird::call(&program, "render", args) {
                        missing.push((stem(edit), e));
                    }
                    report(dir, edit, out, &mut missing);
                }
            }
            RenderBackend::Command(command) => {
                for (edit, _) in batch {
                    cuts_only(dir, edit)?;
                }
                let manifest = batch[0]
                    .1
                    .parent()
                    .and_then(Path::parent)
                    .expect("outs sit in the job's clips folder")
                    .join("manifest.json");
                let clips: Vec<Value> = batch
                    .iter()
                    .map(|(edit, out)| json!({"edit": edit, "out": out}))
                    .collect();
                let text = json!({"project": dir, "clips": clips}).to_string();
                fs::write(&manifest, text)
                    .map_err(|e| format!("can't write {}: {e}", manifest.display()))?;
                let m = manifest.to_string_lossy();
                let args: Vec<String> = command
                    .iter()
                    .map(|a| a.replace("{manifest}", &m))
                    .collect();
                // Stdout and stderr are the job's log. The runner leads the
                // job's process group, so a cancel stops the command too.
                let status = Command::new(&args[0])
                    .args(&args[1..])
                    .current_dir(dir)
                    .stdin(Stdio::null())
                    .status()
                    .map_err(|e| format!("can't run {}: {e}", args[0]))?;
                let why = match status.code() {
                    Some(0) => "the command didn't write it".to_string(),
                    _ => format!("the command {status} without writing it"),
                };
                for (edit, out) in batch {
                    if !out.is_file() {
                        missing.push((stem(edit), why.clone()));
                    }
                    report(dir, edit, out, &mut missing);
                }
            }
        }
        Ok(missing)
    }
}

fn stem(edit: &Path) -> String {
    edit.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Moves a whole clip from the job's folder into `clips/`, replacing an
/// old one, and says so in the log.
fn report(dir: &Path, edit: &Path, out: &Path, missing: &mut Vec<(String, String)>) {
    let name = stem(edit);
    if missing.iter().any(|(n, _)| *n == name) {
        return;
    }
    let to = dir.join(CLIPS).join(format!("{name}.mp4"));
    match place(out, &to) {
        Ok(()) => println!("{name}: {CLIPS}/{name}.mp4"),
        Err(e) => missing.push((name, e)),
    }
}

fn place(from: &Path, to: &Path) -> Result<()> {
    if !from.is_file() {
        return Err("no clip was written".into());
    }
    if fs::rename(from, to).is_ok() {
        return Ok(());
    }
    // Another disk: copy beside `to`, then rename, so `clips/` never holds half a clip.
    let tmp = to.with_extension("tmp");
    let r = fs::copy(from, &tmp)
        .and_then(|_| fs::rename(&tmp, to))
        .map_err(|e| format!("can't move it to {}: {e}", to.display()));
    if r.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    r
}

/// Every file an edit names: each clip's source, insert and sound, any
/// effect's file (a LUT), a music generator and the look. Paths are
/// absolute or relative to the edit's folder, as mockingbird reads them.
// ponytail: the keys (path, file, page, generator) mirror mockingbird's
// timeline schema (packages/timeline/src/index.ts). A new file key there
// must be added here, or the cuts-only check misses it.
fn named_files(edit: &Value) -> Vec<String> {
    fn walk(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::Object(m) => {
                for (k, v) in m {
                    match (k.as_str(), v) {
                        ("path" | "file" | "page" | "generator", Value::String(s)) => {
                            out.push(s.clone())
                        }
                        _ => walk(v, out),
                    }
                }
            }
            Value::Array(a) => a.iter().for_each(|v| walk(v, out)),
            _ => {}
        }
    }
    let mut out = vec![];
    walk(edit, &mut out);
    out
}

/// Refuses an edit that names a file outside `<stream>/cuts/`, links
/// followed, so only the cuts can leave this Mac (docs/LIVE.md, L3).
fn cuts_only(dir: &Path, edit: &Path) -> Result<()> {
    let rel = |p: &Path| p.strip_prefix(dir).unwrap_or(p).display().to_string();
    let text = fs::read_to_string(edit).map_err(|e| format!("{}: {e}", rel(edit)))?;
    let v: Value = serde_json::from_str(&text)
        .map_err(|e| format!("{} isn't a mockingbird project: {e}", rel(edit)))?;
    let cuts = dir
        .join(CUTS)
        .canonicalize()
        .map_err(|e| format!("{CUTS}/: {e}"))?;
    let base = edit.parent().unwrap_or(dir);
    for f in named_files(&v) {
        let ok = base
            .join(&f)
            .canonicalize()
            .is_ok_and(|real| real.starts_with(&cuts));
        if !ok {
            return Err(format!(
                "{} names {f}, which isn't in the stream's {CUTS}/ folder; \
                 the command backend sends only cuts, so nothing was sent",
                rel(edit)
            ));
        }
    }
    Ok(())
}

/// An edit argument: a `.json` file in the stream's `edits/`, as a
/// canonical path.
fn edit_path(dir: &Path, arg: &str) -> Result<PathBuf> {
    let path = dir.join(arg);
    let real = path.canonicalize().map_err(|e| format!("{arg}: {e}"))?;
    let edits = dir.join(EDITS).canonicalize().ok();
    if real.parent() != edits.as_deref()
        || real.extension().is_none_or(|e| e != "json")
        || !real.is_file()
    {
        return Err(format!(
            "{arg}: a render takes .json edit files in the stream's {EDITS}/ folder"
        ));
    }
    Ok(real)
}

/// Queues a render job for a stream's edits. `dir` is canonical. Refused
/// while a stream is live. The job's `tool` is the backend's name, so
/// `stream_start` can refuse while a `command` render runs.
pub fn start(dir: PathBuf, edits: &[String]) -> Result<Job> {
    if let Some(why) = live::held() {
        return Err(format!("a render can't start now: {why}"));
    }
    let p: Project = store::read(&dir.join(PROJECT_FILE))?;
    p.step(CLIPS)
        .map_err(|_| format!("a render needs a {CLIPS} step: use the live workflow"))?;
    if edits.is_empty() {
        return Err(format!(
            "a render needs edits: the {EDITS}/<name>.json files to render"
        ));
    }
    let mut paths = vec![];
    for e in edits {
        let p = edit_path(&dir, e)?;
        if !paths.contains(&p) {
            paths.push(p);
        }
    }
    let backend = RenderBackend::from_config()?;
    // Listed as the job's outputs once it's done.
    let values: BTreeMap<String, String> = paths
        .iter()
        .map(|p| {
            (
                format!("out_{}", stem(p)),
                format!("{CLIPS}/{}.mp4", stem(p)),
            )
        })
        .collect();
    let exe = std::env::current_exe().map_err(|e| format!("can't find this program: {e}"))?;
    let mut command = vec![
        exe.to_string_lossy().into_owned(),
        "render".into(),
        dir.to_string_lossy().into_owned(),
        backend.name().into(),
    ];
    command.extend(paths.iter().map(|p| p.to_string_lossy().into_owned()));
    jobs::queue(
        "render",
        backend.name(),
        command,
        Some(dir),
        Some(CLIPS.into()),
        values,
        None,
    )
}

/// `mockingbird-studio render <project> <backend> <edit>…`, run by the runner.
pub fn run(args: &[String]) -> ExitCode {
    let [dir, backend, edits @ ..] = args else {
        eprintln!("usage: mockingbird-studio render <project> <local|command> <edit>…");
        return ExitCode::from(2);
    };
    match render(Path::new(dir), backend, edits) {
        Ok(v) => {
            println!("{v}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("render: {e}");
            ExitCode::FAILURE
        }
    }
}

fn render(dir: &Path, name: &str, edits: &[String]) -> Result<Value> {
    if edits.is_empty() {
        return Err("no edits".into());
    }
    let backend = RenderBackend::from_config()?;
    if backend.name() != name {
        return Err(format!(
            "[render] backend is {} now, and this job was queued for {name}; start it again",
            backend.name()
        ));
    }
    // The job's own folder; the clips move into clips/ once whole.
    let work = match std::env::var("MOCKINGBIRD_STUDIO_JOB") {
        Ok(id) => jobs::jobs_dir().join(id).join(CLIPS),
        Err(_) => {
            std::env::temp_dir().join(format!("mockingbird-studio-render-{}", std::process::id()))
        }
    };
    for d in [&work, &dir.join(CLIPS)] {
        fs::create_dir_all(d).map_err(|e| format!("can't make {}: {e}", d.display()))?;
    }
    let batch: Vec<(PathBuf, PathBuf)> = edits
        .iter()
        .map(|e| {
            let e = PathBuf::from(e);
            let out = work.join(format!("{}.mp4", stem(&e)));
            let _ = fs::remove_file(&out);
            (e, out)
        })
        .collect();
    let missing = backend.render(dir, &batch)?;
    let made: Vec<String> = batch
        .iter()
        .map(|(e, _)| stem(e))
        .filter(|n| !missing.iter().any(|(m, _)| m == n))
        .collect();
    if missing.is_empty() {
        return Ok(json!({"clips": made}));
    }
    for (name, why) in &missing {
        eprintln!("{name}: {why}");
    }
    let names: Vec<&str> = missing.iter().map(|(n, _)| n.as_str()).collect();
    Err(format!(
        "{} of {} clips not rendered: {}; rendered: {}",
        missing.len(),
        batch.len(),
        names.join(", "),
        if made.is_empty() {
            "none".into()
        } else {
            made.join(", ")
        }
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_file_an_edit_names_is_found() {
        let edit = json!({
            "version": 1,
            "clips": [{"id": "c1", "path": "a.mp4", "from": 0, "to": 1,
                       "effects": [{"name": "lut", "file": "l.cube"}]}],
            "inserts": [{"id": "b1", "path": "b.png", "from": 0, "to": 1,
                         "box": {"x": 0, "y": 0, "w": 1, "h": 1, "path": [{"at": 0, "x": 0, "y": 0}]}}],
            "audio": [{"id": "a1", "path": "s.wav", "at": 0},
                      {"id": "a2", "generator": {"generator": "/g/lofi.js"}, "at": 0}],
            "look": {"file": "look.ts", "approved": true},
        });
        let mut got = named_files(&edit);
        got.sort();
        assert_eq!(
            got,
            ["/g/lofi.js", "a.mp4", "b.png", "l.cube", "look.ts", "s.wav"]
        );
    }

    #[test]
    fn only_files_in_cuts_pass() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join("s/cuts")).unwrap();
        fs::create_dir_all(root.path().join("s/edits")).unwrap();
        let dir = root.path().join("s").canonicalize().unwrap();
        fs::write(dir.join("cuts/01.mp4"), "v").unwrap();
        let rec = root.path().join("rec.mkv");
        fs::write(&rec, "the recording").unwrap();
        std::os::unix::fs::symlink(&rec, dir.join("cuts/link.mkv")).unwrap();
        fs::write(dir.join("edits/notes.mp4"), "v").unwrap();
        let edit = dir.join("edits/e.json");
        let check = |path: &str| {
            fs::write(&edit, json!({"clips": [{"path": path}]}).to_string()).unwrap();
            cuts_only(&dir, &edit)
        };
        check("../cuts/01.mp4").unwrap();
        check(dir.join("cuts/01.mp4").to_str().unwrap()).unwrap();
        for bad in [
            rec.to_str().unwrap(),
            "../cuts/link.mkv",
            "../cuts/../../rec.mkv",
            "notes.mp4",
            "../cuts/none.mp4",
        ] {
            let e = check(bad).unwrap_err();
            assert!(e.contains("edits/e.json names"), "{bad}: {e}");
        }
    }
}
