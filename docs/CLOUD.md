# D. The cloud worker

Status: a plan, written 5 December 2026. Nothing here is built. The gateway
approves it on autopilot. What the owner still has to say is under
[Needs the owner](#needs-the-owner).

Read [README.md](../README.md) and [AGENTS.md](../AGENTS.md) first. The
harness this runs is in `harness/`.

## What it is

A server that makes a video the way `mockingbird-studio make` does, on a
Linux machine. It takes a recording and a brief over HTTP, runs the harness
and mockingbird on them, and hands back the video. It's the hosted service
the README calls optional. Anyone can run the same program on their own
machine, since it's AGPL like the rest.

The milestone ends with that program tested on `127.0.0.1` and on GitHub's
Linux runner, with a fake AI. It isn't deployed anywhere. Deploying it and
giving it a real AI cost money, so both are under [Needs money](#needs-money)
and no coder takes them.

## What's asked

| # | Ask | Planned in |
|---|---|---|
| D1 | A Linux worker that runs the harness and mockingbird, with a Dockerfile | D1a, D1b, D7b |
| D2 | An API: create, upload in resumable parts, status, notes, download, delete | D2a, D2b, D2c, D5 |
| D3 | A queue and a worker: one job per isolated run, no network except what's listed, time and disk limits | D3, D7b |
| D4 | A spending limit, per job and per month, that refuses before starting. A ledger of every run | D4 |
| D5 | Files deleted on request and after a set time. No one reads another person's files, and tests prove it | D2a, D5 |
| D6 | Studio runs a video here or in the cloud from the same screens | D6a, D6b |
| D7 | Linux CI: a generated recording goes in and a playable video comes out, with a fake AI | D1b, D7a, D7b |

## Design

### One program

A new crate, `server/` (package `studio-server`, binary
`mockingbird-studio-server`). It depends on `studio-harness` and never on
`core`, `encoder` or `app`, which are Mac-only. It builds on macOS and
Linux.

| Command | What it does |
|---|---|
| `serve` | The API and the queue, in one process |
| `run-job <folder>` | Makes one video in one folder, then exits. The queue starts it; nothing else does |
| `user add <name>`, `user remove <name>` | Makes a person and prints their token once, or removes them and everything of theirs |
| `sweep` | Deletes what's past its time. `serve` also does it at start and every hour |
| `ledger` | Prints what each run cost |

New crates: `axum` with `tokio` for HTTP, and `rusqlite` with SQLite built
in. tokio is already in the tree. A hand-written HTTP parser isn't worth the
risk on a server that takes strangers' uploads. Any other new crate is
named in its pull request with the reason.

The server speaks plain HTTP and makes no outgoing connection of its own.
TLS belongs to a proxy in front of it, which is part of deploying.

`core/src/make.rs` wires a brief and `[make]` settings into
`redo::whole` and `redo::notes`. D1a moves that wiring into the harness so
the app and the server call one function.

### One job's folder

```
<home>/server.db
<home>/videos/<video id>/
    video/    the harness's folder, as on the Mac: the agent works here
    in/       the recording. The agent's tools may read it
    own/      the brief as asked, the look setting, handed notes.
              The agent never writes here
```

The id is 128 random bits made by the server. No path is built from
anything a client sent. The recording is saved under a fixed name, keeping
only its extension, from a short list.

### The API

JSON over HTTP, under `/v1`. Every request carries
`Authorization: Bearer <token>`.

| Route | What it does |
|---|---|
| `POST /videos` | The brief, who asked and when, the look setting, and the recording's size and SHA-256. Replies with the id. Refused when the look setting is off, the recording is too big, or the month's spending is used up |
| `PUT /videos/{id}/recording` | One part, with `Content-Range`. `308` and a `Range` header until the last byte, as YouTube's resumable upload answers, so `core/src/upload.rs` already speaks it. `bytes */total` asks how much arrived. The finished file must match the SHA-256 |
| `GET /videos`, `GET /videos/{id}` | The person's videos. One video's state, step, tries, and the sentence saying what to do when it failed |
| `GET /videos/{id}/files/{name}` | `video`, `mix`, `log` or `frames/<n>`, with `Range`. `log` is the harness's `log.jsonl`, which only grows, so the app follows it by range |
| `POST /videos/{id}/notes` | Notes pinned to moments, about sound or picture. Queues a fix of only those moments |
| `POST /videos/{id}/cancel` | Stops its job |
| `DELETE /videos/{id}` | Stops its job and removes every file |

`POST /videos` takes `brief` (the harness's brief without `recording`,
which the server names), `asked_via`, `asked_note` when it came over MCP,
`asked_at_ms`, `look` (the saved "Studio picks the look" setting) and
`recording` (`size`, `sha256`, `ext`). They're saved in `own/` as
`brief.json`, `look.json` and `asked.json`.

An error is `{"error": "<a sentence saying what to do>"}`. Another
person's id gets the same `404` as an id that never existed.

A token is 32 random bytes from the operating system. The database keeps
only its SHA-256. Sign-in for other people is a later milestone and
replaces how tokens are handed out, not how they're checked.

### What's stored

| Table | Holds |
|---|---|
| `users` | id, name, the token's hash, when made |
| `videos` | id, owner, state, recording size and hash, when made, finished and deleted |
| `jobs` | id, video, kind (make or fix), state, when queued, started and ended, the failure sentence |
| `ledger` | job, owner, kind, start, end, machine seconds, the AI's cost, the total. No content, so a row outlives its video |

The schema's version is SQLite's `user_version`. Files stay on disk beside
the database.

### A job runs apart from everything else

mockingbird draws pages the agent wrote in Chrome, and those pages can
read any file the process can
([mockingbird#312](https://github.com/NirjharBhattacharjee/mockingbird/issues/312)).
So a job is treated as hostile.

- The queue starts `run-job` as a child in its own process group, with an
  environment cleared down to `PATH`, `LANG`, and a `HOME` and `TMPDIR`
  inside the job. Nothing of the server's is passed on.
- `[jobs] wrap` in `server.toml` is a command that's given the job's
  folder and id and runs the job inside something. The one that ships is
  `server/job-in-docker.sh`: no network, a read-only root, memory and
  process limits, and only that job's folder mounted. It's the same seam
  as `[render] command`, and tests use a stand-in script for it.
- Without a wrap, a job is only a separate process. `serve` then listens
  on `127.0.0.1` and refuses any other address.
- A job has a time limit, `[jobs] minutes`, and a disk limit,
  `[jobs] disk_mb`, measured on its folder every few seconds. Past either
  it's stopped, and the video fails with a sentence naming the limit.
- One job at a time unless `[jobs] at_once` says more.
- A job that was running when the server stopped is marked failed, with
  "start it again". `redo::whole` starts only from a queued video, so
  carrying on mid-run isn't built.

The list of addresses a job may reach is empty in this milestone. A real
AI adds one, the model service, and that's a needs-money task.

### Spending

`[spend]` has `job_usd`, `month_usd` and `machine_usd_per_hour`. `serve`
doesn't start without it: there's no unlimited setting.

- Each job reserves `job_usd` when it's created. A job is refused, before
  any byte is uploaded, when the month's ledger plus the open reservations
  plus `job_usd` would pass `month_usd`. It's checked again when the queue
  takes the job.
- While it runs, its cost is the wall time at the machine rate plus the
  cost the harness logged for each agent run. At `job_usd` it's stopped,
  like the other limits.
- When it ends, however it ends, the ledger gets a row and the reservation
  is replaced by the real cost. An agent run that reported no cost is
  charged the whole reservation.
- Money is counted in whole millionths of a dollar. The month is the
  calendar month in UTC.

The month's limit covers the whole service, since it's the operator's
money. A limit per person belongs with payments.

### Deleting

`DELETE` removes the folder and blanks the row. Finished videos are
removed `[keep] days` after they finished (7 unless set), and an upload
left unfinished for a day is removed too. `user remove` deletes everything
of theirs. The server's log has the method, the route, the status and the
person's id, and never a token, a brief or a file's content.

### The app's side

- `[cloud] url` in `config.toml`. No url means off. It must be `https`,
  except for `127.0.0.1` and `localhost`.
- The token goes in the Keychain through `keychain.rs`, set from the
  window or from the CLI on stdin. It's never set over MCP and never in a
  file, a log or a reply.
- A switch, "Videos may be made in the cloud", saved with its time and
  where it was set, as "Studio picks the look" is. Switching it on is
  refused over MCP.
- `make where=cloud`. `here` stays the default and needs none of this.
  Over MCP it needs the person's words in `note`, as `make` already does.
  They're kept with the time in the job and the video's log.
- A cloud make is still a `make` job on this Mac, so it outlives the chat
  and `job_cancel` stops it. It uploads the recording in parts, follows
  the server's `log.jsonl` into the local video folder, and downloads the
  mix, the frames and the video. The folder ends up shaped like a local
  run's, so `make_status`, `make_list`, `run_report`, Making, Watch and
  Home need no second code path.
- The server is sent the brief, who asked, the look setting and the
  recording. No Google token, no stream key, no other video.
- A stream already doesn't start while a make job runs, and no make starts
  while live. That covers a cloud make too, so nothing is uploaded during
  a stream.

### The fake AI

`mockingbird-studio-server fake-agent`, built only with the `fake-ai`
cargo feature. It takes the flags the harness gives the agent CLI, reads
the prompt on stdin, works out the step, calls mockingbird's real tools
through the MCP server it was given, writes the step's files and prints
the same stream of events. It always makes the same small video from a
generated recording: one clip, its words as captions, a music bed and one
title page drawn in Chrome. It uses no clock and no randomness.

If a measured check can't pass on a generated recording, the task stops
and says which. No limit is loosened and no check is skipped to get
through.

## Rules this keeps

| Rule in AGENTS.md | How |
|---|---|
| No LLM calls from the app, no key of its own | The server starts the agent CLI its operator configured, as the harness does on the Mac. This milestone's only agent is the fake one |
| Network only for what the user asked | The app contacts the one address the user set, for a make they started. The server contacts nothing. A job has no network |
| Cloud credentials only in the Keychain | The service's token, through `keychain.rs` |
| Nothing uploaded while live | No make starts while live, and no stream starts while one runs |
| Everything on the user's machine is free and needs no account | `where=here` is the default and is untouched. The limits are the hosted service's own |
| Every step works with the window closed | D6a, the CLI and MCP, merges before D6b, the window |
| A long job never depends on the chat | A cloud make is a job in the runner |
| No telemetry | The server's log stays on its disk |
| mockingbird stays offline | See the first item under [Needs the owner](#needs-the-owner) |

## Tasks, in merge order

One coder at a time. Two pairs may overlap, since they touch separate
files: D7a with D2a, and D6a with D4, D5 or D7b.

| # | Task | Rating | After |
|---|---|---|---|
| D1a | The server crate and `run-job` | medium | |
| D1b | The fake AI and the generated recording | hard | D1a |
| D7a | Linux CI makes the video | medium | D1b |
| D2a | The store, people and the first routes | hard | D1a |
| D2b | Upload in parts, download by range | medium | D2a |
| D3 | The queue and the limits | hard | D2b, D1b |
| D2c | Notes and fixes | medium | D3 |
| D4 | The spending limit and the ledger | medium | D3 |
| D5 | Deleting, and proof that people are kept apart | medium | D3 |
| D7b | The image, and CI through the API inside it | medium | D5, D7a |
| D6a | The app makes a video in the cloud | hard | D2c |
| D6b | The window | medium | D6a |
| DS1 | Whisper on Linux, measured | easy | D7b |
| D8 | README and AGENTS.md say what `server/` is | easy | D6b |

After D7a the milestone's own line holds: Linux CI makes a video end to
end with a fake AI. If usage runs out there, what's merged still works.
Everything after it turns the worker into a service.

No test uses footage, a real account or the network beyond `127.0.0.1`.
Tests that need mockingbird installed are `#[ignore]`, as in the harness.

**D1a The server crate and `run-job`.** Add `server/` to the workspace.
Move the wiring in `core/src/make.rs` (`makers`, `size`, the frame rate)
into the harness, and call it from both. `run-job <folder>` reads
`own/`, makes or fixes the video in `video/`, and exits with a plain
sentence. `SIGTERM` cancels it and stops everything it started.
`server.toml` has `[make]` with the keys the app's `[make]` has. The
Ubuntu leg of CI formats, lints and tests the crate.
Done when: tests with a stand-in agent and a stand-in mockingbird cover a
folder with no brief, the look setting off refused before any agent run, a
failing agent leaving the video `failed` with its sentence, and `SIGTERM`
during a hanging agent leaving it `cancelled` with the agent's child gone.
The app's make tests pass unchanged.

**D1b The fake AI and the generated recording.** As
[The fake AI](#the-fake-ai) says. The recording is made in the test with
ffmpeg and a free speech synthesiser (`say` on a Mac, `espeak-ng` or
ffmpeg's flite on Linux): about 20 seconds, a known sentence.
Done when: an `#[ignore]` test runs `run-job` on it with real mockingbird
and the video reaches `ready`. `ffprobe` finds one video and one audio
track, the size asked for and a length in range. The pull request has the
test's output and how long it took on this Mac. A build without the
feature has no `fake-agent`.

**D7a Linux CI makes the video.** A new workflow,
`.github/workflows/cloud.yml`, on pull requests that touch `server/`,
`harness/` or itself, and by hand. On `ubuntu-latest` it installs ffmpeg
and mockingbird at a pinned release, checks the installer's SHA-256 before
running it, caches the models and Chrome, and runs D1b's test. It isn't
part of the required `checks` job: it's a slow suite.
Done when: a green run is linked with its timings, and a second run shows
the cache was used. Whatever Chrome needed to start on the runner is
written into this document.
Chrome on the runner: nothing beyond the installer. `models pull chrome`
fetches the pinned `chrome-headless-shell` for linux64, mockingbird starts
it with `--no-sandbox`, and `ubuntu-latest` already has the libraries it
loads. The installer runs from a clone at the pinned tag, so it stays on
that tag rather than moving to the latest release. The Ubuntu packages
are `ffmpeg` and `espeak-ng`; git, curl and unzip are already there.

**D2a The store, people and the first routes.** `serve`, the database,
`user add` and `user remove`, the bearer check, `POST /videos`,
`GET /videos` and `GET /videos/{id}`. The brief is parsed with the
harness's own type.
Done when: tests on a free local port cover create, list and status; no
token and a wrong token getting `401`; another person's id getting a `404`
whose body equals the one for a made-up id, on each of these routes; a
brief with a missing field, the look setting off and a recording over the limit each
refused with a sentence; the data surviving a restart; a second `serve` on
the same home refused; and the token found nowhere in the database's
bytes or the log.

**D2b Upload in parts, download by range.** The two file routes. The
file's length on disk is how much arrived. A part is accepted only where
the file ends, and one request takes at most `[limits] part_mb`.
Done when: tests cover an upload in three parts with the connection
dropped inside one, resumed and equal byte for byte; a wrong SHA-256
failing the video with a sentence; more bytes than declared refused; a
part for another person's video writing nothing; a download resumed
mid-file equal to the file; and a name outside the list, `../` and its
encoded forms included, getting `404`.

**D3 The queue and the limits.** As
[A job runs apart from everything else](#a-job-runs-apart-from-everything-else)
says, without the Docker script, plus the cancel route and the status
route reading the step from the video's log.
Done when: tests with a stand-in for `run-job` and for the wrap cover two
videos made one at a time, oldest first; the wrap given the folder and the
id; a job's environment holding none of the server's variables; the time
limit; the disk limit; cancel stopping a grandchild; a restart marking the
running job failed; and an address other than `127.0.0.1` refused without
a wrap. An `#[ignore]` test sends the generated recording through the API
with the fake AI and downloads a video `ffprobe` accepts.

**D2c Notes and fixes.** The notes route. Notes are saved in `own/`. It's
refused unless the video is ready and no job is on it. The fake AI learns
to play a fix. A fix that fails puts the earlier try back, as the harness
does.
Done when: tests with the stand-in cover the refusals and a fix queued
with its notes. An `#[ignore]` test fixes one moment and the harness's own
comparison finds nothing else changed.

**D4 The spending limit and the ledger.** As [Spending](#spending) says,
and the `ledger` command.
Done when: tests with a clock the test sets cover a create refused when
the month is full, before a byte is uploaded; a second job refused while
the first holds its reservation, and accepted once it settled lower; a job
stopped at its limit, with its row; an unreported cost charged the whole
reservation; sums exact to the millionth; a new month; and `serve`
refusing to start without `[spend]`.

**D5 Deleting, and proof that people are kept apart.** As
[Deleting](#deleting) says. One test walks every route the server
registers with another person's token, and fails when a route is added
without a line for it. This document gets a table of what the service
stores, where and for how long, for the privacy page to come.
Done when: tests cover a delete during a run stopping the job and leaving
no file; every route answering `404` afterwards; a sweep with a set clock
removing a finished video and a stale upload and nothing else;
`user remove` leaving none of their files; the ledger rows still there;
and the route walk.

**D7b The image, and CI through the API inside it.** `server/Dockerfile`:
an x64 base pinned by digest, ffmpeg, mockingbird at the pinned release
with its models and Chrome fetched at build time, a user that isn't root,
and the server. `server/job-in-docker.sh` as the design says, sending
`docker kill` on `SIGTERM`. `cloud.yml` builds the image and runs the
whole path with the script as the wrap: a person made, an upload in parts
with a break, the video ready, downloaded, checked by `ffprobe`, deleted
and gone. Two more fake-AI runs show that a connection out of the job
fails, and that the job can't see `server.db` or another job's folder. The
image is pushed nowhere.
Done when: a green run is linked, with the build time and the image's
size written here. mockingbird has no Chrome for Linux on ARM, so the
image is x64 only and is never built on this Mac.

**D6a The app makes a video in the cloud.** As
[The app's side](#the-apps-side) says, in `core/`: the setting, the token,
the switch, `where=cloud`, the job, cancel reaching the server, fix notes
on a cloud video going to the notes route, and `make_status` saying where
it's made. It reuses `upload.rs`'s part sender.
Done when: tests against a local stand-in server cover each refusal (off,
no token, live, plain `http` to another host); an upload resumed after a
dropped part; the local folder after a run giving the same `make_status`
as a local run's; cancel reaching the server; the switch and the token
refused over MCP; and a planted token, Google token and stream key found
in no request, file, log or reply. An `#[ignore]` test makes the generated
recording's video through a real `mockingbird-studio-server` with the fake
AI.

**D6b The window.** Settings gets a Cloud section: the address, a masked
token field that shows only whether one is set, the switch with its saved
time, and one sentence on what's sent. New video gets "Where: This Mac or
Cloud", shown only when the service is on. Making, Watch and Home gain a
small cloud label and show the server's sentences.
Done when: window tests cover off, on with no token, the server not
answering and a refusal by the limit. The pull request has snapshots
before and after.

**DS1 Whisper on Linux, measured.** A job in `cloud.yml`, started by
hand: for each Whisper model mockingbird runs on Linux x64, the seconds of
speech transcribed per second and the memory used, on a 60 second
generated recording.
Done when: the table is in this document, with the runner's size.

**D8 README and AGENTS.md say what `server/` is.** README: what the
server is, how to run it on `127.0.0.1`, and that it isn't deployed.
AGENTS.md: "What lives here" and the checks. No invariant's text changes.
Done when: both read true against `main`.

## Needs money

Not part of the plan. Autopilot spends nothing and makes no account.

| # | Task | What it costs | Why it needs money | After |
|---|---|---|---|---|
| N5 | Deploy the server: a rented x64 Linux machine, a domain, a TLS proxy, and a wrap that starts a machine per job and removes it on every way out | Not measured. PLAN.md's last figure for two dedicated vCPUs was about €0.07 an hour, which is about €50 a month if left on, so the API's machine should be a smaller one and the job machines should exist only while a job runs. A domain is about $10 to $15 a year. The TLS certificate is free. The owner's limit is $20 a month | A cloud account in the owner's name, which asks for a card. It builds on N2 (#80), which starts and removes machines | D7b |
| N6 | A real AI on the worker: the key held by a proxy outside the job, which is also the one address the job may reach | Billed by the token. Not measured. `run_report` on a video made on this Mac gives the tokens for one video, which is a first estimate before anything is spent | A paid API key. The provider's terms for serving other people must be read first | N5 |
| N7 | One real video through the deployed service, timed and priced (#79) | A few dollars at most, by #79's estimate | It runs on N5 and N6 | N5, N6 |

What the free tasks stand in for, and the swap: the fake AI stands in for
the model (N6), `job-in-docker.sh` on the CI runner for a rented machine
(N5), and `127.0.0.1` for the service's address (N5).

## Needs the owner

Free, but not a coder's to decide.

1. **How AGENTS.md's mockingbird rule reads.** It says "Contacting the
   hosted service doesn't change what mockingbird may be given or where it
   may run." This plan reads that as binding the mockingbird on the user's
   Mac and the render backend. The service runs its own copy on its own
   machine, with no network, on the one recording the user sent for that
   job. If that's right, one sentence in AGENTS.md should say so. If it
   isn't, D6a and D6b stop. Nothing in this milestone sends a real
   recording anywhere: every test uses `127.0.0.1` and a generated one.
2. **Bangla.** DS1 measures speed. Which model is good enough for Bangla
   needs real Bangla speech with a checked transcript, which is the
   owner's own evaluation set.
3. **mockingbird#312** should land before the service takes anyone else's
   recording. Until then a hostile page can read its own job's files, and
   only those.
4. **The numbers.** 7 days kept, 4 GB a recording, 60 minutes and 10 GB a
   job are this plan's defaults. The spending limits have no default.
5. **Docker or Colima on this Mac** is optional. Nothing here needs it.
6. **Publishing the image** to a registry is posting outside the repo.

## Left out on purpose

- Carrying on a job after the server restarts. It's marked failed. Add it
  when restarts mid-job are common.
- A light follower for cloud makes. A cloud make holds off a stream like a
  local one, though only its upload is heavy. Add a hand-over after the
  upload if that gets in the way.
- A limit per person, sign-in, payments, the phone page and counting
  rounds of notes. They're the next milestone's.
- More than one machine. The API, the queue and the files share one disk
  until N5 measures a need.
