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
isn't a task: `bundle.sh` writes an unsigned app, as the Tauri build did.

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
