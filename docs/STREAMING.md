# Streaming with Studio

How to go live from Studio itself, without OBS. To stream with OBS, read
[OBS.md](./OBS.md). How the encoder works is in [ENCODER.md](https://github.com/NirjharBhattacharjee/mockingbird-studio/blob/main/docs/ENCODER.md).

Studio streams on macOS only. OBS stays the encoder until you change it.

## 1. Choose Studio as the encoder

In the window: **Settings → Encoder → Studio**. Or:

```sh
mockingbird-studio live-settings --folder "$HOME/Movies/VOD" --encoder studio
```

`--folder` is where new streams go, recording and all.

## 2. Let Studio capture

macOS asks for three permissions. Start Studio from its app, in
`/Applications`, so they're given to Studio and not to a terminal.

| Permission | Where |
|---|---|
| Screen Recording | System Settings → Privacy & Security → Screen Recording. Turn Studio on there. |
| Camera | Press **Ask for the camera** on Set up |
| Microphone | Press **Ask for the microphone** on Set up |

macOS asks for the camera and the microphone once each. After that, change
them in System Settings. Screen Recording is needed to stream. The camera
and the microphone aren't: without them Set up warns, and the stream goes on.

If you build the app yourself, run `scripts/sign-local.sh create` once
first. Without it macOS takes every build for a new app and forgets what you
allowed.

Then choose the screen, the camera, the microphone and the system sound on
**Set up**. The preview there is what's sent.

## 3. Add a platform

On Set up, press **+ Add a platform** and pick one. That fills in its name
and its layout, and says where the platform shows its URL and key. Paste the
URL, press **Add**, then paste the key into the platform's row and press
**Save key**.

Paste the URL the platform shows you. Studio fills none in, because no
platform publishes one address for everyone, and your key goes to whatever
address is there. It has to start with `rtmps://`. Plain `rtmp://` sends the
key unencrypted, so Studio refuses it.

| Platform | Where its URL and key are | Layout | What to know |
|---|---|---|---|
| YouTube | YouTube Studio → Create → Go live → Live Control Room → Stream. Click the lock by **Stream URL** to see the [RTMPS one](https://support.google.com/youtube/answer/10364924) | Horizontal | The key can be used again. Your channel has to be [verified](https://support.google.com/youtube/answer/2474026), and turning live on the first time can take 24 hours. A scheduled stream also waits for **Go live** in Live Control Room |
| Instagram | instagram.com → add a post → Live. [Live Producer](https://about.instagram.com/blog/tips-and-tricks/instagram-live-producer) shows both | Vertical | A new key every stream. Instagram says access is limited. Press **Go live** there once its preview shows, and **End live video** before you end the stream here |
| TikTok | TikTok shows a [server URL and a key](https://www.tiktok.com/live/creator-networks/en/blog/how-to-go-live-on-tiktok) to accounts it lets stream this way | Vertical | 18 or over, and a number of followers that depends on where you are. TikTok doesn't say whether its URL is `rtmps://`. If it isn't, Studio can't send there |
| X | Live Studio: make an RTMP source, then copy its RTMPS URL and key | Horizontal | You start the broadcast on X once Studio connects. X's help pages couldn't be read when this was written, so check there |

The key goes into your Mac's Keychain. Studio never shows it again, and never
writes it to a file or a log. From the command line it's read from what you
paste, so it isn't in your shell's history:

```sh
mockingbird-studio platform-set --name youtube --layout horizontal --url "rtmps://…"
mockingbird-studio platform-key-set --name youtube
```

An agent can't do this over MCP. Platforms and keys are yours to change.

## 4. Check the upload

Each platform is its own connection, so the upload adds up:

| Layout | Picture | Sound | With the protocol's 5% |
|---|---|---|---|
| Horizontal, 1920×1080 at 30 | 6.0 Mbps | 0.128 | about 6.4 Mbps a platform |
| Vertical, 1080×1920 at 30 | 4.5 Mbps | 0.128 | about 4.9 Mbps a platform |

Run a speed test of your own, and type its upload into **Your line** on Set
up. Studio runs none. Over three quarters of your line, Set up says so: use
fewer platforms, or lower the bitrate with a `[[layout]]` in
`~/.mockingbird-studio/config.toml`:

```toml
[[layout]]
name = "horizontal"
kbps = 4500
```

YouTube gives [5 Mbps as the least](https://support.google.com/youtube/answer/2853702)
for 1080p at 30 frames a second, and Instagram takes 2.25 to 6 Mbps. Studio
sends a keyframe every 2 seconds.

```sh
mockingbird-studio live-settings --upload-mbps 20
mockingbird-studio go-live-check
```

## 5. Go live

**Record only** sends nothing. Use it to rehearse.

**Go live on 2 platforms** sends to the platforms that are on and have a
key. The button counts those. One with no key is warned about first and shows
as failed while live. It goes on air if you paste its key then. Turn it off
to leave it out. Or:

```sh
mockingbird-studio project-new --dir "$HOME/Movies/VOD/2026-12-05" --title "5 December" --workflow live
mockingbird-studio stream-start --project "$HOME/Movies/VOD/2026-12-05"
mockingbird-studio stream-status
```

Over MCP a stream only ever records. Going on air takes the window or the
command line.

While live, the line at the top says how each platform is:

| It says | It means |
|---|---|
| `YouTube ● 6.0 Mbps` | Live, and what's being sent |
| `reconnecting, 12 s` | The connection dropped. Studio tries again after 1, 2, 4, 8, then every 15 seconds. The recording and the other platforms go on |
| `failed` | Nothing more is tried. Usually the platform refused the key, or there's none |

For a failed platform, paste a new key under the line and press **Save key**.
Studio tries it again at once. If a platform changes your key while it's
reconnecting, save the new one under **Settings**, **Platforms**, or with
`platform-key-set`: Studio tries it at once, and shows `failed` if the
platform refuses it. It does both only for a platform this stream was
started with and that's still on. A stream started with Record only goes
nowhere, whatever key you paste.

**End stream** closes every platform and finishes the recording:

```sh
mockingbird-studio stream-end --project "$HOME/Movies/VOD/2026-12-05"
```

## What viewers can't see

- **Studio's own windows**, the plan card included. Studio leaves them out of
  its capture. The preview on Set up shows exactly what's sent.
- **Anything you didn't choose**: one display or one window, and the camera.

Everything else on a display you share is in the picture, notifications
too. Share one window, or turn on a Focus, if that matters.

With OBS as the encoder the card isn't left out, so it's off unless you turn
it on.
