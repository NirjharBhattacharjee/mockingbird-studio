//! One video's run, read back from its `log.jsonl`: each step's wall time
//! and what its agent runs used, the time to the first mix, the first
//! picture and the finished video, and the totals. A value an agent didn't
//! report stays missing: a sum with any run missing it is missing too.

use serde::Serialize;

use crate::making::PICTURE_RENDERED;
use crate::mix::MIX_RENDERED;
use crate::video::{Entry, Event, State};

/// What a stretch of the run took and used.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Cost {
    /// Wall time.
    pub seconds: f64,
    /// Agent runs in it.
    pub runs: u32,
    /// Summed over its agent runs; `None` if any run didn't report it.
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cost_usd: Option<f64>,
}

impl Cost {
    /// Adds `other` in. A sum starts at the first run; one missing a value
    /// leaves it missing for good.
    fn add(&mut self, other: &Cost) {
        self.seconds += other.seconds;
        if other.runs == 0 {
            return;
        }
        let first = self.runs == 0;
        self.runs += other.runs;
        self.input_tokens = sum(first, self.input_tokens, other.input_tokens);
        self.output_tokens = sum(first, self.output_tokens, other.output_tokens);
        self.cost_usd = sum(first, self.cost_usd, other.cost_usd);
    }
}

/// `a + b`, `a` counted as zero when `first`; missing if either is.
fn sum<T: std::ops::Add<Output = T> + Default>(
    first: bool,
    a: Option<T>,
    b: Option<T>,
) -> Option<T> {
    Some(if first { T::default() } else { a? } + b?)
}

/// One step, each time the video went through it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Step {
    pub step: State,
    #[serde(flatten)]
    pub cost: Cost,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Report {
    /// The steps in the order they ran, the waits after a finished,
    /// failed or cancelled video left out.
    pub steps: Vec<Step>,
    /// Seconds from the video being queued to its mix's first render, its
    /// picture's first render and its first time ready; `None` until then.
    pub first_mix: Option<f64>,
    pub first_frame: Option<f64>,
    pub finished: Option<f64>,
    /// The steps added up.
    pub total: Cost,
}

/// The run in `entries`, one video's log. A step still going counts up to
/// the log's last line.
pub fn report(entries: &[Entry]) -> Report {
    let mut r = Report::default();
    let Some(start) = entries.first().map(|e| e.at_ms) else {
        return r;
    };
    let since = |at: u64| at.saturating_sub(start) as f64 / 1000.0;
    // The step under way and when it started.
    let mut on: Option<(State, u64, Cost)> = None;
    let close = |on: &mut Option<(State, u64, Cost)>, r: &mut Report, at: u64| {
        if let Some((step, from, mut cost)) = on.take()
            && !step.done()
        {
            cost.seconds = at.saturating_sub(from) as f64 / 1000.0;
            r.total.add(&cost);
            r.steps.push(Step { step, cost });
        }
    };
    for e in entries {
        match &e.event {
            Event::State { to, .. } => {
                close(&mut on, &mut r, e.at_ms);
                if *to == State::Ready && r.finished.is_none() {
                    r.finished = Some(since(e.at_ms));
                }
                on = Some((*to, e.at_ms, Cost::default()));
            }
            Event::Usage {
                input_tokens,
                output_tokens,
                cost_usd,
                ..
            } => {
                if let Some((_, _, cost)) = &mut on {
                    cost.add(&Cost {
                        seconds: 0.0,
                        runs: 1,
                        input_tokens: *input_tokens,
                        output_tokens: *output_tokens,
                        cost_usd: *cost_usd,
                    });
                }
            }
            Event::Progress { what, .. } if what == MIX_RENDERED && r.first_mix.is_none() => {
                r.first_mix = Some(since(e.at_ms));
            }
            Event::Progress { what, .. } if what == PICTURE_RENDERED && r.first_frame.is_none() => {
                r.first_frame = Some(since(e.at_ms));
            }
            _ => {}
        }
    }
    let last = entries.last().map_or(start, |e| e.at_ms);
    close(&mut on, &mut r, last);
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(ms: u64, event: Event) -> Entry {
        Entry { at_ms: ms, event }
    }
    fn state(ms: u64, to: State) -> Entry {
        at(ms, Event::State { to, fix: None })
    }
    fn usage(ms: u64, step: State, i: Option<u64>, o: Option<u64>, usd: Option<f64>) -> Entry {
        at(
            ms,
            Event::Usage {
                step,
                role: None,
                prompt: None,
                seconds: 1.0,
                input_tokens: i,
                output_tokens: o,
                cost_usd: usd,
            },
        )
    }
    fn progress(ms: u64, step: State, what: &str) -> Entry {
        at(
            ms,
            Event::Progress {
                step,
                what: what.into(),
                role: None,
                prompt: None,
            },
        )
    }

    #[test]
    fn a_run_is_timed_per_step_and_a_missing_value_stays_missing() {
        let log = [
            state(1_000, State::Queued),
            state(2_000, State::Story),
            usage(4_000, State::Story, Some(100), Some(10), Some(0.5)),
            state(5_000, State::Sound),
            usage(6_000, State::Sound, Some(50), None, Some(0.25)),
            progress(7_000, State::Sound, MIX_RENDERED),
            state(8_000, State::Shots),
            state(9_000, State::Making),
            progress(10_500, State::Making, PICTURE_RENDERED),
            progress(11_000, State::Making, PICTURE_RENDERED),
            state(12_000, State::Checking),
            state(13_000, State::Ready),
            // Waiting on the person isn't a step.
            state(60_000, State::Redoing),
            state(61_000, State::Ready),
        ];
        let r = report(&log);
        let steps: Vec<_> = r
            .steps
            .iter()
            .map(|s| (s.step, s.cost.seconds, s.cost.runs))
            .collect();
        assert_eq!(
            steps,
            [
                (State::Queued, 1.0, 0),
                (State::Story, 3.0, 1),
                (State::Sound, 3.0, 1),
                (State::Shots, 1.0, 0),
                (State::Making, 3.0, 0),
                (State::Checking, 1.0, 0),
                (State::Redoing, 1.0, 0),
            ]
        );
        let story = &r.steps[1].cost;
        assert_eq!(
            (story.input_tokens, story.output_tokens, story.cost_usd),
            (Some(100), Some(10), Some(0.5))
        );
        let sound = &r.steps[2].cost;
        assert_eq!((sound.input_tokens, sound.output_tokens), (Some(50), None));
        // A step with no agent run used nothing, rather than an unknown.
        assert_eq!(r.steps[0].cost.input_tokens, None);
        assert_eq!(r.steps[0].cost.runs, 0);
        assert_eq!(
            (r.first_mix, r.first_frame, r.finished),
            (Some(6.0), Some(9.5), Some(12.0))
        );
        assert_eq!(r.total.seconds, 13.0);
        assert_eq!(r.total.runs, 2);
        assert_eq!(r.total.input_tokens, Some(150));
        assert_eq!(r.total.output_tokens, None, "one run didn't report it");
        assert_eq!(r.total.cost_usd, Some(0.75));
    }

    #[test]
    fn a_run_still_going_counts_to_its_last_line() {
        let r = report(&[
            state(0, State::Queued),
            state(500, State::Story),
            progress(2_500, State::Story, "uses Read"),
        ]);
        assert_eq!(r.steps.last().unwrap().cost.seconds, 2.0);
        assert_eq!((r.first_mix, r.finished), (None, None));
        assert_eq!(report(&[]), Report::default());
    }
}
