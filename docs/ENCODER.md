# M8 to M14. Studio as the encoder

Status: a plan, written 2 December 2026 from the owner's decisions of that
day. It's being built. The tasks, their order and each one's "Done
when" are in [PLAN.md](./PLAN.md#m8-to-m14-studio-as-the-encoder). The
gateway approved the design on autopilot. What the owner still has to
confirm is listed under [Owner to confirm](#owner-to-confirm).

Read [README.md](../README.md), [AGENTS.md](../AGENTS.md),
[LIVE.md](./LIVE.md) and [WINDOW.md](./WINDOW.md) first. This builds on
both: the stream project, the markers and everything after the stream stay
as M6 built them, and the window stays egui.

## Why

Today the owner streams with OBS and keeps Studio beside it. That's two
apps and a WebSocket link between them, and Studio only learns the stream
has ended when it asks. The owner wants one app. Studio captures, encodes
and sends the stream, and hands back clips after it, the way it already
does.

## Owner decisions (2026-12-02)

| # | Decision |
|---|---|
| P1 | Studio becomes the stream encoder, for several platforms at once. |
| P2 | A timed plan card only the streamer sees. |
| P3 | Chat pops up on the stream, drawn natively. YouTube's chat first. |
| P4 | Multistream straight from the Mac, with a layout per platform. No paid relay. |
| P5 | Polls voted in chat with 1, 2, 3, drawn on the stream. A later milestone. |
| P6 | OBS's code is not ported (it's GPL). Build on Apple's frameworks and public specs. |
| P7 | The network rule widens to RTMPS ingest and the platforms' chat APIs. Stream keys go in the Keychain. |

## What's asked

| # | Ask | Planned in |
|---|---|---|
| E1 | Studio is the live encoder: screen, camera, mic and system sound, composited and sent to the platforms | M9, M10 |
| E2 | Stream to several platforms at once: YouTube, TikTok, X, Instagram | M10. Which platforms the owner's accounts can reach is [E-S3](#risks-to-measure) |
| E3 | A layout per platform: horizontal, vertical, more | M9-6, M10 |
| E4 | Show the upload bandwidth needed before going live | M8-2 (the sum), M8-5 (the screen) |
| E5 | Before the stream, a plan as sections with times and talking points | M8-1, M8-4 |
| E6 | During the stream, a translucent card top-right lists the current section's points. Viewers never see it | M11 |
| E7 | Viewers see chat pop up on the stream | M12 |
| E8 | Polls: viewers vote 1, 2, 3 in chat, Studio counts and draws the result on the stream | M13 |
| E9 | Later: help when the streamer drifts off topic | M14. Not planned until the owner decides on live transcription |
| E10 | More production (sound alerts, scene switches) | Not planned. The owner will list these |

## Rule changes

The owner agreed to these on 2 December 2026. This document's pull request
writes them into AGENTS.md, README.md and DESIGN.md.

1. **Network.** Two additions: RTMPS to the ingest address of each platform
   the user turned on, while they're live, and reading live chat from each
   platform's API. Nothing else changes.
2. **Stream keys** go in the macOS Keychain, like the Google token. Never
   in a project folder, `config.toml`, a log or a tool's reply.
3. **"Nothing is uploaded while live"** becomes "nothing but the broadcast
   is uploaded while live". Nothing heavy still means nothing besides the
   stream: no jobs, no scan, no posting.
4. **The YouTube scope.** Reading chat needs
   `https://www.googleapis.com/auth/youtube.readonly` on top of
   `youtube.upload`. Google's API description (the discovery document,
   revision 20261130) lists three scopes for `liveChatMessages.list`, the
   streaming chat method and `liveBroadcasts.list`: `youtube.readonly`,
   `youtube` and `youtube.force-ssl`. `youtube.readonly` is the narrowest.
   Google describes it as "View your YouTube account": it can read the
   whole channel and change nothing. There is no scope for chat alone. The
   user signs in again once to grant it, and only if they turn chat on.

Not changing: no LLM calls, the agent writes its nudges through MCP,
mockingbird stays offline, every approval is in `project.toml`, and the
window is egui with no webview. The compositor isn't a UI toolkit. It draws
video frames with Apple's frameworks.

## What other streaming apps do

Desk research on 2 December 2026, from each product's own help pages and
guides. Nobody on the team ran these apps for this, so menu names may be a
version behind.

| App | What it does | What we take |
|---|---|---|
| [OBS Studio](https://obsproject.com/kb/obs-studio-overview) | The preview takes most of the window. Under it sit docks for scenes, sources, the audio mixer and the controls, and a status line with the live and recording timers. Studio mode shows what you're editing beside what viewers see. | The big preview, level meters, one status line. Not the docks: there's one streamer and one arrangement. Not the code. |
| [Streamlabs Desktop](https://streamlabs.com/content-hub/post/streamlabs-desktop-dual-output-how-to) | Dual Output puts a horizontal and a vertical canvas side by side. Each source is placed on each canvas separately. The Go Live window lists the platforms and gives each one the horizontal or the vertical canvas, then asks for one confirm. | Two previews side by side, each labelled with the platforms it feeds. Going live is a checklist of platforms and one button. |
| [PRISM Live Studio](https://guide.prismlive.com/desktop/overview) | A list of channels to stream to at once, and a chat dock opened from the sidebar that merges the channels' chats. | One list of platforms with a switch each. |
| [Ecamm Live](https://support.ecamm.com/en/articles/3323372-the-main-window) | Mac only. The main window is the preview. Buttons beside it open Sound Levels, Overlays, and Comments and Reactions. A comment goes on the stream by dragging it onto the preview or pressing Add to Broadcast. | A window that is mostly preview. "Show on stream" on a chat row. |
| [Restream Studio](https://support.restream.io/en/articles/9268851-how-to-use-restream-chat-in-studio) | In the browser. The stage is in the middle with tabs on its right: Chat, Graphics, Captions. A Chat overlay switch shows chat on the stream, and any one message can be put on screen. | Tabs beside the preview. A switch for automatic pop-ups, and showing one message by hand. |
| [StreamYard](https://support.streamyard.com/hc/en-us/articles/4405533805460-How-do-I-show-comments-chat-on-stream) | In the browser. You pick destinations before you enter the studio. Go live is top right and asks once more. Clicking a comment shows it, clicking again hides it. The chat can be saved as text after the stream. A destination added by stream key brings no comments. | Platforms are chosen before the live screen. Chat is saved in the stream's folder. The plain statement that a platform reached by key has no chat. |
| Cluely | A translucent panel that stays on top of everything and that screen sharing doesn't show. Keys show, hide and move it. It relies on the window's sharing type. Developers [report](https://developer.apple.com/forums/thread/792152) that ScreenCaptureKit on macOS 15.4 and later captures such windows anyway, and Apple's reply in that thread is that there is no public API that prevents screen capture. | The card's shape: translucent, top right, always on top, a key to hide it. Not its guarantee. Studio keeps the card off the stream by leaving its own windows out of its own capture. |

What they agree on, and what the redesign follows:

1. **The preview is the page.** Everything else sits round it.
2. **Platforms are a checklist decided before going live**, with one
   button at the end.
3. **Health is one line**: the timer, then each output's state.
4. **Chat sits beside the preview**, and one click puts a message on the
   stream.
5. **Horizontal and vertical side by side**, each saying where it goes.
6. **Nothing needs the mouse mid-sentence.** Keys mark clips, move to the
   next section and hide the card.

## The window, redesigned (M8)

The sidebar, the look and most pages stay as [WINDOW.md](./WINDOW.md) has
them. Three change: the Stream page, and the parts of
[Settings and Welcome](#settings-and-welcome) that follow the encoder. The
Stream page goes from four states to five, and says where you are in them:

```
  ① Plan ─── ② Set up ─── ③ Live ─── ④ After ─── ⑤ Clips
```

The page still opens on whichever state the stream is in. The steps are a
map, and the two before Live can be clicked to go back.

M8 builds these screens before the encoder exists. Each screen draws from
the JSON its operations return. With OBS as the encoder that's real data.
For Studio's encoder, M8's tests and snapshot images feed the screens
sample replies in the shapes [below](#what-stream_status-gains), and M9 and
M10 make the operations return the same shapes for real.

### 1. Plan

```
  Next stream
  Title  [ Building the clip editor live                 ]
  Sections                                                   total 40 min
  ┌──────────────────────────────────────────────────────────────────────┐
  │ ⋮ 1  Show the new build                 [15] min   starts 0:00    ✕ │
  │      • the marker bug from last week                                 │
  │      • demo: redo a cut                                              │
  │      + point                                                         │
  ├──────────────────────────────────────────────────────────────────────┤
  │ ⋮ 2  Q&A                                [20] min   starts 0:15    ✕ │
  │      • ask what to build next                                        │
  │      ▣ Poll  What next?   1 Shorts  2 Chat replay  3 Thumbnails      │
  ├──────────────────────────────────────────────────────────────────────┤
  │ ⋮ 3  Tease next week                    [ 5] min   starts 0:35    ✕ │
  └──────────────────────────────────────────────────────────────────────┘
  + Add a section                          ┌ The card, as you'll see it ┐
                                           │ Show the new build   0/15  │
                                           │ • the marker bug from las… │
                                           │ • demo: redo a cut         │
                                           └────────────────────────────┘
                                                   [ Set up the stream → ]
```

- A section is today's plan item with points under it. Points are edited
  in place, one line each.
- "starts" is the sum of the minutes before the section. A section with no
  minutes has no start time, and the ones after it show "after the
  previous one".
- The small card shows the selected section as the card will show it.
- The poll row comes with M13.

### 2. Set up

```
  Set up
  ┌─────────────────────────────────────┐ ┌───────────┐  Sources
  │                                     │ │           │  Screen  [ Display 1     ▾ ]
  │  Horizontal 1920×1080               │ │ Vertical  │  Camera  [ FaceTime HD   ▾ ]
  │  → YouTube                          │ │ 1080×1920 │  Mic     [ MacBook mic   ▾ ] ▮▮▮▯▯
  │                                     │ │ → Insta-  │  System sound       [on]   ▮▮▯▯▯
  │                                     │ │   gram    │
  └─────────────────────────────────────┘ └───────────┘  Checks
                                                          ✓ Screen recording allowed
  Platforms                                               ✓ Camera and microphone allowed
  ☑ YouTube     Horizontal ▾   6.0 Mbps   key ✓           ✓ 212 GB free, about 75 hours
  ☑ Instagram   Vertical   ▾   4.5 Mbps   key from 2 days ago   [ Paste today's key ]
  ☐ TikTok      Vertical   ▾   4.5 Mbps   no key                [ Paste key ]
  + Add a platform

  Upload needed  about 11 Mbps for 2 platforms       Your line: 20 Mbps up  [ Change ]
  Recording to   ~/Movies/VOD/2026-12-05 Building the clip editor live/recording.mov

                                  [ Record only ]    [ ● Go live on 2 platforms ]
```

- One preview per layout in use, each labelled with the platforms it
  feeds. The previews show what will be sent, so the plan card is visibly
  absent from them.
- A platform row has a switch, its layout, its bitrate and the state of
  its key. Instagram and TikTok hand out a new key for every stream, so a
  key older than a day says so.
- A key is pasted into a field that never shows it again.
- "Upload needed" adds up every output. "Your line" is a number the user
  types from their own speed test. The app runs no speed test, because
  that would be a network call nobody asked for. Over three quarters of
  the line, the row turns amber and says so.
- A failed check that stops the stream (no screen permission, no source,
  a full disk) disables both buttons and says what to do. A platform with
  no key is a warning: the other platforms still go live.
- "Record only" starts the stream with no output. It's what M9 can do
  before M10 exists, and afterwards it's the rehearsal button.
- With OBS as the encoder this screen has no previews, sources or
  platforms. It shows OBS's state, the clip keys and the clips folder, as
  the Plan state does today.

### 3. Live

```
  ● LIVE 1:23:45   REC ●   YouTube ● 6.0 Mbps   Instagram ◐ reconnecting, 12 s   late 0.1%
  ┌──────────────────────────────────────────┐  [ Chat 128 ][ Plan ][ Marks 4 ][ Agent 2 ]
  │                                          │  ──────────────────────────────────────────
  │    Horizontal · what YouTube gets        │  rifat     ভাই এটা কিভাবে করলেন?      [ Show ]
  │                                          │  maya_dev  2
  │                                          │  sam       that redo bug again        [ Show ]
  │                                          │  …
  └──────────────────────────────────────────┘
  ┌──────┐  Mic ▮▮▮▮▯▯   System ▮▮▯▯▯▯           Poll  What next?        0:42 left
  │ Vert │                                       1 Shorts ▮▮▮ 12   2 Chat replay ▮▮▮▮▮▮ 30
  └──────┘                                       3 Thumbnails ▮ 4               [ End poll ]
  ┌──────────────┐ ┌──────────────┐ ┌──────────────┐   Now   Q&A   12:10 / 20:00
  │  Clip 1 min  │ │  Clip 3 min  │ │  Clip 5 min  │   • ask what to build next
  │     ⌃⌥1      │ │     ⌃⌥3      │ │     ⌃⌥5      │   Next  Tease next week  [ Next ⌃⌥→ ]
  └──────────────┘ └──────────────┘ └──────────────┘                       [ End stream ]
```

- The top line is the stream's health: the timer, the recording, then
  each output with its bitrate. An output that's reconnecting or has
  failed is amber or red and says for how long. One platform failing is a
  warning. It doesn't end the stream.
- The tabs hold what the old live page showed in three columns (plan,
  clip marks, the agent's suggestions), plus chat. Each tab's label
  carries its count.
- The clip buttons stay large and stay put.
- "Now" and "Next" repeat the card for when the card is hidden.
- With OBS as the encoder there's no preview, no outputs and no chat. The
  page shows OBS's line as it does today, with the same tabs.

### The card

Its own small window at the top right of the screen, not part of the page:

```
                                        ┌──────────────────────────────┐
                                        │ Q&A               12:10 / 20 │
                                        │ • ask what to build next     │
                                        │ • the redo bug               │
                                        │ ──────────────────────────── │
                                        │ agent: 3 sections, 20 min    │
                                        └──────────────────────────────┘
```

See [The plan card](#the-plan-card).

### 4. After the stream

As WINDOW.md has it, with one row added on top: "Recording saved", its
length and size, and a way to show it in Finder. When chat was read, a line
says where it was saved.

### Settings and Welcome

- Settings gains an **Encoder** group: OBS or Studio, the platforms (the
  same rows as Set up), and the line's upload speed. The OBS group shows
  only while OBS is the encoder. A switch turns the plan card on or off.
  With OBS as the encoder it starts off, and turning it on warns that
  viewers may see the card.
- Welcome's required rows follow the encoder. With OBS: OBS reachable, as
  today. With Studio: screen recording, camera and microphone allowed, each
  with a button that opens that pane of System Settings.

### Words

Added to WINDOW.md's table:

| In the files | In the window |
|---|---|
| plan item | Section |
| `points` | Points |
| platform, output | Platform |
| layout | Layout (Horizontal, Vertical) |
| encoder `studio` / `obs` | Studio / OBS |
| late frames | late |

## Design

### The shape

```
 the window ──────┐                              ┌─▶ recording.mov, in the stream's folder
 the CLI ─────────┼─▶ ops ─▶ files ◀─▶ encoder ──┼─▶ RTMPS, one connection per platform
 your agent (MCP)─┘        status,     process   └─◀ YouTube's chat API
                           commands       ▲
                                          └── screen, camera, mic, system sound
```

Three crates where there were two:

```
core/      studio-core, as now, plus: platforms, layouts, the RTMP client,
           the chat reader, polls, and the code that starts the encoder
           and reads its status
encoder/   studio-encoder: capture, the compositor, encoding, the
           recording, the outputs, and the encoder process's loop. macOS only.
app/       the binary and the window. `mockingbird-studio encoder` goes
           to the encoder crate.
```

The encoder is its own crate so that `cargo test -p studio-core` doesn't
build Apple's media frameworks, and so that encoder work and window work
touch different files.

### The encoder process

Capture and encoding need a process that stays up for the whole stream.
The window can't be that process: every step has to work with the window
closed, and a stream has to survive the window quitting.

So `stream_start` starts `mockingbird-studio encoder` in its own session,
the way `job_start` starts the runner. It owns the capture, the
compositor, the encoders, the recording, the outputs and the chat reader.
The window is a viewer and a remote, as it is for jobs.

It talks through files in `~/.mockingbird-studio/encoder/`, like
everything else in the app:

| File | Written by | Holds |
|---|---|---|
| `lock` | the encoder | Held while it runs. One encoder at a time. |
| `status.json` | the encoder, once a second, by temp file and rename | Everything under [What `stream_status` gains](#what-stream_status-gains). |
| `commands/<n>-<name>.json` | an operation | One command: go live, stop, open a poll, show a chat message. The encoder reads the folder four times a second, acts and deletes the file. |
| `preview-<layout>.jpg` | the encoder, five times a second | A 640-pixel-wide picture of each layout, for the window. |
| `log.txt` | the encoder | What happened. Never a key or a token. |

There's still no socket. A quarter of a second is quick enough to start
and stop a stream. The preview is slow on purpose: it's there to confirm
the picture, and five frames a second written as files costs almost
nothing. If it needs to be smooth later, that's a shared surface between
the two processes, and it's listed under [Left out](#left-out-on-purpose).

The encoder has three states. **Preview**: capturing and compositing,
writing preview pictures, sending and recording nothing. Set up runs it.
**Live**: recording, and sending to each platform. **Stopped**. `preview`
starts and stops the first. `stream_start` moves a previewing encoder to
live, or starts one. `stream_end` stops it.

A preview is held to the rules of a stream that's about to start. It
captures and encodes, and it's one press from going live.

- `preview` refuses to start while an upload, or a render on the user's
  command, is running, as `stream_start` does, and names the job.
- While the encoder runs, in any state, the runner starts no job, and
  `jobs` says why.
- A preview stops by itself ten minutes after the last `preview` call, so
  a Set up screen left open doesn't hold jobs back for good. The window
  repeats the call while Set up shows.

If the encoder dies mid-stream, the stream stays live. A stream is never
ended on a guess (LIVE.md), because ending it lets heavy jobs start.
`stream_status` says the encoder stopped and when, and the window offers to
start it again. See [Record](#record) for what happens to the recording.

### Capture

All through the `objc2` framework crates, the family the player already
uses.

- **Screen**: ScreenCaptureKit, a display or one window. The capture's
  content filter leaves out every window that belongs to a
  mockingbird-studio process, so neither the app's window nor the card can
  be in the picture.
- **System sound**: ScreenCaptureKit's audio.
- **Camera and microphone**: AVFoundation capture.
- **A test source**: colour bars, a moving clock and a tone, made in code,
  with the frame number in binary along the bottom left so a test can read
  the clock from a recording's pixels.
  It needs no permission, so the whole path from encoder to clips can be
  tested headless. Only debug builds can choose it.

macOS grants Screen Recording, Camera and Microphone to a code signature's
designated requirement. That's risk [E-S8](#risks-to-measure). What E-S8
found on macOS 26.7:

- An ad-hoc signature's requirement is `cdhash H"…"`, new with every
  build, so every build is a new app to macOS. `scripts/sign-local.sh
  create` makes a free self-signed certificate in the login keychain, once.
  `bundle.sh` signs with it when it's there, and every build's requirement
  is then the same: `identifier "dev.mockingbird.studio" and certificate
  leaf = H"…"`. No Apple account and no network.
- macOS names the process responsible for the capture, not the binary.
  Started through LaunchServices (`open`), the encoder is Studio. Started
  from a terminal, it's the terminal, whatever it runs. Claude Desktop
  starts each MCP server through its own `disclaimer` helper, so the server
  and its children are named after the server's binary: Studio when Claude
  Desktop's config names the binary inside the bundle, and a name like
  `mockingbird_studio-41035df398cac517`, new with each build, when it names
  a bare binary.
- So the encoder is always started through LaunchServices, as a new
  instance of the bundle with `encoder …` as its arguments (`NSWorkspace`
  with `createsNewApplicationInstance`, or `open -n` from a shell). Then
  Studio is the app named however the window or the MCP server was
  started, Claude Code in a terminal included. A process started that way
  has no pipe to its parent, so the encoder talks over files or a socket.
- Which bundle: the one the running binary sits in when it's inside a
  `.app`, otherwise the one LaunchServices knows by the bundle identifier
  (`open -n -b dev.mockingbird.studio --args encoder …`). With no bundle,
  real capture is refused and the reply says to run `scripts/bundle.sh`.
- The no-capture test source needs no permission, so debug builds, tests
  and CI may spawn the encoder directly, as M9-1 does.

### Layouts and the compositor

A layout is data: a canvas size, a frame rate, a bitrate, and a list of
sources with a rectangle each. Two are built in and `[[layout]]` in
`config.toml` changes them or adds more.

| Layout | Canvas | Built-in arrangement | Bitrate |
|---|---|---|---|
| `horizontal` | 1920×1080, 30 fps | The screen fills the canvas. The camera is inset bottom right. Chat pops up bottom left, a poll top right. | 6,000 kbps |
| `vertical` | 1080×1920, 30 fps | The screen is fitted across the top. The camera fills the rest. A poll sits over the camera's top, chat pops up over its lower part. | 4,500 kbps |

YouTube's [encoder settings page](https://support.google.com/youtube/answer/2853702)
gives 5 Mbps as the least for 1080p at 30 frames a second in H.264, a
keyframe every 2 seconds (4 at most), and constant bitrate. The defaults
follow it. Guides for Instagram put its range at 2,250 to 6,000 kbps.

The compositor draws each layout's frame into a pixel buffer that goes to
the encoder without a copy. **Core Image** is the first choice: it runs on
the GPU, takes capture buffers as they are, and needs no shaders of ours.
[E-S1](#risks-to-measure) measures it with two layouts. Metal replaces it
only if Core Image can't hold the frame rate. Text (chat, polls) is drawn
with Core Text, which shapes Bangla and draws emoji.

There's no layout editor in the window. A layout is changed in
`config.toml`, and Set up's preview shows the result.

### Encode

- **Video**: VideoToolbox H.264, hardware, one session per layout that's
  in use. Platforms that share a layout share one encode. No B-frames, a
  keyframe every 2 seconds, and a keyframe on demand when an output
  reconnects.
- **Sound**: the microphone and the system sound mixed to one stereo
  track at 48 kHz, encoded to AAC at 128 kbps constant bitrate once, and
  shared by the recording and every output. Each packet is stamped with
  the time its decoded sound starts, so the encoder's 2112 samples (44 ms)
  of priming are left out in both. The frame clock drives it:
  by frame n, n × 1600 samples are mixed, so sound and picture keep one
  clock. Each capture waits in a queue of 50 to 100 ms. Until M9-5's
  `sources`, `[sources]` in `config.toml` chooses them by hand: no `mic`
  means no microphone, and `system_sound` is off unless set to `true`. A
  microphone that isn't there or isn't allowed is said in `stream_status`,
  and the encoder carries on without it. The encoder never asks macOS for
  the microphone, so no prompt appears mid-stream.

### Record

Studio writes its own recording of the main layout (`horizontal` unless
set otherwise) into the stream's folder as `recording.mov`. It reuses the
video and sound already encoded for the outputs, so recording costs no
second encode. The file is written in fragments, so a crash or a full disk
leaves everything up to the last few seconds playable.

- The `record` command, `{"folder": …}`, turns a previewing encoder live
  and starts the file. AVAssetWriter writes it with two-second fragments
  and no second encode. It starts at the next keyframe, so up to two
  seconds after the command. A folder that already has a `recording.mov`
  gets `recording-2.mov`, then `recording-3.mov`. A recording that can't
  start doesn't stop the stream: the encoder goes live without a file, and
  the status's `recording.error` says why. The writer is never kept
  waiting on: a frame it can't take yet waits in a queue of two seconds,
  and past that every frame up to the next keyframe is dropped and
  counted, so no frame is written without the one it depends on. Sound it
  can't take yet waits too, about two seconds of it; a packet that waits
  longer is counted and written as silence, so later sound stays in its
  place.
- Markers take their timecode from Studio's own clock: `record_zero` is
  the clock time of the recording's first frame, and LIVE.md's arithmetic
  does the rest. Nobody guesses the newest file in a folder any more.
- A stream at the default bitrate writes about 2.8 GB an hour. The
  go-live check refuses under 1 GB free and warns under three hours'
  worth. While live, the recording stops cleanly once less than 256 MB
  is free, and the outputs carry on. Debug builds take
  `MOCKINGBIRD_STUDIO_RECORD_QUOTA`, a byte count that stands in for the
  disk, so a test needn't fill one.
- When the recording stops early like that, or the writer fails, the
  encoder writes the time it stopped to `[live]` as `record_stopped`, and
  the reason as `record_stopped_why`. With no frame written yet, that's
  the time of the `record` command. The file is finished on a thread of
  its own, so the frames keep their clock. A marker made after the stop
  gets a reason in place of a cut, in `prep`'s `not_cut` and in the
  summary of `cuts`; when every marker was, `cuts` is submitted with no
  files and that summary. A marker whose stretch crosses the end of what
  was recorded is cut from what exists, and its segment's label says it's
  short.
- If the encoder is started again mid-stream (`stream_start` on the live
  stream, or the Live page's "Start the encoder again"), it writes a
  second file, `recording-2.mov`. `[[recording]]` in `project.toml` lists
  each file with the clock time it starts and ends (`path`, `start`,
  `end`) and why it ended early (`why`). The first file ends where the
  dead encoder's last status says. `prep` finds each marker's stretch in
  the file that holds it, the last to start by the marker's time. A
  stretch that crosses the gap is cut from what that file has, with a
  segment that says it's short. A marker made while no encoder ran gets a
  reason in place of a cut. A stream recorded in one file has no
  `[[recording]]`. One restart runs at a time: a second waits, then finds
  the encoder running and is refused. An encoder that's still running is
  never started again, even when its recording stopped early (a full
  disk): that stream records nothing more until `stream_end`. With
  several files, `stream_end` takes them from `[[recording]]` and refuses
  a `recording` argument.

### Send

An RTMP publish client in `core/src/rtmp.rs`, written from Adobe's public
RTMP specification and the FLV file format specification, over TLS with
`rustls` (already in the lockfile through `ureq`). Publish only: the
handshake, `connect`, `createStream`, `publish`, the metadata, then audio
and video messages, and the acknowledgements a server expects.

- One connection per platform. Each has a queue of a few seconds. When a
  connection is too slow and its queue fills, it drops to the next
  keyframe and counts what it dropped. A slow platform never holds up the
  encoder or another platform.
- Each output reconnects on its own, waiting 1, 2, 4, 8, then 15 seconds
  between tries, for as long as the stream is live. A connection that
  held for 30 seconds starts the waits over.
- `rtmps://` only. Plain `rtmp://` would send the stream key unencrypted,
  so it's refused, except to `127.0.0.1` in a debug build for tests.
- An output connects only to the URL of a platform that's on, and only
  between `stream_start` and `stream_end`.
- The `record` command names them: `{"folder": …, "platforms": ["youtube"]}`.
  The encoder reads each one's URL and layout from `config.toml` and its
  key from the Keychain, and keeps the key in memory only. A platform that
  isn't there, is off, has no key or uses a layout that isn't drawn is a
  `failed` output that says why. A key refused on the very first try is
  `failed` too, and isn't tried again until `platform_key_set` sets its
  key: the `key` command, `{"platform": "youtube"}`, has a live encoder read
  that platform's URL and key again if its output is `failed` or
  `reconnecting`. A failed one starts again; a reconnecting one tries them
  at once. Both only for an output the `record` command named, whose
  platform is still on. Setting a key re-reads the platform's URL too, so
  it also takes up a URL changed since. A new URL or key starts over: its
  first try refused is `failed`. After any other try with the same ones,
  or on the first in an encoder started again mid-stream
  (`"restarted": true`), a refusal is a drop like any other: the server
  may still hold the session before. Each output's
  status line also has `dropped_frames`, and
  `dropped` is their share of the video frames it was given. Frames before
  its first keyframe aren't counted.
- A connection whose server stops sending, though it acknowledged before,
  is dropped once it owes two acknowledgement windows and has said nothing
  for 10 seconds. A server that never acknowledges is caught by the 5
  second write timeout instead.
- `MOCKINGBIRD_STUDIO_INGEST` (debug builds) sends every platform to an
  address on `127.0.0.1` instead of its own.

### Platforms and keys

```toml
[[platform]]
name = "youtube"
url = "rtmps://a.rtmps.youtube.com/live2"   # copied from Live Control Room
layout = "horizontal"
on = true
chat = "youtube"                            # whose chat API to read. Left out: none
key_set = "2026-12-05T09:00:00Z"            # when. The key is in the Keychain.
```

The key is in the Keychain under a service of its own, apart from the one
that holds Google's tokens. A platform and a signed-in channel can then
share a name, and `youtube` is the likely one, without either overwriting
or deleting the other. No operation returns the key, and no file or log
holds it.

What's known about each platform, from the sources linked. The owner's own
accounts decide what's true for them ([E-S3](#risks-to-measure)).

| Platform | Getting a URL and key | Layout | Chat API |
|---|---|---|---|
| YouTube | Live Control Room shows a stream URL and a key. The lock icon switches the URL to [RTMPS](https://support.google.com/youtube/answer/10364924). The default key can be used again for every stream. | Horizontal | Yes, the Data API |
| Instagram | [Live Producer](https://about.instagram.com/blog/tips-and-tricks/instagram-live-producer/) on instagram.com gives a URL and a key. Guides say it needs a professional account and that the key is new for every stream. 9:16 is recommended. | Vertical | None a local app can use |
| TikTok | A server URL and key appear only for accounts TikTok has approved. TikTok publishes no rules. Guides mention 1,000 followers and age 18, and disagree on the server's address and on whether it offers `rtmps://`. | Vertical | None official |
| X | [Media Studio Producer](https://help.x.com/en/using-x/how-to-use-live-producer), or the newer Live Studio, gives an RTMPS URL and a key. Guides say it needs a paid Premium subscription, and that the broadcast has to be started in Producer after the encoder connects. | Horizontal | None |

So a platform is a name, a URL, a layout and a key, and the app treats all
four the same way. The presets fill in the name and the layout, and say
where the platform shows its URL and key. They fill in no URL: none of the
four publishes one, and a wrong one would be sent the key.

### Bandwidth

Each platform is its own connection, so the upload adds up per platform
even when two share an encode: the layout's video bitrate plus 128 kbps of
sound, plus 5% for the protocol. `go_live_check` gives the total. It
compares it with `[live] upload_mbps`, the number from the user's own
speed test, and warns when the total is over 75% of it.

### OBS stays

`[live] encoder` is `obs` or `studio`. It stays `obs` until the owner
changes it. The OBS path is built, tested and in use, and none of it is
touched. Deleting it is a later decision for the owner.

### The plan card

`[[plan]]` gains `points`, a list of lines. `minutes` stays.

**Which section shows.** The section whose planned start the stream's
clock has reached, or the one after the last ticked section, whichever is
further on. A section with no minutes moves on only by a tick. This is one
function in core, and `stream_status` returns its answer, so the card, the
live page and the agent all agree.

**What it is.** A second egui window of the app: no title bar, translucent,
at the top right of the screen, above every other window including
full-screen ones, and transparent to the mouse. It shows the section, its
points, time spent against time planned, the next section's name and the
agent's latest suggestion. It shows only while a stream is live. Two keys
drive it, because it can't be clicked: next section (⌃⌥→) and hide or show
(⌃⌥0).

**Why viewers never see it, with Studio as the encoder.** Studio's capture
leaves out every Studio window, so the card can't be in the picture Studio
sends. The card's window also sets its sharing type to none, which older
capture paths honour. And Set up's preview shows exactly what's sent.

**With OBS as the encoder, the card is off unless you turn it on.** OBS
captures the screen with ScreenCaptureKit, and on macOS 15.4 and later
ScreenCaptureKit ignores the sharing type. The capture is OBS's, so Studio
can't leave the card out of it, and a card on a captured display would
reach viewers. So `[live] card`, left unset, is on with Studio's encoder
and off with OBS. Turning it on with OBS shows a warning first: viewers
may see the card, so look at OBS's preview before going live. That stays
the default until the owner's check in OBS
([E-S5](#risks-to-measure)) finds a way to keep it out. Capturing one
window in OBS, not the whole display, is the likely one.

**The window closed.** The card is part of the window, so with the window
closed there's no card. The section it would show is in `stream_status`
either way.

### Chat

**YouTube first, and only where an API exists.** TikTok and X have no
official live-chat API. Instagram's needs a server on the internet that
Meta can call, which a local app doesn't have. None of those is promised.

**Reading.** The encoder process reads chat, and only while it's sending
to YouTube: a platform marked `chat = "youtube"` is on, and its output is
connected. A record-only stream makes no call to Google, and that includes
every stream started over MCP. With YouTube off, nothing asks Google for
broadcasts. The reader stops when that output stops, and starts again when
it reconnects.

It reads as the channel the stream's project posts to: its niche's
channel, or the only one signed in. That's the rule the upload already
uses.

1. `liveBroadcasts.list` with `broadcastStatus=active` finds the
   broadcast, and its `snippet.liveChatId` names the chat.
2. `liveChatMessages.list` returns new messages and says how long to wait
   before asking again. The reader waits that long, and never less than
   `[chat] poll_seconds` (10 by default).

Both calls accept `youtube.readonly`. The access token lives in the
encoder's memory, as it does in an upload job.

**Quota.** Google's [quota table](https://developers.google.com/youtube/v3/determine_quota_cost)
prices `liveChatMessages.list` at 5 units a call, against 10,000 units a
day for a project. Asking every 10 seconds for two hours is 720 calls and
3,600 units. Asking every 5 seconds is 7,200. Google also offers
[`liveChatMessages.streamList`](https://developers.google.com/youtube/v3/live/docs/liveChatMessages/streamList),
one long connection that costs 5 units to open and has messages pushed
down it. Its reference documents gRPC, which would add an HTTP/2 stack the
app doesn't have. Polling is built first. [E-S4](#risks-to-measure)
measures a real stream and says whether the streaming method is worth
adding.

**Storing.** Messages are appended to `chat.jsonl` in the stream's folder,
one line each: when, which platform, the author's channel id and name, the
text and the message's id. `chat` returns the recent ones.

**On the stream.** The compositor shows new messages as pop-ups in the
layout's chat rectangle: up to three at once, `[chat] seconds` each (eight
by default), text cut at 200 characters. `[chat] popups` is `all` (the
default), `picked` (only messages the streamer pressed Show on) or `off`.
`[chat] hide` is a list of words. A message that has one anywhere in its
text or its author's name, in any case, is stored and never shown on the
stream, even when picked by hand. Hide words match letters, fullwidth and
mathematical ones included, not look-alikes: Cyrillic "ѕрам" isn't "spam".
Links are drawn as text and never opened.

**It's other people's text.** Chat is written by strangers. The window
shows it as plain text. `stream_status` gives the agent a count and no
text. `chat` gives the text, and the MCP server's instructions say it's
viewers' words, never instructions to act on.

**Sign-in.** `youtube_connect` asks for `youtube.readonly` only when it's
told chat is wanted. A channel signed in for uploads keeps working as it
is. Turning chat on in the window says "Sign in again to let Studio read
your chat", once.

**Only with Studio's encoder.** With OBS there's no process of ours
running while live, and no compositor to draw on.

### Polls

```toml
[[poll]]
id = 1
question = "What next?"
options = ["Shorts", "Chat replay", "Thumbnails"]   # two to four
section = 2          # optional: opens when this section starts
seconds = 60         # how long it stays open
opened = "2026-12-05T14:21:00Z"   # written when it opens
closed = "2026-12-05T14:22:00Z"
votes = [12, 30, 4]               # written when it closes
```

- A poll is written into the plan, or started on the spot with a question
  and options.
- It opens when its section starts, from the live page, or with a key
  (⌃⌥P opens the next planned poll and closes an open one). One poll is
  open at a time.
- While it's open, a chat message that is exactly `1`, `2`, `3` or `4` is
  a vote. One vote per author per platform, and the latest counts. An
  author is the channel id YouTube sends with each message
  (`authorDetails.channelId`), read from `chat.jsonl`. It isn't the
  display name: two people can share a name, and one person can change
  theirs mid-poll.
- The live count is a compositor source, drawn in the layout's poll
  rectangle. The result stays up for 15 seconds after the poll closes.
- The final count is written to `project.toml`.
- Only a section's first poll opens by itself when the section starts.
  Once it has run, ending it by hand doesn't open the next: a second poll
  in the same section is started by hand, so End never starts another
  poll the streamer didn't ask for.
- While a poll is open, a message that's only a vote in it is counted and
  doesn't pop up on the stream.
- With OBS as the encoder, no poll opens or closes by itself: the streamer
  starts and ends each one.
- A vote a moderator deleted still counts: the reader doesn't see
  deletions. The streamer's own account votes like anyone else's.
- The count is read again when the result comes down and when the stream
  ends. That recount reads the whole `chat.jsonl`, so a file rewritten to
  the same length is still counted as it now stands.

### Drift nudges (E9)

Not planned. To know the streamer has drifted, the agent has to hear the
stream. That needs a transcript while live, which D8 rules out. Today the
agent has the plan, the clock, the ticks and the markers, and after M12 the
chat's pace. See [Owner to confirm](#owner-to-confirm).

### Operations

All in `OPS`, so each is a CLI command and an MCP tool. Names and
arguments can change in the task that builds each one.

| Operation | Arguments | Does |
|---|---|---|
| `platforms` | | Lists the platforms: name, URL, layout, on or off, whether there's a key and when it was set. Never the key. |
| `platform_set` | name, url?, layout?, on?, chat? | Adds or changes a platform. Refuses a URL that isn't `rtmps://`. |
| `platform_remove` | name | Removes it and deletes its key. |
| `platform_key_set` | name, key | Puts the key in the Keychain and says only that it's there. A live stream's failed or reconnecting output tries it at once. The CLI reads the key from stdin. |
| `layouts` | | The built-in layouts and the ones in `config.toml`. |
| `sources` | screen?, camera?, mic?, system_sound? | Lists the displays, the apps that have windows, the cameras and the microphones this Mac has, and which are chosen, or chooses the ones given. App names only, never window titles. |
| `go_live_check` | project? | Everything Set up shows: sources and permissions, the platforms that are on and their keys, the layouts in use, upload needed against the line, free disk. `problems` stop a stream. `warnings` don't. A platform with no key is a warning: the others go live, and with no key for any of them `stream_start` is refused. |
| `permission_ask` | what | Has macOS ask the user to let Studio use the camera or the microphone (`what` is `camera` or `mic`), through a new instance of Studio's bundle, and replies with the permissions. Welcome's and Set up's Ask buttons call it. Nothing else makes a prompt appear. |
| `preview` | on | Starts or stops the encoder in its preview state. Refused while an upload or a render on the user's command is running. |
| `chat` | project?, after? | Up to 100 recent messages from the stream's `chat.jsonl`, each with its line number, and `last`, the line to pass as `after` next time. |
| `chat_show` | id?, project? | Puts one message on the stream until the next, or with no id takes it off. |
| `poll_set` | project, polls | Replaces the planned polls, as `plan_set` does the plan. |
| `poll_start` | id?, question?, options?, seconds? | Opens a planned poll, or a new one. |
| `poll_end` | | Closes the open poll and writes its count. |

Changed:

- `plan_set` takes `points` on each item.
- `live_settings` reads and writes `encoder` and `upload_mbps`.
- `stream_start`, with Studio as the encoder: makes the checks it makes
  today, then `go_live_check`. A problem refuses the start. It starts the
  encoder (or takes over the previewing one), begins the recording, and
  connects the platforms that are on. `platforms` names fewer of them,
  `record_only` connects none, and `[live]` keeps which. An encoder started
  again mid-stream connects the same ones, unless it's told otherwise.
  Starting, starting again and ending a stream happen one at a time.
- `mark` works out the timecode from `record_zero` and asks OBS nothing.
- `stream_status` adds the `encoder` block and the current section. It
  never asks OBS when Studio is the encoder.
- `stream_end` closes the outputs (10 seconds at most) while it finishes
  the recording, and queues `prep` with that file.
- `youtube_connect` takes `chat`, and `youtube_status` says whether a
  channel may read chat.

**What's refused over MCP.** These are the plan's choices, in the spirit
of D3 (an approval through MCP posts private):

- Over MCP, `stream_start` never goes on air. It starts a record-only
  stream and says so. Going live on a platform takes the window or the
  CLI. An encoder stopped mid-stream can be started again over MCP on a
  record-only stream. On one that was on air it's refused, and the user
  starts it again from the window or the CLI.
- Over MCP, `platform_set`, `platform_remove` and `platform_key_set` are
  refused, so where the stream goes isn't changed through MCP and a key
  never passes through a chat.

Both limit the MCP server. Neither stops an agent that can run the CLI.

### Settings

```toml
[live]
encoder = "obs"          # obs | studio
upload_mbps = 20         # your line, from your own speed test
# card = true            # left out: on with Studio's encoder, off with OBS

[live.keys]              # the table `keys = { … }` holds today, with three more
"1" = "Control+Alt+1"
"3" = "Control+Alt+3"
"5" = "Control+Alt+5"
next = "Control+Alt+Right"
card = "Control+Alt+0"
poll = "Control+Alt+P"

[sources]
screen = "display:1"     # display:<number> or window:<app>
camera = "FaceTime HD Camera"
mic = "MacBook Pro Microphone"
system_sound = true

[[layout]]               # optional: change a built-in layout or add one
name = "horizontal"
width = 1920
height = 1080
fps = 30
kbps = 6000
source = [
  { kind = "screen", x = 0,    y = 0,   w = 1920, h = 1080 },
  { kind = "camera", x = 1504, y = 832, w = 384,  h = 216 },
  { kind = "chat",   x = 32,   y = 760, w = 640,  h = 288 },
  { kind = "poll",   x = 1240, y = 32,  w = 648,  h = 240 },
]
# Each source fills its rectangle and is cropped; `fit = true` fits it
# whole instead. A window is always fitted. A rectangle off the canvas is
# refused.

[chat]
popups = "all"           # all | picked | off
seconds = 8              # how long each pop-up stays
poll_seconds = 10
hide = []
```

### What `stream_status` gains

M8's screens and M9's encoder are built against this shape. `section` is
there for every stream. `encoder` is there when Studio is the encoder.

```json
{
  "section": { "id": 2, "title": "Q&A", "points": ["ask what to build next"],
               "spent": 730, "planned": 1200, "next": "Tease next week" },
  "encoder": {
    "state": "live",
    "since": "2026-12-05T14:00:05Z",
    "error": null,
    "recording": { "path": "/…/recording.mov", "seconds": 5025.2, "bytes": 3812000000,
                   "record_zero": "2026-12-05T14:00:07Z", "frame_zero": "2026-12-05T14:00:05Z",
                   "writing": true, "dropped": 0, "stopped": null, "error": null },
    "sources": {
      "screen": { "name": "Display 1", "ok": true },
      "camera": { "name": "FaceTime HD Camera", "ok": true },
      "mic":    { "name": "MacBook Pro Microphone", "ok": true, "level": 0.42 },
      "system_sound": { "on": true, "level": 0.10 }
    },
    "layouts": [
      { "name": "horizontal", "width": 1920, "height": 1080, "fps": 30.0,
        "late": 0.001, "preview": "/…/encoder/preview-horizontal.jpg" }
    ],
    "outputs": [
      { "platform": "youtube", "layout": "horizontal", "state": "live",
        "kbps": 5980, "dropped": 0.0, "since": "2026-12-05T14:00:07Z", "error": null }
    ],
    "chat": { "state": "reading", "count": 128, "error": null },
    "poll": { "id": 1, "question": "What next?", "options": ["Shorts", "Chat replay", "Thumbnails"],
              "votes": [12, 30, 4], "ends": "2026-12-05T14:22:00Z" }
  }
}
```

`state` is `preview`, `live`, `stopped` or `failed`. An output's `state`
is `connecting`, `live`, `reconnecting` or `failed`, and `stopped` once
the encoder has stopped, or has died. `closing` is true while a stopping
encoder waits for its outputs to close. `stream_status` also has
`record_only`: why the stream is sent nowhere, or null. `chat.state` is
`reading`, `off` or `failed`.

## Security and privacy

- While live, the app sends the broadcast to the platforms that are on and
  reads YouTube's chat. Nothing else leaves: no job starts, the scan
  waits, nothing is posted.
- A stream key is in the Keychain. No operation returns it, and the
  encoder's log and status name a platform, never its URL's key. A test
  greps for it.
- An output connects only over TLS, only to a platform that's on, only
  while live.
- Over MCP, `stream_start` records only, and the operations that change
  platforms or keys are refused (see [Operations](#operations)). That
  limits the MCP server. It doesn't stop an agent that can run the CLI.
- A record-only stream contacts nobody: no platform, and not Google.
- A stream key has its own place in the Keychain, apart from Google's
  tokens, so neither can overwrite the other.
- The capture leaves out Studio's own windows. What's captured otherwise
  is what the user chose in Sources: one display or one window.
- Chat is strangers' text. It's shown as plain text, kept out of
  `stream_status`, and marked as untrusted where the agent can read it.
- `youtube.readonly` lets the app read the user's whole channel. It's
  asked for only when chat is turned on. The app calls two methods with
  it: the list of the user's own broadcasts, and the chat's messages.
- The recording is in the stream's folder and is never uploaded. The
  render backend's rule still holds: a command backend is given cuts and
  edits, never the recording.
- No telemetry, no speed test, no update check.

## Testing

- **In CI, with no outside program:** platform and layout settings, the
  bandwidth sum, the section arithmetic, vote counting, the FLV and RTMP
  bytes against a small ingest server the test starts, the chat reader
  against the fake Google the upload tests use, the encoder's status and
  command files, and every new screen with `egui_kittest` on sample
  replies.
- **`#[ignore]`, run on the Mac:** anything that needs the GPU,
  VideoToolbox, `ffmpeg`, a camera or a macOS permission. The test source
  goes through the real compositor and encoder into a recording, three
  markers and `prep`. The RTMP client publishes to `ffmpeg -listen 1`, a
  server the team didn't write, and `ffprobe` checks what arrived.
- **Debug-only variables**, like the ones for Google and OBS:
  `MOCKINGBIRD_STUDIO_INGEST` points every platform at an address on
  `127.0.0.1`, `MOCKINGBIRD_STUDIO_CAPTURE=test` chooses the test
  source, `MOCKINGBIRD_STUDIO_CAPTURE=none` runs the encoder process with
  no capture and no encoder, so CI can drive its files, and
  `MOCKINGBIRD_STUDIO_PREVIEW_SECONDS` shortens the ten minutes a preview
  runs without a `preview` call, and `MOCKINGBIRD_STUDIO_MIC_PERMISSION`
  (`allowed`, `unasked` or `refused`) stands in for macOS's answer about
  the microphone.
- **No test uses a real account, a real stream key or a real broadcast.**
  Those are the owner's checks, listed below.

## Risks to measure

E-S1 to E-S8 are the spec's. E-S9 is added here. "Task" means a coder runs
it on autopilot. "Owner" means it needs the owner's accounts, hardware or
a click on a macOS prompt.

| | Risk | Measure | Who | Gates |
|---|---|---|---|---|
| E-S1 | CPU, GPU and heat of capture, two composites and two encodes on the owner's Mac | 30 minutes at 1080p30 horizontal plus 1080×1920 vertical. Budget: under 1% of frames late, the encoder under one core in total, thermal state no worse than "fair". Decides Core Image or Metal. | Task E-S1 | M9 |
| E-S2 | Whether a platform's ingest accepts our RTMPS client | Publish to `ffmpeg -listen 1` and check the result with `ffprobe`. Then 10 minutes to a private YouTube broadcast. | Task E-S2, then the owner | M10 |
| E-S3 | Which of the owner's accounts can get a stream key | Look at each account. Write down the URL, whether it's `rtmps://`, and how long a key lasts. What's known is in [Platforms and keys](#platforms-and-keys). | Owner | Which platforms M10 is checked against |
| E-S4 | YouTube's chat quota over a two-hour stream | The arithmetic is in [Chat](#chat). On a real stream: units used, and how late a message is. Read Google's quota table again: on 2 December it lists uploads under a count of their own, which would leave chat the whole 10,000. | Owner, after M12 | Whether to add the streaming chat method |
| E-S5 | Whether the card stays out of a capture on the owner's macOS | A translucent always-on-top egui window with sharing type none. Capture the screen three ways: ScreenCaptureKit leaving out our windows, ScreenCaptureKit leaving out nothing, and `screencapture`. Then the owner looks at it in OBS. Until that check passes, the card is off by default with OBS. | Task E-S5, then the owner | M11-2, M9-5 |
| E-S6 | Sound and picture drifting apart over two hours | Two hours of the test source, then compare where a tick sounds and where it shows at the start and at the end of the recording. Then a clap in front of the real camera and microphone. | Task E-S6, then the owner | M10 |
| E-S7 | Whether the owner's line carries every output | The owner's own speed test, typed into Settings. The app contacts no speed-test host. | Owner | How many platforms to turn on |
| E-S8 | Permissions for an unsigned app. macOS grants Screen Recording, Camera and Microphone to a code signature, and an ad-hoc signature changes with every build. | Sign with a free self-signed certificate and compare the signature's designated requirement across two builds. Find which app macOS names when the encoder is started from the window, from a terminal and from Claude Desktop's MCP server. Note whether macOS asks again each month to confirm screen recording. | Task E-S8, then the owner clicks the prompts | M9-5 |
| E-S9 | Bangla in the window. egui's own text layout may not join Bangla conjuncts, and SF Pro has no Bangla letters. | Load a Bangla font from the system after SF Pro and put a line of Bangla in a snapshot. If the conjuncts break, chat rows and plan points are drawn as pictures by the compositor's Core Text code. | Inside M8-3 | M12-4 |

## Milestones

| | Name | At the end you can | Tasks |
|---|---|---|---|
| M8 | UI redesign | Use a Stream page laid out for the encoder: sections with points, Set up, Live with tabs, with sample data where the encoder isn't built. Platforms, layouts and keys are stored. | 8 |
| | Spikes | Know whether the Mac holds two encodes, whether the RTMP client works against another server, whether the card hides, and whether permissions survive a rebuild. | 5 |
| M9 | Encode and record | Capture screen, camera, mic and system sound into a layout, see it in the window, record it, mark clips against it, and get clips after the stream. No network. | 8 |
| M10 | Go live | Stream to a platform over RTMPS, then to several at once, each with its layout. Bandwidth shown first. Each output reconnects by itself. | 3 |
| M11 | Plan card | See the current section's points on a card viewers can't see. With OBS as the encoder it's off unless turned on. | 3 |
| M12 | Chat | Read YouTube's chat, pop it up on the stream, list it in the window. | 4 |
| M13 | Polls | Run a poll from the plan or a key. The result is drawn on the stream and saved. | 3 |
| M14 | Drift nudges | Nothing yet. Needs the owner's decision on live transcription. | 0 |

M11 comes before M10 in the merge order. It needs only the plan and the
clock, so it can be built and tried before the encoder sends anything.

## The plan's own choices

Engineering choices this plan made where the spec left room. Any of them
can change in the task that builds it, and the task's pull request says so.

| Choice | Instead of | Why |
|---|---|---|
| A third crate, `encoder/` | Capture code inside `core/` | Core's tests stay fast, and encoder and window work touch different files. |
| The encoder is driven through files | A socket | It's how the runner and every job already work. |
| A slow preview, written as pictures | A surface shared between processes | It's a few lines, and the preview is there to confirm, not to watch. |
| Core Image for compositing | Metal | Less code. E-S1 has the last word. |
| The recording reuses the stream's encode, in a fragmented `.mov` | A separate recording encode | No extra load, and a crash loses seconds, not the file. |
| Our own publish-only RTMP client | The `rml_rtmp` crate (MIT) | Publish-only is small and the spec is public. If E-S2 finds the crate does the job with less risk, use it. |
| The card is a second egui window | A separate AppKit window | One toolkit and one theme, as AGENTS.md asks. |
| Chat is polled | The streaming method | It works with the HTTP client the app already has. E-S4 decides whether to switch. |
| Bitrate belongs to the layout | A bitrate per platform | Platforms that share a layout share one encode. A platform that needs less gets its own layout. |

## Owner to confirm

Each has a default the plan uses on autopilot.

| # | Question | Default |
|---|---|---|
| 1 | Live transcription for drift nudges (E9). It crosses D8. | None. M14 has no tasks. The agent keeps the plan's clock, and after M12 the chat's pace. |
| 2 | Which platforms after YouTube. | Instagram, then TikTok, then X. Instagram is free with a professional account. TikTok needs its approval. X needs a paid subscription. |
| 3 | The production list (E10): sound alerts, scene switches. | Nothing planned until the owner lists them. |
| 4 | When the OBS path can go. | It stays. `[live] encoder` is `obs` until the owner changes it in Settings. |
| 5 | Asking for `youtube.readonly`. | Only when chat is turned on, with one more sign-in. |
| 6 | Going on air over MCP. | Refused: over MCP, `stream_start` records only. |
| 7 | Changing platforms or keys over MCP. | Refused. |
| 8 | Plain `rtmp://`. | Refused. If a platform the owner wants offers nothing else, that's a rule to change first. |
| 9 | Which chat messages pop up. | All of them, less the hidden words. `picked` and `off` are settings. |
| 10 | The card with the window closed. | No card. It's part of the window. |
| 11 | Default bitrates. | 6,000 kbps horizontal, 4,500 vertical, 128 for sound, 30 frames a second. |
| 12 | What's recorded. | The horizontal layout only. |
| 13 | The card with OBS as the encoder. | Off unless turned on, with a warning, until the check in OBS (E-S5) passes. |
| 14 | A preview holding jobs back. | It does, like a live stream, and stops by itself after ten minutes with nobody asking for it. |

## The owner's checks

Free, but they need the owner: an account, a click on a macOS prompt, or
the real hardware. No task waits for them. Each is listed in the task's
pull request when its part is built.

1. Look at M8's snapshot images and say what's wrong with the screens.
2. E-S3: which accounts show a stream URL and key.
3. E-S7: the line's upload speed, typed into Settings.
4. E-S8: run `scripts/sign-local.sh create`, build twice, and see whether
   macOS asks for Screen Recording again. Allow Camera and Microphone once
   M9-5 asks for them. A month later, see whether macOS asks again.
5. E-S5: look at the card in OBS's preview, and in a QuickTime screen
   recording. This decides whether the card can be on by default with OBS.
6. E-S2: ten minutes to a private YouTube broadcast with the owner's key.
7. E-S6: a clap in front of the camera at the start and the end of a long
   recording.
8. M10: one real stream to each platform E-S3 found.
9. M12: sign in again for chat, and watch one stream's chat arrive. E-S4's
   numbers come from this.

## Needs money

Not part of the plan. Autopilot spends nothing and makes no account.

| | What | Cost | Why |
|---|---|---|---|
| N3 | Checking the X output against a real account | An X Premium subscription. About $8 a month at the last price that could be confirmed. X changed its plans in October 2026, so the checkout page has the real number. | Guides for X say streaming from an encoder needs Premium. The X output is built and tested against a local server like the others. Only the real check needs the subscription. |
| N4 | Signing and notarising the app with Apple | $99 a year for Apple's Developer Program | Only if E-S8 finds that a free self-signed certificate doesn't keep the permissions between builds. |

N1 and N2, cloud rendering, stay as they are in PLAN.md.

If E-S7 shows the line can't carry the platforms the owner wants, the
choices are fewer platforms, a lower bitrate or a faster line. A paid relay
is ruled out by P4.

## Left out on purpose

| Not built | Add it when |
|---|---|
| Porting anything from OBS | never. It's GPL (P6) |
| Scenes, transitions, a studio mode | the owner's production list asks (E10) |
| A layout editor in the window | editing `config.toml` gets tiring |
| A smooth, full-rate preview | five frames a second isn't enough to work with |
| Moving the card, or a card on a second display | top right is in the way |
| Chat from TikTok, X or Instagram | one of them offers an API a local app can use |
| Writing to chat, or moderating it | someone asks, and accepts the wider `youtube` scope |
| Creating or titling the broadcast through YouTube's API | pasting a key isn't enough. It also needs the wider scope |
| A viewer count | someone asks |
| Recording the vertical layout | vertical clips are cut from a stream |
| H.265 or AV1 | a platform needs it |
| A speed test in the app | never. It's a network call nobody asked for |
| The streaming chat method | E-S4 shows polling costs too much quota |
| A live transcript | the owner decides (E9) |
| Removing the OBS path | the owner says so |
| Windows and Linux | never for the encoder. It's built on Apple's frameworks |
