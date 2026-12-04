//! Noise (L4): the same brief made several times, as separate videos, to
//! see how much the results vary by chance. [`batch`] makes them one after
//! another; everything reported is read back from each video's
//! `log.jsonl`.
//!
//! Two sets of runs are compared by their spread, the lowest and highest a
//! measure came out across a set's runs: where the two spreads meet, the
//! difference is inside the noise and neither set is called better.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use serde::Serialize;

use crate::agent::Cancel;
use crate::run;
use crate::video::{Event, LOG, State, read_log};

/// The fewest values a set needs before its spread says anything.
// ponytail: min and max of three runs is a crude, wary spread; use an exact
// test once batches are big enough to pay for one.
pub const ENOUGH: usize = 3;

/// Why a batch didn't make every run.
#[derive(Debug, PartialEq)]
pub enum Stopped {
    Cancelled,
    TimeLimit,
}

/// Makes a video in each of `dirs`, one after another, with `make`, which
/// answers false if it was cancelled. A run that fails doesn't stop the
/// others. `cancel`, or `limit` passing, cancels the run under way and
/// starts no more.
pub fn batch(
    dirs: &[PathBuf],
    limit: Duration,
    cancel: &Cancel,
    mut make: impl FnMut(&Path, &Cancel) -> Result<bool, String>,
) -> Result<(), Stopped> {
    let stop = cancel.child();
    let late = AtomicBool::new(false);
    let cut = thread::scope(|s| {
        let (done, wait) = mpsc::channel::<()>();
        let (stop, late) = (&stop, &late);
        s.spawn(move || {
            if wait.recv_timeout(limit) == Err(RecvTimeoutError::Timeout) {
                late.store(true, Ordering::SeqCst);
                stop.cancel();
            }
        });
        // Asked again after the last run: a stop can land during it.
        let cut = dirs
            .iter()
            .any(|dir| stop.asked() || matches!(make(dir, stop), Ok(false)))
            || stop.asked();
        drop(done);
        cut
    });
    match (cut, late.load(Ordering::SeqCst)) {
        (false, _) => Ok(()),
        (true, false) => Err(Stopped::Cancelled),
        (true, true) => Err(Stopped::TimeLimit),
    }
}

/// How one run ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Ended {
    /// The video was made: it passed its checks and the reviewer.
    Passed,
    Failed,
    Cancelled,
    /// Started, and not ended: still going, or cut off.
    Unfinished,
    NotRun,
}

/// One run, as its video's log tells it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Run {
    /// The video's folder name.
    pub video: String,
    pub ended: Ended,
    /// Why it failed.
    pub why: Option<String>,
    pub tries: u32,
    pub seconds: Option<f64>,
    /// What the agent CLI said its runs cost; missing if any didn't say.
    pub cost_usd: Option<f64>,
}

/// The run in the video folder `dir`.
pub fn run_of(dir: &Path) -> Run {
    let mut r = Run {
        video: dir
            .file_name()
            .map_or(String::new(), |n| n.to_string_lossy().into_owned()),
        ended: Ended::NotRun,
        why: None,
        tries: 0,
        seconds: None,
        cost_usd: None,
    };
    if !dir.join(LOG).exists() {
        return r;
    }
    r.ended = Ended::Unfinished;
    let entries = match read_log(&dir.join(LOG)) {
        Ok((entries, _)) => entries,
        Err(e) => {
            r.why = Some(e.0);
            return r;
        }
    };
    for e in &entries {
        match &e.event {
            Event::State { to, fix } => {
                r.ended = match to {
                    State::Ready => Ended::Passed,
                    State::Failed => Ended::Failed,
                    State::Cancelled => Ended::Cancelled,
                    _ => Ended::Unfinished,
                };
                r.why = fix.clone();
            }
            Event::Try { n } => r.tries = *n,
            _ => {}
        }
    }
    let total = run::report(&entries).total;
    r.seconds = Some(total.seconds);
    r.cost_usd = total.cost_usd;
    r
}

/// The lowest and highest of `n` values.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Spread {
    pub n: usize,
    pub low: f64,
    pub high: f64,
}

fn spread(values: impl Iterator<Item = f64>) -> Option<Spread> {
    values.fold(None, |s, v| {
        Some(match s {
            None => Spread {
                n: 1,
                low: v,
                high: v,
            },
            Some(s) => Spread {
                n: s.n + 1,
                low: s.low.min(v),
                high: s.high.max(v),
            },
        })
    })
}

/// A set of runs added up.
#[derive(Debug, PartialEq, Serialize)]
pub struct Tally {
    pub runs: usize,
    pub passed: usize,
    pub failed: usize,
    pub cancelled: usize,
    pub unfinished: usize,
    pub not_run: usize,
    /// `passed` out of `runs`: every run counts, however it ended.
    pub pass_rate: f64,
    /// 1 for a pass, 0 for a fail, over the runs that did either.
    pub pass: Option<Spread>,
    /// Over the runs that passed.
    pub tries: Option<Spread>,
    pub seconds: Option<Spread>,
    pub cost_usd: Option<Spread>,
}

pub fn tally(runs: &[Run]) -> Tally {
    let count = |e| runs.iter().filter(|r| r.ended == e).count();
    let passed = || runs.iter().filter(|r| r.ended == Ended::Passed);
    Tally {
        runs: runs.len(),
        passed: count(Ended::Passed),
        failed: count(Ended::Failed),
        cancelled: count(Ended::Cancelled),
        unfinished: count(Ended::Unfinished),
        not_run: count(Ended::NotRun),
        pass_rate: count(Ended::Passed) as f64 / runs.len().max(1) as f64,
        pass: spread(runs.iter().filter_map(|r| match r.ended {
            Ended::Passed => Some(1.0),
            Ended::Failed => Some(0.0),
            _ => None,
        })),
        tries: spread(passed().map(|r| f64::from(r.tries))),
        seconds: spread(passed().filter_map(|r| r.seconds)),
        cost_usd: spread(passed().filter_map(|r| r.cost_usd)),
    }
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Compared {
    /// `pass`, `tries`, `seconds` or `cost_usd`.
    pub measure: &'static str,
    pub a: Option<Spread>,
    pub b: Option<Spread>,
    /// `no change`, `a is better` or `b is better`.
    pub verdict: &'static str,
    /// Why it's no change.
    pub why: Option<String>,
}

/// Compares two sets of runs on each measure. More passes are better, and
/// fewer tries, seconds and dollars.
pub fn compare(a: &[Run], b: &[Run]) -> Vec<Compared> {
    // A run that was cancelled or never ended could have gone either way.
    let open = a
        .iter()
        .chain(b)
        .any(|r| !matches!(r.ended, Ended::Passed | Ended::Failed));
    let (x, y) = (tally(a), tally(b));
    [
        ("pass", x.pass, y.pass),
        ("tries", x.tries, y.tries),
        ("seconds", x.seconds, y.seconds),
        ("cost_usd", x.cost_usd, y.cost_usd),
    ]
    .into_iter()
    .map(|(measure, a, b)| {
        let higher = measure == "pass";
        let told = match (a, b) {
            _ if higher && open => Err("a run was cancelled or didn't finish".to_string()),
            (Some(a), Some(b)) if a.n >= ENOUGH && b.n >= ENOUGH => {
                if a.low > b.high {
                    Ok(if higher { "a is better" } else { "b is better" })
                } else if b.low > a.high {
                    Ok(if higher { "b is better" } else { "a is better" })
                } else {
                    Err("the difference is inside the spread".to_string())
                }
            }
            _ => Err(format!("fewer than {ENOUGH} values on a side")),
        };
        Compared {
            measure,
            a,
            b,
            verdict: told.as_ref().map_or("no change", |v| v),
            why: told.err(),
        }
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ran(ended: Ended, tries: u32, seconds: f64) -> Run {
        Run {
            video: "v".into(),
            ended,
            why: None,
            tries,
            seconds: Some(seconds),
            cost_usd: None,
        }
    }

    fn verdicts(a: &[Run], b: &[Run]) -> Vec<&'static str> {
        compare(a, b).iter().map(|c| c.verdict).collect()
    }

    #[test]
    fn only_a_difference_outside_the_spread_is_called_better() {
        use Ended::*;
        let good = [10.0, 11.0, 12.0].map(|s| ran(Passed, 1, s));
        let bad = [0.0; 3].map(|s| ran(Failed, 2, s));
        // Outside: every run of one passed and every run of the other failed.
        assert_eq!(
            verdicts(&good, &bad),
            ["a is better", "no change", "no change", "no change"]
        );
        assert_eq!(verdicts(&bad, &good)[0], "b is better");
        // Inside: one more pass, and times that overlap.
        let mixed = [
            ran(Passed, 1, 11.5),
            ran(Passed, 1, 20.0),
            ran(Failed, 2, 1.0),
        ];
        assert_eq!(verdicts(&good, &mixed)[0], "no change");
        let slower = [20.0, 21.0, 22.0].map(|s| ran(Passed, 1, s));
        let overlapping = [11.0, 21.0, 22.0].map(|s| ran(Passed, 1, s));
        assert_eq!(
            verdicts(&good, &slower),
            ["no change", "no change", "a is better", "no change"]
        );
        assert_eq!(verdicts(&good, &overlapping)[2], "no change");
        // Too few runs to have a spread, however far apart.
        assert_eq!(verdicts(&good[..2], &bad[..2])[0], "no change");
        // A cancelled run could have gone either way.
        let mut cut = good.to_vec();
        cut.push(ran(Cancelled, 0, 1.0));
        let c = &compare(&cut, &bad)[0];
        assert_eq!(c.verdict, "no change");
        assert!(c.why.as_ref().unwrap().contains("cancelled"));
        let t = tally(&cut);
        assert_eq!(
            (t.runs, t.passed, t.cancelled, t.pass_rate),
            (4, 3, 1, 0.75)
        );
    }

    #[test]
    fn cancel_and_the_time_limit_stop_the_whole_batch() {
        let dirs = ["1", "2", "3"].map(PathBuf::from);
        let long = Duration::from_secs(60);
        let mut made = 0;
        let cancel = Cancel::default();
        // A failed run doesn't stop the batch; a cancelled one does.
        let got = batch(&dirs, long, &cancel, |_, _| {
            made += 1;
            if made == 1 {
                Err("broke".into())
            } else {
                Ok(true)
            }
        });
        assert_eq!((got, made), (Ok(()), 3));
        made = 0;
        let got = batch(&dirs, long, &cancel, |_, stop| {
            made += 1;
            cancel.cancel();
            assert!(stop.asked());
            Ok(true)
        });
        assert_eq!((got, made), (Err(Stopped::Cancelled), 1));
        // One that lands in the last run, however that run answers.
        let late = Cancel::default();
        let got = batch(&dirs[..1], long, &late, |_, _| {
            late.cancel();
            Err("broke".into())
        });
        assert_eq!(got, Err(Stopped::Cancelled));
        made = 0;
        let got = batch(
            &dirs,
            Duration::from_millis(20),
            &Cancel::default(),
            |_, stop| {
                made += 1;
                while !stop.asked() {
                    thread::sleep(Duration::from_millis(5));
                }
                Ok(false)
            },
        );
        assert_eq!((got, made), (Err(Stopped::TimeLimit), 1));
    }

    /// The reviewer, a fake agent, passes some runs and fails others.
    #[test]
    fn runs_that_differ_are_counted_from_their_logs() {
        use crate::review::tests::{made, verdict};
        use crate::sound::tests::done;
        use crate::video::NOTES;
        let mut good = verdict();
        for shot in good["shots"].as_array_mut().unwrap() {
            shot["passed"] = true.into();
        }
        let videos: Vec<_> = (1..=4).map(|n| made(&format!("noise-{n}"))).collect();
        let mut dirs: Vec<PathBuf> = videos.iter().map(|(v, _)| v.dir().into()).collect();
        // One the batch never gets to.
        dirs.push(dirs[0].with_extension("never"));
        let mut n = 0;
        let got = batch(
            &dirs,
            Duration::from_secs(60),
            &Cancel::default(),
            |dir, stop| {
                n += 1;
                if n == 4 {
                    crate::video::Video::open(dir).unwrap().cancel().unwrap();
                    return Ok(false);
                }
                let say = if n == 2 { verdict() } else { good.clone() };
                let agent =
                    crate::agent::tests::fake(&format!("say={say}"), Duration::from_secs(60));
                let mut v = crate::video::Video::open(dir).unwrap();
                let judged = crate::review::judge(&agent, &mut v, stop).unwrap().unwrap();
                if judged.shots.iter().all(|s| s.passed) {
                    v.write(NOTES, b"[]").unwrap();
                    v.go(State::Ready).unwrap();
                    Ok(true)
                } else {
                    v.fail("two shots fail").unwrap();
                    Err("two shots fail".into())
                }
            },
        );
        assert_eq!(got, Err(Stopped::Cancelled));
        let runs: Vec<Run> = dirs.iter().map(|d| run_of(d)).collect();
        let ended: Vec<Ended> = runs.iter().map(|r| r.ended).collect();
        use Ended::*;
        assert_eq!(ended, [Passed, Failed, Passed, Cancelled, NotRun]);
        assert_eq!(runs[1].why.as_deref(), Some("two shots fail"));
        let t = tally(&runs);
        assert_eq!(
            (t.runs, t.passed, t.failed, t.cancelled, t.not_run),
            (5, 2, 1, 1, 1)
        );
        assert_eq!(t.pass_rate, 0.4);
        assert_eq!(
            t.pass,
            Some(Spread {
                n: 3,
                low: 0.0,
                high: 1.0
            })
        );
        for (v, recording) in videos {
            done(v, recording);
        }
    }
}
