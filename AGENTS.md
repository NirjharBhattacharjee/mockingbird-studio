# Agent workflow

Rules for every agent working in this repo. Read [README.md](./README.md)
first: it says what the app is and why it exists.

## What lives here

Studio is the harness and the cloud layer for mockingbird. mockingbird
edits. Studio takes a recording and one line, then plans a video, makes it,
checks it and fixes it. A video can be any length and layout, chosen by the
person making it. Heavy work may run in the cloud, within the invariants
below. Capture and broadcast stay on the device. Studio is AGPL-3.0.
mockingbird stays MIT.

The app is a Rust app: an MCP server, a job runner and one window. The
window is Rust in `app/src/ui/`, built with egui (eframe).
[docs/WINDOW.md](./docs/WINDOW.md) says how. There's no web app for the
desktop.

Being built: the app as the stream's encoder. It captures the screen,
camera and sound, composites them, encodes them and sends them to the
platforms the user turned on. [docs/ENCODER.md](./docs/ENCODER.md) has the
plan.

Planned, not built: the harness and the hosted service.

The design documents in `docs/` quote the rules as they stood when each was
written. This file has the current ones.

Not here:

- OBS's code, or any other GPL code. The encoder is built on Apple's
  frameworks and the public RTMP and FLV specifications.
- Video rendering, transcription, looks, measuring. Those are mockingbird's
  tools. Call them; don't copy them.
- Voice, score and research code. They stay in their own tools and run as
  subprocesses with explicit arguments.
- A user's footage, voice, scripts or channel assets. Projects live outside
  the repo. Tests use synthetic fixtures.

## Hard invariants

If a task, a review comment or your own idea would cross one of these, stop
and say so. Don't implement it quietly.

- No LLM calls from the app. It ships no model and no API key of its own.
  The agent is the user's MCP client. The morning scan runs a CLI the user
  configures. The harness may start the agent CLI the user configured to
  make a video the user asked for. That run has a time limit, can be
  cancelled, and gets only that video's folder and mockingbird's tools.
  Suggestions during a stream are written by the user's agent through an MCP
  tool. The app stores and shows them.
- No licence key and no telemetry. Everything the app does on the user's
  own machine is free, with no paywall or usage cap, and works without an
  account of the app's own. An optional hosted service, off until the user
  turns it on, may need an account, limits or payment. Apart from that
  service, the one sign-in is to the user's own Google account. It's used to
  post to their YouTube channel and, only if they turn chat on, to read
  their own live chat (the `youtube.readonly` scope). Everything else on
  their machine works without it. A cloud render backend runs under the
  user's own cloud account, set up outside the app. The app keeps any cloud
  credential, the hosted service's sign-in included, only in the macOS
  Keychain or the platform's secret store. A cloud credential never goes
  into a project folder, a config file, a log or a tool's reply.
- Network only for what the user asked for: the feeds they listed, downloads
  they approved, the YouTube upload they approved (Google's token
  and revoke addresses, `oauth2.googleapis.com/token` and
  `oauth2.googleapis.com/revoke`, and YouTube's API), the hosted service
  they turned on, for jobs they started, and OBS on this Mac (its WebSocket
  server on `127.0.0.1`, never another host). While the user is live, two
  more: the broadcast itself, over RTMPS, to the ingest address of each
  platform they turned on, and the live chat of each of those platforms that
  has an API, read through that API. Nothing else. The agent CLI the user
  configured, when the app starts it for the morning scan or for a video the
  user asked for, may reach only the model service it's set up for. The app
  itself contacts no render machine, except that hosted service, for jobs
  the user started. The render backend the user set in `config.toml` may.
  The hosted service is sent only what that one job needs: not a token, not
  a stream key, not another project. A job the user didn't start, such as a
  scheduled one, isn't one of these jobs. A job an agent starts over MCP
  counts only with the user's recorded approval. Contacting the hosted
  service doesn't change what mockingbird may be given or where it may run.
- mockingbird stays offline on this Mac. The one exception is the render
  backend the user chose, which may run mockingbird on a rented machine. It
  is given one render job's cuts and edit files and nothing else: not the
  recording, not a token, not another project. Before it calls a backend
  that isn't this Mac, the render job refuses an edit that names a file
  outside the stream's `cuts/` folder.
- While a stream is live, nothing heavy starts besides the stream, and
  nothing but the broadcast is uploaded. The app's own encoder, its
  outputs and the chat it reads are the stream. Nothing else is: no job,
  no scan, no posting. A stream doesn't start while an upload, or a render
  on the user's command, is running. The job runner starts no job, the
  morning scan waits, and the render backend is called only after the
  stream has ended.
- The OBS password stays in OBS's own settings or the macOS Keychain. It
  never goes into a project folder, a config file, a log or a tool's reply.
- Nothing is posted without an approval of the upload step in
  `project.toml`. A video goes up private unless the niche says otherwise.
- The Google token stays in the macOS Keychain. It never goes into a project
  folder, a config file, a log or a tool's reply.
- A platform's stream key stays in the macOS Keychain. It never goes into a
  project folder, a config file, a log or a tool's reply.
- The window is native Rust, built with egui (eframe). No webview, no
  Electron, no bundled browser, no other toolkit. The stream's compositor
  isn't a UI toolkit: it draws video frames with Apple's frameworks.
- Never open mockingbird's `data.db`. Talk to mockingbird through its MCP
  server or CLI.
- Every step works with the window closed. The MCP tools and the CLI must do
  everything the window does, so every step can be tested headless.
- A render or long job never depends on the chat that started it.
- Every approval is written to the project's `project.toml` with the time.
- AGPL-3.0, DCO sign-off, no CLA. Don't copy code under a licence that
  isn't MIT-compatible. OBS is GPL, so none of it is ported.

## Workflow

1. Open a GitHub issue first. The PR closes it.
2. One task, one worktree in `.worktrees/` (gitignored), branch `agent/<name>`
   from `origin/main`. Never commit to `main`.
3. Keep PRs small: under 30 changed files if you can, stacked at most one
   level deep.
4. Run the checks below before pushing.
5. Commit with `git commit -s`. Run commit messages, PR text, docs and
   comments through `/unslop`.
6. Evidence goes in the PR: test output, timings, or a screenshot of the
   window before and after.
7. A local `/code-review` at medium reviews every PR. Fix every comment in
   one push per round, and don't push just to start a review.
8. Don't merge unless told to.

## Checks

| Check | Command |
|---|---|
| Format | `cargo fmt --check` |
| Lint | `cargo clippy --all-targets -- -D warnings` |
| Tests | `cargo test` |

Tests that need mockingbird installed are marked `#[ignore]` and run with
`cargo test -- --ignored`, only for changes to how the app calls it.

## Pacing

Usage is shared across every session. Follow `~/.claude/CLAUDE.md`: one
engineer session per project, the cheaper model for mechanical work, one
background `gh pr checks <n> --watch --required` instead of polling.
