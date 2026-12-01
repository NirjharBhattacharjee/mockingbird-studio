# M6: live streams

Status: draft. Written 29 November 2026 from the owner's decisions of that
day, passed on by the gateway session.

[ENCODER.md](./ENCODER.md), written 2 December 2026, plans the app as the
stream's own encoder. When that's built, three things here change. The
broadcast becomes the one upload allowed while live (D8). The app can make
the recording itself, so a marker's timecode no longer comes from OBS. And
YouTube's chat is read while live. Until then this document stands as
written, and the OBS path it describes stays.

The first five milestones make one video at a time from a script. M6 points
the same app at a live stream: you mark moments while you're live, and you
find them cut, edited and waiting for your yes after the stream ends.

This document is M6's requirements and its design. The tasks are in
[PLAN.md](./PLAN.md#m6-live-streams). Read [README.md](../README.md),
[AGENTS.md](../AGENTS.md) and [DESIGN.md](./DESIGN.md) first. M6 is built
from their parts: projects, steps, notes, jobs, the timeline and the upload.

## What's asked

| # | Ask | Planned | Where |
|---|---|---|---|
| 1 | Connect to OBS and clip with keyboard shortcuts: 1, 3 and 5 minutes | Yes. A key marks the last 1, 3 or 5 minutes. The cutting waits for the end of the stream | M6-1, M6-2, M6-5 |
| 2 | Clips saved in a VOD folder | Yes. Each stream is a project folder under the folder you set | M6-1, M6-3 |
| 3 | Suggestions while live | Yes, from your own agent, as short lines on the stream page. See L1 for what the agent can and can't know | M6-1, M6-8 |
| 4 | Manage the plan for a stream | Yes, a list you tick off live | M6-1, M6-5 |
| 5 | Edited clips when the stream ends | Yes, some minutes after it ends, with no approval in between, as long as your agent is running. See L2 | M6-3, M6-4, M6-8 |
| 6 | Edit on a timeline | You mark a point or a stretch on the timeline and the agent makes the cut. See L5 | M6-6 |
| 7 | Use mockingbird and your own skills, such as live-clips | Yes. The app names your skill to the agent. It doesn't ship one | M6-8 |
| 8 | Render in the cloud on disposable machines, clips saved locally | The render job takes a backend. This Mac is built first. The cloud one needs an account and money, so it's listed apart. See L3 | M6-4, and "Needs money" in PLAN.md |

## Where the asks met the rules

Each of these crossed or came near an invariant in AGENTS.md. Each says what
the rule was, what the owner decided, and what the plan does.

### L1. Suggestions while live

**The rule.** No LLM calls from the app.

**The decision.** The suggestions come from your own agent (Claude Code is
the one in use) through the app's MCP server. The app stores each line and
shows it. It asks no model for anything.

**What the agent knows.** Nothing heavy runs while you're live, so nothing
is transcribed and the agent can't hear the stream. It gets the plan, which
items are ticked and when, how long the stream has run, and the markers
with any label you typed. That's enough for lines like "25 minutes on item
2, planned 10" or "three items left and 20 minutes to go". It isn't enough
for "that joke landed, clip it".

### L2. Clips when the stream ends

**The rules.** Nothing heavy runs during the stream. The app can't start an
agent: AGENTS.md allows a configured CLI for the morning scan only (PRD F3).

**The decision.** From the end of the stream to clips in the folder there
is no approval. Posting keeps its approval.

**How it works.** When the stream ends the app cuts each marked stretch out
of the recording and has mockingbird transcribe it. Neither is a choice, so
neither needs a model. The editing is a choice, so it waits for your agent.
The agent that was giving suggestions is still running, sees that the
stream has ended, and carries on: it writes an edit for each clip and
starts the render. Nothing in between waits for you.

So the clips aren't ready the second you stop. Cutting takes seconds.
Transcribing is estimated at 30 seconds a clip on this Mac. Then come the
agent's edits and the render. If no agent is running, the cuts and their
transcripts wait in the project until one is.

### L3. Rendering in the cloud

**The rules.** "mockingbird itself stays offline", and a network list with
feeds, approved downloads and YouTube on it.

**The decision.** Clips render on rented machines that are thrown away
after each stream, at no more than $20 a month. This Mac transcribes; the
cloud only renders. Nothing leaves the Mac until the stream has ended. The
change to AGENTS.md is in the same pull request as this document.

**What the plan does with it.**

1. *The render job takes a backend.* `local` renders on this Mac after the
   stream. It costs nothing and is built first.
2. *The cloud backend is a command you set, not code in the app.* The app
   writes a list of what to render and runs your command. The command does
   everything on the far side: starts the machines, sends the files, runs
   mockingbird, brings the clips back, removes the machines. So the app
   holds no cloud credentials and never talks to a cloud machine itself,
   and any provider works. This is the plan's choice. Say so if you'd
   rather have a provider built in.
3. *Only a render job's own files leave.* The cuts and edit files of the
   clips being rendered. Never the full recording, a token or another
   project. The job reads each edit before it runs the command and refuses
   one that names a file outside the stream's `cuts/`.
4. *There's no cloud account yet*, and autopilot spends no money. The
   command itself and the measured test run are in PLAN.md's "Needs money"
   list. The free tasks test the command backend against a stand-in script.

### L4. Talking to OBS

**The rule.** Network only for what you asked for.

**The plan.** The app talks to OBS's own WebSocket server on `127.0.0.1`
and refuses any other host. It asks where the recording is and whether OBS
is recording and streaming. It starts a recording if there isn't one, and
stops the recording when you end the stream in the app. It never starts or
stops the broadcast.

OBS protects that server with a password. The app reads it from OBS's own
settings when it needs it and keeps no copy.

### L5. Editing on a timeline

**The rule.** PRD's "Not goals" and DESIGN.md's "Left out on purpose" both
say the window never edits. That's the agent and mockingbird.

**The plan.** Keep the rule. On a clip's timeline you mark a point ("start
here", "end here") or a stretch ("cut this out"), and that's a note like
any other. The agent reads it and makes the cut on a sentence boundary, as
your live-clips skill asks. You get the gesture; the edit stays in one
place.

### L6. Cutting with ffmpeg

**The rule.** D4 lets the app call `ffmpeg` for preview copies only.
Rendering is mockingbird's.

**The plan's choice (D11).** The app also uses `ffmpeg` to copy each marked
stretch out of the recording, with no re-encode. Nothing is rendered: the
copy is the recording's own picture and sound. It makes each stream's
folder complete without the multi-gigabyte recording, keeps transcription
to a few minutes at a time, and means the cloud is sent minutes of video
and not hours.

### L7. Posting

**The rule.** Nothing is posted without an approval of the upload step in
`project.toml`. Private unless the niche says otherwise.

**The plan.** Unchanged. Each clip you keep gets its own upload step, its
own sheet and its own approval, the way M5-4 does it for a film's shorts.

**What Google limits.** An upload costs 1,600 of a project's 10,000 quota
units a day, per
[Google's table](https://developers.google.com/youtube/v3/determine_quota_cost).
That's about six uploads a day. A stream with 15 clips can't all go up
through the API on one day unless Google raises your quota. The upload job
already says so when the quota is spent, and you run it again the next day.

## Decisions

The first four are the owner's, made on 29 November 2026. The last two are
this plan's choices. The gateway approved them on autopilot on 29 November
2026, and the owner has yet to confirm them.

| | Question | Decided |
|---|---|---|
| D7 | Who writes the suggestions and makes the edits? | Your own agent over MCP. The app calls no model. |
| D8 | What runs while the stream is live? | Nothing heavy, and no upload. Markers, the plan and suggestions only. |
| D9 | Where do clips render? | In the cloud on machines thrown away after each stream, at most $20 a month for about 30 streams of 15 clips. The Mac transcribes. Until there's an account, on this Mac. |
| D10 | Are there approvals between the end of the stream and the clips? | No. Posting keeps its approval. |
| D11 | May the app cut marked stretches out of the recording with `ffmpeg`? | Yes, as a copy with no re-encode. Approved by the gateway on autopilot, 29 November 2026. Owner to confirm. |
| D12 | Is the cloud backend built into the app? | No. It's a command you set in `config.toml`. Approved by the gateway on autopilot, 29 November 2026. Owner to confirm. |

## Requirements

1. A stream is a project made with the `live` workflow, in a folder under
   the one you set.
2. A stream has a plan: a list of items you can write, reorder and tick
   off, before and during the stream.
3. While a stream is live, one key each marks the last 1, 3 or 5 minutes.
   The same mark can be made from the window, the CLI and MCP.
4. A marker is never lost. If OBS doesn't answer, the marker is still
   written, with the clock time.
5. Your agent can write a suggestion, and the stream page shows the latest.
6. While a stream is live the job runner starts no job, the morning scan
   waits, and nothing is uploaded. A stream doesn't start while an upload
   is running.
7. When the stream ends, each marker's stretch is cut from the recording
   and transcribed, with no approval and no agent.
8. A render job renders a list of edits through the backend in
   `config.toml`: this Mac, or a command.
9. Rendered clips are reviewed like any step: play them, keep or drop each,
   leave notes on a point or a stretch, approve or ask for a redo.
10. A kept clip posts only through its own approved upload step.
11. Every operation is a CLI command and an MCP tool, as before. No test
    needs OBS, a stream, a cloud account or real footage.

**Done when** this runs on a synthetic recording, once in a headless test
and once by hand with screenshots:

1. You write a plan with three items and start the stream.
2. You press each key once while OBS records, and tick an item. The agent
   writes a suggestion and the stream page shows it.
3. You stop. Three cuts and their transcripts appear in the project.
4. The agent writes an edit for each, renders them and submits the clips.
5. You keep two and drop one, mark a stretch on one clip to cut out, and
   press Redo. The agent re-renders that clip.
6. You approve, and one kept clip goes up private through its own upload
   step.

## The shape

```
while live
  a key, the window, the CLI ─▶ mark ──────────┐
  your agent ─▶ stream_status, suggest ────────┼─▶ project.toml
  OBS on 127.0.0.1 ◀─ where is the recording? ─┘

after the stream
  stream_end ─▶ prep job ─▶ ffmpeg copies out each marked stretch
                          ─▶ mockingbird transcribes each one
  your agent ─▶ writes one edit per clip
             ─▶ render job ─▶ this Mac, or the command you set
  you ─▶ keep or drop, notes, approve ─▶ a post per clip, each approved
```

Still no daemon. A mark is one short process: it opens a connection to OBS,
asks one question, writes the marker and exits. Nothing listens for OBS
events, so the app learns that a stream has ended when somebody asks: the
window, which asks every 2 seconds while it's open, or your agent.

## Words

| Word | Means |
|---|---|
| Stream | One broadcast. A project made with the `live` workflow. |
| Plan item | One thing you mean to cover, with an optional length in minutes and up to 8 points to say. |
| Marker | A moment you marked while live: when, and 1, 3 or 5 minutes counted back from it. |
| Cut | The stretch of the recording a marker covers, copied out with no re-encode. |
| Edit | A mockingbird project file your agent wrote for one clip. |
| Clip | A finished video rendered from an edit. |
| Suggestion | One line from your agent while you're live. |
| Render backend | Where a stream's clips are rendered: this Mac, or a command you set. |

## A stream's folder

```
<stream>/
  project.toml
  cuts/     01.mp4 01.txt 02.mp4 02.txt …   the marked stretches and their transcripts
  edits/    one mockingbird project file per clip, and the agent's arcs.md
  clips/    the rendered clips
```

The recording stays where OBS wrote it. The project keeps its path and
never copies it.

### What project.toml gains

The schema stays 1. These are new tables, and a version that doesn't know
them keeps them when it writes the file.

```toml
workflow = "live"

[live]
state = "live"                      # live | ended. No table: not started
started = "2026-12-01T14:00:05Z"
record_zero = "2026-12-01T13:59:58Z"  # the clock time of 0:00 in the recording
ended = "2026-12-01T16:10:40Z"
recording = "/Users/you/Movies/2026-12-01 14-00-00.mkv"
next_marker = 4

[[plan]]
id = 1
title = "Show the new build"
minutes = 15                        # optional
points = ["what changed", "the fix for #12"]  # optional: up to 8, one line of up to 120 characters each
done = "2026-12-01T14:22:10Z"       # when you ticked it

[[marker]]
id = 3
at = "2026-12-01T14:41:07Z"         # the clock, always
timecode = 2467.2                   # seconds into the recording, from OBS; absent if OBS didn't answer
minutes = 3                         # 1 | 3 | 5
label = "the demo worked"           # optional
via = "window"                      # window | cli | mcp

[[suggestion]]
at = "2026-12-01T14:45:00Z"
text = "25 minutes on item 2, planned 10."
```

A marker row is edited only by `marker_set` and removed only by
`marker_remove`, and only until the stream's cuts are made, never while
the `prep` job is queued or running. An edit removes that marker's
`cuts/NN.mp4` and `cuts/NN.txt`, so the next `prep` job makes them again.

### The `live` workflow

| Step | Gate | After | Holds |
|---|---|---|---|
| cuts | no | | each marker's stretch and its transcript, submitted by the `prep` job |
| edits | no | cuts | the agent's edit files |
| clips | yes | edits | the rendered clips, reviewed here |

There's no `upload` step in the template. A kept clip gets its own, as a
film's short does (see [Posting](#posting)). You can write your own
template for streams; the stream operations work on any project with a
`cuts` step.

## Operations

All in the one table, so each is a CLI command and an MCP tool.

| Operation | Arguments | Does |
|---|---|---|
| `plan_set` | project, items | Replaces the plan. `items` is JSON: `[{id?, title, minutes?, points?}]`. An item sent with its `id` keeps its tick, and its points when sent without `points`. |
| `plan_tick` | project, id, undo? | Ticks an item with the time, or unticks it. |
| `stream_start` | project | Starts the stream: refuses if another is live or a job that uploads is running, asks OBS to record if it isn't, writes `[live]`. |
| `stream_status` | project? | The live stream's state: OBS recording and streaming, time run, the plan, the markers, the latest suggestions. If OBS answers that it has stopped both, ends the stream and queues the `prep` job, as `stream_end` does. |
| `mark` | minutes, label?, project? | Writes a marker for the last 1, 3 or 5 minutes. |
| `marker_set` | id, minutes?, label?, project? | Changes a marker's length or label. |
| `marker_remove` | id, project? | Removes a marker pressed by mistake. |
| `suggest` | text, project? | Stores one line for the stream page. One line, 200 characters at most. |
| `stream_end` | project, recording? | Ends the stream, records where the recording is, and queues the `prep` job. |

`project` can be left out where shown: it's the live stream.

- One stream is live at a time. `stream_start` writes the stream's path to
  `~/.mockingbird-studio/live`, and `stream_end` removes it. That file is
  how `mark` finds the project and how the runner knows to hold jobs. See
  [What waits while you're live](#what-waits-while-youre-live).
- `mark` never fails because of OBS. It writes `at` from the clock first.
  If OBS answers, it adds `timecode`. Its reply says when OBS isn't
  recording, and the stream page shows that as a warning.
- `stream_end` refuses while OBS says it's still broadcasting: stop the
  stream in OBS first. If OBS is still recording, it stops the recording
  and takes the file's path from OBS's reply. If OBS already stopped, it
  takes the newest file in OBS's recording folder that changed since the
  recording began (`record_zero`, less 5 seconds). With no `record_zero`
  OBS never said it recorded this stream, so no file is guessed.
  `recording` names the file yourself, for when neither works or OBS has
  quit.
- `stream_status` leaves the stream live when OBS doesn't answer, and says
  so. A stream is never ended on a guess, because ending it lets heavy jobs
  start.
- `job_start` gains two kinds, `prep` and `render`, below.
- `status` on a stream's project includes `[live]`, the plan, the markers
  and `[live] instructions` from `config.toml`.

## OBS

obs-websocket has shipped inside OBS since version 28. Turn it on under
Tools, WebSocket Server Settings.

- A small client in `core/src/obs.rs` over a blocking WebSocket crate
  (`tungstenite`, MIT or Apache-2.0). One connection per call: hello,
  identify, one or two requests, close.
- The requests used: `GetRecordStatus` (is it recording, and the
  recording's timecode), `GetStreamStatus`, `StartRecord`, `StopRecord`
  (its reply names the file), `GetRecordDirectory`.
- The host is `127.0.0.1`, a constant. The port and the password are read
  from OBS's own settings file for the WebSocket server each time they're
  needed, and never stored:
  `~/Library/Application Support/obs-studio/plugin_config/obs-websocket/config.json`.
  S7 found it plain JSON on OBS 33, so there's no Keychain fallback and no
  `obs_connect` operation.
- The password is never written to `config.toml`, `project.toml`, a job
  file or a log, and no operation returns it.
- Where a stretch sits in the recording comes from the timecode OBS gives
  at the moment of the mark. `record_zero` is worked out once at
  `stream_start`, as the clock minus the timecode. A marker with no
  timecode uses its clock time minus `record_zero`.
- Set OBS to record while it streams, and turn off automatic file
  splitting. A recording split into several files isn't handled.

## The keys

- The window registers three global shortcuts while a stream is live, with
  the `global-hotkey` crate, and drops them when it ends. Each calls
  `mark`. They work while OBS or a game has the focus. A press that fails
  shows as a toast and on the Stream page.
- Defaults: Control-Option-1, Control-Option-3 and Control-Option-5.
  `[live] keys` in `config.toml` changes them. macOS 15 refuses shortcuts
  whose only modifiers are Option and Shift, so the window refuses a set
  like that and says why.
- With the window closed, `mockingbird-studio mark --minutes 3` does the
  same. Bind it to a Stream Deck button or any launcher.
- Pressing a key twice makes two markers. Remove one on the stream page.

## What waits while you're live

Each of these checks one thing: whether `~/.mockingbird-studio/live` is
there.

- **The runner starts no job of any kind.** Queued jobs wait, and `jobs`
  says why.
- **A stream doesn't start over a job that uploads.** `stream_start`
  refuses while a `youtube` job, or a `render` job on the `command`
  backend, is running. It names the job: wait for it or cancel it.
  `stream_start` writes the live file before it looks at the jobs, so the
  runner can't start one in between, and removes the file when it refuses.
- **Any other job that was already running carries on**: mockingbird and
  `ffmpeg` on this Mac, and the tools you declared. `stream_start`'s reply
  names it.
- **The morning scan waits.** launchd starts it, not the runner, so `scan`
  checks for itself. While a stream is live it fetches no feed and runs no
  command, however it was started, and says why. From launchd that's a
  line in the scan's log and a clean exit. That day's scan isn't made up
  later: run it from the Today page or the command line after the stream.
- **A live file left behind.** If the project it names is gone,
  `stream_status` and `jobs` say so and give the path. The runner goes on
  holding, because the folder may be on a disk that isn't plugged in, and
  a stream is never ended on a guess. `stream_end` with that path removes
  the file and does nothing else.

## After the stream: the `prep` job

`stream_end` queues one `prep` job for the stream. For each marker, in
order:

1. Work out the stretch: from `timecode − minutes × 60 − pad` to
   `timecode + pad`, kept inside the recording. `pad` is 20 seconds
   (`[live] pad_seconds`), so the agent has room to find a sentence's start
   and end.
2. Copy it out with `ffmpeg`, all tracks, no re-encode, to `cuts/NN.mp4`.
   A copy starts on a keyframe, so it may begin a few seconds early. The
   job reads back where the marked stretch really sits in the file.
3. Call mockingbird's `transcribe` on the cut and write the text to
   `cuts/NN.txt`. The language and the model come from `[live]` in
   `config.toml`.

When every marker is done, the job submits `cuts` itself, each video with
one segment named `marked` for the stretch you asked for. Other jobs never
submit their outputs, because the agent has to look first. This one may,
because nothing in it was a choice: the stretches are your markers.

- The job skips a marker whose cut and transcript are already there, so
  running it again after a failure carries on.
- `transcribe` joins `motion`, `render` and `look` in the tools a
  `mockingbird` job may call.

### The transcription model

The owner's decision names Whisper large-v3 on this Mac. The owner's
live-clips skill says large-v3 garbles Bangla and names a Bangla fine-tune.
So the model isn't fixed in the app:

```toml
[live]
language = "bn"                            # left out: mockingbird's setting
model = "ggml-bn-tugstugi-medium.bin"     # left out: mockingbird's pick for the language
```

## The render job

`job_start` with kind `render` takes a stream's project and a list of edit
files. Each `edits/<name>.json` becomes `clips/<name>.mp4`.

A `RenderBackend` has one method: render this batch, and report each clip
as it finishes. Two implement it.

**`local`**, the default. One call to mockingbird's `render` per edit, one
at a time, through the code the `mockingbird` job already uses.

**`command`**. The job writes a manifest and runs the command you set, once
for the batch, with no shell:

```toml
[render]
backend = "command"                 # local | command
command = ["/absolute/path/to/render-remote", "{manifest}"]
```

```json
{
  "project": "/Users/you/Movies/VOD/2026-12-01 stream",
  "clips": [
    { "edit": "/…/edits/03.json", "out": "/…/clips/03.mp4" }
  ]
}
```

The command renders each edit with mockingbird, wherever it likes, and
writes each `out`. It writes each one to a temporary name beside it and
renames it into place when it's whole, so a crash mid-write never leaves
half a clip that gets moved into `clips/`. It reads the edit to find the
cuts it uses. When it exits, each `out` that exists is an output and each
one missing is an error with the clip's name.

Before the command runs, the job reads every edit in the batch and checks
each file it names: every clip's source, every insert, every sound and the
look file. Each has to be inside `<stream>/cuts/`, with links followed. If
one isn't, the job fails before the command starts and names the edit and
the file. So an edit that points at the full recording can't send it
anywhere. The `local` backend makes no such check, because nothing leaves.

For both:

- The job is refused while a stream is live. A stream doesn't start while
  a `command` render is running.
- A clip is written to the job's own folder and moved into `clips/` when
  it's whole. A failed render leaves no half clip, and a re-render replaces
  the old file.
- One clip failing doesn't stop the others. The job ends `failed` and lists
  which clips it has and which it doesn't, so the next run names only the
  missing ones.
- The job doesn't submit `clips`. The agent checks the clips first, then
  submits, as with any render.
- Cancel stops the command's whole process group, as for any job.

The cloud isn't in the app. A cloud backend is a `command` that rents
machines, and it's in PLAN.md's "Needs money" list. A test stands in for it
with a script that copies a file to each `out`.

## The agent's part

The MCP server's instructions gain a section for streams:

- While a stream is live, call `stream_status` every few minutes. Call
  `suggest` only when there's something worth one line.
- When `stream_status` says the stream has ended, wait for the `prep` job,
  then work the steps `status` lists as ready.
- For `edits`: read each `cuts/NN.txt`, follow the person's own clip skill
  if `status` names one, write one mockingbird project file per clip to
  `edits/`, and submit. A clip may use more than one cut, and a cut may
  yield no clip.
- Start one `render` job for the edits. When it's done, check the clips,
  then submit `clips` with each clip's parts as segments.
- On a redo, read the notes, change only the edits they touch, and render
  only those.

`[live] instructions` in `config.toml` is your own line to the agent, such
as "Cut with my live-clips skill. Long-form, plain clips." `status` passes
it on as written. The app ships no skill and no editing rules.

In Claude Code, `/loop 3m check the stream` keeps the agent asking. Each
check costs a little of your usage whether or not there's anything to say.

## Review

A stream's clips are the outputs of `clips`, so the timeline from M2 shows
them in a row, each as wide as its length, with its parts as ticks and your
notes as pins.

- **Keep or drop.** `short_decide` takes a clip of a stream the way it
  takes a short of a film. The window shows Keep and Drop beside each.
- **A note on a stretch.** A note gains `to`, so it can cover from `at` to
  `to`. `note_add` takes `to`. On the timeline, `i` sets the start at the
  player's time and `o` the end, and three buttons write the usual notes:
  "Start here" and "End here" at a point, "Cut this out" over a stretch.
  The strip draws a stretch as a bar where a pin would be.
- **Redo** sends the notes back. The agent applies them to the edits and
  re-renders the clips they touch.

The window still changes no edit. A note is a request.

## Posting

M5-4 gives each kept short of a film its own upload step, added by
`short_upload`, with its own sheet and its own approval. M6 uses the same
for a stream's clips and adds one thing:

- `short_upload` takes a kept clip of a stream once `clips` is approved.
- A clip's upload step takes a third file, optional: a thumbnail, under the
  thumbnail step's rules (1280×720, PNG or JPEG, under 2 MB). The job sets
  it after the upload. Shorts don't need one; a 16:9 clip does.

Everything else is M3's and M5-4's: nothing goes up before that step's
approval is in `project.toml`, a clip posts once, private unless the niche
says otherwise, and an approval through MCP posts private.

## Settings

```toml
[live]
folder = "/Users/you/Movies/VOD"    # where the window makes a new stream's project
keys = { "1" = "Control+Alt+1", "3" = "Control+Alt+3", "5" = "Control+Alt+5" }
pad_seconds = 20
language = "bn"
model = "ggml-bn-tugstugi-medium.bin"
instructions = "Cut with my live-clips skill. Long-form, plain clips."

[render]
backend = "local"
```

## Security and privacy

- While a stream is live nothing is uploaded: a stream doesn't start over
  an upload or a `command` render, the runner starts no job, and the scan
  waits. The stream's own network use is OBS on `127.0.0.1`.
- The app never connects to OBS on another host.
- The OBS password is read from OBS's own `config.json` each time it's
  needed, and never stored, logged or returned by the app.
- The app itself contacts no cloud machine. The `command` backend runs a
  program you named in `config.toml`, with one render job's manifest, only
  after the stream has ended.
- A manifest lists only edit files and clip paths inside the stream's
  project folder. A path that leaves the folder is refused, as everywhere.
  An edit that names a file outside `cuts/` is refused before the command
  runs, so the recording can't be sent.
- A suggestion, a marker's label and a plan item are text from you or your
  agent. The window sets them with `textContent`.
- `[live] instructions` is your own text, passed to your own agent.
- Nothing about posting changes.

## Testing

- OBS is tested against a small WebSocket server the test starts, which
  speaks the hello, the password check and the five requests.
  `MOCKINGBIRD_STUDIO_OBS` points the client at it, on `127.0.0.1` only
  and in debug builds only, like the Google test variables.
- The stretch arithmetic is tested on numbers: the pad, a marker in the
  first minute, a marker at the very end, a marker with no timecode.
- The `prep` job needs `ffmpeg` and mockingbird, so its test is `#[ignore]`
  and makes its own recording with `ffmpeg`'s test source.
- The `render` job is tested through the `command` backend with a stand-in
  script. One test gives it an edit that names the recording and finds the
  job failed and the script never run. The `local` backend's test is
  `#[ignore]`.
- The runner's hold is tested with a `tool` job: queued while a stream is
  live, started once it ends.
- `stream_start` is tested beside a running `youtube` job (refused, and no
  live file left), a running `command` render (refused) and a running
  `tool` job (started, and the reply names the job).
- The scan's wait is tested by running `scan` while a stream is live: no
  feed fetched, no command run, and a reply that says why.
- A live file that names a missing folder is tested through
  `stream_status`, `jobs` and `stream_end`.
- The end-to-end test submits the cuts itself, so it runs without `ffmpeg`.
- The stream page's evidence is screenshots, and a run by hand against OBS.

## Risks to measure

| | Risk | Measured in |
|---|---|---|
| S7 | How the app learns the recording's file once OBS has stopped, and where OBS keeps the WebSocket port and password on this Mac | M6-2 |
| S8 | The time from a key press to the marker in `project.toml`, and how close the timecode lands in the recording | M6-2 |
| S9 | Whether the global keys fire while OBS or a game has the focus, and whether macOS asks for a permission | M6-5 |
| S10 | How big a real stream's cuts are, and how long they'd take to send on the owner's line. Free to measure, and it decides whether "clips back in about 10 minutes" from the cloud can hold | M6-3 |
| S11 | How long this Mac takes to render a minute of clip. This is the number the cloud has to beat | M6-4 |
| S12 | Time and cost in the cloud | "Needs money" in PLAN.md |

## Left out on purpose

| Not built | Add it when |
|---|---|
| Hearing the stream while live | you accept the load on the Mac, or a capped upload |
| A tool that waits for the next marker or the end of the stream | asking every few minutes costs too much. It's the `wait` tool of M2-8 |
| Starting an agent when the stream ends | you allow a configured command for it, as for the morning scan. It's a change to AGENTS.md |
| Listening to OBS's events | asking is too slow or misses the end of a stream |
| A notification for a new suggestion | the stream page isn't in view while you're live |
| A second press that changes the last marker's length | removing the extra marker on the page gets tiring |
| A recording split into files, or stopped and started mid-stream | it happens |
| Playing the whole recording in the window | the cuts aren't enough to review from |
| Clearing old cuts | the disk fills. A stream's cuts are a few gigabytes |
| Vertical shorts from a stream | the live-clips skill covers them |
| A provider built into the app | never, unless D12 is reversed |
| B-roll, music or a look file in a clip the `command` backend renders | a clip needs one. The check then has to allow a second folder |
| Running the scan that waited, once the stream ends | you miss a morning's shortlist more than once |
| Reading YouTube's live chat | planned: M12 in [ENCODER.md](./ENCODER.md#chat) |
| Reading YouTube's viewer count | someone asks |
