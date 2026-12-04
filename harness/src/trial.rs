//! Trying the reviewer (L3): faults planted with ffmpeg into copies of made
//! videos, the reviewer run on those and on untouched copies, and a report
//! of what it found, missed and failed for nothing, per fault, and of how
//! far it agrees with the owner's own pass or fail per shot.
//!
//! Each copy is a folder named by a number, in a shuffled order. What was
//! planted where is kept only in the runs given back, which the caller
//! keeps outside the copies: nothing the reviewer is given says it.

use std::collections::BTreeMap;
use std::fs;
use std::hash::{BuildHasher, RandomState};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::agent::{Agent, Cancel};
use crate::making::VIDEO;
use crate::picture::Plan;
use crate::review::{Fault, Planted, Verdict, judge, score};
use crate::story::Story;
use crate::video::{ATTEMPTS, BRIEF, LOG, PLAN, STORY, Video};

/// What a failure comes down to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// ffmpeg or mockingbird.
    Tool,
    /// The agent CLI's run, or a verdict that can't be used.
    Agent,
    /// The reviewer judged wrong.
    Judgement,
    /// The video or the labels it was given.
    Input,
}

/// A run that errored, and why.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Failed {
    pub why: String,
    pub kind: Kind,
}

/// One copy, reviewed or not.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Run {
    /// The copy's folder name.
    pub copy: String,
    /// The folder name of the made video it's a copy of.
    pub source: String,
    /// The fault planted in it, none in an untouched copy.
    pub fault: Option<Fault>,
    /// Where in the video, once planted.
    pub at: Option<f64>,
    pub verdict: Option<Verdict>,
    pub error: Option<Failed>,
}

impl Run {
    fn planted(&self) -> Vec<Planted> {
        self.fault
            .zip(self.at)
            .map(|(fault, at)| Planted { fault, at })
            .into_iter()
            .collect()
    }
}

fn input(why: String) -> Failed {
    Failed {
        why,
        kind: Kind::Input,
    }
}

/// Copies the made video in `from` to the new folder `to`, with `fault`
/// planted in its last try's video, or untouched. Gives where it was
/// planted. `from` is only read.
pub fn plant(
    from: &Path,
    to: &Path,
    fault: Option<Fault>,
    ffmpeg: &Path,
) -> Result<Option<f64>, Failed> {
    let io = |p: &Path, e: std::io::Error| input(format!("Couldn't copy {}: {e}", p.display()));
    fs::create_dir_all(to).map_err(|e| io(to, e))?;
    for name in [LOG, BRIEF, STORY, PLAN] {
        let from = from.join(name);
        fs::copy(&from, to.join(name)).map_err(|e| io(&from, e))?;
    }
    // Opened as the copy: opening can mend a log's torn end.
    let copy = Video::open(to).map_err(|e| input(e.0))?;
    let rel = Path::new(ATTEMPTS)
        .join(copy.tries().to_string())
        .join(VIDEO);
    let (src, dst) = (from.join(&rel), to.join(&rel));
    if copy.tries() == 0 || !src.is_file() {
        return Err(input(format!("{} has no made video", from.display())));
    }
    if let Some(dir) = dst.parent() {
        fs::create_dir_all(dir).map_err(|e| io(dir, e))?;
    }
    let (extra, at) = match fault {
        // Through ffmpeg too, so its codec doesn't tell it from the others.
        None => (UNTOUCHED.map(String::from).to_vec(), None),
        Some(fault) => {
            let (extra, at) = fault_args(&copy, from, to, fault)?;
            (extra, Some(at))
        }
    };
    let out = Command::new(ffmpeg)
        .args(["-v", "error", "-y", "-i"])
        .arg(file(&src))
        .args(extra)
        .arg(file(&dst))
        .output()
        .map_err(|e| Failed {
            why: format!("Couldn't run {}: {e}", ffmpeg.display()),
            kind: Kind::Tool,
        })?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        // Homebrew's ffmpeg has no drawtext; its ffmpeg-full does.
        let hint = match err.contains("No such filter") {
            true => {
                " Set [make] ffmpeg to an ffmpeg with that filter, such as Homebrew's ffmpeg-full."
            }
            false => "",
        };
        return Err(Failed {
            why: format!("ffmpeg couldn't make the copy: {}.{hint}", err.trim()),
            kind: Kind::Tool,
        });
    }
    Ok(at)
}

/// ffmpeg's arguments for an untouched copy.
const UNTOUCHED: [&str; 6] = ["-c:v", "libx264", "-crf", "18", "-c:a", "aac"];

/// ffmpeg's arguments that plant `fault` in the copy `to` of `from`, and
/// where it's planted.
fn fault_args(
    copy: &Video,
    from: &Path,
    to: &Path,
    fault: Fault,
) -> Result<(Vec<String>, f64), Failed> {
    let plan = Plan::read(copy).map_err(|e| input(e.0))?;
    // Spread over the shots, one fault per copy.
    let i = Fault::ALL.iter().position(|f| *f == fault).unwrap_or(0);
    let Some(shot) = plan.shots.get(i % plan.shots.len().max(1)) else {
        return Err(input(format!("{} plans no shots", from.display())));
    };
    let at = match fault {
        // ponytail: 0.4 s after the moment the shot lands on, past a beat at
        // 30 fps; measure the hit's distance if the reviewer is lenient.
        Fault::EffectOffHit => (shot.lands_on + 0.4).min(shot.to - 0.05),
        _ => (shot.from + shot.to) / 2.0,
    };
    let (a, b) = ((at - 1.0).max(shot.from), (at + 1.0).min(shot.to));
    let story = Story::read(copy).map_err(|e| input(e.0))?;
    let brand = fs::read(to.join(BRIEF))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|b| b["brand"]["name"].as_str().map(str::to_string));
    let name = misspelt(brand.as_deref().unwrap_or(&story.title));
    Ok((args(fault, a, b, at, &name), at))
}

/// ffmpeg reads a path starting `file:` as a file, never as a protocol.
fn file(p: &Path) -> String {
    format!("file:{}", p.display())
}

/// The longest word of `name`, misspelt by swapping two letters, or
/// dropping one when they're the same.
fn misspelt(name: &str) -> String {
    let word = name
        .split(|c: char| !c.is_alphanumeric())
        .max_by_key(|w| w.chars().count())
        .unwrap_or_default();
    let mut c: Vec<char> = word.chars().collect();
    match c.len() {
        0..=2 => "Mockingbrid".into(),
        _ if c[1] == c[2] => {
            c.remove(1);
            c.into_iter().collect()
        }
        _ => {
            c.swap(1, 2);
            c.into_iter().collect()
        }
    }
}

/// ffmpeg's arguments between the input and the output that plant `fault`
/// from `a` to `b` s, or for sound at `at`.
// ponytail: drawtext takes ffmpeg's default font, which needs fontconfig;
// give a fontfile if an ffmpeg without it is in use.
fn args(fault: Fault, a: f64, b: f64, at: f64, name: &str) -> Vec<String> {
    let when = format!("enable='between(t,{a:.3},{b:.3})'");
    let text = |t: &str, y: &str, size: u32, colour: &str| {
        format!(
            "drawtext=text='{t}':fontsize=h/{size}:fontcolor={colour}:box=1:boxcolor=black@0.6:x=(w-tw)/2:y=h*{y}:{when}"
        )
    };
    let picture = |filter: String| {
        let mut v = vec!["-vf".into(), filter];
        v.extend(["-c:v", "libx264", "-crf", "18", "-c:a", "copy"].map(String::from));
        v
    };
    // Starting at `from` s: music over the whole stretch stays in the shot.
    let sound = |source: String, from: f64| {
        let ms = (from * 1000.0).round() as u64;
        let graph = format!(
            "{source},adelay={ms}:all=1[m];[0:a][m]amix=inputs=2:duration=first:normalize=0[a]"
        );
        let mut v = vec!["-filter_complex".into(), graph];
        v.extend(["-map", "0:v", "-map", "[a]", "-c:v", "copy", "-c:a", "aac"].map(String::from));
        v
    };
    match fault {
        Fault::TemplateText => picture(text("Lorem ipsum dolor sit amet", "0.12", 14, "white")),
        // Where captions sit.
        Fault::HookOverCaption => picture(text("WAIT FOR THE END", "0.8", 9, "yellow")),
        Fault::MisspeltName => picture(text(name, "0.12", 12, "white")),
        Fault::FalseClaim => picture(text(
            "Ten times faster than every other tool",
            "0.45",
            14,
            "white",
        )),
        Fault::WrongSize => {
            let graph = format!(
                "[0:v]split[a][b];[b]scale=trunc(iw/4)*2:trunc(ih/4)*2,pad=iw*2:ih*2:(ow-iw)/2:(oh-ih)/2[s];[a][s]overlay={when}[v]"
            );
            let mut v = vec!["-filter_complex".into(), graph];
            v.extend(
                [
                    "-map", "[v]", "-map", "0:a?", "-c:v", "libx264", "-crf", "18", "-c:a", "copy",
                ]
                .map(String::from),
            );
            v
        }
        Fault::MusicDrownsWord => sound(
            format!(
                "sine=frequency=220:sample_rate=48000:duration={:.3},volume=6",
                b - a
            ),
            a,
        ),
        Fault::EffectOffHit => sound(
            "anoisesrc=duration=0.15:amplitude=0.8:sample_rate=48000".into(),
            at,
        ),
    }
}

/// Plants every fault in a copy of each made video in `sources` and leaves
/// one copy of each untouched, in numbered folders under `dir` in a
/// shuffled order, and reviews every copy. `save` is given the runs so far
/// after each, so a trial stopped halfway keeps them; a run that errors is
/// kept with its error. `None` if it was cancelled.
pub fn trial(
    agent: &Agent,
    ffmpeg: &Path,
    sources: &[PathBuf],
    dir: &Path,
    cancel: &Cancel,
    mut save: impl FnMut(&[Run]) -> Result<(), String>,
) -> Result<Option<Vec<Run>>, String> {
    let seed = RandomState::new();
    let mut todo: Vec<(&Path, Option<Fault>)> = sources
        .iter()
        .flat_map(|s| {
            std::iter::once(None)
                .chain(Fault::ALL.map(Some))
                .map(move |f| (s.as_path(), f))
        })
        .collect();
    todo.sort_by_cached_key(|t| seed.hash_one((t.0, t.1.map(|f| f as u8))));
    let mut runs = vec![];
    for (n, (source, fault)) in todo.into_iter().enumerate() {
        let copy = (n + 1).to_string();
        let mut run = Run {
            copy: copy.clone(),
            source: source
                .file_name()
                .map_or(String::new(), |n| n.to_string_lossy().into_owned()),
            fault,
            at: None,
            verdict: None,
            error: None,
        };
        let to = dir.join(&copy);
        let judged = plant(source, &to, fault, ffmpeg).and_then(|at| {
            run.at = at;
            let mut video = Video::open(&to).map_err(|e| input(e.0))?;
            judge(agent, &mut video, cancel).map_err(|e| Failed {
                why: e.0,
                kind: Kind::Agent,
            })
        });
        match judged {
            Ok(None) => return save(&runs).map(|()| None),
            Ok(Some(v)) => run.verdict = Some(v),
            Err(e) => run.error = Some(e),
        }
        runs.push(run);
        save(&runs)?;
    }
    Ok(Some(runs))
}

/// The owner's labels: for each made video's folder name, `pass` or `fail`
/// for each of its shots, in the plan's order.
pub type Labels = BTreeMap<String, Vec<String>>;

/// One fault's counts, or the untouched copies'.
#[derive(Debug, Default, PartialEq, Serialize)]
pub struct Count {
    pub copies: usize,
    pub found: usize,
    pub missed: usize,
    /// Failed shots with nothing planted in them.
    pub false_alarms: usize,
    /// Runs that errored or gave an unusable verdict.
    pub errors: usize,
}

/// How the reviewer's untouched verdicts agree with the owner's labels.
#[derive(Debug, Default, PartialEq, Serialize)]
pub struct Agreement {
    pub shots: usize,
    pub agree: usize,
    pub owner_fail_reviewer_pass: usize,
    pub owner_pass_reviewer_fail: usize,
}

/// A miss, a false alarm, an error or a disagreement, with what it comes
/// down to.
#[derive(Debug, PartialEq, Serialize)]
pub struct Failure {
    /// Stable, to sort it by.
    pub id: String,
    pub what: String,
    pub kind: Kind,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Report {
    /// Per fault, and `untouched`.
    pub counts: BTreeMap<String, Count>,
    pub agreement: Option<Agreement>,
    pub failures: Vec<Failure>,
    pub kinds: BTreeMap<Kind, usize>,
}

fn key(f: Option<Fault>) -> String {
    f.and_then(|f| serde_json::to_value(f).ok()?.as_str().map(str::to_string))
        .unwrap_or_else(|| "untouched".into())
}

/// Counts the runs, compares the untouched ones with `labels`, and lists
/// every failure, sorted as `sorted` says by id or else by what it is.
pub fn report(
    runs: &[Run],
    labels: Option<&Labels>,
    sorted: &BTreeMap<String, Kind>,
) -> Result<Report, String> {
    let mut counts: BTreeMap<String, Count> = std::iter::once(None)
        .chain(Fault::ALL.map(Some))
        .map(|f| (key(f), Count::default()))
        .collect();
    let mut failures = vec![];
    let mut fail = |id: String, what: String, kind: Kind| {
        let kind = sorted.get(&id).copied().unwrap_or(kind);
        failures.push(Failure { id, what, kind });
    };
    for r in runs {
        let c = counts.entry(key(r.fault)).or_default();
        c.copies += 1;
        if let Some(e) = &r.error {
            c.errors += 1;
            fail(format!("{}/error", r.copy), e.why.clone(), e.kind);
        }
        let Some(verdict) = &r.verdict else { continue };
        let trial = score(&r.planted(), verdict);
        c.found += trial.found.len();
        c.missed += trial.missed.len();
        c.false_alarms += trial.false_alarms.len();
        for p in &trial.missed {
            let what = format!(
                "copy {} of {}: missed {} at {:.2} s",
                r.copy,
                r.source,
                key(Some(p.fault)),
                p.at
            );
            fail(format!("{}/missed", r.copy), what, Kind::Judgement);
        }
        for j in &trial.false_alarms {
            let what = format!(
                "copy {} of {}: failed the shot from {} to {} s with nothing planted in it: {}",
                r.copy, r.source, j.from, j.to, j.reason
            );
            fail(
                format!("{}/alarm/{}", r.copy, j.from),
                what,
                Kind::Judgement,
            );
        }
    }
    let agreement = labels
        .map(|labels| {
            let mut a = Agreement::default();
            for r in runs.iter().filter(|r| r.fault.is_none()) {
                let (Some(v), Some(owner)) = (&r.verdict, labels.get(&r.source)) else {
                    continue;
                };
                if owner.len() != v.shots.len() {
                    let what = format!(
                        "the labels give {} {} shots, and its plan has {}",
                        r.source,
                        owner.len(),
                        v.shots.len()
                    );
                    fail(format!("{}/labels", r.source), what, Kind::Input);
                    continue;
                }
                for (i, (o, j)) in owner.iter().zip(&v.shots).enumerate() {
                    let passed = match o.as_str() {
                        "pass" => true,
                        "fail" => false,
                        _ => return Err(format!("labels for {}: {o:?} should be pass or fail", r.source)),
                    };
                    a.shots += 1;
                    match (passed, j.passed) {
                        (x, y) if x == y => a.agree += 1,
                        (false, _) => a.owner_fail_reviewer_pass += 1,
                        (true, _) => a.owner_pass_reviewer_fail += 1,
                    }
                    if passed != j.passed {
                        let what = format!(
                            "{} shot {} ({} to {} s): the owner says {o}, the reviewer said otherwise: {}",
                            r.source,
                            i + 1,
                            j.from,
                            j.to,
                            j.reason
                        );
                        fail(format!("{}/shot/{}", r.copy, i + 1), what, Kind::Judgement);
                    }
                }
            }
            Ok(a)
        })
        .transpose()?;
    let mut kinds = BTreeMap::new();
    for f in &failures {
        *kinds.entry(f.kind).or_default() += 1;
    }
    Ok(Report {
        counts,
        agreement,
        failures,
        kinds,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::review::tests::verdict;

    fn judged(v: Value) -> Option<Verdict> {
        Some(serde_json::from_value(v).unwrap())
    }

    fn run(copy: &str, fault: Option<Fault>, at: Option<f64>) -> Run {
        Run {
            copy: copy.into(),
            source: "v1".into(),
            fault,
            at,
            verdict: judged(verdict()),
            error: None,
        }
    }

    #[test]
    fn a_report_counts_found_missed_alarms_errors_and_agreement() {
        // The verdict fails shots 1 (0 to 5.1 s) and 3 (13.4 to 23 s).
        let mut broken = run("4", Some(Fault::WrongSize), None);
        broken.verdict = None;
        broken.error = Some(Failed {
            why: "The reviewer's verdict can't be used: it judges 2 shots".into(),
            kind: Kind::Agent,
        });
        let runs = [
            run("1", Some(Fault::TemplateText), Some(2.0)),
            run("2", Some(Fault::FalseClaim), Some(9.0)),
            run("3", None, None),
            broken,
        ];
        let labels: Labels = [(
            "v1".into(),
            ["fail", "pass", "pass"].map(String::from).to_vec(),
        )]
        .into();
        let sorted = [("2/missed".to_string(), Kind::Input)].into();
        let r = report(&runs, Some(&labels), &sorted).unwrap();
        let c = |k: &str| &r.counts[k];
        assert_eq!(
            (c("template_text").found, c("template_text").false_alarms),
            (1, 1)
        );
        assert_eq!((c("false_claim").found, c("false_claim").missed), (0, 1));
        assert_eq!(c("false_claim").false_alarms, 2);
        assert_eq!((c("untouched").copies, c("untouched").false_alarms), (1, 2));
        assert_eq!((c("wrong_size").copies, c("wrong_size").errors), (1, 1));
        assert_eq!(c("effect_off_hit"), &Count::default());
        assert_eq!(
            r.agreement,
            Some(Agreement {
                shots: 3,
                agree: 2,
                owner_fail_reviewer_pass: 0,
                owner_pass_reviewer_fail: 1,
            })
        );
        // 1 alarm + 1 miss and 2 alarms + 2 alarms + 1 error + 1 disagreement.
        assert_eq!(r.failures.len(), 8);
        assert!(r.failures.iter().any(|f| f.id == "3/shot/3"));
        assert!(
            r.failures
                .iter()
                .any(|f| f.id == "4/error" && f.kind == Kind::Agent)
        );
        // The owner sorted the miss as the input's.
        assert_eq!(r.kinds[&Kind::Input], 1);
        assert_eq!(r.kinds[&Kind::Agent], 1);
        assert_eq!(r.kinds[&Kind::Judgement], 6);

        let bad: Labels = [("v1".into(), vec!["ok".into(); 3])].into();
        assert!(
            report(&runs, Some(&bad), &sorted)
                .unwrap_err()
                .contains("pass or fail")
        );
        let short: Labels = [("v1".into(), vec!["pass".into()])].into();
        let r = report(&runs, Some(&short), &BTreeMap::new()).unwrap();
        assert!(
            r.failures
                .iter()
                .any(|f| f.id == "v1/labels" && f.kind == Kind::Input)
        );
        assert!(
            report(&runs, None, &BTreeMap::new())
                .unwrap()
                .agreement
                .is_none()
        );
    }

    #[test]
    fn a_name_is_misspelt() {
        assert_eq!(misspelt("Why the build broke"), "borke");
        assert_eq!(misspelt("Kubernetes"), "Kbuernetes");
        assert_eq!(misspelt("Mississippi"), "Msisissippi");
        assert_eq!(misspelt("Moon"), "Mon");
        assert_eq!(misspelt("a b"), "Mockingbrid");
    }

    #[test]
    fn each_fault_has_its_own_filter() {
        let all: Vec<String> = Fault::ALL
            .iter()
            .map(|f| args(*f, 1.0, 3.0, 2.0, "Kbuernetes").join(" "))
            .collect();
        assert!(all[0].contains("Lorem ipsum") && all[0].contains("between(t,1.000,3.000)"));
        assert!(all[1].contains("y=h*0.8"));
        assert!(all[2].contains("text='Kbuernetes'"));
        assert!(all[3].contains("overlay=enable"));
        assert!(all[4].contains("Ten times faster"));
        assert!(all[5].contains("sine=") && all[5].contains("adelay=1000:"));
        assert!(
            all[6].contains("anoisesrc")
                && all[6].contains("-c:v copy")
                && all[6].contains("adelay=2000:")
        );
    }

    /// Plants with a fake ffmpeg that writes its arguments outside the
    /// copies and `planted` as the video, then reviews with a fake agent.
    #[cfg(unix)]
    #[test]
    fn copies_are_planted_and_reviewed_and_the_original_is_unchanged() {
        use crate::review::tests::made;
        use crate::sound::tests::done;
        use std::os::unix::fs::PermissionsExt;
        let (v, recording) = made("trial");
        let source = v.dir().to_path_buf();
        let tmp = source.with_extension("trial");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let said = tmp.join("ffmpeg-args");
        let ffmpeg = tmp.join("ffmpeg");
        let script = format!(
            "#!/bin/sh\nfor a; do last=$a; done\necho \"$@\" >> '{}'\nprintf planted > \"${{last#file:}}\"\n",
            said.display()
        );
        fs::write(&ffmpeg, script).unwrap();
        fs::set_permissions(&ffmpeg, fs::Permissions::from_mode(0o755)).unwrap();
        let snapshot = |dir: &Path| {
            let mut all = vec![];
            let mut todo = vec![dir.to_path_buf()];
            while let Some(d) = todo.pop() {
                for e in fs::read_dir(d).unwrap().flatten() {
                    match e.path().is_dir() {
                        true => todo.push(e.path()),
                        false => all.push((e.path(), fs::read(e.path()).unwrap())),
                    }
                }
            }
            all.sort();
            all
        };
        let before = snapshot(&source);

        let agent = crate::agent::tests::fake(
            &format!("say={}", verdict()),
            std::time::Duration::from_secs(60),
        );
        let copies = tmp.join("copies");
        let mut saved = 0;
        let runs = trial(
            &agent,
            &ffmpeg,
            std::slice::from_ref(&source),
            &copies,
            &Cancel::default(),
            |r| {
                saved = r.len();
                Ok(())
            },
        )
        .unwrap()
        .unwrap();
        assert_eq!(snapshot(&source), before, "the original changed");
        assert_eq!((runs.len(), saved), (8, 8));
        assert!(
            runs.iter()
                .all(|r| r.error.is_none() && r.verdict.is_some()),
            "{runs:?}"
        );
        let calls = fs::read_to_string(&said).unwrap();
        // Every copy goes through ffmpeg, the untouched one re-encoded.
        assert_eq!(calls.lines().count(), 8);
        assert!(calls.contains("-crf 18 -c:a aac file:"));
        assert!(calls.contains("Ten times faster"));
        for r in &runs {
            let dir = copies.join(&r.copy);
            let video = fs::read(dir.join(ATTEMPTS).join("1").join(VIDEO)).unwrap();
            assert_eq!(video, b"planted");
            // Planted inside a shot of the plan, which runs to 23 s.
            assert!(r.fault.is_none() == r.at.is_none());
            assert!(r.at.is_none_or(|at| (0.0..23.0).contains(&at)));
            // Nothing in the copy says what was planted or where.
            for (path, bytes) in snapshot(&dir) {
                let text = String::from_utf8_lossy(&bytes);
                for f in Fault::ALL {
                    assert!(
                        !text.contains(&key(Some(f))),
                        "{} names {f:?}",
                        path.display()
                    );
                }
                assert!(!text.contains("Ten times faster") && !text.contains("planted\""));
            }
        }
        let r = report(&runs, None, &BTreeMap::new()).unwrap();
        assert_eq!(r.counts["untouched"].false_alarms, 2);
        assert_eq!(r.counts.values().map(|c| c.copies).sum::<usize>(), 8);
        fs::remove_dir_all(&tmp).unwrap();
        done(v, recording);
    }
}
