//! A redo of an ended stream's `cuts` re-cuts every marker: it queues the
//! prep job (which overwrites each cut in `redo`), sends `edits` back, and is
//! written to project.toml. It removes nothing, so no failure leaves a cut
//! missing. Refused while any job of the stream is queued or
//! running, and when prep can't be queued: then nothing is saved.

use std::fs;

use serde_json::json;
use studio_core::ops::dispatch;
use studio_core::project::Via;

#[test]
fn a_redo_of_cuts_queues_prep_again() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path().join("home");
    // SAFETY: set before any thread this test starts reads the environment.
    unsafe { std::env::set_var("MOCKINGBIRD_STUDIO_HOME", &home) };
    let dir = t.path().join("stream");
    let run = |op: &str, args: serde_json::Value| dispatch(op, &args, Via::Cli);
    run(
        "project_new",
        json!({"dir": dir, "title": "S", "workflow": "live"}),
    )
    .unwrap();
    run("stream_start", json!({"project": dir})).unwrap();
    run("mark", json!({"minutes": 1})).unwrap();
    run("mark", json!({"minutes": 1})).unwrap();
    let rec = t.path().join("rec.mkv");
    fs::write(&rec, "").unwrap();
    let v = run("stream_end", json!({"project": dir, "recording": rec})).unwrap();
    let first = v["prep"]["id"].as_str().unwrap().to_string();

    // What the first prep run leaves: two cuts, `cuts` done, then the edits.
    let cuts = dir.join("cuts");
    fs::create_dir_all(&cuts).unwrap();
    let files = ["01.mp4", "01.txt", "02.mp4", "02.txt"];
    for f in files {
        fs::write(cuts.join(f), "x").unwrap();
    }
    let rel: Vec<String> = files.iter().map(|f| format!("cuts/{f}")).collect();
    run(
        "submit",
        json!({"project": dir, "step": "cuts", "files": rel}),
    )
    .unwrap();
    fs::create_dir_all(dir.join("edits")).unwrap();
    fs::write(dir.join("edits/a.json"), "{}").unwrap();
    run(
        "submit",
        json!({"project": dir, "step": "edits", "files": ["edits/a.json"]}),
    )
    .unwrap();

    // The first prep job is still queued: no redo yet.
    let redo = json!({"project": dir, "step": "cuts", "note": "wider pad"});
    let e = run("redo", redo.clone()).unwrap_err();
    assert!(e.contains("prep job"), "{e}");
    // It finished.
    let job = home.join("jobs").join(&first).join("job.toml");
    let done = fs::read_to_string(&job)
        .unwrap()
        .replace("state = \"queued\"", "state = \"done\"");
    fs::write(&job, done.clone()).unwrap();

    // A render is reading the cuts.
    let toml = || fs::read_to_string(dir.join("project.toml")).unwrap();
    let before = toml();
    let render = home.join("jobs").join("render-1");
    fs::create_dir_all(&render).unwrap();
    let running = done
        .replace(&first, "render-1")
        .replace("state = \"done\"", "state = \"running\"")
        .replace("tool = \"prep\"", "tool = \"render\"");
    fs::write(render.join("job.toml"), &running).unwrap();
    let e = run("redo", redo.clone()).unwrap_err();
    assert!(e.contains("render"), "{e}");
    assert_eq!(toml(), before);
    assert!(cuts.join("01.mp4").exists());
    fs::remove_dir_all(&render).unwrap();

    // Prep can't be queued: the jobs folder is a file.
    let jobs = home.join("jobs");
    let aside = home.join("jobs-aside");
    fs::rename(&jobs, &aside).unwrap();
    fs::write(&jobs, "").unwrap();
    run("redo", redo.clone()).unwrap_err();
    assert_eq!(toml(), before);
    fs::remove_file(&jobs).unwrap();
    fs::rename(&aside, &jobs).unwrap();
    for f in files {
        assert!(cuts.join(f).exists(), "{f} was removed");
    }

    let v = run("redo", redo).unwrap();
    assert_eq!(v["decision"], "redo", "{v}");
    assert!(v["at"].is_string(), "{v}");
    assert_eq!(v["prep_job"]["kind"], "prep", "{v}");
    assert_eq!(v["prep_job"]["state"], "queued", "{v}");
    assert_ne!(v["prep_job"]["id"], first.as_str());
    for f in files {
        let kept = fs::read_to_string(cuts.join(f)).unwrap();
        assert_eq!(kept, "x", "{f} is left for prep to overwrite");
    }
    let s = run("status", json!({"project": dir})).unwrap();
    assert_eq!(s["steps"][0]["state"], "redo", "{s}");
    assert_eq!(s["steps"][1]["state"], "redo", "edits goes back too: {s}");
    assert!(toml().contains("wider pad"));
}
