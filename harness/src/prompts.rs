//! Each role's prompt lives in `harness/prompts/<role>.md`, built into the
//! app. Every agent run logs its role and prompt version, and [`compare`]
//! sets two versions side by side from those logs.

use serde::Serialize;

use crate::agent::Step;
use crate::review::SHOTS;
use crate::video::{Entry, Event};
use crate::{making, picture, review, sound, story};

/// Every role's step, in the order a video is made.
pub const STEPS: [&Step; 5] = [
    &story::STEP,
    &sound::STEP,
    &picture::STEP,
    &making::STEP,
    &review::STEP,
];

/// The step of the role named `role`.
pub fn step(role: &str) -> Option<&'static Step> {
    STEPS.into_iter().find(|s| s.role == role)
}

/// What the runs of one prompt version came to.
#[derive(Debug, Default, PartialEq, Serialize)]
pub struct Tally {
    pub version: String,
    /// Agent runs logged with this version: the sample behind every number.
    pub runs: u32,
    /// The videos they ran in.
    pub videos: u32,
    /// Checks of what a run made, logged before the next agent run.
    pub checks: u32,
    pub checks_passed: u32,
    /// Reviews given after a run, before the role's next run, and those in
    /// which every shot passed.
    pub verdicts: u32,
    pub verdicts_passed: u32,
    /// `verdicts_passed` over `verdicts`; `None` with no verdicts.
    pub verdict_pass_rate: Option<f64>,
    /// Tries started after a run, before the role's next run: each one
    /// a make again.
    pub tries: u32,
}

/// Tallies the runs of `role` logged with each of `versions`, over the
/// logs of every video.
// ponytail: a run is a stretch of consecutive log lines with the same role
// and version; two runs with nothing logged between them count as one. Log a
// run's start if that ever happens.
pub fn compare(role: &str, versions: &[&str], logs: &[Vec<Entry>]) -> Vec<Tally> {
    let mut out: Vec<Tally> = versions
        .iter()
        .map(|v| Tally {
            version: v.to_string(),
            ..Tally::default()
        })
        .collect();
    for log in logs {
        let mut seen = vec![false; out.len()];
        // The agent of the line before, the last run of any role, and the
        // tally of this role's last run, if it's one compared.
        let mut prev = None;
        let mut last = None;
        let mut mine = None;
        for e in log {
            let by = match &e.event {
                Event::Progress {
                    role: Some(r),
                    prompt: Some(p),
                    ..
                }
                | Event::Usage {
                    role: Some(r),
                    prompt: Some(p),
                    ..
                } => Some((r.as_str(), p.as_str())),
                _ => None,
            };
            if let Some((r, p)) = by {
                if prev != by && r == role {
                    mine = out.iter().position(|t| t.version == p);
                    if let Some(i) = mine {
                        out[i].runs += 1;
                        seen[i] = true;
                    }
                }
                last = by;
            }
            prev = by;
            let Some(t) = mine.map(|i| &mut out[i]) else {
                continue;
            };
            match &e.event {
                Event::Check { what, passed, .. } if what == SHOTS => {
                    t.verdicts += 1;
                    t.verdicts_passed += u32::from(*passed);
                }
                Event::Check { passed, .. } if last.is_some_and(|(r, _)| r == role) => {
                    t.checks += 1;
                    t.checks_passed += u32::from(*passed);
                }
                Event::Try { .. } => t.tries += 1,
                _ => {}
            }
        }
        for (t, s) in out.iter_mut().zip(seen) {
            t.videos += u32::from(s);
        }
    }
    for t in &mut out {
        t.verdict_pass_rate =
            (t.verdicts > 0).then(|| f64::from(t.verdicts_passed) / f64::from(t.verdicts));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video::State;

    fn e(event: Event) -> Entry {
        Entry { at_ms: 0, event }
    }

    fn ran(role: &str, prompt: &str) -> Entry {
        e(Event::Progress {
            step: State::Making,
            what: "uses Read".into(),
            role: Some(role.into()),
            prompt: Some(prompt.into()),
        })
    }

    fn check(what: &str, passed: bool) -> Entry {
        e(Event::Check {
            what: what.into(),
            passed,
            stamp: None,
            results: vec![],
        })
    }

    #[test]
    fn every_role_has_a_prompt_file_and_a_version() {
        for s in STEPS {
            assert!(!s.task.trim().is_empty(), "{}", s.role);
            assert_eq!(s.version().len(), 12);
            assert_eq!(step(s.role).map(|s| s.task), Some(s.task));
        }
        let versions: std::collections::HashSet<_> = STEPS.iter().map(|s| s.version()).collect();
        assert_eq!(versions.len(), STEPS.len());
        assert!(step("director").is_none());
    }

    #[test]
    fn runs_checks_verdicts_and_tries_go_to_the_version_that_ran() {
        let one = vec![
            e(Event::Try { n: 1 }),
            ran("making", "aaa"),
            ran("making", "aaa"),
            check("attempts/1/video.mp4", false),
            ran("review", "rrr"),
            check("verdict.json", true),
            check(SHOTS, false),
            e(Event::Try { n: 2 }),
            ran("making", "bbb"),
            check("attempts/2/video.mp4", true),
            ran("review", "rrr"),
            check("verdict.json", true),
            check(SHOTS, true),
        ];
        let two = vec![ran("making", "aaa"), check("attempts/1/video.mp4", true)];
        // Logged before versions were: counts for neither.
        let old = vec![
            e(Event::Progress {
                step: State::Making,
                what: "uses Read".into(),
                role: None,
                prompt: None,
            }),
            check(SHOTS, true),
        ];
        let got = compare("making", &["aaa", "bbb"], &[one, two, old]);
        let want =
            |version: &str, runs, videos, checks, checks_passed, verdicts, passed, rate, tries| {
                Tally {
                    version: version.into(),
                    runs,
                    videos,
                    checks,
                    checks_passed,
                    verdicts,
                    verdicts_passed: passed,
                    verdict_pass_rate: rate,
                    tries,
                }
            };
        assert_eq!(
            got,
            [
                want("aaa", 2, 2, 2, 1, 1, 0, Some(0.0), 1),
                want("bbb", 1, 1, 1, 1, 1, 1, Some(1.0), 0),
            ]
        );
        // The reviewer's own runs get its verdicts, and the checks of its reply.
        let log = vec![
            ran("review", "rrr"),
            check("verdict.json", true),
            check(SHOTS, true),
        ];
        let got = compare("review", &["rrr", "zzz"], &[log]);
        assert_eq!(got[0].runs, 1);
        assert_eq!((got[0].checks, got[0].checks_passed), (1, 1));
        assert_eq!((got[0].verdicts, got[0].verdicts_passed), (1, 1));
        assert_eq!(got[1], want("zzz", 0, 0, 0, 0, 0, 0, None, 0));
    }
}
