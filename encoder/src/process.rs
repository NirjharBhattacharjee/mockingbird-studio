//! `mockingbird-studio encoder`: the encoder process (docs/ENCODER.md).
//! It holds core's encoder lock and keeps a steady clock: a frame every
//! thirtieth of a second, whether or not the source delivered a new one.
//! Each frame is drawn and encoded per layout. Five times a second it writes
//! a preview picture of each layout, four times a second it takes commands,
//! and once a second it writes its status. Sending and recording come later
//! (M9-3, M10): in M9-1 nothing leaves the process but its files.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::process::ExitCode;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use image::ExtendedColorType;
use image::codecs::jpeg::JpegEncoder;
use jiff::Timestamp;
use objc2::rc::autoreleasepool;
use serde_json::{Value, json};
use studio_core::encoder;

use crate::Source;
use crate::compose;
use crate::encode::FPS;
use crate::pipeline::{PREVIEW_WIDTH, Picture, Pipeline};

const PICTURE_EVERY: u64 = FPS as u64 / 5;
const COMMANDS_EVERY: Duration = Duration::from_millis(250);
const STATUS_EVERY: Duration = Duration::from_secs(1);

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
        Ok(()) => {
            eprintln!("encoder: stopped");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("encoder: {e}");
            let _ = encoder::write_status(json!({"state": "failed", "error": e}));
            ExitCode::FAILURE
        }
    }
}

/// What draws the picture. Debug builds take `MOCKINGBIRD_STUDIO_CAPTURE`:
/// `test` for the test source, `none` for no capture and no encoder at all,
/// so tests in CI can drive the process's files.
fn capture() -> &'static str {
    let chosen = std::env::var("MOCKINGBIRD_STUDIO_CAPTURE")
        .ok()
        .filter(|_| cfg!(debug_assertions));
    match chosen.as_deref() {
        Some("test") => "test",
        Some("none") => "none",
        _ => "display",
    }
}

/// A flat grey that steps every picture: no capture, but a picture that
/// changes. A tenth of the real width, so a debug build's JPEG encoder
/// doesn't take a core.
fn stand_in(layout: &compose::Layout, n: u64) -> Picture {
    let width = PREVIEW_WIDTH / 10;
    let height = (layout.height * width / layout.width) & !1;
    let grey = (n / PICTURE_EVERY * 16 % 256) as u8;
    Picture {
        layout: layout.name,
        width,
        height,
        rgba: vec![grey; width * height * 4],
    }
}

/// Writes a picture as JPEG through a temp file and a rename, so the
/// window never reads half of one. On the writer thread: the frame thread
/// only hands the bytes over.
fn write_picture(p: &Picture) -> Result<(), String> {
    let path = encoder::preview_path(p.layout);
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

fn serve() -> Result<(), String> {
    let mode = capture();
    let mut feed = match mode {
        "none" => None,
        m => {
            let source = Source::start(m == "test")?;
            let pipeline = Pipeline::new()?;
            autoreleasepool(|_| pipeline.warm(&source.frame(0)))?;
            Some((source, pipeline))
        }
    };
    let source_name = match &feed {
        Some((s, _)) => s.name(),
        None => "nothing (MOCKINGBIRD_STUDIO_CAPTURE=none)",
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
    // Going live, and the `live` state, come with M9-3 and M10.
    let state = "preview";
    let mut until = Instant::now() + encoder::preview_for();
    let mut until_at = Timestamp::now() + encoder::preview_for();
    let status = |state: &str, until_at: Option<Timestamp>, fps: f64, late: f64| -> Value {
        let layouts: Vec<Value> = compose::built_in()
            .iter()
            .map(|l| {
                json!({
                    "name": l.name, "width": l.width, "height": l.height,
                    "fps": fps, "late": late,
                    "preview": encoder::preview_path(l.name),
                })
            })
            .collect();
        json!({
            "state": state,
            "since": since,
            "until": until_at,
            "error": null,
            "sources": {"screen": {"name": source_name, "ok": true}},
            "layouts": layouts,
        })
    };
    encoder::write_status(status(state, Some(until_at), 0.0, 0.0))?;

    // The frame loop is the user-facing work: keep it on a performance core
    // and wake it on time, as macOS does for a player's frame thread.
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE, 0)
    };
    let slot = Duration::from_secs(1) / FPS as u32;
    let start = Instant::now();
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
                    if let Some((done, pics)) = pipeline.frame(n, &source.frame(n), picture)? {
                        made += 1;
                        // Handed over a slot later than drawn: late after two.
                        if Instant::now() > start + slot * (done as u32 + 2) {
                            late += 1;
                        }
                        pics.into_iter().for_each(|p| drop(pictures.try_send(p)));
                    }
                    Ok(())
                })?,
                None => {
                    made += 1;
                    if picture {
                        for l in compose::built_in() {
                            let _ = pictures.try_send(stand_in(&l, n));
                        }
                    }
                }
            }
            n += 1;
        }

        // On the wall clock, not frame numbers, which a late slot skips.
        let now = Instant::now();
        if now >= next_commands {
            next_commands = (next_commands + COMMANDS_EVERY).max(now);
            for c in encoder::take_commands() {
                match c.as_str() {
                    "preview" => {
                        until = now + encoder::preview_for();
                        until_at = Timestamp::now() + encoder::preview_for();
                    }
                    "stop" => stop = true,
                    // Going live comes with M9-3 and M10.
                    other => eprintln!("encoder: no command {other:?}, left alone"),
                }
            }
            if now >= until {
                eprintln!(
                    "encoder: no preview call for {} s, so the preview stops",
                    encoder::preview_for().as_secs()
                );
                stop = true;
            }
        }
        if now >= next_status && !stop {
            next_status = (next_status + STATUS_EVERY).max(now);
            let fps = (made - made_before) as f64 / second.elapsed().as_secs_f64();
            (made_before, second) = (made, now);
            if let Err(e) = encoder::write_status(status(
                state,
                Some(until_at),
                fps,
                late as f64 / n.max(1) as f64,
            )) {
                eprintln!("encoder: {e}");
            }
        }
    }

    if let Some((_, pipeline)) = &mut feed {
        autoreleasepool(|_| pipeline.finish())?;
    }
    drop(pictures);
    let _ = writer.join();
    encoder::write_status(status("stopped", None, 0.0, late as f64 / n.max(1) as f64))
}
