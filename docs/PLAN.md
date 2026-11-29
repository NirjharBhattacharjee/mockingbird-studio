# Plan: tasks and merge order

Status: draft, waiting for the owner's approval. Written 25 November 2026,
and revised the same day after the owner's decisions.

The tasks for [PRD.md](./PRD.md), built the way [DESIGN.md](./DESIGN.md)
says. Each task is one issue and one PR under 30 files. The rating says which
coder takes it: hard, medium or easy.

There are 36 tasks in six milestones: M1 the first slice, M2 jobs and
previews, M3 publishing, M4 the scan, M5 workflows, M6 live streams. M6 was
added on 29 November 2026. Its requirements and design are in
[LIVE.md](./LIVE.md).

## Rules for every task

- Read README.md, AGENTS.md and DESIGN.md first. If a task seems to need
  something an invariant forbids, stop and say so.
- Merge in the order given. Rebase only the PR that's next to merge.
- One coder at a time, except where a milestone says tasks can overlap.
- Tests use fixtures made in the test. No footage, no network, and never a
  real upload.

## M1. One project, one gate, the notes round trip

Order: 1, 2, then 3, 4 and 5, then 6.

Task 1 declares every dependency M1 needs and leaves stubs for the CLI, the
MCP server and the window. After task 2 merges, tasks 3, 4 and 5 touch
separate files (`core/src/cli.rs`, `core/src/mcp.rs`, and `app/` with `ui/`)
and can overlap. If they run one at a time, the order is 3, 4, 5.

| # | Task | Rating | After | Files |
|---|---|---|---|---|
| M1-1 | Scaffold | medium | | about 18 |
| M1-2 | Core: `project.toml` and the operations | hard | M1-1 | about 10 |
| M1-3 | CLI | easy | M1-2 | about 4 |
| M1-4 | MCP server | medium | M1-2 | about 5 |
| M1-5 | Window | medium | M1-2 | about 8 |
| M1-6 | The loop, end to end | easy | M1-3, M1-4, M1-5 | about 4 |

**M1-1 Scaffold.** A Cargo workspace with `core/` (the `studio-core`
library, no Tauri) and `app/` (Tauri 2, the `mockingbird-studio` binary),
and `ui/index.html` showing an empty window. `main` sends `mcp` to a stub in
core, any other argument to a CLI stub, and no arguments to the window,
returning before Tauri starts in the first two cases. Declare the M1
dependencies now so later PRs leave `Cargo.toml` and `Cargo.lock` alone.
Keep the icon set to the files Tauri needs. Add one CI workflow on a macOS
runner: format, lint, tests.
Done when: the three checks pass locally and in CI, `mockingbird-studio`
opens a window, and `mockingbird-studio mcp` exits without one.

**M1-2 Core.** In `core/`: the `project.toml` schema 1 types, read and write
under a lock with a temp file and a rename, the step states and their rules,
notes, decisions, the path check, the list of projects in `config.toml`, the
built-in `explainer` workflow with its twelve steps (thumbnail and
description among them), and the table of ten operations with JSON in and
JSON out. `via` is an argument of the dispatch function, not of any
operation.
Done when: tests cover every arrow in the state diagram, a refused `submit`
past an open gate, a path that leaves the folder, and two processes writing
the same project without losing a write.

**M1-3 CLI.** One command per operation, generated from the table, with
`--json`. Honour `MOCKINGBIRD_STUDIO_HOME`. Errors go to stderr with a
non-zero exit.
Done when: a test runs the binary through new, submit, note-add, redo,
notes, note-done, submit and approve on a temp folder, and checks
`project.toml`.

**M1-4 MCP server.** `mockingbird-studio mcp` over stdio with `rmcp`: one
tool per operation with a schema, the instructions text, and the line about
waiting notes on every reply. Add `docs/CLAUDE_DESKTOP.md` on registering it.
Add the test that every operation is both a CLI command and an MCP tool.
Measure S1: how Claude Desktop starts and stops the server, and how long a
tool call may run. Write the numbers in the PR.
Done when: a test starts the binary, lists the tools and runs the M1-3 loop
over JSON-RPC. The PR shows Claude Desktop listing the tools.

**M1-5 Window.** `ui/` and `app/`: the layout in DESIGN.md, the `op`
command, the asset protocol scoped to the listed project folders, the
content security policy, a preview by file kind, notes with a time taken
from the player, Approve, Redo with a note, and the 2-second refresh.
Measure S2: playing and seeking a local H.264 file.
Done when: the PR has screenshots of a script in review, a note pinned at a
time on a clip, and the step after Approve. A decision made in the window
has `via = "window"` in `project.toml`.

**M1-6 The loop, end to end.** One test that plays the PRD's five "done
when" steps with the MCP server as the agent and the CLI as the person. A
"Try it" section in the README, and the README's "Nothing is built yet"
line brought up to date.
Done when: the test passes and the README steps work on a clean checkout.

## M2. Jobs and previews

Order: 1, 2, 3, 4, 5. M2-6, M2-7 and M2-8 depend only on M1 and can go in
any gap.

| # | Task | Rating | After | Notes |
|---|---|---|---|---|
| M2-1 | Jobs: files, the detached runner, two at a time, cancel, recovery, the `tool` kind, four operations | hard | M1 | Measures S3. Test: the process that queued a job is killed and the job finishes. |
| M2-2 | The `mockingbird` job kind: an MCP client over stdio to `mockingbird mcp` | medium | M2-1 | Measures S4. Tests are `#[ignore]`. |
| M2-3 | Preview copies: `ffprobe` on submit, the `proxy` job, lengths | medium | M2-1 | |
| M2-4 | Window: the jobs page with the queue, the end of the log and cancel | easy | M2-1 | |
| M2-5 | Timeline: segments on submit, the strip, pins, click to seek | medium | M2-3 | |
| M2-6 | Text rounds: keep each round's text, show what changed | medium | M1 | |
| M2-7 | Packaging: the `.app`, and `setup` that writes the Claude Desktop entry after asking | medium | M1 | |
| M2-8 | `wait`: a tool that returns when you decide | easy | M1-4 | Only if S1 shows Claude Desktop allows a call long enough to be useful. |

## M3. Publish

Order: 1, 2, 3, 4, 5, 6. M3-2 and M3-3 depend only on M1, so they can also
go in a gap in M2.

| # | Task | Rating | After | Files |
|---|---|---|---|---|
| M3-1 | Niches: config, operations, a settings page | medium | M2 | about 8 |
| M3-2 | Description step: the sheet, its checks, its view | medium | M1 | about 7 |
| M3-3 | Thumbnail step: its checks and its preview | easy | M1 | about 5 |
| M3-4 | Google sign-in | hard | M3-1 | about 8 |
| M3-5 | The `youtube` job | hard | M2-1, M3-4 | about 8 |
| M3-6 | Upload step: the review, the automatic start, the post in the window | medium | M3-1, M3-2, M3-3, M3-5 | about 8 |

**M3-1 Niches.** `[[niche]]` in `config.toml` with name, feeds, workflow,
visibility (private unless set) and channel. The `niches`, `niche_add`,
`niche_set`, `niche_remove`, `feed_add` and `feed_remove` operations. A
settings page in the window that lists niches and edits those fields. Feeds
are stored now and used in M4.
Done when: a test sets a niche's visibility from the CLI and reads it back
through MCP, and the PR has a screenshot of the page.

**M3-2 Description step.** The `description/sheet.toml` format. `submit` on
the description step refuses a sheet that breaks a limit in DESIGN.md, with
a message naming the field. Check the limits against YouTube's reference
and say in the PR where each came from. The window shows the sheet as
YouTube lays it out, with counts and copy buttons.
Done when: tests cover each refusal and one good sheet, and the PR has a
screenshot of a sheet in review with a note on it.

**M3-3 Thumbnail step.** `submit` on the thumbnail step refuses anything
but one PNG or JPEG at 1280×720 under 2 MB. The window shows it full size
and at feed size beside the title from the sheet, when there is one.
Done when: tests cover a wrong size, a wrong type and an oversized file, on
images made in the test, and the PR has a screenshot.

**M3-4 Google sign-in.** `youtube_connect`, `youtube_status` and
`youtube_disconnect`, as in DESIGN.md: the browser, PKCE, the loopback
redirect, the `youtube.upload` scope only, the refresh token in the
Keychain. A "Sign in" button on the settings page. `docs/YOUTUBE.md` on
making the OAuth client and setting it to "In production". Measure S5:
sign in, and check eight days later that the token still works. The PR
doesn't wait for that. Add the result to it as a comment afterwards.
Done when: a test runs the whole exchange against a local server and shows
that no reply, file or log holds the token. The PR shows a real sign-in by
hand, with the token blanked.

**M3-5 The `youtube` job.** The five steps in DESIGN.md: the access token,
the resumable upload with a retry inside a broken chunk, the `post` row
written as soon as Google answers, the thumbnail, and each failure's
message. Google's hosts are two constants a test can replace. Measure S6
with one real upload of a synthetic film to a test channel, private.
Done when: tests against a local server cover a clean upload, a chunk that
breaks and carries on, a visibility Google changed, a refused thumbnail, an
expired sign-in and a spent quota. The PR shows the `post` row from the
real upload, with the id blanked.

**M3-6 Upload step.** `submit` on `upload` takes exactly one video. The
review view shows the film, the sheet, the thumbnail, the channel and the
visibility, with "Approve and post". `approve` on `upload` queues the job
when there's no post yet and the channel is signed in. An approval with
`via = "mcp"` posts private. `job_start` refuses a second post without
`again`. The window shows the post and its link, and says so when Google
set a different visibility or refused the thumbnail.
Done when: a headless test goes from three approved steps to a `post` row
against the local server, a second approval makes no second upload, and an
MCP approval on a public niche asks for private. The PR has screenshots of
the review and of the posted state.

## M4. The scan

Order: 1, 2, 3, 4.

| # | Task | Rating | After | Notes |
|---|---|---|---|---|
| M4-1 | Scan: fetch the listed feeds, parse, the time window, drop seen links, the scan file, `scan` and `topics` | medium | M3-1 | Tests read feeds from files. |
| M4-2 | Shortlist: the configured command, `topics_set` for an agent, `topic_pick` into a project | medium | M4-1 | |
| M4-3 | Schedule: the launchd agent for the scan time | medium | M4-1 | |
| M4-4 | Window: the Today page | medium | M4-2 | |

## M5. Workflows

A first cut. Split again when M2 has been used on a real video.

| # | Task | Rating | After |
|---|---|---|---|
| M5-1 | Workflow templates, the `short` built-in, a niche's default | medium | M4 |
| M5-2 | Steps side by side: what can be worked on now, who has claimed it, shown in the window | medium | M5-1 |
| M5-3 | Shorts: a decision per output | medium | M5-2 |
| M5-4 | Post a film's shorts, each with its own sheet | medium | M5-3, M3-6 |

## M6. Live streams

Added 29 November 2026. Read [LIVE.md](./LIVE.md) before any of these: it
has the decisions (D7 to D12), the file formats and the operations.

Order: 1, 2, 3, 4, 5, 6, 7, 8.

M6-5 touches only `ui/` and `app/`, so it can overlap M6-3 or M6-4. M6-6
depends only on M2 and can go in any gap before M6-8, whose test uses it,
but not beside M6-5: both change `ui/app.js`. M6-7 waits for M5-4 (#56).

Two more rules for these tasks:

- New code goes in new files: `core/src/live.rs`, `core/src/obs.rs`,
  `core/src/render.rs`. `core/src/ops.rs` gets rows in the table and
  nothing else, edited by hand.
- No task here spends money, signs up for anything or contacts a cloud
  machine. If one seems to need that, stop and say so.

| # | Task | Rating | After | Files |
|---|---|---|---|---|
| M6-1 | Streams in core: the `live` workflow, the plan, markers, suggestions, the hold on jobs | medium | M5-1 | about 9 |
| M6-2 | OBS: the client, timecodes, the recording's file, the end of the stream | hard | M6-1 | about 6 |
| M6-3 | The `prep` job: cut, transcribe, submit. The scan waits while live | medium | M6-1 | about 6 |
| M6-4 | The `render` job and its two backends | medium | M6-3 | about 6 |
| M6-5 | Window: the stream page and the keys | medium | M6-2 | about 8 |
| M6-6 | Notes on a stretch of the timeline | medium | M2-5 | about 5 |
| M6-7 | Keep, drop and post a stream's clips | medium | M6-1, M5-4 | about 6 |
| M6-8 | The agent's part: instructions, the how-to, the loop end to end | easy | M6-4, M6-6, M6-7 | about 5 |

**M6-1 Streams in core.** The built-in `live` workflow (`cuts`, `edits`,
`clips`). The `[live]`, `[[plan]]`, `[[marker]]` and `[[suggestion]]`
tables in `project.toml`, with the schema still 1. The operations
`plan_set`, `plan_tick`, `stream_start`, `stream_status`, `mark`,
`marker_set`, `marker_remove`, `suggest` and `stream_end`, and the
`~/.mockingbird-studio/live` file that makes one stream live at a time.
`status` shows a stream's plan, markers and state. The hold comes with the
file, so `main` never has a live stream that jobs ignore: the runner
starts no job while the live file exists, and `jobs` says why they wait.
`stream_start` refuses while a `youtube` job is running and names it; any
other running job carries on and is named in the reply. A live file whose
project is gone is reported by `stream_status` and `jobs`, and removed by
`stream_end`. No OBS yet: a marker carries the clock time, and
`stream_end` takes `recording`. `stream_end` queues no job yet either.
Done when: tests cover a plan set twice that keeps its ticks, a second
`stream_start` refused while one is live, `mark` with no project finding
the live stream, a mark refused for a length other than 1, 3 or 5, a
marker changed and removed, a suggestion over one line refused, `via` set
by the layer, and two processes marking at once without losing a marker.
They also cover a `tool` job held while a stream is live and started once
it ends, `stream_start` refused beside a running `youtube` job with no
live file left behind, `stream_start` allowed beside a running `tool` job,
and a live file naming a missing folder reported by `stream_status` and
`jobs` and cleared by `stream_end`.
The test that every operation is a CLI command and an MCP tool still
passes.

**M6-2 OBS.** `core/src/obs.rs`: a blocking WebSocket client to
`127.0.0.1`, the password check, and the five requests in LIVE.md. The
port and password read from OBS's own settings; the Keychain and an
`obs_connect` operation only if that file can't be relied on.
`stream_start` asks OBS to record if it isn't and works out `record_zero`.
`mark` adds the timecode and still writes the marker when OBS doesn't
answer. `stream_end` refuses during a broadcast, stops the recording and
takes the file's path, or finds the newest file in the recording folder.
`stream_status` ends a stream when OBS says both have stopped, and never
when OBS doesn't answer. Measure S7 and S8.
Done when: tests against a WebSocket server the test starts cover a good
and a wrong password, a mark with a timecode, a mark with OBS down, a
recording started by `stream_start`, `stream_end` in each of its three
cases, and `stream_status` ending a stream. A test shows that no reply,
file or log holds the password, and that a host other than `127.0.0.1` is
refused. The PR shows a run against real OBS: three marks, and each
timecode checked against the recording by eye.

**M6-3 The `prep` job.** A job kind that, for each marker, works out the
stretch, copies it out with `ffmpeg` with no re-encode, has mockingbird
transcribe it with `[live]`'s language and model, and then submits `cuts`
with a `marked` segment per video. It skips what's already done.
`transcribe` joins the tools a `mockingbird` job may call. `stream_end`
queues the job. The morning scan runs from launchd, not the runner, so
`scan` checks `~/.mockingbird-studio/live` itself: while a stream is live
it fetches no feed and runs no command, says why, and exits cleanly.
Measure S10 on a real recording's cuts: their total size, and the owner's
upload speed.
Done when: tests cover the stretch arithmetic (the pad, a marker in the
first minute, one at the very end, one with no timecode), `stream_end`
queuing the job, and a `scan` run while a stream is live that fetches
nothing, runs no command and says why. An `#[ignore]` test makes a
recording with `ffmpeg`, marks it three times and finds three cuts, three
transcripts and `cuts` done. The PR has the S10 numbers.

**M6-4 The `render` job.** A job kind that takes a stream's project and a
list of edits, and a `RenderBackend` with one method and two
implementations: `local`, one mockingbird `render` per edit through the
existing call, and `command`, the manifest and the command from
`[render]` in `config.toml`. Refused while a stream is live, and
`stream_start` refuses while a `render` job on the `command` backend is
running. Before the command runs, the job reads each edit and fails if one
names a file outside the stream's `cuts/` (a clip's source, an insert, a
sound or the look file, with links followed), so the full recording can't
be sent. Each clip is written to the job's folder and moved into `clips/`
when whole. One failed clip doesn't stop the rest. The job doesn't submit.
Measure S11: this Mac's render time for a minute of clip.
Done when: tests run the `command` backend with a stand-in script and
cover a clean batch, one clip the script didn't write, a path that leaves
the project, an edit that names the recording (the job fails and the
script never runs), a cancel, a refusal while a stream is live, and
`stream_start` refused while a `command` render is running. An `#[ignore]`
test renders one edit with the `local` backend. The PR has S11.

**M6-5 Window: the stream page.** For a project with a `cuts` step that
hasn't ended: the plan with ticks and an editor, Start and End, a line for
OBS (recording, broadcasting, time run), the markers with a label field
and a remove button, "Clip 1, 3, 5 min" buttons, and the latest
suggestions. A "New stream" button that makes a `live` project under
`[live] folder`. The global keys from `[live] keys`, registered while a
stream is live, with Tauri's `global-shortcut` plugin. Measure S9.
Done when: the PR has screenshots of a plan before the stream, the page
while live with markers and a suggestion, and the warning when OBS isn't
recording. A marker made by a key has `via = "window"`. The PR says
whether the keys fired with OBS in front and whether macOS asked for a
permission.

**M6-6 Notes on a stretch.** A note gains `to`. `note_add` takes it and
refuses a `to` at or before `at`, or past the file's end. On the timeline,
`i` and `o` set the start and the end, "Start here", "End here" and "Cut
this out" write the note, and the strip draws a stretch as a bar. `notes`
returns `to`, so the agent gets the stretch.
Done when: tests cover a good stretch, the two refusals, and a file
written before `to` existed still loading. The PR has a screenshot of a
clip with a point note and a stretch note on its strip.

**M6-7 Keep, drop and post a stream's clips.** `short_decide` and
`short_upload` take a clip of a `live` project's `clips` step as they take
a short of a film's `shorts`. A clip's upload step takes an optional third
file, a thumbnail under the thumbnail step's rules, and the `youtube` job
sets it after the upload. The window shows Keep and Drop on a stream's
clips.
Done when: a headless test against the local YouTube server keeps one
clip and drops another, adds the kept clip's upload step, submits a video,
a sheet and a thumbnail, approves, and finds one `post` row with the
thumbnail set. A dropped clip's upload step is refused, an approval
through MCP posts private, and a second approval makes no second upload.

**M6-8 The agent's part.** The stream section of the MCP server's
instructions. `[live] instructions` passed on by `status`. `docs/OBS.md`:
turning on OBS's WebSocket server, recording while streaming, the keys,
the `mark` command for a Stream Deck, the line that keeps Claude Code
checking, and the model setting for Bangla. One headless test of LIVE.md's
"done when": plan, start, three marks, a tick, a suggestion, end, cuts
submitted by the test, edits, a render through the stand-in command, keep
two and drop one, a note on a stretch, redo, a re-render, approve. The
README's line about live streams brought up to date.
Done when: the test passes, and the steps in `docs/OBS.md` work on a clean
checkout with OBS installed.

### Needs money

Not part of the plan. Autopilot spends nothing and makes no account, so no
coder takes these until the owner says so. The free tasks stop at the
cloud's door: M6-4's `command` backend is tested with a stand-in script,
and swapping in the real command is N2.

| # | Task | What it costs | Why it needs money | After |
|---|---|---|---|---|
| N1 | The measured test run: one real recording's cuts rendered on rented machines, timed and priced | A few dollars at most; the machine time is likely under $1 | It needs a cloud account in the owner's name, which asks for an email and usually a card | M6-3, M6-4 |
| N2 | The cloud render command that `[render] command` points at, and the image its machines start from | Estimated at $7 to $10 a month for 30 streams of 15 clips. The owner's limit is $20 a month | Rented machine time, billed by the second or the hour | N1 |

**N1 The test run.** With the cuts and edits M6-3 and M6-4 produce from
one real stream: start machines by hand, send the cuts, render, bring the
clips back. Measure the minutes from the end of the stream to the last
clip, the cost per clip, and how much of the time is the upload (S10).
Compare with S11, this Mac's own time. The result picks the provider and
says whether the cloud is worth it at all.

**N2 The command.** A program in `cloud/` that reads a manifest, starts
the machines, sends each clip's cuts and edit, runs mockingbird, writes
each `out`, and removes the machines on every way out, including a failure
and a cancel. It keeps a ledger of what each run cost and refuses to start
when the month has passed the limit you set. A machine left running is the
one thing that can break the limit, so it also has a command that finds
and removes any it started.

What's known about the price:

- Modal bills by the second. Its list price is about $0.0000131 per
  physical core per second, and its free plan lists $30 of compute a month,
  which would cover the estimate if both hold. It still needs an account.
- Hetzner bills by the hour. Its prices rose by 2.1 to 2.75 times on 15
  June 2026 (two dedicated vCPUs are now about €0.07 an hour), so an
  estimate made from older prices has to be redone.
- Neither figure has been checked against a real render. That's what N1 is
  for.

Two things N2 needs that aren't money, and belong to mockingbird's repo:

- mockingbird has no one-shot render command (D6), so a rented machine
  needs one, or a small script that calls its MCP server.
- On Linux mockingbird picks Whisper's `small` model, which is weak on
  Bangla. A clip with captions has to carry the Mac's transcript with it.
  The live-clips style has no captions, so this can wait.

## What changed in this revision

| Before | Now |
|---|---|
| M5-2 Post to YouTube, blocked on D1 | Unblocked and split into M3-4, M3-5 and M3-6 |
| M5-1 The upload sheet | Became M3-2, the description step's view |
| | New: M3-3, the thumbnail step |
| M3-1 Niches and feeds, easy | M3-1, medium: it now carries visibility, the channel and a settings page |
| M3-2 to M3-5, the scan | M4-1 to M4-4. The Today page lost its settings half to M3-1 |
| M4-1 to M4-3, workflows | M5-1 to M5-3 |
| | New: M5-4, posting a film's shorts |
| M1-2 | The built-in workflow has twelve steps, not ten |
