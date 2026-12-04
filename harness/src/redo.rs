//! Redo (DECEMBER.md B9): a piece that fails its measured checks or the
//! reviewer is made again, at most [`TRIES`] times, then the video fails
//! with a sentence saying what still fails.
//!
//! - The sound: [`sound`] directs it and makes the mix, and directs it again
//!   with the numbers that failed. Each try is kept in `attempts/<n>/`.
//! - The picture: [`check`] measures the made video and has it reviewed. A
//!   shot failed on its sound sends the sound back to the director; then
//!   only the shots tied to the moments that changed are planned and made
//!   again. Any other failure is made again over the same mix: a bad picture
//!   never changes the mix, and [`Video::go`] refuses to move on if it did.
//!
//! - The person's notes on a made video ([`notes`]): only the shots under a
//!   noted moment are made again. A note on the sound goes to the director
//!   first, then only the shots tied to what it changed; a note on the
//!   picture keeps the mix. Before the video is ready again, everything
//!   outside the noted shots is measured against the video before the fix,
//!   and the fix fails if it changed.
//!
//! The tries are counted from `log.jsonl`, since the video was last ready,
//! so a restart doesn't get more and a fix gets its own.

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::agent::{Agent, Cancel};
use crate::checks::{self, Asked, LIMITS, Meter, Outcome};
use crate::making::{self, VIDEO};
use crate::mix::{self, TIMES, Tools, said};
use crate::picture::{self, Plan, Shot, sounds};
use crate::review::{self, Judged, Verdict};
use crate::sound::{self, SoundMap};
use crate::story;
use crate::video::{ATTEMPTS, Error, Event, LOG, MIX, NOTES, Result, SOUND, State, VERDICT, Video};

/// The most tries a piece gets.
pub const TRIES: usize = 2;
/// How far apart two times may be and still be the same.
const EPS: f64 = 0.01;

/// What the steps are made with.
pub struct Makers<'a> {
    pub agent: &'a Agent,
    pub tools: &'a mut dyn Tools,
    pub meter: &'a mut dyn Meter,
    /// mockingbird's plugin folder, for its generators and effects.
    pub plugin: &'a Path,
    /// The user's "Studio picks the look" setting.
    pub setting: &'a Path,
    /// The size and length the video was asked to be.
    pub asked: &'a Asked,
    /// The video's frame rate, which a hit's distance from its cut is
    /// counted in.
    pub fps: f64,
}

/// The sound step with its redo: directs the sound and makes the mix until
/// the mix passes its measured checks, each time telling the director what
/// failed (`why` the first time, when the reviewer sent the sound back).
/// Returns the passed map; the video stays in the sound step. After the last
/// try the video fails, saying what still fails. `None` if it was cancelled.
pub fn sound(
    k: &mut Makers,
    video: &mut Video,
    cancel: &Cancel,
    why: &str,
) -> Result<Option<SoundMap>> {
    let mut why = why.to_string();
    loop {
        let before = mix_checks(video)?.len();
        if before >= TRIES {
            return give_up(
                video,
                format!(
                    "The mix still fails after {TRIES} tries: {why}. {}",
                    next(
                        video,
                        &format!(
                            "Listen to {MIX} and direct the sound yourself, or start the video again with another line."
                        )
                    )?
                ),
            );
        }
        let dir = video.new_try()?;
        if sound::direct(k.agent, video, cancel, &why)?.is_none() {
            return Ok(None);
        }
        let made = mix::make(k.tools, k.meter, k.plugin, video);
        let checked = mix_checks(video)?;
        // The mix and its times are written just before they're measured:
        // unmeasured, the ones in the folder are an older try's.
        let measured = made.is_ok() || checked.len() > before;
        let wrote: &[&str] = if measured {
            &[SOUND, MIX, TIMES]
        } else {
            &[SOUND]
        };
        for name in wrote {
            let from = video.dir().join(name);
            if from.is_file() {
                fs::copy(&from, dir.join(name)).map_err(|e| {
                    Error(format!(
                        "Couldn't keep {} in {}: {e}. Check the disk has room, then run the sound step again.",
                        from.display(),
                        dir.display()
                    ))
                })?;
            }
        }
        match made {
            Ok(_) => return SoundMap::read(video).map(Some),
            // Measured and failed: direct it again with the numbers.
            Err(_) if measured => {
                let failed = checked.last().into_iter().flatten().filter(|o| !o.passed());
                why = failed.map(said).collect::<Vec<_>>().join("; ");
            }
            Err(e) => return Err(e),
        }
    }
}

/// One of the person's notes on a made video, as Studio kept it outside the
/// video's folder: what it's about, where, in seconds of the video, and
/// their words. A note on a moment has `from` and `to` the same.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Note {
    pub about: About,
    pub from: f64,
    pub to: f64,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum About {
    Sound,
    Picture,
}

impl Note {
    /// Whether the note falls in the shot: a moment on it, or a stretch
    /// overlapping it.
    fn on(&self, s: &Shot) -> bool {
        match self.to - self.from <= EPS {
            true => s.from - EPS <= self.from && self.from < s.to - EPS,
            false => self.from < s.to - EPS && s.from + EPS < self.to,
        }
    }
}

/// A fix under way: the try that was ready before it, and the stretches
/// outside the noted shots, which must come out unchanged. Worked out
/// before any agent runs, from the notes Studio handed over, never from
/// the folder the agent writes.
pub struct Fixing {
    before: u32,
    rest: Vec<(f64, f64)>,
}

/// Stretches shorter than this aren't compared: under a few frames,
/// there's nothing to measure.
// ponytail: fixed; take it from the frame rate if a layout runs slower.
const SHORTEST: f64 = 0.1;

/// Fixes the person's notes on a ready video: only the shots under a noted
/// moment are made again, the sound first when a note is about the sound,
/// then the video is checked as a made one is, and everything outside the
/// noted shots is compared with the video before the fix. The notes are
/// kept in the folder's `notes.json`. Returns the passing verdict once the
/// video is ready again; `None` if it was cancelled.
pub fn notes(
    k: &mut Makers,
    video: &mut Video,
    cancel: &Cancel,
    notes: &[Note],
) -> Result<Option<Verdict>> {
    let state = video.state();
    if state != State::Ready {
        return Err(Error(format!(
            "Notes are fixed on a made video: it is in the {state} step."
        )));
    }
    if notes.is_empty() {
        return Err(Error("No notes to fix. Add one first.".into()));
    }
    let plan = Plan::read(video)?;
    let map = SoundMap::read(video)?;
    for n in notes {
        if !(n.from.is_finite() && 0.0 <= n.from && n.from <= n.to && n.to <= map.length + EPS) {
            return Err(Error(format!(
                "The note from {} to {} s isn't within the video's {} s. Pin it inside the video.",
                n.from, n.to, map.length
            )));
        }
        if !plan.shots.iter().any(|s| n.on(s)) {
            return Err(Error(format!(
                "The note at {} s is on no shot of the video's {} s. Pin it inside a shot.",
                n.from, map.length
            )));
        }
    }
    let noted = |s: &Shot| notes.iter().any(|n| n.on(s));
    // The rest: every stretch between the noted shots.
    let mut rest = vec![];
    let mut from = 0.0;
    for s in plan.shots.iter().filter(|s| noted(s)) {
        rest.push((from, s.from));
        from = s.to;
    }
    rest.push((from, map.length));
    rest.retain(|(a, b)| b - a >= SHORTEST);
    let fix = Fixing {
        before: video.on(),
        rest,
    };
    let json = serde_json::to_vec_pretty(notes).expect("notes always serialise");
    video.write(NOTES, &json)?;
    video.go(State::Redoing)?;
    let heard: Vec<String> = notes
        .iter()
        .filter(|n| n.about == About::Sound)
        .map(|n| format!("{} (from {} to {} s)", n.text, n.from, n.to))
        .collect();
    let why = |s: &Shot| {
        let words: Vec<&str> = notes
            .iter()
            .filter(|n| n.on(s))
            .map(|n| n.text.as_str())
            .collect();
        match words.is_empty() {
            true => "its sound changed, and it was planned again on the new sound".into(),
            false => format!("the person's note: {}", words.join("; ")),
        }
    };
    let redo = |shots: &[Shot], keep: &[Shot]| -> Vec<Judged> {
        shots
            .iter()
            .filter(|s| !keep.contains(s) || noted(s))
            .map(|s| Judged {
                from: s.from,
                to: s.to,
                passed: false,
                reason: why(s),
                at: notes
                    .iter()
                    .find(|n| n.on(s))
                    .map_or(s.from, |n| n.from.clamp(s.from, s.to)),
                sound: false,
            })
            .collect()
    };
    let redo = if heard.is_empty() {
        video.go(State::Making)?;
        redo(&plan.shots, &plan.shots)
    } else {
        let told = format!(
            "the person's notes on the sound: {}. Change the sound only there, and keep every other time in the map as it was",
            heard.join("; ")
        );
        let Some((new, keep)) = resound(k, video, cancel, &told, &map, &plan)? else {
            return Ok(None);
        };
        // A change that reaches past the noted shots would change the rest:
        // stop before anything is planned or drawn.
        let past: Vec<String> = plan
            .shots
            .iter()
            .filter(|s| !keep.contains(s) && !noted(s))
            .map(|s| format!("the shot from {} to {} s", s.from, s.to))
            .chain(
                ((new.length - map.length).abs() > EPS)
                    .then(|| format!("the length, {} s against {} s", new.length, map.length)),
            )
            .collect();
        if !past.is_empty() {
            return give_up(
                video,
                format!(
                    "The new sound changes more than the notes: {}. Nothing was drawn, and the video is back as it was before the fix ({ATTEMPTS}/{}/{VIDEO}). Pin the notes on the sound more narrowly, then fix them again.",
                    past.join("; "),
                    fix.before
                ),
            );
        }
        let Some(plan) = replan(k, video, cancel, plan, &keep)? else {
            return Ok(None);
        };
        redo(&plan.shots, &keep)
    };
    if making::make(k.agent, k.tools, k.setting, video, cancel, &redo)?.is_none() {
        return Ok(None);
    }
    video.go(State::Checking)?;
    check(k, video, cancel, Some(&fix))
}

/// Sends the sound back to the director, saying `why`. Gives the new map
/// and the shots of `plan` not tied to what it changed; the video is left
/// in the shots step. `None` if it was cancelled.
fn resound(
    k: &mut Makers,
    video: &mut Video,
    cancel: &Cancel,
    why: &str,
    map: &SoundMap,
    plan: &Plan,
) -> Result<Option<(SoundMap, Vec<Shot>)>> {
    video.go(State::Sound)?;
    let Some(new) = sound(k, video, cancel, why)? else {
        return Ok(None);
    };
    video.go(State::Shots)?;
    let moved = tied(map, &new, plan);
    let keep = plan
        .shots
        .iter()
        .filter(|s| !moved.contains(s))
        .cloned()
        .collect();
    Ok(Some((new, keep)))
}

/// Plans again every shot of `plan` not in `keep`. `None` if it was
/// cancelled.
fn replan(
    k: &mut Makers,
    video: &mut Video,
    cancel: &Cancel,
    plan: Plan,
    keep: &[Shot],
) -> Result<Option<Plan>> {
    match keep.len() == plan.shots.len() {
        true => Ok(Some(plan)),
        false => picture::plan(k.agent, video, cancel, keep),
    }
}

/// The checking step with its redo: measures the last try's video, has it
/// reviewed, and makes again what fails, until everything passes and the
/// video is ready, or a piece has had its tries and the video fails, saying
/// what still fails. In a `fix`, the video is ready only once everything
/// outside the notes measures as it did before; otherwise it fails. Returns
/// the passing verdict; `None` if it was cancelled.
pub fn check(
    k: &mut Makers,
    video: &mut Video,
    cancel: &Cancel,
    fix: Option<&Fixing>,
) -> Result<Option<Verdict>> {
    loop {
        let state = video.state();
        if state != State::Checking {
            return Err(Error(format!(
                "A video is checked once it's made: it is in the {state} step."
            )));
        }
        let made = format!("{ATTEMPTS}/{}/{VIDEO}", video.tries());
        let path = video.dir().join(&made);
        let map = SoundMap::read(video)?;
        let mut measured = checks::picture(k.meter, &path, k.asked, &LIMITS);
        measured.push(checks::hits(k.meter, &path, &map.planned(), k.fps, &LIMITS));
        video.measured(&made, &measured)?;
        let Some(verdict) = review::review(k.agent, video, cancel)? else {
            return Ok(None);
        };
        let whole: Vec<String> = measured.iter().filter(|o| !o.passed()).map(said).collect();
        if whole.is_empty() && verdict.shots.iter().all(|j| j.passed) {
            if let Some(f) = fix {
                let was = format!("{ATTEMPTS}/{}/{VIDEO}", f.before);
                let same =
                    checks::unchanged(k.meter, &video.dir().join(&was), &path, &f.rest, &LIMITS);
                if !video.measured(&format!("{made} against {was}"), &same)? {
                    let what: Vec<String> = same.iter().filter(|o| !o.passed()).map(said).collect();
                    return give_up(
                        video,
                        format!(
                            "The fix changed the video outside the notes: {}. The video is back as it was before the fix ({was}); add a note saying more, then fix it again.",
                            what.join("; ")
                        ),
                    );
                }
            }
            video.go(State::Ready)?;
            return Ok(Some(verdict));
        }
        let plan = Plan::read(video)?;
        let heard: Vec<&Judged> = verdict
            .shots
            .iter()
            .filter(|j| !j.passed && j.sound)
            .collect();
        let redo = if !heard.is_empty() {
            let why = heard.iter().map(|j| shot(j)).collect::<Vec<_>>().join("; ");
            video.go(State::Redoing)?;
            let Some((_, keep)) = resound(k, video, cancel, &why, &map, &plan)? else {
                return Ok(None);
            };
            let Some(plan) = replan(k, video, cancel, plan, &keep)? else {
                return Ok(None);
            };
            let mut redo: Vec<Judged> = plan
                .shots
                .iter()
                .filter(|s| !keep.contains(s))
                .map(|s| Judged {
                    from: s.from,
                    to: s.to,
                    passed: false,
                    reason: "its sound changed, and it was planned again on the new sound".into(),
                    at: s.from,
                    sound: false,
                })
                .collect();
            // Nothing moved: the shots that sounded wrong are made again
            // over the new mix.
            if redo.is_empty() {
                redo = heard.into_iter().cloned().collect();
            }
            redo
        } else {
            // A failed measured check is the whole video's: every shot.
            let redo: Vec<Judged> = verdict
                .shots
                .iter()
                .filter(|j| !j.passed || !whole.is_empty())
                .map(|j| {
                    let own = (!j.passed).then_some(j.reason.clone());
                    Judged {
                        passed: false,
                        reason: own
                            .into_iter()
                            .chain(whole.clone())
                            .collect::<Vec<_>>()
                            .join("; "),
                        ..j.clone()
                    }
                })
                .collect();
            if picture_tries(video)? >= TRIES {
                let what = redo.iter().map(shot).collect::<Vec<_>>().join("; ");
                return give_up(
                    video,
                    format!(
                        "The picture still fails after {TRIES} tries: {what}. {}",
                        next(
                            video,
                            &format!(
                                "Watch {made} and make those shots yourself, or start the video again with another line."
                            )
                        )?
                    ),
                );
            }
            video.go(State::Redoing)?;
            video.go(State::Making)?;
            redo
        };
        if making::make(k.agent, k.tools, k.setting, video, cancel, &redo)?.is_none() {
            return Ok(None);
        }
        video.go(State::Checking)?;
    }
}

/// A whole video from its queued brief: the story, the sound with its redo,
/// the shots, the picture, and the checks with their redo. Returns the
/// passing verdict once the video is ready. `None` if it was cancelled; the
/// video's state is then the caller's to change, as it is after an error
/// that didn't fail the video.
pub fn whole(k: &mut Makers, video: &mut Video, cancel: &Cancel) -> Result<Option<Verdict>> {
    let state = video.state();
    if state != State::Queued {
        return Err(Error(format!(
            "A video is made whole from its brief: it is in the {state} step. Start it again in a new folder."
        )));
    }
    if story::plan(k.agent, video, cancel)?.is_none() || sound(k, video, cancel, "")?.is_none() {
        return Ok(None);
    }
    video.go(State::Shots)?;
    if picture::plan(k.agent, video, cancel, &[])?.is_none()
        || making::make(k.agent, k.tools, k.setting, video, cancel, &[])?.is_none()
    {
        return Ok(None);
    }
    video.go(State::Checking)?;
    check(k, video, cancel, None)
}

/// A failed shot in a sentence's words.
fn shot(j: &Judged) -> String {
    format!(
        "the shot from {} to {} s, {} (at {} s)",
        j.from, j.to, j.reason, j.at
    )
}

/// The shots tied to a moment the new sound map changed: each that lands on
/// a time where a sound no longer starts or stops, and each with a hit or
/// the end added, moved or taken away within it, and each past the new
/// end.
fn tied(old: &SoundMap, new: &SoundMap, plan: &Plan) -> Vec<Shot> {
    let changed = |a: Vec<f64>, b: Vec<f64>| {
        let missing = |x: &[f64], y: &[f64]| -> Vec<f64> {
            x.iter()
                .filter(|t| !y.iter().any(|u| (*t - u).abs() <= EPS))
                .copied()
                .collect()
        };
        [missing(&a, &b), missing(&b, &a)].concat()
    };
    let moved = changed(sounds(old), sounds(new));
    let marks =
        |m: &SoundMap| -> Vec<f64> { m.hits.iter().map(|h| h.at).chain([m.length]).collect() };
    let edges = changed(marks(old), marks(new));
    plan.shots
        .iter()
        .filter(|s| {
            moved.iter().any(|t| (t - s.lands_on).abs() <= EPS)
                || edges
                    .iter()
                    .any(|t| (s.from - EPS..=s.to + EPS).contains(t))
                // Past a shorter new end.
                || s.to > new.length + EPS
        })
        .cloned()
        .collect()
}

/// The results of each check of the mix since the video was last ready,
/// oldest first.
fn mix_checks(video: &Video) -> Result<Vec<Vec<Outcome>>> {
    Ok(since_ready(video)?
        .into_iter()
        .filter_map(|e| match e {
            Event::Check { what, results, .. } if what == MIX => Some(results),
            _ => None,
        })
        .collect())
}

/// The reviews since the mix last passed or the video was last ready: the
/// picture's tries on that mix.
fn picture_tries(video: &Video) -> Result<usize> {
    Ok(since_ready(video)?
        .iter()
        .rev()
        .take_while(|e| !matches!(e, Event::Check { what, passed: true, .. } if what == MIX))
        .filter(|e| matches!(e, Event::Check { what, .. } if what == VERDICT))
        .count())
}

fn events(video: &Video) -> Result<Vec<Event>> {
    let (entries, _) = crate::video::read_log(&video.dir().join(LOG))?;
    Ok(entries.into_iter().map(|e| e.event).collect())
}

/// The log since the video was last ready: a fix's own.
fn since_ready(video: &Video) -> Result<Vec<Event>> {
    let mut all = events(video)?;
    let ready = all.iter().rposition(|e| {
        matches!(e, Event::State { to, .. } if *to == State::Ready)
            || matches!(e, Event::Restore { .. })
    });
    Ok(all.split_off(ready.map_or(0, |i| i + 1)))
}

/// What to do after a piece ran out of tries: in a fix, the video goes back
/// as it was before it; otherwise `then`.
fn next(video: &Video, then: &str) -> Result<String> {
    let fixing = events(video)?.iter().any(|e| {
        matches!(
            e,
            Event::State {
                to: State::Ready,
                ..
            } | Event::Restore { .. }
        )
    });
    Ok(match fixing {
        true => {
            "The video is back as it was before the fix; add a note saying more, then fix it again."
                .into()
        }
        false => then.into(),
    })
}

fn give_up<T>(video: &mut Video, fix: String) -> Result<T> {
    video.fail(&fix)?;
    Err(Error(fix))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::tests::fake;
    use crate::checks::{Blank, Picture, Sound, Word};
    use crate::making::{LookSetting, PROJECT};
    use crate::mix::tests::Fake;
    use crate::sound::tests::{at_sound, done, map};
    use crate::video::PLAN;
    use crate::video::tests::check_mix;
    use serde_json::{Value, json};
    use std::path::PathBuf;
    use std::time::Duration;

    /// Measures a clean mix and video as mockingbird would. `loud` is the
    /// whole mix's loudness, one per mix measured, then -14 LUFS; `width`
    /// is the video's. Two videos' frames differ at the `differs` times.
    struct Ear {
        loud: Vec<f64>,
        width: u32,
        differs: Vec<f64>,
    }

    impl Meter for Ear {
        fn sound(
            &mut self,
            path: &Path,
            span: Option<(f64, f64)>,
        ) -> std::result::Result<Sound, String> {
            // A made video sounds the same all through.
            if path.extension().is_some_and(|x| x == "mp4") {
                return Ok(Sound {
                    lufs: Some(-14.0),
                    true_peak: -2.0,
                    sample_peak: -2.5,
                    under_voice: Some(20.0),
                });
            }
            let map: SoundMap =
                serde_json::from_slice(&fs::read(path.with_file_name(SOUND)).unwrap()).unwrap();
            let Some((from, to)) = span else {
                let lufs = match self.loud.is_empty() {
                    true => -14.0,
                    false => self.loud.remove(0),
                };
                return Ok(Sound {
                    lufs: Some(lufs),
                    true_peak: -2.0,
                    sample_peak: -2.5,
                    under_voice: Some(20.0),
                });
            };
            let quiet = map
                .silence
                .iter()
                .any(|s| s.from <= from + EPS && to <= s.to + EPS);
            let effect = map.effects.iter().any(|e| (e.at - from).abs() < EPS);
            Ok(Sound {
                lufs: Some(if effect { -10.0 } else { -14.0 }),
                true_peak: -2.0,
                sample_peak: if quiet { -80.0 } else { -3.0 },
                under_voice: Some(20.0),
            })
        }
        fn picture(&mut self, _: &Path) -> std::result::Result<Picture, String> {
            Ok(Picture {
                width: self.width,
                height: 1920,
                seconds: 23.0,
                lufs: Some(-14.0),
            })
        }
        /// A cut at the start of each shot.
        fn cuts(&mut self, video: &Path) -> std::result::Result<Vec<f64>, String> {
            let folder = video.ancestors().nth(3).unwrap();
            let plan: Plan = serde_json::from_slice(&fs::read(folder.join(PLAN)).unwrap()).unwrap();
            Ok(plan.shots.iter().map(|s| s.from).collect())
        }
        fn words(&mut self, _: &Path, _: f64, _: f64) -> std::result::Result<Vec<Word>, String> {
            Err("not asked".into())
        }
        fn blanks(&mut self, _: &Path) -> std::result::Result<Vec<Blank>, String> {
            Ok(vec![])
        }
        fn alike(
            &mut self,
            _: &Path,
            _: &Path,
            from: f64,
            to: f64,
        ) -> std::result::Result<f64, String> {
            let differ = self.differs.iter().any(|t| (from..=to).contains(t));
            Ok(if differ { 50.0 } else { 100.0 })
        }
    }

    /// The mix maker's fake, which also takes the picture maker's look.
    struct Both(Fake);

    impl Tools for Both {
        fn tool(&mut self, name: &str, args: Value) -> std::result::Result<String, String> {
            match name == "edit" && args["ops"][0]["op"] == "set" {
                true => Ok("set the look".into()),
                false => self.0.tool(name, args),
            }
        }
        fn ffmpeg(&mut self, args: &[String]) -> std::result::Result<(), String> {
            self.0.ffmpeg(args)
        }
    }

    const ASKED: Asked = Asked {
        width: 1080,
        height: 1920,
        min_s: 10.0,
        max_s: 60.0,
    };

    /// Runs `f` with the makers: an agent that plays `turns`, in order of
    /// each step's task, and an ear that hears `loud` and sees `width`.
    /// Gives back what `f` did and each prompt the agent was given.
    fn with<T>(
        v: &mut Video,
        turns: &[Value],
        loud: Vec<f64>,
        width: u32,
        f: impl FnOnce(&mut Makers, &mut Video) -> T,
    ) -> (T, Vec<String>) {
        with_tools(v, turns, loud, width, Fake::default(), vec![], f)
    }

    /// [`with`], with these tools.
    fn with_tools<T>(
        v: &mut Video,
        turns: &[Value],
        loud: Vec<f64>,
        width: u32,
        tools: Fake,
        differs: Vec<f64>,
        f: impl FnOnce(&mut Makers, &mut Video) -> T,
    ) -> (T, Vec<String>) {
        let script = v.dir().with_extension("script.json");
        let prompts = PathBuf::from(format!("{}.prompts", script.display()));
        let _ = fs::remove_file(&prompts);
        fs::write(&script, json!(turns).to_string()).unwrap();
        let setting = v.dir().with_extension("look.json");
        LookSetting::save(&setting, true).unwrap();
        let agent = fake(
            &format!("script={}", script.display()),
            Duration::from_secs(60),
        );
        let mut tools = Both(tools);
        let mut ear = Ear {
            loud,
            width,
            differs,
        };
        let mut k = Makers {
            agent: &agent,
            tools: &mut tools,
            meter: &mut ear,
            plugin: Path::new("/opt/mockingbird/plugin"),
            setting: &setting,
            asked: &ASKED,
            fps: 30.0,
        };
        let out = f(&mut k, v);
        let said: Vec<String> = fs::read_to_string(&prompts)
            .unwrap_or_default()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        let left: Vec<Value> = serde_json::from_slice(&fs::read(&script).unwrap()).unwrap();
        assert!(left.is_empty(), "turns not played: {left:?}");
        for p in [script, prompts, setting] {
            let _ = fs::remove_file(p);
        }
        (out, said)
    }

    fn turn(task: &str, reply: impl ToString) -> Value {
        json!({"task": task, "reply": reply.to_string()})
    }

    /// The data a prompt was given.
    fn data(prompt: &str) -> Value {
        let (_, rest) = prompt.split_once("<data>\n").unwrap();
        let (data, _) = rest.split_once("\n</data>").unwrap();
        serde_json::from_str(data).unwrap()
    }

    /// The shots over the test map, the first landing on the music's start.
    fn shots() -> Value {
        json!({"shots": [
            {"from": 0.0, "to": 5.1, "picture": "the red build badge", "done_when": "the badge fills the frame", "lands_on": 0.0},
            {"from": 5.1, "to": 13.4, "picture": "the cache diagram", "done_when": "the stale entry is circled", "lands_on": 5.1},
            {"from": 13.4, "to": 23.0, "picture": "the speaker", "done_when": "the face is centred", "lands_on": 13.4},
        ]})
    }

    /// A verdict passing every shot but `failed`, which fails in its
    /// picture or, with `sound`, in its sound.
    fn verdict(failed: Option<(usize, bool)>) -> Value {
        let mut v = json!({"shots": [
            {"from": 0.0, "to": 5.1, "passed": true, "reason": "the badge fills the frame at 2 s", "at": 2.0},
            {"from": 5.1, "to": 13.4, "passed": true, "reason": "the stale entry is circled in red", "at": 7.0},
            {"from": 13.4, "to": 23.0, "passed": true, "reason": "the face is centred", "at": 15.0},
        ]});
        if let Some((i, sound)) = failed {
            let s = &mut v["shots"][i];
            s["passed"] = json!(false);
            s["sound"] = json!(sound);
            s["reason"] = json!(match sound {
                true => "music at -9 LU over \"Friday\"",
                false => "the caption reads \"Lorem ipsum\"",
            });
        }
        v
    }

    /// A video in the checking step: the test map's mix passed, the shots
    /// planned and the first try made.
    fn checking(test: &str) -> (Video, PathBuf) {
        let (mut v, recording) = at_sound(&format!("redo-{test}"), "");
        v.write(SOUND, map().to_string().as_bytes()).unwrap();
        v.write(MIX, b"RIFF").unwrap();
        check_mix(&mut v, true);
        v.go(State::Shots).unwrap();
        v.write(PLAN, shots().to_string().as_bytes()).unwrap();
        v.go(State::Making).unwrap();
        let tried = v.new_try().unwrap();
        fs::write(tried.join(PROJECT), r#"{"clips": []}"#).unwrap();
        fs::write(tried.join(VIDEO), b"mp4").unwrap();
        v.go(State::Checking).unwrap();
        (v, recording)
    }

    fn states(v: &Video) -> Vec<State> {
        events(v)
            .unwrap()
            .into_iter()
            .filter_map(|e| match e {
                Event::State { to, .. } => Some(to),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_failed_mix_is_directed_again_with_its_numbers_then_given_up() {
        let director = turn(sound::STEP.task, map());
        // Too quiet, then fine.
        let (mut v, recording) = at_sound("redo-sound-ok", "");
        let (got, said) = with(
            &mut v,
            &[director.clone(), director.clone()],
            vec![-20.0],
            1080,
            |k, v| sound(k, v, &Cancel::default(), ""),
        );
        assert_eq!(
            got.unwrap().unwrap(),
            serde_json::from_value(map()).unwrap()
        );
        assert_eq!((v.state(), v.tries()), (State::Sound, 2));
        assert!(data(&said[0]).get("redo").is_none());
        let why = data(&said[1])["redo"].as_str().unwrap().to_string();
        assert!(why.starts_with("loudness -20.0 against -14.0"), "{why}");
        // Each try is kept.
        for n in ["1", "2"] {
            for name in [SOUND, MIX, TIMES] {
                assert!(
                    v.dir().join(ATTEMPTS).join(n).join(name).is_file(),
                    "{n}/{name}"
                );
            }
        }
        v.go(State::Shots).unwrap();
        done(v, recording);

        // Too quiet twice: the video fails, saying what still fails.
        let (mut v, recording) = at_sound("redo-sound-fail", "");
        let (got, _) = with(
            &mut v,
            &[director.clone(), director],
            vec![-20.0, -21.0],
            1080,
            |k, v| sound(k, v, &Cancel::default(), ""),
        );
        let err = got.unwrap_err();
        assert!(
            err.0
                .starts_with("The mix still fails after 2 tries: loudness -21.0"),
            "{err}"
        );
        assert_eq!(v.state(), State::Failed);
        assert_eq!(v.fix(), Some(err.0.as_str()));
        assert_eq!(mix_checks(&v).unwrap().len(), 2);
        done(v, recording);
    }

    #[test]
    fn a_try_that_wrote_no_mix_keeps_no_older_one() {
        let (mut v, recording) = at_sound("redo-stale", "");
        v.write(SOUND, map().to_string().as_bytes()).unwrap();
        v.write(MIX, b"an older mix").unwrap();
        v.write(TIMES, b"its times").unwrap();
        let mut tools = Fake::default();
        tools.fail = Some("render");
        let turns = [turn(sound::STEP.task, map())];
        let (got, _) = with_tools(&mut v, &turns, vec![], 1080, tools, vec![], |k, v| {
            sound(k, v, &Cancel::default(), "")
        });
        assert!(got.unwrap_err().0.contains("render"));
        let tried = v.dir().join(ATTEMPTS).join("1");
        assert!(tried.join(SOUND).is_file());
        assert!(!tried.join(MIX).exists() && !tried.join(TIMES).exists());
        done(v, recording);
    }

    #[test]
    fn shots_past_a_shorter_new_end_are_tied() {
        let old: SoundMap = serde_json::from_value(map()).unwrap();
        let mut new = old.clone();
        new.length = 20.0;
        new.music.stop = 20.0;
        let plan: Plan = serde_json::from_value(json!({"shots": [
            {"from": 0.0, "to": 13.4, "picture": "a", "done_when": "b", "lands_on": 0.5},
            {"from": 13.4, "to": 19.0, "picture": "a", "done_when": "b", "lands_on": 13.4},
            {"from": 19.0, "to": 20.5, "picture": "a", "done_when": "b", "lands_on": 13.4},
            {"from": 20.5, "to": 22.0, "picture": "a", "done_when": "b", "lands_on": 13.4},
            {"from": 22.0, "to": 23.0, "picture": "a", "done_when": "b", "lands_on": 13.4},
        ]}))
        .unwrap();
        let from: Vec<f64> = tied(&old, &new, &plan).iter().map(|s| s.from).collect();
        assert_eq!(from, [19.0, 20.5, 22.0]);
    }

    #[test]
    fn a_bad_picture_is_made_again_over_the_same_mix() {
        let (mut v, recording) = checking("picture");
        let turns = [
            turn(review::STEP.task, verdict(Some((1, false)))),
            turn(making::STEP.task, "made the shot again"),
            turn(review::STEP.task, verdict(None)),
        ];
        let (got, said) = with(&mut v, &turns, vec![], 1080, |k, v| {
            check(k, v, &Cancel::default(), None)
        });
        assert_eq!(
            serde_json::to_value(got.unwrap().unwrap()).unwrap(),
            verdict(None)
        );
        assert_eq!((v.state(), v.tries()), (State::Ready, 2));
        // Only the failed shot, with its reason, and from the last project.
        let redo: Vec<Judged> =
            serde_json::from_str(data(&said[1])["redo"].as_str().unwrap()).unwrap();
        assert_eq!(redo.len(), 1);
        assert_eq!(
            (redo[0].from, redo[0].reason.as_str()),
            (5.1, "the caption reads \"Lorem ipsum\"")
        );
        let project = |n: &str| fs::read(v.dir().join(ATTEMPTS).join(n).join(PROJECT)).unwrap();
        assert_eq!(project("2"), project("1"));
        // The mix was never touched: no sound step, the same bytes.
        assert_eq!(fs::read(v.dir().join(MIX)).unwrap(), b"RIFF");
        assert_eq!(states(&v).iter().filter(|s| **s == State::Sound).count(), 1);
        done(v, recording);
    }

    #[test]
    fn a_bad_sound_goes_back_to_the_director_and_only_its_shots_are_redone() {
        let (mut v, recording) = checking("sound");
        // The director starts the music later, so nothing starts at 0 s.
        let mut later = map();
        later["music"]["start"] = json!(0.2);
        later["music"]["energy"][0] = json!([0.2, 0.2]);
        let mut replanned = shots();
        replanned["shots"][0]["lands_on"] = json!(0.2);
        let turns = [
            turn(review::STEP.task, verdict(Some((0, true)))),
            turn(sound::STEP.task, &later),
            turn(picture::STEP.task, &replanned),
            turn(making::STEP.task, "made the first shot again"),
            turn(review::STEP.task, verdict(None)),
        ];
        let (got, said) = with(&mut v, &turns, vec![], 1080, |k, v| {
            check(k, v, &Cancel::default(), None)
        });
        got.unwrap().unwrap();
        assert_eq!((v.state(), v.tries()), (State::Ready, 3));
        assert!(
            data(&said[1])["redo"]
                .as_str()
                .unwrap()
                .contains("music at -9 LU")
        );
        // The two shots not tied to the moved music are kept as they were.
        let keep: Vec<Shot> =
            serde_json::from_str(data(&said[2])["keep"].as_str().unwrap()).unwrap();
        let before: Plan = serde_json::from_value(shots()).unwrap();
        assert_eq!(keep, before.shots[1..]);
        assert_eq!(
            Plan::read(&v).unwrap(),
            serde_json::from_value(replanned).unwrap()
        );
        let redo: Vec<Judged> =
            serde_json::from_str(data(&said[3])["redo"].as_str().unwrap()).unwrap();
        assert_eq!(redo.iter().map(|j| j.from).collect::<Vec<_>>(), [0.0]);
        // The sound's try is kept beside the pictures'.
        let kept: SoundMap = serde_json::from_slice(
            &fs::read(v.dir().join(ATTEMPTS).join("2").join(SOUND)).unwrap(),
        )
        .unwrap();
        assert_eq!(kept.music.start, 0.2);
        assert_eq!(
            states(&v)[5..],
            [
                State::Checking,
                State::Redoing,
                State::Sound,
                State::Shots,
                State::Making,
                State::Checking,
                State::Ready
            ]
        );
        done(v, recording);
    }

    #[test]
    fn a_queued_video_is_made_whole() {
        let (v, recording) = at_sound("redo-whole", "");
        // Back to queued: only the brief.
        let dir = v.dir().to_path_buf();
        let brief = fs::read(dir.join(crate::video::BRIEF)).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        let mut v = Video::create(&dir, &brief).unwrap();
        let turns = [
            turn(story::STEP.task, crate::sound::tests::story()),
            turn(sound::STEP.task, map()),
            turn(picture::STEP.task, shots()),
            json!({"task": making::STEP.task, "reply": "made it",
                "write": [format!("{ATTEMPTS}/2/{PROJECT}"), r#"{"clips": []}"#]}),
            turn(review::STEP.task, verdict(None)),
        ];
        let (got, _) = with(&mut v, &turns, vec![], 1080, |k, v| {
            whole(k, v, &Cancel::default())
        });
        got.unwrap().unwrap();
        assert_eq!((v.state(), v.tries()), (State::Ready, 2));
        assert!(v.dir().join(ATTEMPTS).join("2").join(VIDEO).is_file());
        // Only from queued.
        let (again, _) = with(&mut v, &[], vec![], 1080, |k, v| {
            whole(k, v, &Cancel::default())
        });
        assert!(again.unwrap_err().0.contains("in the ready step"));
        done(v, recording);
    }

    #[test]
    fn a_picture_failing_its_measured_checks_twice_fails_the_video() {
        let (mut v, recording) = checking("measured");
        let turns = [
            turn(review::STEP.task, verdict(None)),
            turn(making::STEP.task, "made it again"),
            turn(review::STEP.task, verdict(None)),
        ];
        // Landscape where portrait was asked.
        let (got, said) = with(&mut v, &turns, vec![], 1920, |k, v| {
            check(k, v, &Cancel::default(), None)
        });
        let err = got.unwrap_err();
        assert!(
            err.0.starts_with(
                "The picture still fails after 2 tries: the shot from 0 to 5.1 s, size"
            ),
            "{err}"
        );
        assert!(err.0.contains("1920x1920 against 1080x1920 asked"), "{err}");
        assert_eq!((v.state(), v.tries()), (State::Failed, 2));
        assert_eq!(v.fix(), Some(err.0.as_str()));
        // A measured check is the whole video's: every shot was made again.
        let redo: Vec<Judged> =
            serde_json::from_str(data(&said[1])["redo"].as_str().unwrap()).unwrap();
        assert_eq!(redo.len(), 3);
        // Each try's numbers are in the log.
        let measured = events(&v)
            .unwrap()
            .into_iter()
            .filter(
                |e| matches!(e, Event::Check { what, passed: false, .. } if what.ends_with(VIDEO)),
            )
            .count();
        assert_eq!(measured, 2);
        done(v, recording);
    }

    fn note(about: About, from: f64, to: f64, text: &str) -> Note {
        Note {
            about,
            from,
            to,
            text: text.into(),
        }
    }

    /// The checks of the made video against the one before the fix.
    fn compared(v: &Video) -> Vec<(String, bool, Vec<Outcome>)> {
        events(v)
            .unwrap()
            .into_iter()
            .filter_map(|e| match e {
                Event::Check {
                    what,
                    passed,
                    results,
                    ..
                } if what.contains(" against ") => Some((what, passed, results)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_picture_note_makes_only_its_shot_again_over_the_same_mix() {
        let (mut v, recording) = checking("note-picture");
        let circle = note(About::Picture, 7.0, 7.0, "circle the stale entry in red");
        // Only a made video takes notes.
        let (early, _) = with(&mut v, &[], vec![], 1080, |k, v| {
            notes(k, v, &Cancel::default(), std::slice::from_ref(&circle))
        });
        assert!(early.unwrap_err().0.contains("in the checking step"));
        let turns = [
            turn(review::STEP.task, verdict(None)),
            turn(making::STEP.task, "circled it"),
            turn(review::STEP.task, verdict(None)),
        ];
        let (got, said) = with(&mut v, &turns, vec![], 1080, |k, v| {
            check(k, v, &Cancel::default(), None).unwrap().unwrap();
            notes(k, v, &Cancel::default(), std::slice::from_ref(&circle))
        });
        got.unwrap().unwrap();
        assert_eq!((v.state(), v.tries()), (State::Ready, 2));
        // Only the noted shot, with the person's words.
        let redo: Vec<Judged> =
            serde_json::from_str(data(&said[1])["redo"].as_str().unwrap()).unwrap();
        assert_eq!(redo.len(), 1);
        assert_eq!(
            (redo[0].from, redo[0].at, redo[0].reason.as_str()),
            (5.1, 7.0, "the person's note: circle the stale entry in red")
        );
        // The mix was never touched, and the notes are kept in the folder.
        assert_eq!(fs::read(v.dir().join(MIX)).unwrap(), b"RIFF");
        assert_eq!(states(&v).iter().filter(|s| **s == State::Sound).count(), 1);
        let kept: Vec<Note> =
            serde_json::from_slice(&fs::read(v.dir().join(NOTES)).unwrap()).unwrap();
        assert_eq!(kept, [circle]);
        // The rest was measured against the video before, and passed.
        let c = compared(&v);
        assert_eq!(c.len(), 1);
        let (what, passed, results) = &c[0];
        assert_eq!(what, "attempts/2/video.mp4 against attempts/1/video.mp4");
        assert!(passed);
        let spans: Vec<&str> = results.iter().map(|o| o.detail()).collect();
        assert_eq!(
            spans,
            [
                "23.00 s against 23.00 s before",
                "from 0.00 to 5.10 s",
                "from 0.00 to 5.10 s",
                "from 13.40 to 23.00 s",
                "from 13.40 to 23.00 s"
            ]
        );
        done(v, recording);
    }

    #[test]
    fn a_sound_note_goes_to_the_director_then_only_its_shots_are_made_again() {
        let (mut v, recording) = checking("note-sound");
        // The director starts the music later, so the first shot moves.
        let mut later = map();
        later["music"]["start"] = json!(0.2);
        later["music"]["energy"][0] = json!([0.2, 0.2]);
        let mut replanned = shots();
        replanned["shots"][0]["lands_on"] = json!(0.2);
        let turns = [
            turn(review::STEP.task, verdict(None)),
            turn(sound::STEP.task, &later),
            turn(picture::STEP.task, &replanned),
            turn(making::STEP.task, "made the first shot again"),
            turn(review::STEP.task, verdict(None)),
        ];
        let soft = note(About::Sound, 0.0, 1.0, "the music comes in too hard");
        let (got, said) = with(&mut v, &turns, vec![], 1080, |k, v| {
            check(k, v, &Cancel::default(), None).unwrap().unwrap();
            notes(k, v, &Cancel::default(), &[soft])
        });
        got.unwrap().unwrap();
        assert_eq!(v.state(), State::Ready);
        let told = data(&said[1])["redo"].as_str().unwrap().to_string();
        assert!(
            told.contains("the music comes in too hard (from 0 to 1 s)")
                && told.contains("Change the sound only there"),
            "{told}"
        );
        let keep: Vec<Shot> =
            serde_json::from_str(data(&said[2])["keep"].as_str().unwrap()).unwrap();
        let before: Plan = serde_json::from_value(shots()).unwrap();
        assert_eq!(keep, before.shots[1..]);
        let redo: Vec<Judged> =
            serde_json::from_str(data(&said[3])["redo"].as_str().unwrap()).unwrap();
        assert_eq!(redo.iter().map(|j| j.from).collect::<Vec<_>>(), [0.0]);
        // The rest is after the noted shot.
        let c = compared(&v);
        assert!(c[0].1);
        assert_eq!(c[0].2[1].detail(), "from 5.10 to 23.00 s");
        done(v, recording);
    }

    #[test]
    fn a_new_sound_that_reaches_past_the_notes_fails_before_drawing() {
        let (mut v, recording) = checking("note-past");
        // The note is on the second shot; the director moves the music's
        // start, which the first shot lands on.
        let mut later = map();
        later["music"]["start"] = json!(0.2);
        later["music"]["energy"][0] = json!([0.2, 0.2]);
        let turns = [
            turn(review::STEP.task, verdict(None)),
            turn(sound::STEP.task, &later),
        ];
        let quieter = note(About::Sound, 7.0, 8.0, "quieter under the diagram");
        let (got, _) = with(&mut v, &turns, vec![], 1080, |k, v| {
            check(k, v, &Cancel::default(), None).unwrap().unwrap();
            notes(k, v, &Cancel::default(), &[quieter])
        });
        let err = got.unwrap_err();
        assert!(
            err.0.starts_with(
                "The new sound changes more than the notes: the shot from 0 to 5.1 s. Nothing was drawn, and the video is back"
            ),
            "{err}"
        );
        assert!(
            err.0
                .contains("back as it was before the fix (attempts/1/video.mp4)"),
            "{err}"
        );
        // No shots planned, no try made after the sound's.
        assert_eq!((v.state(), v.tries()), (State::Failed, 2));
        // C5a: put back on the video before the fix, with why.
        assert_ne!(
            fs::read(v.dir().join(SOUND)).unwrap(),
            map().to_string().as_bytes()
        );
        v.restore(&err.0).unwrap();
        assert_eq!((v.state(), v.on()), (State::Ready, 1));
        assert_eq!(v.fix(), Some(err.0.as_str()));
        assert_eq!(
            fs::read(v.dir().join(SOUND)).unwrap(),
            map().to_string().as_bytes()
        );
        assert_eq!(fs::read(v.dir().join(MIX)).unwrap(), b"RIFF");
        v.mix_ok().unwrap();
        // The next fix has its own tries again.
        assert!(mix_checks(&v).unwrap().is_empty());
        done(v, recording);
    }

    #[test]
    fn a_note_on_no_shot_is_refused() {
        let (mut v, recording) = checking("note-none");
        let turns = [turn(review::STEP.task, verdict(None))];
        let (got, _) = with(&mut v, &turns, vec![], 1080, |k, v| {
            check(k, v, &Cancel::default(), None).unwrap().unwrap();
            let end = note(About::Picture, 23.0, 23.0, "hold the end");
            notes(k, v, &Cancel::default(), &[end])
        });
        assert!(got.unwrap_err().0.contains("on no shot"));
        assert_eq!(v.state(), State::Ready);
        done(v, recording);
    }

    #[test]
    fn a_fix_that_changes_the_rest_fails_saying_where() {
        let (mut v, recording) = checking("note-rest");
        let turns = [
            turn(review::STEP.task, verdict(None)),
            turn(making::STEP.task, "circled it"),
            turn(review::STEP.task, verdict(None)),
        ];
        let circle = note(About::Picture, 6.0, 8.0, "circle the stale entry");
        let (got, _) = with_tools(
            &mut v,
            &turns,
            vec![],
            1080,
            Fake::default(),
            vec![15.0],
            |k, v| {
                check(k, v, &Cancel::default(), None).unwrap().unwrap();
                notes(k, v, &Cancel::default(), &[circle])
            },
        );
        let err = got.unwrap_err();
        assert!(
            err.0.starts_with(
                "The fix changed the video outside the notes: unchanged picture 50.0 against 98.0 (from 13.40 to 23.00 s)"
            ),
            "{err}"
        );
        assert!(
            err.0
                .contains("back as it was before the fix (attempts/1/video.mp4)"),
            "{err}"
        );
        assert_eq!(v.state(), State::Failed);
        assert!(!compared(&v)[0].1);
        done(v, recording);
    }
}
