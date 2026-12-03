//! Polls in the window (M13-3): planned under a section on Plan and saved
//! with `poll_set`, started and ended on Live or with the `poll` key, and
//! each one's result After. The window only calls the operations; core
//! counts the votes.

use eframe::egui::{Button, Label, RichText, Sense, TextEdit, Ui, vec2};
use serde_json::{Value, json};

use super::super::backend::Backend;
use super::super::keys;
use super::super::settings::{self, chip};
use super::super::theme;
use super::{State, live, now, secs};

/// Said on Plan and Live when OBS is the encoder.
const OBS: &str = "With OBS, start and end each poll yourself";

/// Core's limit on a poll's options.
const OPTIONS: usize = 4;

/// A planned poll, as typed. Only polls that haven't opened: one that has
/// is a result, and `poll_set` keeps it as it is.
#[derive(Default)]
pub(super) struct Draft {
    id: Option<u64>,
    /// The plan item it opens with; None for one planned for any time.
    section: Option<u64>,
    question: String,
    options: Vec<String>,
    seconds: String,
}

#[derive(Default)]
pub(super) struct Polls {
    drafts: Vec<Draft>,
    dirty: bool,
    saving: bool,
    resave: bool,
    /// The arguments of the save on its way.
    sent: Value,
    /// Why the drafts weren't sent: the poll, and the words.
    refused: Option<(usize, String)>,
    /// Why core refused the last save.
    error: Option<String>,
    /// A start or an end is on its way.
    busy: bool,
    /// Why the last start or end was refused.
    failed: Option<String>,
}

impl Polls {
    /// The polls of a stream's view that haven't opened.
    pub(super) fn of(v: &Value) -> Polls {
        let drafts = v["polls"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|p| p["opened"].is_null())
            .map(|p| Draft {
                id: p["id"].as_u64(),
                section: p["section"].as_u64(),
                question: p["question"].as_str().unwrap_or_default().into(),
                options: p["options"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|o| o.as_str().unwrap_or_default().into())
                    .collect(),
                seconds: p["seconds"]
                    .as_u64()
                    .map_or(String::new(), |s| s.to_string()),
            })
            .collect();
        Polls {
            drafts,
            ..Polls::default()
        }
    }

    /// `poll_set`'s arguments, or the first poll that can't be sent and why.
    fn args(&self, project: &Value) -> Result<Value, (usize, String)> {
        let mut list = Vec::new();
        for (i, d) in self.drafts.iter().enumerate() {
            let options: Vec<&str> = d
                .options
                .iter()
                .map(|o| o.trim())
                .filter(|o| !o.is_empty())
                .collect();
            if d.question.trim().is_empty() {
                return Err((i, "Not saved: a poll needs a question.".into()));
            }
            if options.len() < 2 {
                return Err((
                    i,
                    "Not saved: a poll needs at least two options. Fill in another, or delete the poll."
                        .into(),
                ));
            }
            let mut v = json!({"question": d.question.trim(), "options": options});
            if let Some(id) = d.id {
                v["id"] = id.into();
            }
            if let Some(s) = d.section {
                v["section"] = s.into();
            }
            let secs = d.seconds.trim();
            if !secs.is_empty() {
                let n: u64 = secs.parse().map_err(|_| {
                    (
                        i,
                        "Not saved: how long it runs is a number of seconds, such as 60.".into(),
                    )
                })?;
                v["seconds"] = n.into();
            }
            list.push(v);
        }
        Ok(json!({"project": project, "polls": list}))
    }
}

impl State {
    /// Saves the planned polls, one save at a time. Nothing is sent while
    /// one can't be: the poll says why.
    pub(super) fn save_polls(&mut self, b: &Backend) {
        let p = &mut self.polls;
        p.dirty = false;
        let args = match p.args(&self.view["project"]) {
            Ok(a) => a,
            Err(why) => {
                p.refused = Some(why);
                return;
            }
        };
        p.refused = None;
        if !self.view["project"].is_string() {
            return;
        }
        if p.saving {
            p.resave = true;
            return;
        }
        p.saving = true;
        p.sent = args.clone();
        b.send("poll_set", args, "polls");
    }

    /// `poll_set`'s reply. New polls take their ids only if nothing has
    /// changed since: core numbers them in the order sent.
    pub(super) fn polls_saved(&mut self, result: Result<Value, String>, b: &Backend) {
        self.polls.saving = false;
        match result {
            Ok(v) => {
                self.polls.error = None;
                if self.polls.args(&self.view["project"]).ok() == Some(self.polls.sent.clone()) {
                    let sent: Vec<u64> = self.polls.sent["polls"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|p| p["id"].as_u64())
                        .collect();
                    let mut new = v["polls"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|p| p["opened"].is_null())
                        .filter_map(|p| p["id"].as_u64())
                        .filter(|id| !sent.contains(id));
                    for d in self.polls.drafts.iter_mut().filter(|d| d.id.is_none()) {
                        d.id = new.next();
                    }
                }
                if v["project"] == self.view["project"] {
                    self.view["polls"] = v["polls"].clone();
                    self.polls_seen();
                }
            }
            Err(e) => self.polls.error = Some(format!("Polls not saved: {e}")),
        }
        if self.polls.resave {
            self.polls.resave = false;
            self.save_polls(b);
        }
    }

    /// A start's or an end's reply: the poll, put into the view at once.
    pub(super) fn poll_moved(&mut self, result: Result<Value, String>) {
        self.polls.busy = false;
        match result {
            Ok(v) => {
                self.polls.failed = None;
                let poll = v["poll"].clone();
                if v["project"] != self.view["project"] || !poll.is_object() {
                    return;
                }
                let list = self.view["polls"].as_array_mut();
                match list {
                    Some(list) => match list.iter_mut().find(|p| p["id"] == poll["id"]) {
                        Some(p) => *p = poll,
                        None => list.push(poll),
                    },
                    None => self.view["polls"] = json!([poll]),
                }
                self.polls_seen();
            }
            Err(e) => self.polls.failed = Some(format!("The poll didn't change: {e}")),
        }
    }

    /// Keeps the drafts in step with the view's polls. One that has opened
    /// is a result and leaves them, so `poll_set` isn't sent it again.
    /// With nothing typed or on its way, they're the view's: a poll opened
    /// or planned elsewhere, such as by the agent, shows here.
    pub(super) fn polls_seen(&mut self) {
        let opened: Vec<u64> = self.view["polls"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|p| !p["opened"].is_null())
            .filter_map(|p| p["id"].as_u64())
            .collect();
        let p = &mut self.polls;
        let editing = p.dirty || p.refused.is_some();
        let gone: Vec<u64> = p
            .drafts
            .iter()
            .filter_map(|d| d.id.filter(|id| opened.contains(id)))
            .collect();
        p.drafts
            .retain(|d| d.id.is_none_or(|id| !opened.contains(&id)));
        // One opened elsewhere, such as by the agent, while being typed in.
        if editing && let Some(id) = gone.first() {
            p.error = Some(format!("Poll {id} opened, so it can't be changed."));
        }
        let quiet = !p.dirty && !p.saving && !p.resave && p.refused.is_none();
        if quiet && p.drafts.iter().all(|d| d.id.is_some()) {
            p.drafts = Polls::of(&self.view).drafts;
        }
    }

    /// What Start or End, or the `poll` key (`key`), sends now: `poll_end`
    /// while a poll is open, else `poll_start` with the next planned poll.
    /// Start takes the one under the section under way first, then any
    /// other. The key takes only that one, or one planned for any time:
    /// pressed blind, it never opens a later section's poll.
    pub(super) fn poll_action(&self, key: bool) -> Option<(&'static str, Value)> {
        let polls = self.view["polls"].as_array()?;
        if polls.iter().any(is_open) {
            return Some(("poll_end", json!({"project": self.project()})));
        }
        let now = live::section(self).map(|s| s["id"].clone());
        let mut planned = polls.iter().filter(|p| p["opened"].is_null());
        let current = planned.clone().find(|p| {
            now.as_ref()
                .is_some_and(|n| n.is_number() && p["section"] == *n)
        });
        let next = match key {
            true => current.or_else(|| planned.find(|p| p["section"].is_null())),
            false => current.or_else(|| planned.next()),
        }?;
        let args = json!({"project": self.project(), "id": next["id"]});
        Some(("poll_start", args))
    }

    /// Sends [`Self::poll_action`], one at a time.
    pub(super) fn poll_press(&mut self, b: &Backend, key: bool) {
        if self.polls.busy {
            return;
        }
        if let Some((op, args)) = self.poll_action(key) {
            self.polls.busy = true;
            self.polls.failed = None;
            b.send(op, args, "poll_op");
        }
    }

    /// A section is gone: so are the polls planned under it.
    pub(super) fn drop_polls_of(&mut self, section: Option<u64>, b: &Backend) {
        let Some(id) = section else { return };
        let before = self.polls.drafts.len();
        self.polls.drafts.retain(|d| d.section != Some(id));
        if self.polls.drafts.len() != before {
            self.polls.refused = None;
            self.save_polls(b);
        }
    }
}

/// Whether the configured encoder is OBS. The encoder's status can't say:
/// Studio's hasn't arrived yet in the first second of a stream.
fn obs(ui: &Ui) -> bool {
    settings::with(ui.ctx(), |st, _| st.live["encoder"] != "studio")
}

fn is_open(p: &Value) -> bool {
    p["opened"].is_string() && p["closed"].is_null()
}

/// `+ poll` for a section, once it has been saved and has an id.
pub(super) fn add(polls: &mut Polls, section: Option<u64>, ui: &mut Ui) {
    if ui
        .add_enabled(section.is_some(), Button::new("+ poll").small())
        .on_disabled_hover_text("Give the section a title first")
        .clicked()
    {
        polls.drafts.push(Draft {
            section,
            options: vec![String::new(); 2],
            ..Draft::default()
        });
    }
}

/// The polls under one section (`section`), or planned for any time
/// (None). Says whether to save.
pub(super) fn plan(polls: &mut Polls, section: Option<u64>, ui: &mut Ui) -> bool {
    let mut save = false;
    let mut gone = None;
    for (i, d) in polls.drafts.iter_mut().enumerate() {
        if d.section != section {
            continue;
        }
        ui.horizontal(|ui| {
            ui.add_space(64.0);
            let l = ui.label(RichText::new("▣ Poll").color(theme::ACCENT_TEXT));
            let q = ui
                .add(
                    TextEdit::singleline(&mut d.question)
                        .hint_text("What next?")
                        .desired_width(300.0),
                )
                .labelled_by(l.id);
            let l = ui.label(RichText::new("open for").color(theme::DIM));
            let s = ui
                .add(
                    TextEdit::singleline(&mut d.seconds)
                        .hint_text("60")
                        .desired_width(40.0),
                )
                .labelled_by(l.id);
            ui.label(RichText::new("s").color(theme::DIM));
            polls.dirty |= q.changed() || s.changed();
            save |= (q.lost_focus() || s.lost_focus()) && polls.dirty;
            if ui
                .small_button("×")
                .on_hover_text("Delete this poll")
                .clicked()
            {
                gone = Some(i);
            }
        });
        let mut drop = None;
        ui.horizontal(|ui| {
            ui.add_space(64.0);
            let n = d.options.len();
            for (k, o) in d.options.iter_mut().enumerate() {
                let l = ui.label(format!("Option {}", k + 1));
                let r = ui
                    .add(TextEdit::singleline(o).desired_width(110.0))
                    .labelled_by(l.id);
                polls.dirty |= r.changed();
                save |= r.lost_focus() && polls.dirty;
                if n > 2
                    && ui
                        .small_button("×")
                        .on_hover_text("Delete this option")
                        .clicked()
                {
                    drop = Some(k);
                }
            }
            if n < OPTIONS && ui.small_button("+ option").clicked() {
                d.options.push(String::new());
                // Typed, as far as a refresh goes: the empty field stays.
                polls.dirty = true;
            }
        });
        if let Some(k) = drop {
            d.options.remove(k);
            save = true;
        }
        if let Some((_, why)) = polls.refused.as_ref().filter(|(r, _)| *r == i) {
            ui.horizontal(|ui| {
                ui.add_space(64.0);
                ui.add(Label::new(RichText::new(why).color(theme::WARN)).wrap());
            });
        }
    }
    if let Some(i) = gone {
        polls.drafts.remove(i);
        polls.refused = None;
        save = true;
    }
    save
}

/// Polls planned for any time, which no section holds, and why the last
/// save was refused.
pub(super) fn plan_rest(s: &mut State, b: &Backend, ui: &mut Ui) {
    if obs(ui) && !s.polls.drafts.is_empty() {
        ui.label(RichText::new(OBS).color(theme::DIM));
    }
    if s.polls.drafts.iter().any(|d| d.section.is_none()) {
        ui.label(RichText::new("Polls at any time").color(theme::DIM));
        if plan(&mut s.polls, None, ui) {
            s.save_polls(b);
        }
    }
    if let Some(e) = &s.polls.error {
        ui.add(Label::new(RichText::new(e).color(theme::WARN)).wrap());
    }
}

/// Each option with a bar for its votes and the count.
fn bars(ui: &mut Ui, options: &Value, votes: &Value) {
    let votes: Vec<u64> = votes
        .as_array()
        .into_iter()
        .flatten()
        .map(|v| v.as_u64().unwrap_or(0))
        .collect();
    let most = votes.iter().copied().max().unwrap_or(0).max(1);
    for (i, o) in options.as_array().into_iter().flatten().enumerate() {
        let n = votes.get(i).copied().unwrap_or(0);
        ui.horizontal(|ui| {
            ui.label(format!("{} {}", i + 1, o.as_str().unwrap_or_default()));
            let (r, _) = ui.allocate_exact_size(vec2(120.0, 8.0), Sense::hover());
            ui.painter().rect_filled(r, 2, theme::RAISED);
            let mut lit = r;
            lit.set_width(r.width() * n as f32 / most as f32);
            ui.painter().rect_filled(lit, 2, theme::ACCENT);
            ui.label(n.to_string());
        });
    }
}

/// Live's poll panel: the open poll with its time left and Start or End,
/// from the stream's polls, and the encoder's count while it has one.
pub(super) fn panel(s: &mut State, b: &Backend, enc: &Value, ui: &mut Ui) {
    let polls = s.view["polls"].as_array().cloned().unwrap_or_default();
    // No polls, no panel: a poll is planned on Plan, or by the agent.
    if polls.is_empty() {
        return;
    }
    // Only Studio's encoder opens and closes a poll by itself.
    if obs(ui) {
        ui.label(RichText::new(OBS).color(theme::DIM));
    }
    let open = polls.iter().find(|p| is_open(p)).cloned();
    let action = s.poll_action(false);
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Poll").text_style(theme::section()));
        match (&open, &action) {
            (Some(p), _) => {
                ui.label(p["question"].as_str().unwrap_or_default());
                let counting = enc["poll"]["id"] == p["id"];
                let ends = secs(&enc["poll"]["ends"])
                    .filter(|_| counting)
                    .or_else(|| Some(secs(&p["opened"])? + p["seconds"].as_i64()?));
                if let Some(end) = ends {
                    let left = end - now();
                    let text = if left > 0 {
                        format!("{}:{:02} left", left / 60, left % 60)
                    } else {
                        "time's up".into()
                    };
                    ui.label(RichText::new(text).color(theme::DIM));
                }
            }
            (None, Some(_)) => {
                let next = action
                    .as_ref()
                    .and_then(|(_, a)| polls.iter().find(|p| p["id"] == a["id"]));
                let q = next
                    .and_then(|p| p["question"].as_str())
                    .unwrap_or_default();
                ui.label(RichText::new(format!("Next: {q}")).color(theme::DIM));
            }
            (None, None) => {
                ui.label(RichText::new("No poll left").color(theme::DIM));
            }
        }
    });
    if let Some(p) = &open {
        if enc["poll"]["id"] == p["id"] {
            bars(ui, &p["options"], &enc["poll"]["votes"]);
        } else {
            for (i, o) in p["options"].as_array().into_iter().flatten().enumerate() {
                ui.label(format!("{} {}", i + 1, o.as_str().unwrap_or_default()));
            }
            ui.label(RichText::new("Votes are counted when it ends.").color(theme::DIM));
        }
    }
    if let Some((op, _)) = action {
        let word = if op == "poll_end" {
            "End poll"
        } else {
            "Start poll"
        };
        let key = keys::with(ui.ctx(), |k| {
            k.on.iter()
                .find(|(m, _)| *m == "poll")
                .map(|(_, t)| chip(t))
        });
        ui.horizontal(|ui| {
            if ui.add_enabled(!s.polls.busy, Button::new(word)).clicked() {
                s.poll_press(b, false);
            }
            if let Some(k) = key {
                ui.label(RichText::new(format!("({k})")).color(theme::DIM));
            }
            if s.polls.busy {
                ui.spinner();
            }
        });
    }
    if let Some(e) = &s.polls.failed {
        ui.add(Label::new(RichText::new(e).color(theme::WARN)).wrap());
    }
    // The last result, until the next poll opens.
    if open.is_none()
        && let Some(last) = polls.iter().rfind(|p| p["closed"].is_string())
    {
        ui.label(
            RichText::new(format!(
                "Last poll: {}",
                last["question"].as_str().unwrap_or_default()
            ))
            .color(theme::DIM),
        );
        bars(ui, &last["options"], &last["votes"]);
    }
    ui.add_space(8.0);
}

/// After the stream: each poll that ran, with its result. The ended
/// stream's `status` is newer than the view, so a recount shows.
pub(super) fn results(s: &State, ui: &mut Ui) {
    let polls = match s.status["stream"]["polls"].as_array() {
        Some(p) => p,
        None => match s.view["polls"].as_array() {
            Some(p) => p,
            None => return,
        },
    };
    if polls.is_empty() {
        return;
    }
    ui.add_space(8.0);
    ui.label(RichText::new("Polls").text_style(theme::section()));
    let ran: Vec<&Value> = polls.iter().filter(|p| p["opened"].is_string()).collect();
    if ran.is_empty() {
        ui.label(RichText::new("No poll ran.").color(theme::DIM));
    }
    for p in ran {
        let q = p["question"].as_str().unwrap_or_default();
        ui.label(RichText::new(q).strong());
        if p["closed"].is_null() {
            ui.label(RichText::new("Still open: not counted yet.").color(theme::WARN));
        } else {
            let total: u64 = p["votes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_u64)
                .sum();
            bars(ui, &p["options"], &p["votes"]);
            ui.label(RichText::new(format!("{total} votes")).color(theme::DIM));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    fn draft(options: &[&str]) -> Draft {
        Draft {
            question: "What next?".into(),
            section: Some(2),
            options: options.iter().map(|o| o.to_string()).collect(),
            ..Draft::default()
        }
    }

    fn poll(id: u64, section: Option<u64>) -> Value {
        json!({"id": id, "question": format!("Poll {id}"), "options": ["A", "B"],
            "section": section})
    }

    fn sent(s: &State) -> Vec<Value> {
        let a = s.polls.args(&s.view["project"]).unwrap();
        a["polls"].as_array().unwrap().clone()
    }

    /// A started poll leaves the drafts, so the next save doesn't send it
    /// (poll_set refuses a poll that has run), and what's being typed in
    /// another stays.
    #[test]
    fn a_started_poll_leaves_the_drafts_and_the_next_save_goes_through() {
        let mut s = State {
            view: json!({"project": "/s", "polls": [poll(1, Some(1)), poll(2, Some(2))]}),
            ..State::default()
        };
        s.polls_seen();
        assert_eq!(sent(&s).len(), 2);
        // Typing in poll 2 while poll 1 is started on Live.
        s.polls.drafts[1].question = "Tea or coffee?".into();
        s.polls.dirty = true;
        let mut opened = poll(1, Some(1));
        opened["opened"] = json!("2026-12-05T14:21:00Z");
        s.poll_moved(Ok(json!({"project": "/s", "poll": opened})));
        let polls = sent(&s);
        assert_eq!(polls.len(), 1, "{polls:?}");
        assert_eq!(polls[0]["id"], 2);
        assert_eq!(polls[0]["question"], "Tea or coffee?");

        // Opened elsewhere (the agent, over MCP) while it's typed in: gone
        // once the view says, and said.
        s.view["polls"][1]["opened"] = json!("2026-12-05T14:30:00Z");
        s.polls_seen();
        assert!(sent(&s).is_empty());
        assert_eq!(
            s.polls.error.as_deref(),
            Some("Poll 2 opened, so it can't be changed.")
        );
        s.polls.dirty = false;
        // A poll planned elsewhere shows, with nothing typed.
        s.view["polls"] = json!([poll(3, None)]);
        s.polls_seen();
        assert_eq!(sent(&s)[0]["id"], 3);
    }

    /// The key starts the current section's poll, or one for any time,
    /// never a later section's; Start does.
    #[test]
    fn the_key_never_starts_a_later_sections_poll() {
        let mut s = State {
            view: json!({"project": "/s", "section": {"id": 1}, "polls": [poll(2, Some(2))]}),
            ..State::default()
        };
        assert!(s.poll_action(true).is_none());
        assert_eq!(s.poll_action(false).unwrap().1["id"], 2);
        s.view["polls"] = json!([poll(2, Some(2)), poll(3, None)]);
        assert_eq!(s.poll_action(true).unwrap().1["id"], 3);
        s.view["polls"] = json!([poll(2, Some(2)), poll(3, None), poll(4, Some(1))]);
        assert_eq!(s.poll_action(true).unwrap().1["id"], 4);
        assert_eq!(s.poll_action(false).unwrap().1["id"], 4);
    }

    #[test]
    fn the_obs_line_follows_the_configured_encoder_not_its_status() {
        for (encoder, shown) in [("studio", false), ("obs", true)] {
            let mut s = State {
                view: json!({"project": "/s", "polls": [{"closed": "2026-12-05T14:22:00Z"}]}),
                ..State::default()
            };
            let h = Harness::new_ui(move |ui| {
                // theme::apply's style takes from the next frame.
                let section = eframe::egui::FontId::proportional(15.0);
                ui.style_mut().text_styles.insert(theme::section(), section);
                settings::with(ui.ctx(), |st, _| st.live = json!({"encoder": encoder}));
                let b = Backend::new(ui.ctx().clone(), |_, _| Ok(Value::Null));
                panel(&mut s, &b, &Value::Null, ui);
            });
            assert_eq!(h.query_by_label(OBS).is_some(), shown, "{encoder}");
        }
    }

    #[test]
    fn one_option_isnt_sent_and_is_said_in_plain_words() {
        let p = Polls {
            drafts: vec![draft(&["Shorts", "  "])],
            ..Polls::default()
        };
        let (i, why) = p.args(&json!("/s")).unwrap_err();
        assert_eq!(i, 0);
        assert!(why.contains("at least two options"), "{why}");
        let p = Polls {
            drafts: vec![draft(&["Shorts", "Chat replay"])],
            ..Polls::default()
        };
        let a = p.args(&json!("/s")).unwrap();
        assert_eq!(
            a["polls"],
            json!([{"question": "What next?", "options": ["Shorts", "Chat replay"], "section": 2}])
        );
    }
}
