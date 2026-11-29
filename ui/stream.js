// The stream page: a stream's plan, Start and End, what OBS says, the
// markers and the latest suggestions. Operations only, like every page; the
// global keys are registered by the app itself while a stream is live.
// Uses app.js's $, el, op, sel, projects, media and the other pages' setters.
"use strict";

let streamView = null; // stream_status's reply for the stream shown
let streamKeys = null; // live_settings: the keys, whether they're on, the folder
let streamNote = ""; // what the last action said, until the next one
let streamAsked = 0;
const streamDrawn = {}; // each part's last key, to skip redraws that change nothing
let pendingMarker = null; // the marker the remove dialog is about

const streamOpen = () => document.body.classList.contains("stream");
const streamProject = () => streamView?.project;

function setStreamPage(open) {
  document.body.classList.toggle("stream", open);
  $("stream-page").hidden = !open;
  $("stream-button").setAttribute("aria-pressed", String(open));
  if (!open) return;
  setJobsPage(false);
  setSettingsPage(false);
  setTodayPage(false);
  media()?.pause();
  streamNote = "";
  refreshStream().then(fillNew);
}

$("stream-button").onclick = () => setStreamPage(!streamOpen());
// Any other button in the list opens its own page, so this one closes.
document.querySelector("nav").addEventListener("click", (e) => {
  const b = e.target.closest("button");
  if (b && b.id !== "stream-button") setStreamPage(false);
}, true);

// The live stream; else the selected project, if it's a stream.
async function refreshStream() {
  const n = ++streamAsked;
  let v;
  let k;
  try {
    v = await op("stream_status");
    if (!v.project && sel.project) {
      const mine = await op("stream_status", { project: sel.project });
      if ("plan" in mine) v = mine; // a project that isn't a stream has no plan
    }
    k = await invoke("live_settings");
  } catch (e) {
    if (n !== streamAsked) return;
    streamNote = String(e);
    return drawStream();
  }
  if (n !== streamAsked) return;
  streamView = v;
  streamKeys = k;
  drawStream();
}

// Runs one operation on the stream shown, then redraws. Says what it said.
async function streamOp(name, args = {}, said = () => "") {
  streamNote = "";
  try {
    streamNote = said(await op(name, { project: streamProject(), ...args })) ?? "";
  } catch (e) {
    streamNote = String(e);
  }
  await refreshStream();
}

function hms(seconds) {
  const s = Math.floor(seconds);
  const h = Math.floor(s / 3600);
  const mm = String(Math.floor((s % 3600) / 60)).padStart(h ? 2 : 1, "0");
  return `${h ? `${h}:` : ""}${mm}:${String(s % 60).padStart(2, "0")}`;
}

const time = (at) => new Date(at).toLocaleTimeString();
const changed = (part, value) => {
  const key = JSON.stringify(value);
  if (streamDrawn[part] === key) return false;
  streamDrawn[part] = key;
  return true;
};

function drawStream() {
  const v = streamView?.project ? streamView : null;
  const live = v?.live?.state === "live";
  const ended = v?.live?.state === "ended";
  const title = v && (projects.find((p) => p.project === v.project)?.title ?? v.project);
  $("stream-heading").textContent = title ? `Stream · ${title}` : "Stream";
  $("stream-state").textContent = !v
    ? streamView?.error ?? "No stream is live, and the selected project isn't a stream. Make one below, or pick one in the list."
    : live ? `Live for ${hms(v.seconds)}, since ${time(v.live.started)}.`
    : ended ? `Ended at ${time(v.live.ended)} after ${hms(v.seconds)}. The prep job cuts each marker's stretch out of the recording.`
    : "Not started. Write the plan, then start the stream when OBS is ready.";
  drawObs(live ? v.obs : null);
  $("stream-start").hidden = !v || !!v.live;
  for (const b of document.querySelectorAll(".clip-button")) b.hidden = !live;
  $("stream-end").hidden = $("stream-recording").hidden = !live;
  drawKeys(live);
  $("stream-error").textContent = streamNote;
  $("plan-edit").hidden = !v || ended || !$("plan-form").hidden;
  if (changed("plan", [v?.project, v?.plan, ended])) drawPlan(v, ended);
  if (changed("markers", [v?.project, v?.markers, ended])) drawMarkers(v, ended);
  if (changed("suggestions", [v?.project, v?.suggestions])) drawSuggestions(v);
}

// One line for OBS: recording, broadcasting, and a warning when markers
// can't get OBS's timecode.
function drawObs(obs) {
  const p = $("stream-obs");
  p.className = "";
  if (!obs) return (p.textContent = "");
  if (obs.error) {
    p.className = "warn";
    p.textContent = `OBS doesn't answer: ${obs.error}. Markers get the clock time only.`;
  } else if (obs.warning) {
    p.className = "warn";
    p.textContent = obs.warning;
  } else if (!obs.recording) {
    p.className = "warn";
    p.textContent = `OBS isn't recording${obs.streaming ? ", though it's broadcasting" : ""}. Markers get the clock time only: start the recording in OBS.`;
  } else {
    p.textContent = `OBS is recording and ${obs.streaming ? "broadcasting" : "not broadcasting"}.`;
  }
}

function drawKeys(live) {
  const k = streamKeys;
  const p = $("stream-keys");
  p.className = k?.error ? "warn" : "hint";
  if (!k) return (p.textContent = "");
  const list = k.keys ? `${k.keys["1"]}, ${k.keys["3"]} and ${k.keys["5"]} mark the last 1, 3 and 5 minutes` : "";
  p.textContent = k.error ? `The keys are off: ${k.error}`
    : live && k.on ? `${list}, with OBS or a game in front.`
    : live ? `${list} once the window picks up the stream, within 2 seconds.`
    : `While a stream is live, ${list}. Set [live] keys in config.toml to change them.`;
}

function drawPlan(v, ended) {
  const list = $("plan");
  list.replaceChildren();
  if (!v) return;
  if (!v.plan.length) list.append(el("li", "No plan yet.", { class: "empty" }));
  for (const i of v.plan) {
    const li = el("li");
    const id = `plan-${i.id}`;
    const box = el("input", null, { type: "checkbox", id });
    box.checked = !!i.done;
    box.disabled = ended;
    box.onchange = () => streamOp("plan_tick", box.checked ? { id: i.id } : { id: i.id, undo: true });
    const label = el("label", i.title, { for: id });
    if (i.minutes) label.append(el("span", ` ${i.minutes} min`, { class: "meta" }));
    if (i.done) label.append(el("span", ` ticked ${time(i.done)}`, { class: "meta" }));
    li.append(box, label);
    list.append(li);
  }
}

// The plan as text: one item a line, its length as "(15 min)" at the end.
const MIN = /^(.*?)\s*\((\d+)\s*min\)\s*$/;
$("plan-edit").onclick = () => {
  $("plan-text").value = (streamView.plan ?? []).map((i) => (i.minutes ? `${i.title} (${i.minutes} min)` : i.title)).join("\n");
  $("plan-form").hidden = false;
  $("plan").hidden = true;
  drawStream();
  $("plan-text").focus();
};
const closePlan = () => {
  $("plan-form").hidden = true;
  $("plan").hidden = false;
  drawStream();
};
$("plan-cancel").onclick = closePlan;
$("plan-form").onsubmit = async (e) => {
  e.preventDefault();
  // A line whose title is unchanged keeps its item's id, so its tick stays.
  const old = [...(streamView.plan ?? [])];
  const items = $("plan-text").value.split("\n").filter((l) => l.trim()).map((line) => {
    const m = line.match(MIN);
    const item = m ? { title: m[1].trim(), minutes: Number(m[2]) } : { title: line.trim() };
    const was = old.findIndex((o) => o.title === item.title);
    if (was >= 0) item.id = old.splice(was, 1)[0].id;
    return item;
  });
  await streamOp("plan_set", { items });
  if (!streamNote) closePlan();
};

function drawMarkers(v, ended) {
  const list = $("markers");
  // A redraw keeps a label being typed, and where the cursor was.
  const had = document.activeElement;
  const typing = list.contains(had) ? { id: had.id, value: had.value, from: had.selectionStart, to: had.selectionEnd } : null;
  list.replaceChildren();
  if (!v) return;
  if (!v.markers.length) list.append(el("li", "No markers yet.", { class: "empty" }));
  for (const m of [...v.markers].reverse()) {
    const li = el("li");
    const via = m.via === "window" ? "window or key" : m.via;
    li.append(el("span", `${time(m.at)} · last ${m.minutes} min`, { class: "when" }));
    li.append(el("span", m.timecode != null ? ` at ${hms(m.timecode)} · ${via}` : ` · ${via} · clock time only`, { class: m.timecode != null ? "meta" : "meta warn" }));
    const id = `marker-${m.id}`;
    const label = el("input", null, { id, value: m.label ?? "", placeholder: "Label", "aria-label": `Label for the marker at ${time(m.at)}` });
    label.disabled = ended;
    label.onchange = () => streamOp("marker_set", { id: m.id, label: label.value });
    label.onkeydown = (e) => e.key === "Enter" && label.blur();
    const rm = el("button", "Remove", { type: "button", "aria-label": `Remove the marker at ${time(m.at)}` });
    rm.hidden = ended;
    rm.onclick = () => {
      pendingMarker = m;
      $("remove-text").textContent = `Remove the ${m.minutes} minute marker made at ${time(m.at)}?`;
      $("remove-dialog").returnValue = "";
      $("remove-dialog").showModal();
    };
    const row = el("div", null, { class: "row" });
    row.append(label, rm);
    li.append(row);
    list.append(li);
  }
  if (typing?.id && $(typing.id)) {
    const i = $(typing.id);
    i.value = typing.value;
    i.focus();
    i.setSelectionRange(typing.from, typing.to);
  }
}

// The dialog is shared with the settings page, which ignores it while its
// own niche is unset.
$("remove-dialog").addEventListener("close", () => {
  const m = pendingMarker;
  pendingMarker = null;
  if ($("remove-dialog").returnValue === "remove" && m) streamOp("marker_remove", { id: m.id });
});

function drawSuggestions(v) {
  const list = $("suggestions");
  list.replaceChildren();
  if (!v) return;
  if (!v.suggestions.length) list.append(el("li", "None yet. Your agent writes them with suggest while you're live.", { class: "empty" }));
  for (const s of [...v.suggestions].reverse()) {
    const li = el("li", s.text);
    li.prepend(el("span", time(s.at), { class: "meta" }), " ");
    list.append(li);
  }
}

$("stream-start").onclick = () => streamOp("stream_start", {}, (r) =>
  [r.obs?.error && `Started. ${r.obs.error}.`, r.running?.length && `Still running: ${r.running.map((j) => `${j.kind} ${j.id}`).join(", ")}.`].filter(Boolean).join(" "));

$("stream-end").onclick = () => {
  const recording = $("stream-recording").value.trim();
  streamOp("stream_end", recording ? { recording } : {}, () => ($("stream-recording").value = "", ""));
};

for (const b of document.querySelectorAll(".clip-button")) {
  b.onclick = () => streamOp("mark", { minutes: Number(b.dataset.minutes) }, (r) => r.warning);
}

// A new stream's project, in a folder under [live] folder named like OBS's files.
function fillNew() {
  const now = new Date();
  const pad = (n) => String(n).padStart(2, "0");
  const day = `${now.getFullYear()}-${pad(now.getMonth() + 1)}-${pad(now.getDate())}`;
  if (!$("stream-title").value) $("stream-title").value = `Stream ${day}`;
  const folder = streamKeys?.folder?.replace(/\/+$/, "");
  if (!$("stream-dir").value && folder) $("stream-dir").value = `${folder}/${day} ${pad(now.getHours())}-${pad(now.getMinutes())}`;
  if (!folder) $("stream-dir").title = "Set [live] folder in config.toml to fill this in.";
}

$("stream-new").onsubmit = async (e) => {
  e.preventDefault();
  streamNote = "";
  try {
    const got = await op("project_new", { dir: $("stream-dir").value.trim(), title: $("stream-title").value, workflow: "live" });
    $("stream-title").value = $("stream-dir").value = "";
    Object.assign(sel, { project: got.project, step: null, file: null });
    refresh();
  } catch (err) {
    streamNote = String(err);
  }
  await refreshStream();
  fillNew();
};

setInterval(() => streamOpen() && !document.hidden && refreshStream(), 2000);
