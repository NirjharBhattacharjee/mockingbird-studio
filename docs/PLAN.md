# Plan: tasks and merge order

Status: draft, waiting for the owner's approval. Written 25 November 2026,
and revised the same day after the owner's decisions.

The tasks for [PRD.md](./PRD.md), built the way [DESIGN.md](./DESIGN.md)
says. Each task is one issue and one PR under 30 files. The rating says which
coder takes it: hard, medium or easy.

There are 51 tasks in seven milestones: M1 the first slice, M2 jobs and
previews, M3 publishing, M4 the scan, M5 workflows, M6 live streams, M7 the
window rebuilt in Rust. M6 was added on 29 November 2026. Its requirements
and design are in [LIVE.md](./LIVE.md). M7 was added on 30 November 2026.
Its pages and design are in [WINDOW.md](./WINDOW.md).

M8 to M14, Studio as the stream's encoder, were added on 2 December 2026
with 34 more tasks. Their decisions and design are in
[ENCODER.md](./ENCODER.md).

Milestone D, the cloud worker, was planned on 5 December 2026 with 14
tasks. Its design, its tasks and their order are in [CLOUD.md](./CLOUD.md).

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

## M7. The window, rebuilt in Rust

Added 30 November 2026. Read [WINDOW.md](./WINDOW.md) before any of these:
it has the owner's decisions (W1 to W4), every page, the words, the look,
the architecture and the tests.

The numbers are WINDOW.md's. Four of its rows are split in two here (3, 4,
5 and 7), and M7-10 is a fix the rewrite doesn't make by itself. Until M7-9
merges, `mockingbird-studio window` opens the new window and no arguments
still opens the old one.

Two things were decided here because WINDOW.md didn't say, and are the
owner's to confirm: `project_remove`, the operation behind the Videos
page's Remove button (M7-3a), and what a changed title does in the posting
panel (M7-6).

Order: 10, 1, 3a, 2, 3b, 4a, 4b, 5b, 5a, 6, 7a, 7b, 8, 9.

These can overlap, because they touch separate files:

- M7-10 and M7-3a (`core/`, and for M7-3a one line of `app/src/keys.rs`)
  with M7-1 (the rest of `app/`). If M7-3a adds a crate to core,
  `Cargo.lock` is the one file they share, and the second to merge resolves
  it again when it rebases.
- M7-2 (`app/src/media/`) with M7-3a, M7-3b and M7-4a.
- M7-5b (`review.rs`, `timeline.rs`) with M7-3b, M7-4a and M7-4b.
- M7-6 (`post.rs`, `review.rs`) with M7-7a (`videos.rs`).
- M7-8 (`ideas.rs`, `activity.rs`) with anything after M7-1.

Everything else runs in order: M7-3b and M7-4a both change `ui/mod.rs`, and
M7-4a, M7-4b and M7-5a all change `stream.rs`.

Rules for these tasks:

- The window calls `ops::dispatch(name, args, Via::Window)` through
  `backend.rs` and nothing else in core. If a page needs something no
  operation gives, add the operation to core's table, so the CLI and MCP
  get it too, and say so in the PR.
- Until M7-9, leave `ui/`, `tauri.conf.json`, `capabilities/` and the Tauri
  code in `main.rs` and `keys.rs` alone. The old window has to keep
  working. The one exception is M7-3a's line in `keys.rs`.
- Each page stays in its own file. Colours, sizes and fonts come from
  `theme.rs`, and the words on screen from WINDOW.md's Words table.
- Each page task adds one `egui_kittest` test that walks the page's main
  path on a temp `MOCKINGBIRD_STUDIO_HOME`, and puts snapshot images in the
  PR. Tests need no real video, no real OBS and no network.
- No task here spends money, signs up for anything or signs the app.

| # | Task | Rating | After | Files |
|---|---|---|---|---|
| M7-0 | The plan: this section, WINDOW.md, the rule changes | easy | | 4 |
| M7-10 | A whole-number `duration` still checks a stretch's end | easy | | about 4 |
| M7-1 | Shell: eframe behind `window`, theme, sidebar, backend thread, poll, toasts, empty pages, test harness | hard | M7-0 | about 16 |
| M7-3a | Core: `obs_check`, `live_settings` and `project_remove` | medium | M7-10 | about 8 |
| M7-2 | Player and PDF | hard | M7-1 | about 5 |
| M7-3b | Settings and Welcome | medium | M7-1, M7-3a | about 5 |
| M7-4a | Stream page: plan, live and the LIVE pill | medium | M7-3b | about 4 |
| M7-4b | The global keys on `global-hotkey` | medium | M7-4a | about 4 |
| M7-5b | Review, Clips and the shared timeline | medium | M7-2 | about 5 |
| M7-5a | Stream page: after the stream | easy | M7-4b, M7-5b | about 2 |
| M7-6 | Posting panel | medium | M7-5b | about 4 |
| M7-7a | Videos: the list and a project's page | medium | M7-3a, M7-5b | about 4 |
| M7-7b | Videos: the steps with a view of their own | medium | M7-6, M7-7a | about 4 |
| M7-8 | Ideas and Activity | medium | M7-1 | about 4 |
| M7-9 | Make the new window the default and delete the old one | easy | all | about 20 |

**M7-0 The plan.** This section, WINDOW.md, the two rule changes in
AGENTS.md, and DESIGN.md's window and code-layout sections pointed at
WINDOW.md.
Done when: it's merged.

**M7-10 A whole-number `duration`.** `core/src/project.rs` (`note_add`'s
check that a stretch ends inside the file) and `core/src/ops.rs` (the same
read, near `duration`) take a file's length with `as_float()`. That's
nothing for a TOML integer, so a hand-written `duration = 10` skips the
check. `core/src/prep.rs` already reads `pad_seconds` as an integer or a
float. Make that read one helper and use it at all three places.
Done when: a test adds a note with `to` past the end of an output whose
`duration` is a whole number and is refused, and the same note inside the
length is taken. The tests for `pad_seconds` still pass.

**M7-1 Shell.** `mockingbird-studio window` opens an eframe window. No
arguments still opens the Tauri one. In `app/src/ui/`: `theme.rs` with
WINDOW.md's Look, and SF Pro read from `/System/Library/Fonts/` with egui's
own font when it's missing. The sidebar with its six entries and the
footer. The Activity count is the running jobs, and the Clips count is the
streams whose `clips` step is waiting for you; both come from the poll.
`backend.rs`, the worker thread that runs each operation off the UI thread
and asks for a repaint. The poll, every 2 seconds while the window is
visible. Toasts for an operation's error. One file per page, each showing
its empty state and nothing else. The test harness, and the `snapshots`
feature that renders images locally.

Declare every dependency M7 needs now (WINDOW.md lists them), on an egui
release that builds with the workspace's Rust, so later PRs leave
`Cargo.toml` and `Cargo.lock` alone. Tauri and eframe have to share one
binary until M7-9. If they can't, make the new window a second binary
target in `app/` until then, and say so in the PR.
Done when: a test opens the shell on an empty home, clicks every sidebar
entry and finds that page's empty state. A test shows a refused operation
as a toast. A test shows a frame still drawn while a slow operation runs.
`app/tests/modes.rs` passes unchanged: `mcp` opens no window. The PR has a
snapshot of the shell, and says whether SF Pro loaded.

**M7-3a Core operations.** Three rows in the table, with their code beside
what it touches (`obs.rs`, `live.rs`, the project list), not in `ops.rs`.
`obs_check` connects once to OBS on `127.0.0.1` and says whether it's
reachable, the port it tried, OBS's version, and whether it's recording or
broadcasting. It never returns the password. `live_settings` reads `[live]`
from `config.toml`, or writes the fields it's given after the checks the
keys get today in `app/src/keys.rs`. Its reply also names the render
backend, read only (W4). The key check moves to core with it, so there's
one check: this operation uses it, M7-4b's registration will, and the old
window does too, through a one-line change that makes `keys.rs` call it.
That line is the only change to `keys.rs`. Leave the rest of it, and the
Tauri `keys::live_settings` command, for M7-9 to delete. `project_remove`
takes a folder off the list in `config.toml` and touches nothing in the
folder. It's refused for the stream that's live. WINDOW.md's Videos page
has a Remove button and no operation behind it, so this one is new.
Done when: tests against the fake OBS in `core/tests/obs.rs` cover OBS
reachable with its version and both states, not reachable, a wrong
password said in plain words, and a reply with no password in it.
`live_settings` round-trips every field and keeps the rest of
`config.toml`. A key set of Option and Shift alone, and one it can't read,
are refused with the file unchanged. The tests in `keys.rs` still pass.
`project_remove` leaves the folder's files as they were. The test that
every operation is a CLI command and an MCP tool still passes.

**M7-2 Player and PDF.** `app/src/media/`. `player.rs` drives `AVPlayer`
through the `objc2` crates: frames from `AVPlayerItemVideoOutput` into an
egui texture, with play, pause, exact seek, the current time, the length,
and a first-frame thumbnail. An audio file plays through the same player.
`pdf.rs` renders PDFKit pages into textures. macOS only. Nothing here calls
an operation.
Done when: an `#[ignore]` test makes a 3-second clip with `ffmpeg`, plays
it, seeks to 2.0 seconds and reads a frame. A test renders the first page
of a PDF made in the test. The PR gives the CPU use of 1080p30 playback
against the target, under 25% of one core on Apple Silicon, and says so
plainly if it misses.

**M7-3b Settings and Welcome.** `settings.rs`: the five groups in
WINDOW.md. Folders and the Google client file come from native pickers. A
refused key set shows the macOS rule and writes nothing. "Test connection"
calls `obs_check`. The render backend is shown, not edited. `welcome.rs`:
the checklist, shown instead of Stream until the clips folder is set, OBS
is reachable and the keys are valid. The other rows say they're optional.
The agent row shows the command and copies it; the app doesn't edit the
agent's settings. "How?" opens `docs/OBS.md` as a file on this Mac: the
copy in the app's Resources, which M7-9's `bundle.sh` puts there, or the
repo's when the app runs from a checkout. It opens no web address. This
task also fills the footer: OBS from `obs_check`, and the agent's last call
if `status` gives it cheaply, else "—".
Done when: tests show Welcome on a fresh home and Stream once the three
required rows are done, a clips folder and padding changed in Settings and
read back from `config.toml`, a refused key set with its rule on screen
and the file unchanged, a niche and a feed added and removed, and "How?"
asking for a file path, not a web address. The PR has snapshots of Welcome
and of Settings.

**M7-4a Stream page: plan and live.** `stream.rs`, the first two states in
WINDOW.md. Plan: the title and Go live make the stream's project under
`[live] folder`; plan rows are edited in place, reordered and deleted, and
saved with `plan_set`; a refused `stream_start` is said in plain words by
the button. When OBS doesn't start recording, `stream_start` isn't
refused: the stream starts and the reply carries `obs.error`, which the
page shows as the amber warning. Live: the timer, OBS's line, the three
large Clip buttons,
plan ticks with time spent against time planned, clip marks with a label
and a length edited in place and a remove that asks first, the agent's
suggestions with the line about 10 quiet minutes, and End stream with its
two refusals. The red LIVE pill shows on every page and goes back to the
stream.
Done when: one test walks plan, Go live, Clip 3 min and finds the mark's
row, with `via = "window"` in `project.toml`. Tests cover a Go live
refused beside a stream that's already live and said by the button, a Go
live with OBS down that starts the stream and shows the amber warning, a
tick, a mark relabelled and removed, and the pill on another page. The PR
has snapshots of the plan, of the page while live with marks and a
suggestion, and of the warning when OBS isn't recording.

**M7-4b The global keys.** Port `app/src/keys.rs` to the `global-hotkey`
crate for the new window: registered while a stream is live, dropped when
it ends, with `[live] keys` checked by M7-3a's check. Port it, don't
rewrite it. The Tauri window keeps its own keys until M7-9. Two faults in
the old keys are fixed on the way. A press that fails is shown in the
window, as a toast and on the stream page, not only on stderr. And the keys
register only when the live file names a project that exists, so a stale
live file registers none. The stream page says whether the keys are on,
and why not.
Done when: `a_key_marks_via_the_window` still passes. Tests cover a stale
live file registering nothing, and a failed mark reaching the window. The
PR says whether a key fired with another app in front and whether macOS
asked for a permission. If that needs a person, the PR lists it as a hand
check for the owner.

**M7-5b Review, Clips and the timeline.** `review.rs` and `timeline.rs`.
Clips lists the streams with clips waiting and opens Review. Review is
WINDOW.md's fourth state: the counts, the thumbnails with kept and dropped
marks, the player, the strip with segments as ticks, notes as pins and
stretches as bars, a click that seeks, and the notes panel. The keys (← →
K D Space i o n) act only while this page is showing. `o` before `i` says
"Press i first" and asks the server nothing. Approve stays off until every
clip is kept or dropped. Send back opens the sheet of notes that will go
back. The player's controls, the strip and the notes panel are written so
M7-7a can use them again.
Done when: a test on a stream with three clips keeps one with K, drops one
with D, finds Approve off, decides the third and approves, with the
approval in `project.toml` as `via = "window"`. A stretch set with `i` and
`o` is written with `at` and `to`. `o` before `i` shows the line and
writes nothing. With another page showing, the keys do nothing. Send back
lists the open notes and sends them. The PR has a snapshot of a clip with
a point note and a stretch on its strip.

**M7-5a Stream page: after the stream.** `stream.rs`, the third state: one
row per stage, each taking its state from the `prep` job and the `cuts`
step, the `edits` step, then the `render` job and the `clips` step. A
failed job shows its last log line and a way to Activity. While `edits`
waits on the agent, the page shows the sentence to paste and a Copy
button. Once `clips` is waiting for you, the Stream page shows M7-5b's
Review.
Done when: a test on an ended stream made in the test finds the right rows
while `prep` runs, while `edits` waits on the agent (and Copy puts the
sentence on the clipboard), after a `render` that failed, and with `clips`
in review. The PR has a snapshot.

**M7-6 Posting panel.** `post.rs`: the side panel for one kept clip.
`short_upload` adds the clip's upload step. The title, description and
tags come from the sheet. The old window showed the sheet and didn't edit
it. Here a changed field is a note for the agent, sent with Send back, and
"Approve and post" posts the sheet as it stands, so the panel says so
while a field differs from the sheet. A thumbnail picked here is checked
(1280×720, PNG or JPEG, under 2 MB) and attached through an operation, not
copied in by the window. If no operation can attach one to a step that's
waiting for you, add a small one. Visibility shows the niche's setting.
Progress comes from the upload job, and a clip's posted or failed state
shows on its thumbnail in Review. A channel that isn't signed in is said
so, with the way to Settings.
Done when: a test against the stand-in YouTube server the upload tests use
keeps a clip, opens the panel, attaches a thumbnail, approves and finds
one `post` row. A thumbnail of the wrong size shows the rule and attaches
nothing. A changed title goes back as a note and posts nothing. The PR has
snapshots of the panel before and after the post.

**M7-7a Videos: the list and a project's page.** `videos.rs`. The list:
one card per project with its title, workflow, the step waiting for you
and when it last changed; "New video" and "Add existing folder" with
native pickers; Remove asks first and calls `project_remove`. A project's
page: the steps down the left with WINDOW.md's words, and the selected
step on the right with its version and state, Approve and Send back, the
claim line with Unclaim, the files, a preview by kind (text, image, PDF,
audio, video, with the preview copy when macOS can't play the file), and
notes, using M7-5b's player controls, strip and notes panel.
Done when: a test adds a folder made in the test, opens its script step in
review, adds a note, sends it back and finds `redo` in `project.toml`.
Tests cover Approve with `via = "window"`, Unclaim on a stale claim, and
Remove leaving the folder on disk. The PR has snapshots of the list, a
script in review and a video with a note on its strip.

**M7-7b Videos: the steps with a view of their own.** What the old window
drew specially, in the new one: the description sheet laid out as YouTube
shows it with counts and copy buttons, the thumbnail at full and feed size
beside the title, what changed between two versions of a text, Keep, Drop
and Post on a film's shorts, and the upload step with M7-6's panel, the
post's link, and the lines for a visibility Google changed or a thumbnail
it refused.
Done when: tests cover a sheet with a field over its limit shown with its
count, a short kept and its upload step added, and an upload step that's
posted showing its link. The PR has snapshots of a sheet in review, a
thumbnail step, and a posted upload step.

**M7-8 Ideas and Activity.** `ideas.rs`: a card per niche with its last
scan and shortlist, "Scan now" (it fetches the feeds only, and says so),
and "Make a video" with a suggested folder, a picker and `topic_pick`.
`activity.rs`: running jobs then finished ones, a job's log in a pane that
follows new lines, Cancel that asks first, a 5-second poll, and the banner
with waiting jobs while a stream is live. Rated medium, not WINDOW.md's
easy: it's two new pages, not a mechanical change.
Done when: tests cover the empty state with no niche, a shortlist item
made into a project, a running job's log shown, a cancel confirmed, and
the banner while a live file exists. The PR has a snapshot of each page.

**M7-9 Make the new window the default.** No arguments opens the egui
window, and `window` goes. Delete `tauri`, `tauri-plugin-global-shortcut`
and `tauri-build` from the manifests, and `ui/`, `tauri.conf.json`,
`capabilities/`, `app/gen/` with its line in `.gitignore`, `build.rs` and
the Tauri code in `main.rs` and `keys.rs`. Add `scripts/bundle.sh`, which
builds a release and writes an unsigned `mockingbird-studio.app` with an
`Info.plist`, an icon made from `app/icons/icon.png`, and `docs/OBS.md` in
its Resources for Welcome's "How?". Bring the README,
`docs/CLAUDE_DESKTOP.md` and LIVE.md's lines about the keys up to date, and
take the "until M7-9" sentences out of AGENTS.md and DESIGN.md. The PR
lists every control the old window had beside the control that replaces
it. A control with no replacement stops the task: report it instead of
deleting.
Done when: there's no HTML, CSS or JavaScript in the repo and no `tauri`
in `Cargo.lock`. The three checks pass. The app `bundle.sh` writes opens
the window, its binary still answers `mcp`, and "How?" opens the bundled
`docs/OBS.md`. The PR has the table of old and new controls.

### Needs money

Nothing in M7. N1 and N2 above stay as they are (W4). The one thing near
M7 that would cost money is signing and notarising the `.app`, which needs
Apple's Developer Program at $99 a year. WINDOW.md leaves it out, so it
isn't a task. `bundle.sh` signs ad hoc, or with the free self-signed
certificate `scripts/sign-local.sh create` makes. Either way the app isn't
notarized.

## M8 to M14. Studio as the encoder

Added 2 December 2026. Read [ENCODER.md](./ENCODER.md) before any of
these. It has the owner's decisions (P1 to P7), the rule changes, the
screens, the design, the shape of every reply the screens draw from, and
the risks (E-S1 to E-S9).

There are 34 tasks: 8 in M8, 5 spikes, 8 in M9, 3 in M10, 3 in M11, 4 in
M12 and 3 in M13. M14 has none until the owner decides on live
transcription. Everything here is free. What needs money is listed apart
at the end and is not part of the plan.

Order: M8-0, M8-1, M8-3, M8-2, E-S1, M8-4, M8-5, M8-6, M8-7, E-S5, E-S2,
E-S8, M11-1, M9-1, M11-2, M9-2, M11-3, M9-3, M9-4, E-S6, M9-5, M9-6, M9-7,
M9-8, M10-1, M10-2, M10-3, M12-1, M12-2, M12-3, M12-4, M13-1, M13-2,
M13-3.

M11 comes before M10. The card needs only the plan and the clock, so it
can be built and tried before the encoder sends anything. With OBS as the
encoder the card is off unless the user turns it on.

These can overlap, because they touch separate files:

- E-S1 and M9-1, M9-2, M9-3, M9-6 (`encoder/`) with any task that stays in
  `app/src/ui/`: M8-3 to M8-7, M11-2, M11-3.
- E-S2 (`core/src/rtmp.rs`, `core/src/flv.rs`) and E-S8 (`scripts/`) with
  anything.
- After M8-3, each of M8-4 (`stream/plan.rs`), M8-5 (`stream/setup.rs`)
  and M8-6 (`stream/live.rs`) with the others. M8-7 follows M8-5, whose
  platform rows it uses.
- M12-1 (`core/src/youtube.rs`) with any M10 task.

Everything else runs in order. M8-1, M8-2, M11-1, M9-4, M10-2, M12-2 and
M13-1 all change `core/src/live.rs` or add rows to `core/src/ops.rs`, so
they go one at a time. `Cargo.toml` and `Cargo.lock` are shared too: E-S1
declares every crate the encoder needs, and the second of two overlapping
pull requests to merge resolves the lockfile again when it rebases.

Rules for these tasks:

- No task uses a real account, a real stream key or a real broadcast.
  Outputs are tested against a server on `127.0.0.1`. If a task needs the
  owner's account, the real camera, or a click on a macOS prompt, it does
  what it can without, and lists the rest in its pull request as a hand
  check for the owner. Never click a permission prompt for the owner.
- No task spends money, signs up for anything, or signs the app with a
  paid certificate.
- No code from OBS, and none under a licence that isn't MIT-compatible.
  The sources are Apple's documentation and the public RTMP and FLV
  specifications.
- A key or a token never goes into a file, a log, a reply, a test's
  output or a snapshot image.
- New code goes in new files. `core/src/ops.rs` gets rows in the table
  and nothing else.
- The window calls `ops::dispatch(name, args, Via::Window)` and nothing
  else in core. Words on screen come from WINDOW.md's table and
  ENCODER.md's.
- Each screen task adds an `egui_kittest` test that walks the screen's
  main path, and puts snapshot images in its pull request.
- A test that needs the GPU, VideoToolbox, `ffmpeg`, a camera or a macOS
  permission is `#[ignore]`. Its pull request says what was run on the
  Mac, with the numbers.
- The OBS path keeps working. Its tests pass unchanged unless the task
  says which one changes and why.

| # | Task | Rating | After | Files |
|---|---|---|---|---|
| M8-0 | The plan: this section, ENCODER.md, the rule changes | easy | | 7 |
| M8-1 | Sections with points | easy | M8-0 | about 4 |
| M8-3 | The Stream page in steps, and a Bangla font (E-S9) | medium | M8-0 | about 9 |
| M8-2 | Platforms, layouts, keys and the go-live check | medium | M8-1 | about 10 |
| E-S1 | Spike: two encodes on this Mac | hard | M8-0 | about 10 |
| M8-4 | Plan screen | medium | M8-1, M8-3 | about 4 |
| M8-5 | Set up screen | medium | M8-2, M8-3 | about 5 |
| M8-6 | Live screen | medium | M8-3 | about 5 |
| M8-7 | Settings, Welcome and after the stream | medium | M8-5 | about 6 |
| E-S5 | Spike: the card and the capture | medium | E-S1, M8-3 | about 5 |
| E-S2 | Spike: an RTMP client another server accepts | hard | M8-0 | about 6 |
| E-S8 | Spike: permissions that survive a rebuild | medium | E-S1 | about 5 |
| M11-1 | Which section is current | easy | M8-1 | about 3 |
| M9-1 | The encoder process | hard | E-S1, M8-2 | about 10 |
| M11-2 | The card | medium | M11-1, E-S5, M8-6 | about 5 |
| M9-2 | Sound | hard | M9-1 | about 6 |
| M11-3 | Keys for the card | easy | M11-2 | about 4 |
| M9-3 | The recording | hard | M9-2 | about 6 |
| M9-4 | A stream on Studio's encoder | medium | M9-3 | about 8 |
| E-S6 | Spike: drift over two hours | easy | M9-4 | about 3 |
| M9-5 | Real sources and permissions | hard | M9-4, E-S5, E-S8 | about 9 |
| M9-6 | Layouts | medium | M9-5 | about 6 |
| M9-7 | The window on the real encoder | medium | M9-6, M8-7 | about 7 |
| M9-8 | When the encoder stops mid-stream | hard | M9-4 | about 7 |
| M10-1 | Outputs | hard | E-S2, M9-6 | about 8 |
| M10-2 | Going live | medium | M10-1, E-S6 | about 7 |
| M10-3 | The window, live for real, and the how-to | medium | M10-2, M9-7 | about 8 |
| M12-1 | Signing in for chat | medium | M8-0 | about 7 |
| M12-2 | Reading chat | medium | M12-1, M9-4 | about 8 |
| M12-3 | Chat on the stream | hard | M12-2, M9-6 | about 7 |
| M12-4 | Chat in the window | medium | M12-2, M8-6 | about 5 |
| M13-1 | Polls in core | medium | M12-2 | about 6 |
| M13-2 | Polls on the stream | medium | M13-1, M12-3 | about 6 |
| M13-3 | Polls in the window | medium | M13-1, M8-4, M11-3 | about 6 |

### M8. The window, redesigned

**M8-0 The plan.** This section, ENCODER.md, the rule changes in
AGENTS.md, README.md and DESIGN.md, and a line in LIVE.md and WINDOW.md
that points here.
Done when: it's merged.

**M8-1 Sections with points.** `[[plan]]` items gain `points`: up to 8
lines of up to 120 characters each. `plan_set` takes them. An item sent
with its `id` and no `points` keeps the points it had, so a caller that
doesn't know about points loses none. `status` and `stream_status` return
them.
Done when: tests cover points set through the CLI and read back through
MCP, a plan set again by `id` without `points` keeping them, a ninth point
and a two-line point refused, and a `project.toml` written before points
still loading.

**M8-3 The Stream page in steps.** Split `app/src/ui/stream.rs` into
`app/src/ui/stream/`: `mod.rs` (which state shows, and the steps line),
`plan.rs`, `setup.rs`, `live.rs` and `after.rs`, each with its own state,
so the tasks after this one don't share a file. The split changes no
behaviour. Then add the steps line and the Set up state between Plan and
Live. With OBS as the encoder, Set up shows what Plan's last lines show
today: OBS's state, the clip keys, the clips folder and Go live.
`theme.rs` gains the colours and sizes the new screens need, and loads a
Bangla font from the system after SF Pro. Measure E-S9.
Done when: the tests in `app/tests/stream.rs` pass, changed only where one
now has to press "Set up the stream" first, and the pull request names
those. One test walks Plan, Set up, Go live and Live with OBS as the
encoder. The pull request has a snapshot with a line of Bangla in it and
says whether the conjuncts joined.

**M8-2 Platforms, layouts, keys and the go-live check.**
`core/src/platform.rs`: `[[platform]]` and `[[layout]]` in `config.toml`,
the two built-in layouts, and the operations `platforms`, `platform_set`,
`platform_remove`, `platform_key_set`, `layouts` and `go_live_check`.
`live_settings` gains `encoder` and `upload_mbps`. A platform may carry
`chat = "youtube"`, which M12-2 reads. A key goes into the Keychain
through the code the Google token uses, moved into a module both use, with
its test folder. Keys get a Keychain service of their own, apart from the
tokens', so a platform and a channel with the same name never share an
item. `platform_set` refuses a URL that isn't
`rtmps://`. A debug build also takes `rtmp://127.0.0.1`. Over MCP the
three operations that write are refused, and the CLI reads a key from
stdin. At this stage `go_live_check` reports what needs no encoder: the
platforms that are on and whether each has a key, the layouts in use, the
upload needed against the line with the warning over 75%, and the free
disk where the stream will be recorded. `live_settings` refuses `encoder =
"studio"` until M9-4, and says the encoder isn't in this build yet.
Done when: tests cover a platform added, changed, switched off and
removed with the rest of `config.toml` kept. A key is set and `platforms`
says only that it's there. No reply, file or log holds the key. With a
channel and a platform both named `youtube`, setting the platform's key
leaves the channel's token as it was, and removing the platform leaves the
channel signed in. The three writing operations are refused over MCP. An `rtmp://` URL is refused. A
`[[layout]]` changes a built-in. The upload sum is right for two platforms
on one layout and for two on two, and the warning shows over 75%. The test
that every operation is a CLI command and an MCP tool still passes.

**M8-4 Plan screen.** `stream/plan.rs`, ENCODER.md's first screen:
sections with points edited in place (add, change, delete, reorder), each
section's planned start, the total, the small card for the selected
section, and "Set up the stream". Saved with `plan_set`.
Done when: a test adds a section with two points, reorders two sections
and finds both changes in `project.toml`. "starts" shows the sum of the
minutes before. A section after one with no minutes shows "after the
previous one". A ninth point is refused in plain words. The pull request
has snapshots.

**M8-5 Set up screen.** `stream/setup.rs`, ENCODER.md's second screen.
With Studio as the encoder: a preview per layout in use, labelled with the
platforms it feeds; the sources with level meters; the checks; the
platform rows (switch, layout, bitrate, the key's state, a field to paste
a key that never shows it again, add and remove), in a file of their own
so Settings can use them; the upload needed against the line; where the
recording goes; Record only and Go live. A problem disables both buttons
and says what to do. A warning doesn't. A key older than a day says so.
The screen draws from `go_live_check`, `platforms`, `layouts` and the
`encoder` block of `stream_status`. `sources` and `preview` don't exist
yet, so tests feed the screen sample replies in ENCODER.md's shapes, and a
real run says Studio's encoder isn't in this build yet.
Done when: tests on sample replies cover two layouts each labelled with
its platforms, a platform switched off and the total dropping, a pasted
key reaching the Keychain's test folder with the field left empty, the
amber line over 75%, a problem disabling both buttons, and OBS as the
encoder showing OBS's state. No snapshot shows a key. The pull request has
snapshots of both encoders.

**M8-6 Live screen.** `stream/live.rs`, ENCODER.md's third screen: the
health line (timer, recording, each output with its state and bitrate, late
frames), the main preview and the small ones, the meters, the tabs (Chat,
Plan, Marks, Agent) with their counts, the Now and Next line with a Next
button that ticks the current section, the clip buttons, the poll panel
when `stream_status` has a poll, and End stream. With OBS as the encoder:
OBS's line as today, the same tabs, no preview, outputs or chat.
Everything the old live page did still works.
Done when: tests on sample replies cover an output that's reconnecting
shown amber with its seconds, a failed output shown red while the timer
runs on, the counts on the tabs, a chat message with a web address shown
as plain text, and Next ticking the section. The old live page's tests
pass. The pull request has snapshots with Studio and with OBS as the
encoder.

**M8-7 Settings, Welcome and after the stream.** `settings.rs`: an Encoder
group with OBS or Studio (Studio can't be chosen until M9-7, and says
why), M8-5's platform rows, and the line's upload speed. The OBS group
shows only while OBS is the encoder. `welcome.rs`: the required rows
follow the encoder. With Studio they are screen recording, camera and
microphone, each with a button that opens that pane of System Settings.
`stream/after.rs`: a "Recording saved" row with the length, the size and a
way to show it in Finder.
Done when: tests cover the upload speed changed and read back from
`config.toml`, Welcome on a sample check with Studio as the encoder
showing the three permission rows, and After showing the recording row
from a sample reply. The pull request has snapshots.

### Spikes

Each measures one risk from ENCODER.md and writes the result into its row
of the risks table there.

**E-S1 Two encodes on this Mac.** A new crate, `encoder/`
(`studio-encoder`), in the workspace. Declare every crate the encoder will
need now: the `objc2` bindings for ScreenCaptureKit, VideoToolbox, Core
Image, Core Text and AudioToolbox, all MIT or Apache-2.0. In the crate:
capture of one display, a Core Image compositor that draws `horizontal`
and `vertical` from it, a VideoToolbox H.264 session for each, and the test
source (colour bars, a moving clock, a tick each second). `mockingbird-studio
encoder --bench <minutes>` runs all of it and throws the output away. Each
minute it prints the frames made, the frames that were late, the process's
CPU time and the thermal state. No sound, no file, no network. Run it for
30 minutes on the owner's Mac from the terminal, which already has Screen
Recording, once with the display and once with the test source.
Done when: the pull request has both runs' numbers against E-S1's budget
and says Core Image or Metal. `mcp` and the CLI still start no capture. If
Core Image misses the budget, say so and stop: Metal is a new task.

**E-S5 The card and the capture.** `app/src/ui/card.rs`: a second egui
window with no title bar, translucent, at the top right, above full-screen
windows, on every Space, transparent to the mouse, with its sharing type
set to none, showing sample text. A debug-only variable shows it until
M11-2. Capture the screen three ways and keep the pictures:
ScreenCaptureKit leaving out this process's windows (E-S1's capture),
ScreenCaptureKit leaving out nothing, and `screencapture`.
Done when: the pull request has the three pictures and says for each
whether the card is in it. It says whether the card stays above a
full-screen app, on every Space, with the main window minimised, and after
the app is hidden, and whether a click passes through it. The owner's hand
check is listed: the card in OBS's preview and in a QuickTime screen
recording.

**E-S2 An RTMP client another server accepts.** `core/src/flv.rs`: tags
for H.264 and AAC, their sequence headers, and the metadata.
`core/src/rtmp.rs`: a publish-only client over TCP or TLS (`rustls`): the
handshake, chunking, the AMF0 commands, the acknowledgements, and a close
that unpublishes. Written from the public specifications. A small ingest
server in the tests answers the handshake and the commands and keeps the
tags it's sent.
Done when: tests against that server cover tags arriving whole and in
order, a run over TLS with a certificate made in the test, a refused
publish reported with the platform's name and never the key, and a
connection cut mid-stream returning an error within 5 seconds. An
`#[ignore]` test makes 20 seconds of H.264 and AAC with `ffmpeg`,
publishes it in real time to `ffmpeg -listen 1` on `127.0.0.1`, and
`ffprobe` finds both tracks and the right length in what arrived. The pull
request shows that `ffprobe` output and says whether `rml_rtmp` was used.
The owner's hand check is listed: 10 minutes to a private YouTube
broadcast.

**E-S8 Permissions that survive a rebuild.** `scripts/sign-local.sh`
makes a self-signed code-signing certificate when asked and signs the
bundle with it. Test it against a temporary keychain, never the login
keychain. `bundle.sh` signs when that certificate exists, and its
`Info.plist` gains the camera and microphone usage lines. Compare the
signature's designated requirement (`codesign -d -r-`) across two builds,
ad-hoc and self-signed. Start E-S1's bench from the bundle through `open`,
from a terminal, and as a child of the MCP server, and find which app
macOS names for Screen Recording each time. If a prompt appears, note the
app it names and leave it for the owner.
Done when: the pull request has both pairs of designated requirements,
says which app macOS names for each way of starting, and says how the
encoder should be started so that Studio is the app named. The steps for
the owner are listed: run `sign-local.sh`, build twice, and see whether
macOS asks again.

**E-S6 Drift over two hours.** An `#[ignore]` test records the test
source for two hours through M9-3's path, then finds where a tick sounds
and where it shows at the first minute and at the last.
Done when: the pull request has both offsets. The budget is 40
milliseconds at each end. The owner's hand check is listed: a clap in
front of the real camera and microphone at the start and the end of a long
recording.

### M9. Encode and record

**M9-1 The encoder process.** `mockingbird-studio encoder` in its own
session, with the files ENCODER.md lists: the lock, `status.json` once a
second by temp file and rename, the `commands/` folder read four times a
second, a preview picture per layout five times a second, and `log.txt`.
Three states: preview, live, stopped. Picture only, from E-S1's capture or
the test source, on a steady clock: a frame every thirtieth of a second
whether or not the source delivered a new one. `core/src/encoder.rs`
starts it, reads its status, writes
commands, and notices a dead encoder (no process, or a status more than 5
seconds old). The `preview` operation. A preview is held to a starting
stream's rules: `preview` refuses to start while a `youtube` job or a
`render` job on the `command` backend is running, and names it. While the
encoder runs, in any state, the runner starts no job and `jobs` says why.
A preview stops by itself ten minutes after the last `preview` call. A
debug-only setting runs the process with no capture and no encoder, so
tests in CI can drive its files. With that test source the encoder may be
spawned directly, the way `jobs.rs` starts the runner. With real capture
it's started through LaunchServices as a new instance of the bundle
(`open -n`), found as ENCODER.md's E-S8 notes say, so macOS names Studio
as the app capturing.
Done when: tests cover `preview` on reaching the preview state within 2
seconds with a picture that changes, `preview` off leaving no process and
a free lock, a second encoder refused, the encoder carrying on after the
process that started it is killed, and a killed encoder noticed within 5
seconds. `preview` is refused beside a running `youtube` job and beside a
running `command` render, with no encoder left behind. A `tool` job queued
while a preview runs starts once it stops. A preview nobody asks for again
stops by itself (the ten minutes shortened in the test). `encoder` opens
no window.

**M9-2 Sound.** The microphone through AVFoundation and the system sound
through ScreenCaptureKit, mixed to stereo at 48 kHz and encoded to AAC at
128 kbps once. The test source's tick. A level for each in the status.
Either can be missing: with no microphone chosen, or no permission, the
encoder carries on with what it has and the status says so.
Done when: an `#[ignore]` test encodes 60 seconds of the test source's
sound, decodes it and finds the length within 50 milliseconds and a tick
each second. The levels move in the status. A missing microphone
permission is reported and nothing crashes. The pull request says what was
heard from the real microphone and system sound, or lists that for the
owner if a prompt has to be clicked first.

**M9-3 The recording.** The main layout's H.264 and the AAC written to
`recording.mov` in the stream's folder, in fragments. `record_zero` is the
clock time of the first frame. The status has the path, the length and the
size. When the disk is nearly full the recording stops cleanly and the
encoder carries on. The time it stopped is written to `[live]`, and `prep`
uses it: a marker made after the recording stopped gets a reason in place
of a cut, and a marker whose stretch crosses that moment is cut from what
exists, with a segment that says it's short.
Done when: tests on numbers cover a marker before the recording stopped,
one whose stretch crosses the stop, and one after it, which makes no cut
and is reported with the reason. `#[ignore]` tests cover 30 seconds of the
test source giving a
file `ffprobe` reads with both tracks and the right length, a file that
plays to within 5 seconds of the moment the encoder was killed, and the
frame at a given time into the file showing that time on the test source's
clock to within a tenth of a second.

**M9-4 A stream on Studio's encoder.** `live_settings` accepts `encoder =
"studio"`. With it, `stream_start` makes the checks it makes today, then
`go_live_check`: a problem refuses the start and leaves no live file. It
starts the encoder or takes over a previewing one, begins the recording,
and writes `encoder`, `record_zero` and `recording` to `[live]`. It
records only: outputs come in M10-2. `mark` works out the timecode from
`record_zero` and never contacts OBS. `stream_status` adds the `encoder`
block, never asks OBS, and never ends the stream by itself: a dead encoder
is reported with its last log line and the stream stays live. `stream_end`
stops the encoder, waits for the file to be finished, and queues `prep`
with it. With a dead encoder it uses the file as it stands. The hold is
unchanged: the runner starts no job, the scan waits, and a stream doesn't
start beside an upload. The MCP server's instructions are brought up to
date.
Done when: tests with M9-1's no-capture encoder cover start, mark, status
and end, with `[live]` saying `studio` and a timecode equal to the clock
less `record_zero`. A start with a problem is refused and leaves no live
file. The fake OBS sees no connection. A dead encoder is reported and the
stream is still live. `stream_end` after a dead encoder still queues
`prep`. An `#[ignore]` test goes from the test source through three marks
and `stream_end` to three cuts with their transcripts.

**M9-5 Real sources and permissions.** The `sources` operation lists the
displays, the apps that have windows, the cameras and the microphones,
and chooses among them in `[sources]`. It returns app names, never window
titles, because a title can hold private text and an agent can call this.
The camera through AVFoundation, into the compositor. Capture of one
window. The capture's filter leaves out every window of a
mockingbird-studio process. `go_live_check` reports each permission
(screen, camera, microphone) as allowed, not asked yet or refused, without
making a prompt appear. No screen permission is a problem. No camera or
microphone is a warning. The encoder is started the way E-S8 found, so
that Studio is the app macOS names.
Done when: tests cover `sources` listing and choosing with `config.toml`
kept, no window title in any reply, and `go_live_check` on faked
permission answers giving the problem and the warnings in plain words.
`#[ignore]` tests find frames from a display and from a window at the
canvas's size, and a Studio window that's on screen absent from the
captured frame. The pull request has a picture of the real screen
composited, with the camera if it's allowed, and lists the rest for the
owner.

**M9-6 Layouts.** The compositor draws any layout from its data: each
source in its rectangle, fitted or filled, in the list's order. Both
built-in layouts as ENCODER.md describes them. One encode per layout in
use, where "in use" means a platform that's on names it, or it's the one
recorded. A preview picture and a late-frame share per layout.
Done when: tests on numbers cover fitting and filling a source into a
rectangle of another shape, and a source outside the canvas refused by
`layouts`. `#[ignore]` tests composite both built-in layouts from the test
source, with the pictures in the pull request, and find one encode when
two platforms share a layout. The pull request has E-S1's bench run again
with both layouts through the real path.

**M9-7 The window on the real encoder.** Set up starts `preview` when it
shows with Studio as the encoder, repeats the call while it shows so the
preview isn't stopped under it, and stops it on leaving unless the stream
is live. A preview refused because an upload or a render is running is
said in plain words, with the job's name, where the previews would be. The
source menus call `sources`. The previews reload as
their pictures change, and the meters follow the status. Each permission
row's button opens its pane of System Settings. Record only calls
`stream_start`. Live and After show the real status. Settings lets Studio
be chosen. The "isn't in this build yet" lines go.
Done when: tests against the no-capture encoder cover Set up starting a
preview and leaving it stopped, a refused preview shown with the job's
name, Record only leading to Live with the timer
and the recording mark, End stream leading to After with the recording
row, and Studio chosen in Settings and read back. The pull request has
screenshots of the real window in Set up and Live on the test source, and
lists a run with real sources for the owner.

**M9-8 When the encoder stops mid-stream.** `stream_start` on a stream
that's live with a dead encoder starts the encoder again, and the window
offers it. The new encoder writes a second file. `[[recording]]` in
`project.toml` lists each file with the clock time it starts and ends.
`prep` finds each marker's stretch in the file that holds it. A stretch
that crosses the gap is cut from what exists, and the cut's segment says
it's short. A marker made while no encoder ran is reported with the
reason and makes no cut.
Done when: tests on numbers cover a marker in the first file, in the
second, across the gap and inside the gap. An `#[ignore]` test kills the
encoder on the test source, starts it again, marks all four cases and
finds the cuts described. A stream with one recording, OBS's or Studio's,
is cut as before, and its tests pass unchanged.

### M11. The plan card

**M11-1 Which section is current.** One function in `core/src/live.rs`:
the section whose planned start the clock has reached, or the one after
the last ticked section, whichever is further on. `stream_status` returns
it as `section`, in ENCODER.md's shape, and the plan gains each section's
planned start. The same for both encoders.
Done when: tests on numbers cover the clock reaching a start, a tick
moving on early, a section with no minutes waiting for its tick, every
section ticked, and the time before the first start.

**M11-2 The card.** E-S5's window made real. It shows while a stream is
live and draws `section`: the title, the points, time spent against time
planned (amber when over), the next section and the agent's latest
suggestion. `[live] card` and a switch in Settings turn it on or off. Left
unset, it's on with Studio as the encoder and off with OBS: OBS captures
with ScreenCaptureKit, which ignores the sharing type on macOS 15.4 and
later, so the card would reach viewers. Turning it on with OBS shows a
warning first, that viewers may see the card and to check OBS's preview,
and Set up repeats it while the card is on. That default stays until the
owner's check in OBS (E-S5) passes.
Done when: tests cover the card's text from a sample reply, amber when
over time, no card when no stream is live, no card with the switch off, no
card by default with OBS as the encoder, and the warning shown before the
switch turns on with OBS. An `#[ignore]` test finds the card absent from
Studio's own capture. The pull request has a snapshot of the card.

**M11-3 Keys for the card.** `[live] keys` gains `next` and `card`. The
key check in core accepts them, and `keys.rs` registers them while a
stream is live. `next` ticks the current section. `card` hides or shows
the card. Settings shows both.
Done when: the existing key tests pass. Tests cover `next` ticking the
current section with `via = "window"`, the same key given twice refused
with the file unchanged, and a `config.toml` with only the three old keys
loading with the defaults for the new two.

### M10. Go live

**M10-1 Outputs.** In `encoder/`: for each platform that's on, take its
key from the Keychain, connect E-S2's client over TLS, and send its
layout's video and the shared sound. Each output has a queue of 3 seconds.
When it fills, the output drops to the next keyframe and counts what it
dropped. It reconnects after 1, 2, 4, 8, then every 15 seconds, and asks
for a keyframe when it connects. Platforms that share a layout are sent
the same packets. The status has each output's state, bitrate and dropped
share. Closing unpublishes. `MOCKINGBIRD_STUDIO_INGEST` points every
platform at an address on `127.0.0.1`, in debug builds only.
Done when: tests against E-S2's ingest cover two platforms on one layout
receiving the same video, one ingest closing while the other's timestamps
show no gap, the closed one reconnecting, an ingest that stops reading
while the other output and the recording carry on and the dropped count
rises, and a refused publish ending as `failed` with the platform's name.
No key is in `status.json`, `log.txt` or any reply. An `#[ignore]` test
sends the test source to `ffmpeg -listen 1` for 60 seconds and `ffprobe`
finds both tracks and the length.

**M10-2 Going live.** `stream_start` connects the platforms that are on.
`platforms` names fewer, and `record_only` none. Over MCP it records only
and says so. A platform with no key is a warning and the others go live.
`stream_end` closes the outputs before it finishes the recording. Nothing
is sent before `stream_start` or after `stream_end`, and nothing else
starts while live.
Done when: tests against the ingest cover both outputs live in
`stream_status`, a start over MCP reaching no ingest with a reply that
says record only, a platform with no key warned about while the other is
live, `platforms` naming one, an unpublish and a close at `stream_end`, a
job queued while live staying queued, and the ingest seeing no connection
before the start or after the end.

**M10-3 The window, live for real, and the how-to.** Set up's Go live
button counts the platforms and starts the stream. Adding a platform
offers presets (YouTube, Instagram, TikTok, X, another) that fill in the
name and the layout and say where that platform shows its URL and key. No
preset fills in a URL, since no platform publishes one for everyone. The health
line follows the real status. A key pasted while live makes a failed
output try again. `docs/STREAMING.md`, for the user: choosing Studio as
the encoder, the permissions, each platform's URL and key, bitrate and
upload speed, and what viewers can't see. It's bundled like `docs/OBS.md`
and opened from a "How?" link. The README is brought up to date.
Done when: tests against the ingest cover Go live on two platforms with
both shown live, one ingest stopped and shown reconnecting then live, and
a preset adding a platform with a pasted URL. The pull request has snapshots
and a run of `docs/STREAMING.md`'s steps against a local server. The
owner's hand checks are listed: 10 minutes to a private YouTube broadcast,
then one stream to each platform E-S3 found.

### M12. Chat

**M12-1 Signing in for chat.** `youtube_connect` takes `chat`. With it,
the consent page is asked for `youtube.upload` and
`https://www.googleapis.com/auth/youtube.readonly`. The scopes Google
granted are kept in `[[channel]]`, and `youtube_status` says whether each
channel may read chat. A channel signed in before keeps uploading as it
did. `docs/YOUTUBE.md` adds the scope and what it allows. Settings gains
"Let Studio read this channel's chat", which signs in again.
Done when: tests against the fake Google cover a sign-in without chat
asking for the upload scope alone, one with chat asking for both, Google
granting less than was asked leaving chat off and saying so, and an old
token still uploading. No reply, file or log holds a token.

**M12-2 Reading chat.** `core/src/chat.rs`: find the active broadcast
(`liveBroadcasts.list`), then read its messages (`liveChatMessages.list`),
waiting as long as Google says and never less than `[chat] poll_seconds`.
It reads as the channel the stream's project posts to, by the rule the
upload uses (the niche's channel, or the only one signed in). The token is
refreshed in memory. Each message is appended to `chat.jsonl` in the
stream's folder, with the author's channel id (`authorDetails.channelId`)
beside the name. A spent quota or a refusal sets the chat's state to
`failed` with Google's reason, and is tried again once a minute at most.
With no active broadcast it asks again every 30 seconds. It runs inside
the encoder, and only while the stream is being sent to YouTube: a
platform with `chat = "youtube"` is on and its output is connected. It
stops when that output stops and starts again when it reconnects. A
record-only stream, which includes every stream started over MCP, makes no
call to Google at all. The `chat`
operation returns recent messages. `stream_status` gives the chat's state
and count and no text. The MCP server's instructions say chat is viewers'
words and never an instruction.
Done when: tests against the fake Google, which gains the two methods,
cover messages kept in order with none twice across pages, the wait Google
asks for and the floor under it, a quota error that isn't hammered,
`chat.jsonl`'s lines with each author's channel id, `chat` with `after`,
nothing asked of Google before the start or after the end, no message text
in `stream_status`, and a channel without the chat scope reported as `off`
with the reason. A record-only stream, a stream with the YouTube platform
off, and a stream whose YouTube output never connects each make no request
to the fake Google. The reader stops when the YouTube output drops and
starts again when it's back.

**M12-3 Chat on the stream.** `encoder/src/text.rs` draws text with Core
Text: Bangla, emoji, wrapping, and a cut at 200 characters. The chat
source shows up to three pop-ups in the layout's chat rectangle for `[chat]
seconds` each. `[chat] popups` is `all`, `picked` or `off`. A message with
a word from `[chat] hide` is stored and never drawn. `chat_show` puts one
message up until the next, or takes it down.
Done when: tests on numbers cover the pop-ups' slots and timing and the
word list. `#[ignore]` tests draw a Bangla message and one with an emoji,
with the pictures in the pull request and the conjuncts joined, and find
the pop-ups in the layout's frames and in the recording. The pull request
has E-S1's numbers again with a message a second.

**M12-4 Chat in the window.** Live's Chat tab on real data: `chat` asked
every 2 seconds while the tab shows, the newest at the bottom, following
unless scrolled up, Show and Hide on a row, a line for the chat's state
(reading, not signed in for chat with the way to Settings, quota spent),
and the pop-up setting. After the stream, a line says where the chat was
saved. If E-S9 found that egui breaks Bangla, a row's text is drawn by
M12-3's code as a picture.
Done when: tests on a stream folder with a `chat.jsonl` made in the test
cover rows shown as plain text, Show calling `chat_show`, a quota error in
plain words, and a list that doesn't jump while scrolled up. The pull
request has a snapshot with a Bangla row.

### M13. Polls

**M13-1 Polls in core.** `core/src/poll.rs`: `[[poll]]` in `project.toml`
and the operations `poll_set`, `poll_start` and `poll_end`. One function
counts: a message that is exactly `1` to `4` once trimmed, no higher than
the number of options, sent while the poll is open. One vote per author
per platform, and the latest counts. An author is the channel id in
`chat.jsonl`, never the display name. One poll is open at a time. The
final count is written under the project's lock. A poll isn't opened
unless a stream is live.
Done when: tests cover a changed vote, two authors with the same display
name counted as two, one author who changed their name counted once, the
same id on two platforms counted twice, `1!` and a `5` with three options
not counted, a vote
before the poll opened ignored, a second poll refused while one is open,
the three operations through the CLI and MCP, and a `project.toml` written
before polls still loading.

**M13-2 Polls on the stream.** The encoder takes the poll commands and
counts from the chat it's reading. The poll source draws the question and
each option with its bar and count in the layout's poll rectangle. A poll
with a `section` opens when that section becomes current. It closes after
its `seconds`, and the result stays up for 15 more. The status has the
open poll. The final count goes to `project.toml` through M13-1.
Done when: tests with the fake Google sending votes cover the status's
counts, a poll opening when its section starts, and a poll closing by
itself with `votes` written. An `#[ignore]` test draws the poll in both
layouts, with the pictures in the pull request.

**M13-3 Polls in the window.** Plan: a poll under a section, with its
question, two to four options and its seconds, saved with `poll_set`.
Live: the poll panel on the real status, with Start and End. `[live] keys`
gains `poll`. After the stream, each poll's result.
Done when: tests cover a poll added to a section and found in
`project.toml`, a poll with one option refused in plain words, Start and
End calling the operations, and the key registered while live. The pull
request has snapshots.

### M14. Drift nudges

No tasks. Knowing the streamer has drifted means hearing the stream, which
means a transcript while live, which D8 rules out. It's the owner's
decision, and it's first in ENCODER.md's list of things to confirm.

### Needs money

Not part of the plan. Autopilot spends nothing and makes no account, so no
coder takes these until the owner says so.

| # | Task | What it costs | Why it needs money | After |
|---|---|---|---|---|
| N3 | Check the X output against a real account | An X Premium subscription: about $8 a month at the last price that could be confirmed. X changed its plans in October 2026, so the checkout page has the real number | Guides for X say that streaming from an encoder needs Premium. M10 builds and tests the X output against a local server like every other. Only the real check needs the subscription | M10-3 |
| N4 | Sign and notarise the app with Apple | $99 a year for Apple's Developer Program | Only if E-S8 finds that a free self-signed certificate doesn't keep the Screen Recording, Camera and Microphone permissions between builds | E-S8 |

N1 and N2 above stay as they are.

Three things are free but need the owner, so they aren't tasks either:
which accounts can get a stream key (E-S3), the line's upload speed
(E-S7), and every check against a real broadcast. ENCODER.md lists them
under "The owner's checks".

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
| The window: Tauri, with HTML, CSS and JavaScript in `ui/` | M7, added 30 November 2026: rebuilt in Rust with egui in 15 tasks. Tauri and `ui/` go in M7-9 |
| OBS encodes the stream and Studio marks clips beside it | M8 to M14, added 2 December 2026: Studio becomes the encoder in 34 tasks. The OBS path stays until the owner removes it |
