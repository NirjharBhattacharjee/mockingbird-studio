# Streaming with OBS

How to set up OBS, the keys and your agent for a live stream. What happens
and why is in [LIVE.md](./LIVE.md).

## 1. Turn on OBS's WebSocket server

obs-websocket has shipped inside OBS since version 28. The app uses it to
ask where the recording is and whether OBS is recording and streaming.

1. In OBS, open **Tools → WebSocket Server Settings**.
2. Tick **Enable WebSocket server**. Leave the port at 4455 unless
   something else uses it.
3. Tick **Enable Authentication** and set a password, or keep the one OBS
   made. Click **Apply**.

The app reads the port and the password from OBS's own settings file each
time it needs them:
`~/Library/Application Support/obs-studio/plugin_config/obs-websocket/config.json`.
It keeps no copy, and you don't type the password anywhere else.

Two things to know:

- **The server listens on every network interface**, not only this Mac.
  Anyone on your network can reach the port, so keep authentication on
  with a strong password. The app only ever connects to `127.0.0.1`.
- **Safe Mode turns it off.** If OBS crashed last time, it offers to start
  in Safe Mode, which runs without the WebSocket server. Start OBS normally
  before you go live, or the app can't reach it. Markers are still written,
  with the clock time only.

## 2. Record while you stream

The cuts come from OBS's recording, so it has to record the whole stream
into one file.

1. **Settings → Advanced → Automatically record when streaming**: tick it.
   `stream-start` also asks OBS to record if it isn't.
2. **Settings → Output → Recording** (Advanced output mode): leave
   **Automatic File Splitting** off. A recording split into files isn't
   handled.

## 3. A stream's project and the keys

Set where new streams go and what your agent should do with them, in
`~/.mockingbird-studio/config.toml`:

```toml
[live]
folder = "/Users/you/Movies/VOD"
instructions = "Cut with my live-clips skill. Long-form, plain clips."
```

Make a stream and start it, from the window or the command line:

```sh
mockingbird-studio project-new --dir "/Users/you/Movies/VOD/2026-12-01" --title "1 December" --workflow live
mockingbird-studio stream-start --project "/Users/you/Movies/VOD/2026-12-01"
```

While a stream is live, and the window is open, three keys mark the last 1,
3 or 5 minutes: **Control-Option-1**, **Control-Option-3** and
**Control-Option-5**. They work while OBS or a game has the focus. To change
them:

```toml
[live]
keys = { "1" = "Control+Alt+1", "3" = "Control+Alt+3", "5" = "Control+Alt+5" }
```

macOS refuses a key whose only modifiers are Option and Shift, so include
Control or Command.

## 4. A Stream Deck button

With the window closed, the same mark is one command. It finds the live
stream by itself:

```sh
/Applications/mockingbird-studio.app/Contents/MacOS/mockingbird-studio mark --minutes 3
```

A Stream Deck's **System → Open** action doesn't reliably pass
arguments, so make one small script per length and point the button at it.
For 3 minutes, save this as `~/bin/mark-3.command`:

```sh
#!/bin/sh
exec /Applications/mockingbird-studio.app/Contents/MacOS/mockingbird-studio mark --minutes 3
```

Make it runnable with `chmod +x ~/bin/mark-3.command`, then set the
button's **Open** to that file. Do the same for 1 and 5 minutes. Add
`--label "the demo worked"` to a script if you like. Any other launcher can
run the same scripts.

When you're done, stop the stream in OBS, then end it in the app:

```sh
mockingbird-studio stream-end --project "/Users/you/Movies/VOD/2026-12-01"
```

## 5. Keep your agent checking

Add the app's MCP server to Claude Code once:

```sh
claude mcp add mockingbird-studio -- /Applications/mockingbird-studio.app/Contents/MacOS/mockingbird-studio mcp
```

Before you go live, start Claude Code and type:

```
/loop 3m check the stream
```

Every 3 minutes it calls `stream_status`, writes a suggestion when there's
one worth making, and after the stream it edits and renders the clips. Each
check costs a little of your usage whether or not there's anything to say,
so stop the loop once the clips are submitted.

## 6. Bangla and other languages

After the stream, each cut is transcribed on this Mac. Whisper large-v3
garbles Bangla, so name the language and a model for it:

```toml
[live]
language = "bn"
model = "ggml-bn-tugstugi-medium.bin"
```

`model` is a Whisper model file in mockingbird's models folder,
`~/.mockingbird/models/`. `mockingbird models` lists the ones you have, and
`mockingbird models pull <name or URL>` fetches another. Leave both out to
use mockingbird's own settings.
