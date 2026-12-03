//! `mockingbird-studio encoder`: the encoder process (docs/ENCODER.md).
//! It holds core's encoder lock and keeps a steady clock: a frame every
//! thirtieth of a second, whether or not the source delivered a new one.
//! Each frame is drawn and encoded per layout. Five times a second it writes
//! a preview picture of each layout, four times a second it takes commands,
//! and once a second it writes its status, with a level for the microphone
//! and the system sound. The sound is mixed and encoded on the same clock
//! (sound.rs). The `record` command (`{"folder": …}`) makes it live: the
//! main layout and the sound go to `recording.mov` in that folder
//! (record.rs), and live chat is read on its own thread (core's chat.rs).
//! The `record` command's `platforms` are sent to as well, each on its own
//! connection (core's output.rs), and YouTube's chat is read while the
//! output that reads it is connected. While live, the `key` command
//! (`{"platform": …}`) has that platform's output try again, if it failed
//! or is reconnecting. While live, the stream's polls are counted and
//! drawn (polls.rs); the `poll` command has it look at them at once.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::process::ExitCode;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use image::ExtendedColorType;
use image::codecs::jpeg::JpegEncoder;
use jiff::Timestamp;
use objc2::rc::autoreleasepool;
use objc2_core_foundation::CFRetained;
use objc2_core_media::CMSampleBuffer;
use serde_json::{Value, json};
use studio_core::chat::{Chat, Popups};
use studio_core::output::{self, Output, Packet, Target};
use studio_core::platform::{self, Layout};
use studio_core::{encoder, sources};

use crate::Source;
use crate::camera::Camera;
use crate::encode::FPS;
use crate::pipeline::{PREVIEW_WIDTH, Picture, Pipeline};
use crate::polls::Polls;
use crate::popups::Drawer;
use crate::record::Recording;
use crate::send;
use crate::sound::{self, Mic, Sound};

const PICTURE_EVERY: u64 = FPS as u64 / 5;
const COMMANDS_EVERY: Duration = Duration::from_millis(250);
const STATUS_EVERY: Duration = Duration::from_secs(1);
/// How long the outputs are given to close. `stream_end` kills the encoder
/// after 30 seconds.
const CLOSE_WITHIN: Duration = Duration::from_secs(10);

pub fn run() -> ExitCode {
    studio_core::jobs::close_inherited();
    let _lock = match encoder::take_lock() {
        Ok(l) => l,
        Err(e) => {
            eprintln!("encoder: {e}");
            return ExitCode::FAILURE;
        }
    };
    eprintln!("encoder: started, pid {}", std::process::id());
    match serve() {
        Ok(true) => {
            eprintln!("encoder: stopped");
            ExitCode::SUCCESS
        }
        // Its last status and the log already say why.
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("encoder: {e}");
            let _ = encoder::write_status(json!({"state": "failed", "error": e}));
            ExitCode::FAILURE
        }
    }
}

/// What `config.toml`'s `[sources]` chooses: the screen, the camera, the
/// microphone and whether the system sound is on. With no microphone, why
/// not.
fn chosen() -> (sources::Chosen, String) {
    match studio_core::store::read_config() {
        Ok(c) => (
            sources::chosen(&c),
            "No microphone is chosen in config.toml's [sources].".into(),
        ),
        Err(e) => {
            let c = sources::chosen(&Default::default());
            (
                c,
                format!("config.toml can't be read, so no microphone is chosen: {e}"),
            )
        }
    }
}

/// The layouts to encode, the recorded one first. Without a readable
/// config.toml, or with a `[[layout]]` that isn't valid, only the built-in
/// recorded layout, and why: for the log and the status's `warning`.
fn layouts() -> (Vec<Layout>, Option<String>) {
    match studio_core::store::read_config().and_then(|c| platform::in_use(&c)) {
        Ok(l) => (l, None),
        Err(e) => {
            let why = format!(
                "Only the built-in {} layout is drawn: {e}",
                platform::RECORDED
            );
            eprintln!("encoder: {why}");
            let l = platform::in_use(&Default::default()).expect("the built-in layouts");
            (l, Some(why))
        }
    }
}

/// The sound failed mid-way: it's dropped, said in the status, and the
/// picture carries on.
fn lost_sound(heard: &mut Option<(Sound, Option<Mic>)>, sources: [&mut Value; 2], e: String) {
    eprintln!("encoder: the sound stopped: {e}");
    *heard = None;
    for s in sources {
        s["ok"] = json!(false);
        s["error"] = json!(format!("The sound stopped: {e}"));
    }
}

/// A flat grey that steps every picture: no capture, but a picture that
/// changes. A tenth of the real width, so a debug build's JPEG encoder
/// doesn't take a core.
fn stand_in(layout: &Layout, n: u64) -> Picture {
    let width = PREVIEW_WIDTH / 10;
    let height = (layout.height as usize * width / layout.width as usize) & !1;
    let grey = (n / PICTURE_EVERY * 16 % 256) as u8;
    Picture {
        layout: layout.name.clone(),
        width,
        height,
        rgba: vec![grey; width * height * 4],
    }
}

/// Writes a picture as JPEG through a temp file and a rename, so the
/// window never reads half of one. On the writer thread: the frame thread
/// only hands the bytes over.
fn write_picture(p: &Picture) -> Result<(), String> {
    let path = encoder::preview_path(&p.layout);
    let tmp = path.with_extension("jpg.tmp");
    let io = |e: std::io::Error| format!("can't write {}: {e}", path.display());
    let rgb: Vec<u8> = p
        .rgba
        .chunks_exact(4)
        .flat_map(|px| [px[0], px[1], px[2]])
        .collect();
    let mut out = BufWriter::new(File::create(&tmp).map_err(io)?);
    JpegEncoder::new_with_quality(&mut out, 80)
        .encode(
            &rgb,
            p.width as u32,
            p.height as u32,
            ExtendedColorType::Rgb8,
        )
        .map_err(|e| format!("can't write {}: {e}", path.display()))?;
    out.flush().map_err(io)?;
    drop(out);
    std::fs::rename(&tmp, &path).map_err(io)
}

/// Answers whether it ended well; its last status is written either way.
fn serve() -> Result<bool, String> {
    let mode = encoder::capture();

    // The sound: whatever can be had of it. A missing microphone or system
    // sound is said in the status, and the encoder carries on without it.
    let (chose, no_mic) = chosen();
    let (mic_name, system_on) = (chose.mic.clone(), chose.system_sound);
    let mut mic = json!({"name": mic_name, "ok": false, "level": 0.0, "error": null});
    let mut system = json!({"on": false, "level": 0.0, "error": null});
    let mut system_feed = None;
    let mut heard: Option<(Sound, Option<Mic>)> = match mode {
        "none" => {
            // Nothing is opened; only what would stop the microphone is said.
            let why = match &mic_name {
                None => no_mic,
                Some(_) => sound::mic_allowed().err().unwrap_or_else(|| {
                    "Nothing is captured (MOCKINGBIRD_STUDIO_CAPTURE=none).".into()
                }),
            };
            mic["error"] = json!(why);
            None
        }
        "test" => {
            mic = json!({"name": "the test source", "ok": true, "level": 0.0, "error": null});
            Some((Sound::test()?, None))
        }
        _ => {
            let feed = sound::feed();
            let opened = match &mic_name {
                None => Err(no_mic),
                Some(name) => Mic::start(name, feed.clone()),
            };
            match &opened {
                Ok(_) => mic["ok"] = json!(true),
                Err(e) => {
                    eprintln!("encoder: no microphone: {e}");
                    mic["error"] = json!(e);
                }
            }
            system_feed = system_on.then(sound::feed);
            system["on"] = json!(system_on);
            let s = Sound::captured(opened.is_ok().then_some(feed), system_feed.clone())?;
            Some((s, opened.ok()))
        }
    };

    let (layouts, layout_warning) = layouts();
    let mut feed = match mode {
        "none" => None,
        m => {
            let source = Source::start((m == "display").then_some(&*chose.screen), system_feed)?;
            if let Source::Screen(c, _) = &source
                && let Some(e) = &c.sound_error
            {
                eprintln!("encoder: {e}");
                system["on"] = json!(false);
                system["error"] = json!(e);
            }
            let window = m == "display" && chose.screen.starts_with("window:");
            let mut pipeline = Pipeline::new(layouts.clone(), window)?;
            // With a camera chosen, its kernels too, from the screen's frame.
            let with_camera = m == "display" && chose.camera.is_some();
            autoreleasepool(|_| {
                let f = source.frame(0);
                pipeline.warm(&f, with_camera.then_some(&*f))
            })?;
            Some((source, pipeline))
        }
    };
    let source_name = match &feed {
        Some((s, _)) => s.name(),
        None => "nothing (MOCKINGBIRD_STUDIO_CAPTURE=none)".into(),
    };
    // The camera, if one is chosen and can be had: without it the stream
    // carries on and the status says why.
    let mut camera_view = json!({"name": chose.camera, "ok": false, "error": null});
    let camera = match (&chose.camera, mode) {
        (None, _) => None,
        (Some(name), "display") => match Camera::start(name) {
            Ok(c) => {
                camera_view["ok"] = json!(true);
                Some(c)
            }
            Err(e) => {
                eprintln!("encoder: no camera: {e}");
                camera_view["error"] = json!(e);
                None
            }
        },
        (Some(_), _) => {
            camera_view["error"] = json!("The test source has no camera.");
            None
        }
    };
    eprintln!("encoder: previewing from {source_name}");

    // JPEGs are made off the frame thread. A picture is dropped rather
    // than queued when the writer is behind.
    let (pictures, inbox) = mpsc::sync_channel::<Picture>(2);
    let writer = std::thread::spawn(move || {
        for p in inbox {
            if let Err(e) = write_picture(&p) {
                eprintln!("encoder: {e}");
            }
        }
    });

    let since = Timestamp::now();
    let mut state = "preview";
    // The recording while live, or why it couldn't start.
    let mut recording: Option<Recording> = None;
    let mut record_error: Option<String> = None;
    let mut into: Option<(String, Timestamp)> = None;
    // Why nothing is sent, as the record command said.
    let mut record_only = Value::Null;
    // Live chat, read while the YouTube output is connected.
    let mut chat: Option<Chat> = None;
    // Its messages as pop-ups on the frames.
    let mut popups: Option<Drawer> = None;
    // Its polls, counted from that chat and drawn.
    let mut polls: Option<Polls> = None;
    // The outputs while live; the clock's seconds when it went live, which
    // their times count from; the sound's configuration; and which
    // layouts' outputs have been given their head.
    let mut outputs: Vec<Output> = vec![];
    let mut base = 0.0;
    let mut aac: Option<Vec<u8>> = None;
    let mut heads: Vec<Option<Vec<Packet>>> = vec![];
    // An output's target, read again off the frame thread: the
    // Keychain can keep its caller waiting.
    let (retry, retried) = mpsc::channel::<(String, Result<Target, String>)>();
    // Platforms whose key was set and is still to be read, and those whose
    // target is being read.
    let (mut rekeyed, mut reading): (Vec<String>, Vec<String>) = (vec![], vec![]);
    let mut until = Instant::now() + encoder::preview_for();
    let mut until_at = Timestamp::now() + encoder::preview_for();
    let status = |state: &str,
                  until_at: Option<Timestamp>,
                  fps: f64,
                  late: f64,
                  levels: [f32; 2],
                  mic: &Value,
                  system: &Value,
                  recording: Value|
     -> Value {
        let level = |v: &Value, l: f32| {
            let mut v = v.clone();
            v["level"] = json!((l * 100.0).round() / 100.0);
            v
        };
        let layouts: Vec<Value> = layouts
            .iter()
            .map(|l| {
                json!({
                    "name": l.name, "width": l.width, "height": l.height,
                    "fps": fps, "late": late,
                    "preview": encoder::preview_path(&l.name),
                })
            })
            .collect();
        json!({
            "state": state,
            "since": since,
            "until": until_at,
            "error": null,
            "warning": layout_warning,
            "sources": {
                "screen": {"name": source_name, "ok": true},
                "camera": camera_view,
                "mic": level(mic, levels[0]),
                "system_sound": level(system, levels[1]),
            },
            "layouts": layouts,
            "recording": recording,
        })
    };
    encoder::write_status(status(
        state,
        Some(until_at),
        0.0,
        0.0,
        [0.0; 2],
        &mic,
        &system,
        Value::Null,
    ))?;

    // The frame loop is the user-facing work: keep it on a performance core
    // and wake it on time, as macOS does for a player's frame thread.
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE, 0)
    };
    let slot = Duration::from_secs(1) / FPS as u32;
    let start = Instant::now();
    // Frame 0's clock time, for the recording's `record_zero`.
    let clock = Timestamp::now();
    // AAC packets out of the sound so far.
    let mut packets = 0u64;
    let (mut n, mut late, mut made) = (0u64, 0u64, 0u64);
    let (mut made_before, mut second) = (0u64, Instant::now());
    let (mut next_commands, mut next_status) = (start + COMMANDS_EVERY, start + STATUS_EVERY);
    let mut stop = false;
    while !stop {
        let due = start + slot * n as u32;
        let now = Instant::now();
        if now < due {
            std::thread::sleep(due - now);
            continue;
        }
        if now >= due + slot {
            // A whole slot behind: skip to the current one, and count it.
            let behind = ((now - due).as_nanos() / slot.as_nanos()) as u64;
            late += behind;
            n += behind;
        } else {
            let picture = n % PICTURE_EVERY == 0;
            match &mut feed {
                Some((source, pipeline)) => autoreleasepool(|_| -> Result<(), String> {
                    let kept = keep(pipeline, &outputs, &recording);
                    if let Some(drawn) = popups.as_ref().and_then(Drawer::latest) {
                        pipeline.set_chat(drawn);
                    }
                    if let Some(drawn) = polls.as_ref().and_then(Polls::latest) {
                        pipeline.set_poll(drawn);
                    }
                    let cam = camera
                        .as_ref()
                        .and_then(Camera::latest)
                        .map(|b| unsafe { objc2_core_image::CIImage::imageWithCVPixelBuffer(&b) });
                    if let Some((done, pics)) =
                        pipeline.frame(n, &source.frame(n), cam.as_deref(), picture)?
                    {
                        made += 1;
                        // Handed over a slot later than drawn: late after two.
                        if Instant::now() > start + slot * (done as u32 + 2) {
                            late += 1;
                        }
                        pics.into_iter().for_each(|p| drop(pictures.try_send(p)));
                    }
                    for (i, l) in pipeline.layouts.iter().enumerate() {
                        if !kept[i] {
                            continue;
                        }
                        let frames = pipeline.encoders[i].take();
                        if let Some(head) = heads.get_mut(i) {
                            send_video(l, &frames, &outputs, head, aac.as_deref(), base);
                        }
                        if i == 0
                            && let Some(r) = &mut recording
                            && r.writing()
                        {
                            r.video(frames);
                        }
                    }
                    Ok(())
                })?,
                None => {
                    made += 1;
                    if picture {
                        for l in &layouts {
                            let _ = pictures.try_send(stand_in(l, n));
                        }
                    }
                }
            }
            n += 1;
        }

        // Sound for every slot, skipped or not, to the recording and the
        // outputs.
        match heard.as_mut().map(|(s, _)| s.until(n)) {
            Some(Err(e)) => lost_sound(&mut heard, [&mut mic, &mut system], e),
            Some(Ok(out)) => {
                let to: &[Output] = if aac.is_some() { &outputs } else { &[] };
                record_sound(&mut recording, &mut packets, out, to, base)
            }
            None => {}
        }

        // On the wall clock, not frame numbers, which a late slot skips.
        let now = Instant::now();
        if now >= next_commands {
            next_commands = (next_commands + COMMANDS_EVERY).max(now);
            for (c, body) in encoder::take_commands() {
                match c.as_str() {
                    "preview" => {
                        until = now + encoder::preview_for();
                        until_at = Timestamp::now() + encoder::preview_for();
                    }
                    "record" if state == "live" => {
                        eprintln!("encoder: already live, so record is left alone")
                    }
                    "record" => {
                        let folder = body["folder"].as_str().unwrap_or_default();
                        let cookie = heard.as_ref().map(|(s, _)| s.aac.cookie());
                        // Live either way: a recording that can't start is
                        // said in the status, and the stream goes on.
                        state = "live";
                        into = Some((folder.to_string(), Timestamp::now()));
                        record_only = body["record_only"].clone();
                        let p = Polls::start(folder.as_ref(), &layouts);
                        if feed.is_some() {
                            let settings = || {
                                let c = studio_core::store::read_config().ok()?;
                                Some(Popups::of(&c))
                            };
                            let voting = p.voting();
                            popups =
                                Some(Drawer::start(folder.as_ref(), &layouts, settings, voting));
                        }
                        polls = Some(p);
                        // It reads while YouTube's output is connected.
                        chat = Some(Chat::start(folder.as_ref(), &body["chat"]));
                        let names: Vec<String> = body["platforms"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|v| v.as_str().map(String::from))
                            .collect();
                        base = n as f64 / FPS as f64;
                        aac = cookie.as_deref().and_then(send::asc).map(<[u8]>::to_vec);
                        if cookie.is_some() && aac.is_none() {
                            eprintln!("encoder: no AAC configuration, so no sound is sent");
                        }
                        // With nothing captured they connect all the same
                        // and send nothing: CAPTURE=none, on this Mac only.
                        let drawn: Vec<&str> = layouts.iter().map(|l| l.name.as_str()).collect();
                        heads = vec![None; drawn.len()];
                        outputs = output::open(&names, &drawn, body["restarted"] == true);
                        // Nothing captured means nothing recorded.
                        if feed.is_some() {
                            match Recording::start(folder.as_ref(), cookie.as_deref(), clock) {
                                Ok(r) => {
                                    recording = Some(r);
                                    record_error = None;
                                    eprintln!("encoder: live, recording into {folder}");
                                }
                                Err(e) => {
                                    eprintln!("encoder: live, but can't record: {e}");
                                    record_error = Some(e);
                                }
                            }
                        } else {
                            eprintln!("encoder: live, with nothing captured to record");
                        }
                    }
                    "key" => {
                        let name = body["platform"].as_str().unwrap_or_default().to_string();
                        if !rekeyed.contains(&name) {
                            rekeyed.push(name);
                        }
                    }
                    "chat_show" => match &popups {
                        Some(p) => p.pick(body["id"].as_str().map(String::from)),
                        None => eprintln!("encoder: not live, so no chat message is shown"),
                    },
                    "poll" => match &polls {
                        Some(p) => p.wake(),
                        None => eprintln!("encoder: not live, so there's no poll"),
                    },
                    "stop" => stop = true,
                    other => eprintln!("encoder: no command {other:?}, left alone"),
                }
            }
            for (name, t) in retried.try_iter().filter(|_| !stop) {
                reading.retain(|r| *r != name);
                let Some(o) = outputs.iter_mut().find(|o| o.platform == name) else {
                    continue;
                };
                // An output still trying takes it itself. So does one that has
                // connected since the read began: it keeps the newest key for
                // when that connection drops.
                let t = match t {
                    Ok(t) => match o.retarget(t) {
                        Some(t) => Ok(t),
                        None => continue,
                    },
                    // One turned off since, or with no key, goes on as it was.
                    Err(e) if !o.ended() => {
                        eprintln!("encoder: {e}");
                        continue;
                    }
                    Err(e) => Err(e),
                };
                *o = match t {
                    Ok(t) => {
                        // It's sent somewhere now.
                        record_only = Value::Null;
                        Output::start(t)
                    }
                    Err(e) => Output::failed(&name, &o.layout, &e),
                };
                let i = layouts.iter().position(|l| l.name == o.layout);
                if let Some(Some(head)) = i.and_then(|i| heads.get(i)) {
                    o.set_head(head.clone());
                }
            }
            // A failed or reconnecting output's is read now. One set during a
            // read waits for it: that one may have had the key before. So
            // does one set during a first try, which may yet be refused.
            rekeyed.retain(|name| {
                let Some(o) = outputs.iter().find(|o| o.platform == *name) else {
                    return false;
                };
                if o.live() {
                    return false;
                }
                if reading.contains(name) || !(o.ended() || o.reconnecting()) {
                    return true;
                }
                reading.push(name.clone());
                let drawn: Vec<String> = layouts.iter().map(|l| l.name.clone()).collect();
                let (name, retry) = (name.clone(), retry.clone());
                std::thread::spawn(move || {
                    let t = output::again(&name, &drawn);
                    let _ = retry.send((name, t));
                });
                false
            });
            if state == "preview" && now >= until {
                eprintln!(
                    "encoder: no preview call for {} s, so the preview stops",
                    encoder::preview_for().as_secs()
                );
                stop = true;
            }
        }
        if now >= next_status && !stop {
            next_status = (next_status + STATUS_EVERY).max(now);
            // A Studio window opened since, such as the card, stays out.
            // Polled once a second, without waiting: macOS offers no
            // notification for a window appearing, and a launch
            // notification wouldn't catch the window that opens later.
            if let Some((source, _)) = &feed {
                source.refresh();
            }
            let fps = (made - made_before) as f64 / second.elapsed().as_secs_f64();
            (made_before, second) = (made, now);
            // An open microphone that has gone quiet is said, and forgiven
            // when it sends again.
            if let Some((s, Some(_))) = &heard {
                let quiet = s.mic_quiet();
                mic["ok"] = json!(!quiet);
                mic["error"] = json!(quiet.then(|| format!(
                    "Nothing from the microphone for {} s: unplugged, or sending sound the encoder can't take.",
                    sound::QUIET_SECONDS
                )));
            }
            if let Some(r) = &mut recording {
                r.check();
            }
            let mut s = status(
                state,
                (state == "preview").then_some(until_at),
                fps,
                late as f64 / n.max(1) as f64,
                heard.as_mut().map_or([0.0; 2], |(s, _)| s.levels()),
                &mic,
                &system,
                recording_view(&recording, &record_error, &into),
            );
            if let Some(c) = &chat {
                c.sending(outputs.iter().any(Output::chat_live));
            }
            s["chat"] = chat.as_ref().map_or(Value::Null, Chat::view);
            s["poll"] = polls.as_ref().map_or(Value::Null, Polls::view);
            s["outputs"] = outputs.iter().map(Output::view).collect();
            s["record_only"] = record_only.clone();
            if let Err(e) = encoder::write_status(s) {
                eprintln!("encoder: {e}");
            }
        }
    }

    // Nothing more is asked of Google once the stream stops. Its thread is
    // waited for last, so a call under way never holds up the recording.
    if let Some(c) = &chat {
        c.stop();
    }
    let mut flushed = Ok(());
    if let Some((_, pipeline)) = &mut feed {
        flushed = autoreleasepool(|_| pipeline.finish()).map(drop);
        for (i, l) in pipeline.layouts.iter().enumerate() {
            let frames = pipeline.encoders[i].take();
            if let Some(head) = heads.get_mut(i) {
                send_video(l, &frames, &outputs, head, aac.as_deref(), base);
            }
            if i == 0
                && let Some(r) = &mut recording
            {
                r.video(frames);
            }
        }
    }
    match heard.as_mut().map(|(s, _)| s.finish()) {
        Some(Err(e)) => lost_sound(&mut heard, [&mut mic, &mut system], e),
        Some(Ok(out)) => {
            let to: &[Output] = if aac.is_some() { &outputs } else { &[] };
            record_sound(&mut recording, &mut packets, out, to, base)
        }
        None => {}
    }
    drop(heard);
    // Each output sends those last frames, unpublishes and closes. The
    // recording is finished meanwhile, so no connection holds it up.
    let closed = output::close_all(outputs, CLOSE_WITHIN);
    if let Some(Err(e)) = recording.as_mut().map(Recording::finish) {
        eprintln!("encoder: {e}");
        record_error = Some(e);
    }
    drop(pictures);
    let _ = writer.join();
    let mut s = status(
        "stopped",
        None,
        0.0,
        late as f64 / n.max(1) as f64,
        [0.0; 2],
        &mic,
        &system,
        recording_view(&recording, &record_error, &into),
    );
    s["chat"] = chat.as_ref().map_or(Value::Null, Chat::view);
    s["record_only"] = record_only;
    s["closing"] = json!(true);
    // Written while it waits: a status over 5 seconds old reads as an
    // encoder that hangs, and a second stream_end would kill it. "stopped"
    // even after a failed flush, for the same reason.
    s["outputs"] = closed(&mut |views| {
        s["outputs"] = views.into();
        if let Err(e) = encoder::write_status(s.clone()) {
            eprintln!("encoder: {e}");
        }
    })
    .into();
    s["closing"] = json!(false);
    s["chat"] = chat.map_or(Value::Null, Chat::finish);
    let ok = flushed.is_ok();
    if let Err(e) = flushed {
        eprintln!("encoder: {e}");
        s["state"] = json!("failed");
        s["error"] = json!(e);
    }
    encoder::write_status(s).map(|()| ok)
}

/// Keeps each layout's encode while an output sends it, or, for the main
/// layout, while the recording writes, and answers which are kept. An
/// output that has just connected makes its layout's next frame a
/// keyframe.
fn keep(pipeline: &Pipeline, outputs: &[Output], recording: &Option<Recording>) -> Vec<bool> {
    let writing = recording.as_ref().is_some_and(Recording::writing);
    let layouts = pipeline.layouts.iter().zip(&pipeline.encoders);
    layouts
        .enumerate()
        .map(|(i, (l, e))| {
            let mut sending = false;
            for o in outputs.iter().filter(|o| o.layout == l.name && !o.ended()) {
                sending = true;
                if o.wants_key() {
                    e.key_next();
                }
            }
            let on = sending || (i == 0 && writing);
            e.keep(on);
            on
        })
        .collect()
}

/// Hands a layout's frames to the outputs that send it. Nothing goes
/// before `head`, which comes from its first keyframe: without it a
/// platform can't decode them.
fn send_video(
    layout: &Layout,
    frames: &[CFRetained<CMSampleBuffer>],
    outputs: &[Output],
    head: &mut Option<Vec<Packet>>,
    asc: Option<&[u8]>,
    base: f64,
) {
    let to: Vec<&Output> = outputs.iter().filter(|o| o.layout == layout.name).collect();
    if to.is_empty() {
        return;
    }
    for f in frames {
        let Some(p) = send::video(f, base) else {
            continue;
        };
        if head.is_none() {
            if !p.key {
                continue;
            }
            let Some(h) = send::head(layout, f, asc) else {
                eprintln!(
                    "encoder: no H.264 configuration for {}, so none of it is sent yet",
                    layout.name
                );
                continue;
            };
            to.iter().for_each(|o| o.set_head(h.clone()));
            *head = Some(h);
        }
        to.iter().for_each(|o| o.push(p.clone()));
    }
}

/// Numbers the sound's packets and hands them to the recording and the
/// outputs, which share each packet.
fn record_sound(
    recording: &mut Option<Recording>,
    packets: &mut u64,
    out: Vec<Vec<u8>>,
    outputs: &[Output],
    base: f64,
) {
    for p in out {
        if let Some(r) = recording {
            r.audio(*packets, &p);
        }
        if !outputs.is_empty()
            && let Some(a) = send::audio(*packets, &p, base)
        {
            outputs.iter().for_each(|o| o.push(a.clone()));
        }
        *packets += 1;
    }
}

/// The status's `recording`: the file, or why there's none.
/// `into` is the record command's folder and time. With nothing captured,
/// that time stands for the first frame, so a stream's markers still get a
/// timecode in tests.
fn recording_view(
    recording: &Option<Recording>,
    error: &Option<String>,
    into: &Option<(String, Timestamp)>,
) -> Value {
    let Some((folder, at)) = into else {
        return Value::Null;
    };
    let mut v = match recording {
        Some(r) => r.view(),
        None if error.is_none() => json!({"path": null, "record_zero": at, "writing": false}),
        None => json!({}),
    };
    v["folder"] = json!(folder);
    v["error"] = json!(error);
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sound failure drops the sound and says so; nothing else stops.
    #[test]
    fn a_sound_failure_is_said_and_the_sound_dropped() {
        let mut heard = Some((Sound::test().unwrap(), None));
        let mut mic = json!({"name": "the test source", "ok": true, "error": null});
        let mut system = json!({"on": false, "error": null});
        lost_sound(&mut heard, [&mut mic, &mut system], "boom (-50)".into());
        assert!(heard.is_none());
        assert_eq!(mic["ok"], false);
        assert_eq!(mic["error"], "The sound stopped: boom (-50)");
        assert_eq!(system["error"], "The sound stopped: boom (-50)");
    }
}
