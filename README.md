# mockingbird-studio

Studio is the harness and the cloud layer for
[mockingbird](https://github.com/NirjharBhattacharjee/mockingbird).
mockingbird edits. Studio takes a recording and one line from you, then
plans a video, makes it, checks it and fixes it. A video can be any length
and layout, and you choose both. Heavy work may run in the cloud. Capture
and broadcast stay on your device. The desktop app is Rust and egui, and
there's no web app for the desktop.

The harness and the cloud layer aren't built yet. What's here today is a
local app that runs a video channel's pipeline, from a morning scan of the
news to a finished film and its shorts on your YouTube channel. You talk to
an agent (Claude Desktop is the one I use). The agent does the work through
mockingbird's tools and this app's. The app keeps the state, shows every
preview, holds the render jobs, and waits for your yes at each step.

Built so far: projects with a gate on each step, notes, and Approve or Redo,
from the window, the command line and the MCP server; render jobs that
outlive the chat; preview copies and a timeline; niches; the description and
thumbnail steps; the upload to YouTube after your yes; the morning scan;
workflow templates. What was built, and in what order, is in
[docs/](./docs/): the [PRD](./docs/PRD.md), the [design](./docs/DESIGN.md)
and the [tasks](./docs/PLAN.md).

Live streams: mark moments from OBS with a key while you're live, and find
them cut, edited and waiting for your yes after the stream. Your agent edits
them and renders them on this Mac, or through a command you set. The design
is in [docs/LIVE.md](./docs/LIVE.md), and setting up OBS is in
[docs/OBS.md](./docs/OBS.md). A cloud render command isn't built yet.

The app can be the stream's encoder too, in place of OBS. It captures the
screen, the camera and the sound, records them, sends the stream to several
platforms at once with a layout for each, and shows your plan on a card your
viewers can't see. How to set it up is in
[docs/STREAMING.md](./docs/STREAMING.md). It's been tested against servers
on this Mac, not yet on a real platform, so OBS stays the default. Chat
messages pop up on the stream, with words you list kept off it; that hasn't
been tried on a real platform yet either. The plan is in [docs/ENCODER.md](./docs/ENCODER.md).

The rest of this README is the first plan, written after doing the whole
pipeline by hand once, on 24 November 2026.

> The Claude Code plugin that used to live here moved into mockingbird's repo
> as [`plugin/`](https://github.com/NirjharBhattacharjee/mockingbird/tree/main/plugin).
> Install `mockingbird@mockingbird` from there.

## The pipeline, as it ran on 24 November

One 9-minute news explainer and five shorts, from an empty folder to
upload-ready files, took about eight hours (14:00 to 22:10) and eight Claude
Code sessions in tmux panes.

| # | Step | What it made | How | What I approved |
|---|---|---|---|---|
| 1 | Research | the day's AI stories, then every article on the one I picked | a small bot that reads RSS feeds (Hacker News, Google News, lab blogs, tech press), with a web page and an MCP tool, no API keys | the topic |
| 2 | Style study | how a reference channel writes and directs its videos | transcripts and frame sheets of its videos | |
| 3 | Script | 77 lines of narration with visual notes and sources, as a PDF | Claude, from the research and the style study | the script |
| 4 | Direction | the motion design: look, 3D world, shot list, source cards, a rights check for b-roll | Claude | |
| 5 | Voice | 8:58 of narration at −14 LUFS | Qwen3-TTS on the Mac, one line at a time, checked by Whisper and pitch | the voice (one built-in speaker, after rejecting a cloned one that drifted) |
| 6 | Look | two rounds of three mood boards, the second from my own reference images | mockingbird `look`, 9-second boards | one look |
| 7 | Sound | an original score in eight movements, 118 sound effects tied to words, a mix | a sampler over CC0 orchestral samples, licensed effects | the mix, by ear |
| 8 | Title and thumbnail | a title from 124 trending videos, a 1280×720 thumbnail | search, ImageMagick, a cutout | the title (the thumbnail is still waiting) |
| 9 | Assets | article screenshots, 18 public-domain and CC clips, photos, a credits file | yt-dlp, Wikimedia Commons, a screenshot tool | |
| 10 | Previews | low-resolution renders of every chapter, checked on contact sheets | mockingbird `motion`, shots written as code and timed to words in the narration | |
| 11 | Shorts | five 1080×1920 shorts, 41 to 59 s each | three panes in parallel, each from one hand-written brief | |
| 12 | Film | 9:12 at 1920×1080, ten 60-second chunks joined with the mix | mockingbird `motion`, about 5 minutes of rendering per minute of film | |
| 13 | Upload | captions (.srt with timing), chapters, description, sources, credits | Claude | |

Steps 5, 6, 7, 8 and 9 ran at the same time in different panes.

## What went wrong

The output was good. Getting there was a mess.

- **State lived in chat.** Three sessions ran out of context or were cleared
  mid-build. Each time the next one had to rebuild what was done from the
  folder and the old transcript. Decisions like "Look F" or "the Aiden voice"
  were only in memory notes.
- **Previews were everywhere.** QuickTime windows, Finder, PDFs, "play it for
  me". Some clips were VP9 and wouldn't open on a Mac at all. To see what
  another pane had made, I had to ask a third pane to find it.
- **Panes were coordinated by hand.** I wrote the shorts brief myself, gave
  each pane its folders, and checked on them one by one.
- **Renders died with their session.** A long `motion` render belongs to the
  session that started it. Clear the session and the job is gone.
- **Code was written per video.** The film's build script, caption maker, word
  timer and patches live in that video's folder. The next video starts from
  nothing.
- **Work was spread over four places.** The research bot, the TTS script, the
  channel folder with its sound library, and mockingbird.

## The app

```
 you ──chat──▶ Claude Desktop (or any MCP client)
                  │            │
                  │ MCP        │ MCP
                  ▼            ▼
          mockingbird-studio   mockingbird
          (state, previews,    (transcribe, look,
           jobs, approvals)     motion, render, measure)
                  │
                  ├──▶ the app window: every step, every preview, approve or redo
                  └──▶ YouTube: the film, its description and thumbnail, after your yes
```

**One folder per video, one layout.** `project.toml` records each step's
state, its files and who approved what, when. A new session asks the app
where things stand instead of reading transcripts.

**Steps are gates.** Research, script, voice, look, sound, assets, previews,
shorts, film, thumbnail, description, upload. A step that needs your yes
stops until it has one. You approve or ask for a redo, with a note, in the
app window. The agent picks up the note through the app's MCP tools.

**Previews in one place.** Audio players for voice and mix, the mood boards
side by side, contact sheets and MP4s for every render, the script with its
changes. Every clip is converted to something the window can play.

**The app owns the render queue.** It starts mockingbird renders itself, so
they keep going when a chat ends, and it can run two at a time.

**It posts to YouTube after your yes.** You sign in to your own Google
account once, and the token stays in the Keychain on your Mac. Every video
has a thumbnail step and a description step (title, description, tags,
chapters). The agent makes both and you approve them like anything else.
When you approve the upload step, the app uploads the film to your channel
with its description and thumbnail. Each niche says whether its videos go up
private, unlisted or public, and private is the default. Google keeps
uploads private until the API project you made has passed its audit, so
until then you press Publish in YouTube Studio yourself.

**The morning scan runs on its own.** At a time you set, the app pulls the
feeds and asks an agent from the command line (`claude -p` today, any CLI you
configure) for a short list of topics. You see the list when you open the
app.

**No model inside.** The app ships no model and no API key, and never calls
an LLM API. The agent is whatever MCP client you use, or a command-line
agent you configure, so nothing here is tied to Claude. The harness, when
it's built, starts that agent with a time limit and a Cancel, and gives it
only that video's folder and mockingbird's tools.

**Built in Rust.** One Mac app: an MCP server, a job runner and a native
window drawn with egui, with no webview or bundled browser.
`scripts/bundle.sh` builds it into `mockingbird-studio.app`. Voice, score
and research tools stay as they are and run as subprocesses.

## Try it

Needs a Rust toolchain on a Mac. Build once, then play both sides of the
loop: the command line is you, and `mockingbird-studio mcp` is what your
agent calls (see [docs/CLAUDE_DESKTOP.md](./docs/CLAUDE_DESKTOP.md)).

```sh
rm -rf /tmp/video /tmp/studio-home
cargo build --release
alias studio="$PWD/target/release/mockingbird-studio"
export MOCKINGBIRD_STUDIO_HOME=/tmp/studio-home   # keeps the try-out apart from your projects

studio project-new --dir /tmp/video --title Example
echo "a topic" > /tmp/video/research/topic.md
studio submit --project /tmp/video --step research --files research/topic.md
studio note-add --project /tmp/video --step research --text "name a second source"
studio redo --project /tmp/video --step research --note "one note"
studio notes --project /tmp/video          # what the agent reads
studio note-done --project /tmp/video --id 1 --reply "added"
studio submit --project /tmp/video --step research --files research/topic.md
studio approve --project /tmp/video --step research
grep -A5 decision /tmp/video/project.toml  # both decisions, with their times
studio                                     # the window: the same project, the same buttons
unset MOCKINGBIRD_STUDIO_HOME
```

The same steps run headless in `cargo test --test loop`, with the MCP server
as the agent.

## The scan's shortlist command

`mockingbird-studio scan` pulls each niche's feeds. Run from the command
line, or by the morning schedule, it can also give the new items to a
command you choose, which picks the topics. Set the command in
`~/.mockingbird-studio/config.toml`:

```toml
[scan]
command = ["claude", "-p", "--tools", "", "--strict-mcp-config"]
```

- The command runs exactly as written, with no shell.
- On stdin it gets a fixed instruction, the niche's name, and the new items
  as a JSON list of `{link, feed, title, published}`.
- The items are text from other people's websites, so give the command no
  tools. In the example, `--tools ""` turns off Claude Code's built-in tools
  and `--strict-mcp-config` loads no MCP servers.
- On stdout it prints a JSON list of up to 20 topics, best first:
  `[{"title": "...", "why": "...", "items": ["<a link from the input>"]}]`.
  Text around the list is ignored. If any topic cites a link that wasn't in
  the input, or has a title over one line, the whole list is refused.
- It has 10 minutes and 1 MB of output. If it fails, the scan keeps its
  items and records why in `error`.
- A scan over MCP or from the window doesn't run the command. The agent
  ranks the items and saves them with `topics_set`.

## What it won't do

- Render video. mockingbird does that.
- Post anything without your yes. An upload starts only after you approve
  the upload step.
- Go online except for what you asked for: the feeds you listed, assets you
  approved for download, and the upload to your own channel that you
  approved. Live streams add two: OBS on this Mac, and the render backend
  you set, which is called only after a stream has ended. Studio's encoder
  adds two more, both only while you're live: the broadcast
  itself, sent over RTMPS to the platforms you turned on, and reading your
  stream's chat. The hosted service, if you turn it on, is contacted for the
  jobs you start. An agent command you configured, when the app starts it for
  the morning scan or for a video you asked for, may reach only the model
  service it's set up for.
- Charge for, cap or ask an account for anything the app does on your
  machine.
  The only sign-in there is to your own Google account, for posting, and for
  reading your own live chat if you turn that on. Everything else works
  without it. An optional hosted service may need an account, have limits or
  cost money. It isn't built.
- Ask for a licence key or send telemetry.
- Keep a stream key anywhere but the Keychain, or a cloud credential
  anywhere but the Keychain or your system's secret store.

## License

Studio is licensed under the GNU Affero General Public License, version 3
([LICENSE](./LICENSE), `AGPL-3.0-only`). Contributions are signed off under
the DCO. There's no CLA.

It used to be MIT. Everything published before the commit that added
[LICENSE-MIT](./LICENSE-MIT) was released under the MIT licence and stays
MIT. That file keeps the licence text and copyright notice for that code.

The bundle `scripts/bundle.sh` writes carries LICENSE, LICENSE-MIT and, in
`Contents/Resources`, the notices of the crates and fonts built into the app
(`THIRD-PARTY-NOTICES.txt` and `licenses/fonts/`). `scripts/notices.py`
writes them at bundle time and fails the bundle on a licence it doesn't know
as AGPL-compatible.

[mockingbird](https://github.com/NirjharBhattacharjee/mockingbird) is a
separate project and stays MIT.
