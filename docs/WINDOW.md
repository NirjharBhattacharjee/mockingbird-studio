# M7. The window, rebuilt in Rust

Status: the owner's decisions and spec from 30 November 2026. The tasks,
their order and each one's "Done when" are in
[PLAN.md](./PLAN.md#m7-the-window-rebuilt-in-rust). Cloud work (#79, #80)
stays out.

M8 redesigns the Stream page for the app's own encoder, and changes the
parts of Settings and Welcome that follow the encoder: see
[ENCODER.md](./ENCODER.md#the-window-redesigned-m8). Where the two differ
on those three, ENCODER.md is the newer. Every other page stays as it is
here.

## Why

The owner opened the window and couldn't tell what the app was for. It opens
on "Pick a step" with four unexplained buttons (Today, Jobs, Settings,
Stream) and a project list. Words like step, gate, claim and round come
straight from `project.toml`. Folders are typed in as paths. Nothing says
what to do first.

The owner also wants a pure Rust app: no webview, no HTML, CSS or
JavaScript.

## Owner decisions (2026-11-30)

| # | Decision |
|---|---|
| W1 | The window is pure Rust, built with **egui** (eframe). Tauri, WebKit and `ui/` go. |
| W2 | **Live streams come first.** The app opens on the stream. The news-video pipeline (scan, projects, workflows) moves to a second section. |
| W3 | **Dark, creator-tool look**, like OBS, DaVinci Resolve or Descript: a dark canvas, one accent colour, big previews. |
| W4 | Cloud rendering stays later. The window shows the render backend, nothing more. |

## Rule changes (AGENTS.md and DESIGN.md)

These cross written invariants. The owner asked for them. The M7-0 doc PR
changes the text:

- "Tauri is the only GUI" becomes: **the window is native Rust, built with
  egui (eframe). No webview, no Electron, no bundled browser, no other
  toolkit.**
- "The window's UI is plain HTML, CSS and JavaScript" becomes: the window
  is Rust in `app/src/ui/`.
- DESIGN.md "The window" and "Code layout" are replaced by a pointer to this
  file.

Everything else stays as it is. That includes: no LLM calls, the network
allowlist, every step working with the window closed, approvals written to
`project.toml`, and the OBS password and Google token kept in the Keychain.
The window still calls only `ops::dispatch(name, args, Via::Window)`, so
the MCP tools and the CLI keep doing everything the window does.

## What the window must explain

The first screen answers three questions in plain words:

1. **What is this?** "Mark the best moments while you're live. When the
   stream ends, your clips are cut, edited by your agent and waiting here
   for your yes."
2. **What do I do now?** The next action is one obvious button: finish
   setup, plan the stream, go live, wait (and say for what), or review.
3. **What's happening?** Every state that waits on something says what it's
   waiting for: OBS, your agent, a render, or you.

### Words

The window stops using file-format words. `project.toml` and the ops keep
their names. Only the labels change.

| In the files | In the window |
|---|---|
| step `todo` | Not started |
| claimed | Your agent is working on it |
| `review` | Waiting for you |
| `approved` / `done` | Approved / Done |
| `redo` | Sent back |
| Redo with a note | Send back with notes |
| gate | (never shown) |
| round 3 | Version 3 |
| project (live workflow) | Stream |
| project (other workflows) | Video |
| marker | Clip mark |
| job | Activity |
| Today / scan | Ideas |

## Layout

```
┌──────────────┬───────────────────────────────────────────────────────┐
│ ● mockingbird│                                                       │
│              │                    the page                           │
│  ◉ Stream    │                                                       │
│  ▣ Clips   3 │                                                       │
│  ─────────── │                                                       │
│  ▶ Videos    │                                                       │
│  ✦ Ideas     │                                                       │
│  ≡ Activity 1│                                                       │
│              │                                                       │
│  ⚙ Settings  │                                                       │
│              │                                                       │
│ OBS ● ready  │                                                       │
│ Agent ○ idle │                                                       │
└──────────────┴───────────────────────────────────────────────────────┘
```

- **Sidebar.** Stream (home), Clips (streams with clips waiting for you,
  with a count), then Videos, Ideas, Activity (running jobs, with a count),
  Compare and Settings. Live streams get the top half.
- **Footer.** OBS: ready / recording / live / not reachable. Agent: the
  last time an MCP call reached this app ("active 2 min ago" or "idle").
  That comes from the latest `via = "mcp"` record in `status`. If that's not
  cheap to get, show "—" and leave it for later.
- While a stream is live, the sidebar shows a red **LIVE 1:23:45** pill. It
  appears on every page, and clicking it goes back to the stream.

## Pages

### Welcome (first run)

Shown instead of Stream until the required items are done, and never while
a stream is live or ended. Reachable later from Settings.

```
  Clip your live streams without leaving the stream.
  Mark a moment with a key. After the stream your agent edits the clips
  and you approve them here.

  ✓  Clips folder        ~/Movies/VOD                     [Change]
  ●  OBS                 Not reachable on 127.0.0.1:4455  [Test again]   How?
  ✓  Clip keys           ⌃⌥1  ⌃⌥3  ⌃⌥5                    [Change]
  ○  Transcription       Bangla · medium model            [Choose]
  ○  Your agent          claude mcp add … (copy)          [Copy]
  ○  YouTube (optional)  Not signed in                    [Sign in]

                                       [ Plan my first stream → ]
```

- Required: clips folder and valid keys. The others are optional and say
  so. OBS is marked when it doesn't answer, but it doesn't hold the user
  here: it's often off until they go live, and the Stream page and the
  footer say it too.
- "How?" opens `docs/OBS.md` as a file on this Mac: the copy in the app's
  Resources, or the repo's when the app runs from a checkout. It opens no
  web address. The one under the platform rows opens `docs/STREAMING.md`.
- The agent row shows the exact command to add the MCP server. It's text
  plus a Copy button. The app doesn't edit the agent's config.

### Stream (home)

One page, four states. The state comes from `stream_status` and the
stream's steps.

**1. Plan** (a stream project exists and hasn't started, or none exists yet)

```
  Next stream                                        OBS ● ready
  ┌─────────────────────────────────────────────┐
  │ Title  [ Building the clip editor live     ]│
  └─────────────────────────────────────────────┘
  Sections                                          total 55 min
   ↑↓ 1  Show the new build                [15] min  starts 0:00   ✕
          • the marker bug from last week                          ✕
          + point
   ↑↓ 2  Q&A                               [20] min  starts 0:15   ✕
   ↑↓ 3  Tease next week                   [ 5] min  starts 0:35   ✕
   + Add a section

  While live: ⌃⌥1 ⌃⌥3 ⌃⌥5 mark the last 1, 3 or 5 minutes.

                                              [ ● Go live ]
```

- With no stream project, the title field and Go live make one. The project
  goes in `[live] folder` under `<date> <title>`, the same folder the old
  window suggested. A "Change folder" link opens a native folder picker.
- Sections are editable rows, not a textarea. Arrows reorder them, minutes
  are optional, and each holds up to 8 one-line points (a section needs a
  title before it takes one). Saving calls `plan_set`, and sends a section's
  points only when they were changed here, so points the agent set stay.
- Go live calls `stream_start`. A refusal (an upload is running, another
  stream is live) is shown in plain words next to the button. If OBS
  doesn't start recording, the stream still starts, and the reply's
  `obs.error` is shown as the amber warning on the live page.

**2. Live**

```
  ● LIVE  1:23:45     OBS recording ●  streaming ●
  ┌──────────────┐ ┌──────────────┐ ┌──────────────┐
  │   Clip 1 min │ │   Clip 3 min │ │   Clip 5 min │
  │     ⌃⌥1      │ │     ⌃⌥3      │ │     ⌃⌥5      │
  └──────────────┘ └──────────────┘ └──────────────┘
  Plan                         Clip marks (4)           From your agent
  ✓ Show the new build 18/15   #4 1:21:02 3 min [label] "25 min on item 2,
  ▸ Q&A               12/20    #3 0:58:40 1 min [label]  planned 20."
  ○ Tease next week      /5    …                  ✕     …
                                                       [ End stream ]
```

- The clip buttons are large because they get pressed mid-sentence. Each
  press flashes and adds a row at the top of Clip marks. If `mark` says OBS
  isn't recording, that becomes an amber warning above the buttons.
- Plan rows tick with one click (`plan_tick`). The current item shows time
  spent against time planned and turns amber when it runs over.
- Clip marks: the label is edited inline and the length is a 1/3/5
  dropdown (`marker_set`). ✕ asks for confirmation, then `marker_remove`.
- "From your agent" lists suggestions, newest first. If none have come in
  for 10 minutes, it says "Your agent hasn't said anything for 10 min.
  Is `/loop` running?"
- End stream calls `stream_end`. If OBS is still broadcasting, it says
  "Stop the stream in OBS first." If no recording can be found, a native
  file picker asks for it (`recording`).

**3. After the stream** (cuts, edits and clips steps not yet in review)

```
  Your clips are on their way                     ended 16:10 · 2:10:35
   ✓ Cut 6 stretches from the recording            0:42
   ● Transcribing 4 of 6                           Activity ›
   ○ Your agent edits each clip         Waiting for your agent.
                                         Tell it: "Edit my stream clips"  [Copy]
   ○ Rendering                          on this Mac
   ○ Ready for you
```

- One row per stage. Each takes its state from the `prep` job and the
  `cuts` step, then the `edits` step, then the `render` job and the `clips`
  step. A failed job shows its last log line and an Activity link.
- When the `edits` step is waiting on the agent, the page shows the
  sentence to paste and a Copy button. The app never calls an LLM (rule).
- An ended stream whose clips aren't approved shows again on launch.

**4. Review** (the `clips` step is waiting for you). This is also what the
Clips page opens.

```
  6 clips · 4 kept · 1 dropped · 1 undecided       [ Send back ] [ Approve ]
  ┌────┐┌────┐┌────┐┌────┐┌────┐┌────┐
  │ 01 ││ 02 ││ 03 ││ 04 ││ 05 ││ 06 │   thumbnails, kept ✓ / dropped ✕
  └────┘└────┘└────┘└────┘└────┘└────┘
  ┌───────────────────────────────────────────┐  Notes on clip 03
  │                                           │  ● 0:12–0:31 cut this out
  │                 the player                │  ● 1:40 end here
  │                                           │
  └───────────────────────────────────────────┘  [i] start  [o] end
   ▶ 0:42 / 2:58   ━━━━━━●━━━━━━━━━━━━━━━━━━━    Start here · End here
   timeline: segments as ticks, notes as pins     · Cut this out
   [ Keep ]  [ Drop ]                              [ Add a note ]
```

- Clicking a thumbnail loads that clip. ← and → move between clips, K
  keeps, D drops (`short_decide`), Space plays and pauses, i and o set a
  stretch, n adds a note at the playhead.
- Keys only act on the page that's showing. This fixes the old bug where
  i, o and n reached a hidden player.
- Pressing o before i says "Press i first" inline. The server isn't asked.
- Approve stays disabled until every clip is kept or dropped. Send back
  opens a sheet listing the notes that will go back, with one optional
  overall note (`redo`).
- After Approve, each kept clip gets a **Post** button (below).

### Posting a clip

A side panel, one per kept clip (`short_upload`, then the clip's upload
step):

- Title, description and tags come from the sheet (`sheet`, `round_text`).
  They're editable. A changed field goes back to your agent as a note,
  through Send back. "Approve and post" posts the sheet as it stands, and
  the panel says so while a field differs from the sheet.
- Thumbnail: a drop zone or file picker, checked at 1280×720, PNG or JPEG,
  under 2 MB, with the rule shown when a file fails.
- Visibility shows the niche's setting, private by default.
- "Approve and post" approves the upload step, which posts. A plain line
  under it says "YouTube allows about 6 uploads a day on a new API
  project." Progress comes from the upload job.
- Each clip's posted / failed state shows on its thumbnail.

### New video

One line saying what the video should be, a recording (dropped on the
window, chosen, or typed as a path), a length and a layout, then Make. Make
calls `make`, which starts a make job; the page then says the job started,
its folder, and links to Activity. With "Studio picks the look" off, the
page says so and offers to switch it on (`look_setting`). A refusal shows
under the form as a sentence.

The first time, the page also asks for the brand inline: a name, and
colours and a note on tone if wanted. `brand` saves it in Studio's own
`brand.json`, and `make` puts it into each video's brief. After that the
page shows it with Edit. While something typed there isn't saved, Make
waits.

Once a make ends, ready, failed or cancelled, a closed Run section under
its buttons shows the run from `run_report`: each step's time, agent runs,
tokens in and out and cost, then the total, and the time to the first mix,
the first frame and the finished video. A value the agent didn't report
says "not reported". The page scrolls to fit it.

### Watch

Once a make is ready, the page plays it in the shared player, with its
notes beside it. `n` pins a note where the video is (`i` and `o` mark a
stretch), the note says whether it's about the sound or the picture, and
Enter adds it. Fix notes hands every note not yet handed over to be fixed.
All of it goes through `make_notes`, which keeps the notes and each
hand-off, with its time, in Studio's own `notes/` folder, outside the
video's folder where the agent writes. Fix notes records the hand-off
only; making the video again from the notes is C5.

### Videos

The original pipeline, with the same features as the old Projects view.

- **List:** one card per project, showing its title, workflow, the step
  waiting for you (if any) and when it last changed. "New project folder"
  and "Add existing folder" use native folder pickers (`project_new`,
  `project_add`). Remove asks first.
- **Project page:** the steps as a vertical progress list on the left
  (status words from the Words table), and the selected step on the right:

```
  Script · version 2 · Waiting for you                 [Send back] [Approve]
  ┌──────────────────────────────────────────┐   Notes
  │ preview: text, image, PDF, audio, video  │   ● line 12 …
  └──────────────────────────────────────────┘   ✓ 0:04 …
  Files  script.md  script.pdf                     [ Add a note ]
```

- Shorts: Keep / Drop per short, then Post, the same as stream clips.
- Upload step: the same posting panel.
- "Your agent is working on it (claimed 4 min ago)" with an Unclaim button
  once the claim is 30 minutes old.

### Ideas (was Today)

- One card per niche: its last scan time, then its shortlist with title,
  source and why it's on the list. "Scan now" fetches the feeds only, and
  says so.
- "Make a video" on an item opens a sheet with a suggested folder and a
  picker, then `topic_pick`.
- Empty state: "Add a niche and its feeds in Settings to get ideas here."

### Activity (was Jobs)

- Running jobs on top with their kind, project and elapsed time, then
  finished jobs.
- Selecting a job shows its log in a monospace pane that follows new lines.
  Cancel asks first.
- While a stream is live, a banner says "Heavy jobs wait until the stream
  ends." and lists queued jobs as waiting.

### Compare

- Two made videos side by side as Video A and Video B, from `pairs next`.
  One plays at a time; the other waits behind its Watch button.
- Nothing shows which video each is until the choice: Better (A, B or
  Tie), Why and Your name, then Choose (`pairs choose`). Then it says
  which was which, and Next pair.
- Empty state: "Two made videos are needed to compare".

### Settings

Grouped sections in one scrolling page:

- **Stream:** clips folder (picker), clip keys (shown as ⌃⌥1 style chips,
  typed as `Control+Alt+1`, checked live with the macOS rule shown when a
  set is refused), padding seconds, transcription language and model,
  instructions for your agent, render backend (shown, not edited, W4).
- **OBS:** host is always 127.0.0.1, port shown, "Test connection". The
  password stays in OBS or the Keychain and is never shown.
- **YouTube:** channels, sign in (client file via picker), disconnect.
- **Ideas:** niches with their feeds (add, remove, settings), daily scan
  time.
- **Setup checklist:** reopens Welcome.

## Look (W3)

- Dark only. Backgrounds `#0F1012` (app), `#17181B` (panels) and `#1F2024`
  (raised). Text `#E8E8EA`, dimmed text `#9A9BA1`, borders `#2A2B30`.
- One accent, violet `#8B7CFF`, for primary buttons and selection. Status
  colours: live red `#FF4D4F`, ready green `#3DD68C` and warning amber
  `#F5A524`, used only for status.
- Type: SF Pro, loaded at runtime from `/System/Library/Fonts/`. It isn't
  bundled (licence). If it's missing, fall back to egui's default. Sizes:
  13 body, 15 section, 22 page title, 34 for the live timer. Monospace
  (SF Mono, same rule) for logs and times.
- 8 px grid, 8 px corner radius on panels and 6 px on buttons. No
  gradients, and one shadow on dialogs.
- Every page has an empty state that says what to do next, never a blank
  panel.
- Buttons have text labels. Icons are always paired with a label or a
  tooltip. Keyboard focus is visible.

All of this lives in one `theme.rs`. No page sets its own colours.

## Architecture

```
app/src/
  main.rs        arguments go to core as now; no arguments opens the window
  keys.rs        global clip keys, ported to the `global-hotkey` crate
  ui/
    mod.rs       App: sidebar, routing, the 2 s poll, toasts
    backend.rs   a thread per operation, running ops::dispatch off the UI thread
    theme.rs     colours, fonts, spacing
    welcome.rs  stream.rs  review.rs  post.rs  videos.rs
    ideas.rs    activity.rs  settings.rs
    timeline.rs  the strip shared by Review and Videos
  media/
    player.rs    AVFoundation playback into an egui texture
    pdf.rs       PDFKit pages rendered to images
```

- **Backend.** The UI calls `send(op, args, reply_to)`. Each call gets its
  own thread, which calls `ops::dispatch(..., Via::Window)`, sends the
  result back on a channel and calls `ctx.request_repaint()`. A slow op (a
  sign-in waiting on the browser) never freezes the window or holds up the
  poll. An op that panics comes back as an error. Replies are `serde_json::Value`, read
  into small structs where a page needs them. No second copy of core's
  types.
- **Polling.** `projects` and `jobs`, for the sidebar's counts, every 2 s.
  The poll is skipped only while the window is minimised, so it also runs
  while the window is hidden or covered. Pages add their own: `status` (or
  `stream_status` on the live page), and every 5 s on Activity.
  `stream_status` keeps running while the window is minimised, because the
  clip keys register and drop through it. No daemon and no file watching.
- **Video and audio.** egui has no player, so `media/player.rs` drives
  `AVPlayer` through the `objc2-av-foundation` crates (MIT/Apache).
  `AVPlayerItemVideoOutput` hands BGRA frames to an egui texture each
  repaint, and AVPlayer plays the sound and keeps the clock. That gives
  play, pause, exact seek, current time, duration and a first-frame
  thumbnail (`AVAssetImageGenerator`). Files macOS can't play still use the
  existing proxy copies. macOS only, like the Keychain code.
- **PDF.** `media/pdf.rs` renders pages with PDFKit (`objc2-pdf-kit`) into
  textures, in a scrolling column.
- **Images.** The `image` crate, through `egui_extras` loaders.
- **Text.** Plain text in a scrolling monospace view, the same as the old
  `<pre>`. Markdown rendering stays out until asked for.
- **File and folder pickers.** `rfd` (native NSOpenPanel). No more typed
  paths. A typed path is still accepted where the old window took one.
- **Global keys.** `global-hotkey` (the crate Tauri's plugin wraps,
  MIT/Apache), registered while a stream is live and dropped when it ends,
  with the same `[live] keys` parsing and the same Control-or-Command rule.
  Port `keys.rs`. Don't rewrite it.
- **Reading files.** The window reads only paths that come from a listed
  project's outputs or the user's own picker, the same boundary the asset
  protocol scope gave.
- **Agent text.** Notes, suggestions and feed items are shown as plain
  text. egui doesn't render HTML, and no text from an agent or feed becomes
  a clickable link.

### New core operations

These are small, and in the ops table so the CLI and MCP get them too:

| Op | Args | Does |
|---|---|---|
| `obs_check` | — | Connects to OBS on 127.0.0.1 once. Says reachable or not, the port it tried, its version, and whether it's recording or streaming. Never returns the password. |
| `live_settings` | folder?, keys?, pad_seconds?, language?, model?, instructions? | Reads `[live]` from `config.toml`, or writes the fields given, after the same checks the keys get today. Its reply also names the render backend, read only. Replaces the window-only `keys::live_settings` command. |
| `project_remove` | project | Takes a folder off the list in `config.toml`. Touches nothing in the folder. Refused for the stream that's live. |

The plan added `project_remove`, the port and the backend's name: the
Videos page's Remove button, Welcome's OBS row and Settings' backend line
each need an operation behind them.

### Dependencies

Add `eframe` and `egui_extras` (egui's stable line), `global-hotkey`,
`rfd`, `image`, and `objc2` with `objc2-foundation`, `objc2-av-foundation`,
`objc2-core-media`, `objc2-core-video` and `objc2-pdf-kit`. Dev-only:
`egui_kittest`. All MIT or Apache-2.0. Remove `tauri`,
`tauri-plugin-global-shortcut` and `tauri-build`.

### Packaging

Tauri made the `.app`. Replace it with `scripts/bundle.sh`, which runs
`cargo build --release` and writes `mockingbird-studio.app` with an
`Info.plist` and the icon from `app/icons/`. No signing (that's the owner's
call later).

## Testing

- **Core:** `obs_check` against the fake OBS server the M6-2 tests already
  use. `live_settings` round-trips `config.toml`.
- **UI:** `egui_kittest` drives pages headless. It finds widgets by label,
  clicks and types, against a temp `MOCKINGBIRD_STUDIO_HOME` with synthetic
  projects. Each page gets one test that walks its main path (for example:
  plan → Go live → Clip 3 min → mark row shown). These run in CI with no
  GPU.
- **Screenshots for PRs:** kittest snapshot images rendered locally
  (`cargo test -p mockingbird-studio --features snapshots`), attached to the
  PR as before. Not run in CI, since macOS runners may lack Metal.
- **Player:** one `#[ignore]` test that plays a synthetic 3 s ffmpeg clip,
  seeks to 2.0 s and reads a frame. It runs locally. The PR gives CPU use
  for 1080p30 playback (target under 25% of one core on Apple Silicon).
- **Unchanged:** `app/tests/*` run the binary's CLI, so they don't change.

## Build order

Each row is one issue and one PR. Since M7-9, no arguments opens the egui
window, and `window` is no longer a command.

| # | Task | Difficulty | After | Files (about) |
|---|---|---|---|---|
| M7-0 | Doc PR: this file, the AGENTS.md and DESIGN.md rule changes | easy | — | 4 |
| M7-1 | Shell: eframe behind `window`, theme, sidebar, backend thread, poll, toasts, empty pages, kittest harness | hard | M7-0 | ~10 |
| M7-2 | Player and PDF: `media/`, with the measured CPU in the PR | hard | M7-1 | ~4 |
| M7-3 | `obs_check` and `live_settings` ops, Settings page, Welcome checklist | medium | M7-1 | ~8 |
| M7-4 | Stream page, plan and live states, keys ported to `global-hotkey`, LIVE pill | medium | M7-3 | ~5 |
| M7-5 | After-stream tracker, Review page, shared timeline | medium | M7-2, M7-4 | ~5 |
| M7-6 | Posting panel (clips and shorts) | medium | M7-5 | ~3 |
| M7-7 | Videos: list, project page, step previews, notes | medium | M7-5 | ~4 |
| M7-8 | Ideas and Activity pages | easy | M7-1 | ~3 |
| M7-9 | Flip the default to the new window. Delete Tauri, `ui/`, `tauri.conf.json`, `capabilities/`, `gen/`, `build.rs`. Add `scripts/bundle.sh`. Update the README. | easy | all | ~20 |

These can run at the same time because they touch different files: M7-2
with M7-3, and M7-8 with anything after M7-1. Everything else runs in
order.

[PLAN.md](./PLAN.md#m7-the-window-rebuilt-in-rust) splits rows 3, 4, 5 and
7 in two, adds M7-10 (a fix in core the rewrite doesn't make) and rates
M7-8 medium. Where this table and PLAN.md differ, follow PLAN.md.

## Done means

- Someone who has never seen the app opens it and, without docs, can say
  what it's for and get to "Go live". The owner checks this.
- Every action the old window had exists in the new one. M7-9 lists them in
  its PR as a table: old control → new control.
- No HTML, CSS or JavaScript in the repo, and no `tauri` in `Cargo.lock`.
- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and
  `cargo test` pass.

## Left out on purpose

- A light theme (W3).
- Editing a clip's cuts in the window. A note is still a request to the
  agent, as in LIVE.md.
- Markdown rendering, waveforms and multi-track timelines.
- Cloud backend setup screens (W4, #79, #80).
- Windows and Linux. AVFoundation, PDFKit and the Keychain are macOS only,
  as before.
- Code signing and notarisation.
