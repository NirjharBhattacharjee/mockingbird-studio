//! studio-encoder: capture, compositing and encoding for Studio's own
//! stream encoder (docs/ENCODER.md). macOS only.
//!
//! `mockingbird-studio encoder` is the encoder process (process.rs).
//! `mockingbird-studio encoder --bench <minutes>` is E-S1's measure: it
//! captures, composites both built-in layouts, encodes each with
//! VideoToolbox and throws the output away. With `--chat`, a chat message a
//! second pops up. No sound, no network.

mod camera;
mod capture;
mod compose;
mod encode;
mod pipeline;
mod polls;
mod popups;
mod process;
mod record;
mod send;
mod sound;
mod test_source;
pub mod text;

use std::ffi::c_void;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use objc2::rc::{Retained, autoreleasepool};
use objc2_core_image::CIImage;
use objc2_foundation::{NSProcessInfo, NSProcessInfoThermalState};

use encode::FPS;
use pipeline::Pipeline;

const USAGE: &str =
    "usage: mockingbird-studio encoder [--bench <minutes> [--source display|test] [--chat]]";

pub fn run(args: &[String]) -> ExitCode {
    if args.is_empty() {
        return process::run();
    }
    match parse(args).and_then(|(minutes, test, chat)| bench(minutes, test, chat)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

/// `(minutes, test source, chat)` from the arguments.
fn parse(args: &[String]) -> Result<(u64, bool, bool), String> {
    let mut minutes = None;
    let mut test = false;
    let mut chat = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--chat" {
            chat = true;
            continue;
        }
        match (a.as_str(), it.next().map(String::as_str)) {
            ("--bench", Some(m)) => minutes = m.parse().ok().filter(|&m| m > 0),
            ("--source", Some("display")) => test = false,
            ("--source", Some("test")) => test = true,
            _ => return Err(USAGE.into()),
        }
    }
    minutes.map(|m| (m, test, chat)).ok_or(USAGE.into())
}

/// Where the picture comes from.
enum Source {
    Test(test_source::TestSource),
    Screen(capture::Capture, String),
}

impl Source {
    /// The test source, or `screen` (`display:<n>` or `window:<app>`) at
    /// the horizontal canvas's size once its first frame is in, with the
    /// system sound into `system` if given.
    fn start(screen: Option<&str>, system: Option<sound::Feed>) -> Result<Source, String> {
        let Some(screen) = screen else {
            return Ok(Source::Test(test_source::TestSource::new()));
        };
        let c = capture::Capture::start(screen, 1920, 1080, system, false)?;
        c.first()?;
        Ok(Source::Screen(c, studio_core::sources::screen_name(screen)))
    }

    /// Frame `n` of the clock: the screen's newest frame, new or not.
    fn frame(&self, n: u64) -> Retained<CIImage> {
        match self {
            Source::Test(t) => t.frame(n),
            Source::Screen(c, _) => unsafe {
                CIImage::imageWithCVPixelBuffer(&c.latest().expect("a frame"))
            },
        }
    }

    /// Leaves out Studio's windows that opened since the capture began.
    fn refresh(&self) {
        if let Source::Screen(c, _) = self {
            c.refresh();
        }
    }

    fn name(&self) -> String {
        match self {
            Source::Test(_) => "the test source".into(),
            Source::Screen(_, name) => name.clone(),
        }
    }
}

/// One frame of `screen` (`display:<n>` or `window:<app>`) at its own
/// shape covering 1920×1080, as RGBA, top row first, with every
/// mockingbird-studio window left out unless `ours`. For the `#[ignore]`
/// tests that look at real captures.
pub fn still(screen: &str, ours: bool) -> Result<(usize, usize, Vec<u8>), String> {
    still_after(screen, ours, || ())
}

/// [`still`], with `meanwhile` run once the capture has its first frame.
/// The capture then looks again for Studio's windows, as the encoder does
/// once a second, before its frame is taken.
pub fn still_after(
    screen: &str,
    ours: bool,
    meanwhile: impl FnOnce(),
) -> Result<(usize, usize, Vec<u8>), String> {
    use objc2::AllocAnyThread;
    use objc2_core_image::{CIRenderDestination, kCIFormatRGBA8};
    use objc2_core_video::{CVPixelBufferGetHeight, CVPixelBufferGetWidth};
    let c = capture::Capture::start(screen, 1920, 1080, None, ours)?;
    c.first()?;
    meanwhile();
    c.refresh();
    // The new filter, then a frame drawn with it.
    std::thread::sleep(std::time::Duration::from_secs(1));
    let buffer = c.first()?;
    let (w, h) = (
        CVPixelBufferGetWidth(&buffer),
        CVPixelBufferGetHeight(&buffer),
    );
    let mut rgba = vec![0u8; w * h * 4];
    autoreleasepool(|_| {
        let image = unsafe { CIImage::imageWithCVPixelBuffer(&buffer) };
        // SAFETY: `rgba` stays put until the task has finished.
        let into = unsafe {
            CIRenderDestination::initWithBitmapData_width_height_bytesPerRow_format(
                CIRenderDestination::alloc(),
                std::ptr::NonNull::new(rgba.as_mut_ptr() as *mut c_void).expect("a buffer"),
                w,
                h,
                w * 4,
                kCIFormatRGBA8,
            )
        };
        let task = compose::Compositor::new().start(&image, &into, w, h)?;
        unsafe { task.waitUntilCompletedAndReturnError() }
            .map_err(|e| format!("Core Image failed: {}", e.localizedDescription()))
    })?;
    Ok((w, h, rgba))
}

/// The process's CPU time so far, user and system.
fn cpu_seconds() -> f64 {
    let mut u: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) };
    let t = |v: libc::timeval| v.tv_sec as f64 + v.tv_usec as f64 / 1e6;
    t(u.ru_utime) + t(u.ru_stime)
}

/// The system processes that do part of the work outside this one: the
/// hardware encoder's service, ScreenCaptureKit's and the window server.
const HELPERS: [&str; 3] = ["VTEncoderXPCService", "replayd", "WindowServer"];

/// Each helper's pid that this user may read, and the names of those it
/// can't find or may not read (the window server runs as its own user).
fn helpers() -> (Vec<libc::c_int>, Vec<&'static str>) {
    let mut pids = vec![0 as libc::c_int; 8192];
    let bytes = (pids.len() * size_of::<libc::c_int>()) as libc::c_int;
    let count = unsafe { libc::proc_listallpids(pids.as_mut_ptr() as *mut c_void, bytes) };
    pids.truncate(count.max(0) as usize);
    let (mut readable, mut found) = (vec![], vec![]);
    for pid in pids {
        let mut name = [0u8; 64];
        let len = unsafe { libc::proc_name(pid, name.as_mut_ptr() as *mut c_void, 64) };
        let name = String::from_utf8_lossy(&name[..len.max(0) as usize]).into_owned();
        if let Some(h) = HELPERS.iter().find(|h| **h == name)
            && helper_cpu(pid).is_some()
        {
            readable.push(pid);
            found.push(*h);
        }
    }
    let missing = HELPERS.into_iter().filter(|h| !found.contains(h)).collect();
    (readable, missing)
}

/// A process's CPU time so far, if this user may read it.
// libc points at the mach2 crate for the timebase; one call isn't worth a crate.
#[allow(deprecated)]
fn helper_cpu(pid: libc::c_int) -> Option<f64> {
    let mut info: libc::rusage_info_v2 = unsafe { std::mem::zeroed() };
    let ok = unsafe {
        libc::proc_pid_rusage(
            pid,
            libc::RUSAGE_INFO_V2,
            &mut info as *mut _ as *mut libc::rusage_info_t,
        )
    };
    // The times are in Mach ticks.
    let mut base = libc::mach_timebase_info { numer: 0, denom: 0 };
    unsafe { libc::mach_timebase_info(&mut base) };
    (ok == 0 && base.denom != 0).then(|| {
        (info.ri_user_time + info.ri_system_time) as f64 * base.numer as f64
            / base.denom as f64
            / 1e9
    })
}

fn helpers_cpu(pids: &[libc::c_int]) -> f64 {
    pids.iter().filter_map(|&p| helper_cpu(p)).sum()
}

/// The thermal state, ranked so that the hottest wins and "unknown" never
/// hides a real one.
fn thermal() -> (u8, &'static str) {
    match NSProcessInfo::processInfo().thermalState() {
        NSProcessInfoThermalState::Nominal => (1, "nominal"),
        NSProcessInfoThermalState::Fair => (2, "fair"),
        NSProcessInfoThermalState::Serious => (3, "serious"),
        NSProcessInfoThermalState::Critical => (4, "critical"),
        _ => (0, "unknown"),
    }
}

/// What the bench's chat says, over and over.
const BENCH_CHAT: [&str; 3] = [
    "ভাই এটা কিভাবে করলেন? স্ক্রিপ্ট আর ক্ষমতা দুটোই দেখান",
    "how does the cut know where the sentence ends?",
    "this is so good 🎉🔥 can you share the repo? 👀",
];

/// With `chat`, a message a second goes through the pop-ups as on a stream.
fn bench(minutes: u64, test: bool, chat: bool) -> Result<(), String> {
    let screen = studio_core::sources::MAIN_DISPLAY;
    let source = Source::start((!test).then_some(screen), None)?;
    let both = studio_core::platform::layouts_of(&Default::default())?;
    let mut pipeline = Pipeline::new(both, false)?;
    // The camera's rectangle is drawn from the screen too, to cost what
    // the camera will.
    autoreleasepool(|_| {
        let f = source.frame(0);
        pipeline.warm(&f, Some(&f))
    })?;
    let folder = std::env::temp_dir().join(format!("encoder-bench-{}", std::process::id()));
    let popups = match chat {
        true => {
            std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
            let settings = || Some(studio_core::chat::Popups::of(&Default::default()));
            let d = popups::Drawer::start(&folder, &pipeline.layouts, settings, || 0);
            Some(d)
        }
        false => None,
    };
    let (mut said, mut redrawn, mut slowest) = (0usize, 0u64, Duration::ZERO);
    let (helper_pids, missing) = helpers();
    println!(
        "E-S1 bench: {minutes} min from {}, horizontal 1920×1080 and vertical 1080×1920 at {FPS} fps",
        source.name()
    );
    println!(
        "A frame is drawn in its 1/{FPS} s slot and encoded in the next. It's late when it reaches both encoders after that next slot ends, or its slot is skipped."
    );
    println!(
        "cpu is this process; helpers is {} (pids {helper_pids:?}){}. GPU time isn't measured.",
        HELPERS.join(", "),
        if missing.is_empty() {
            String::new()
        } else {
            format!(
                ", without {} (not found, or not readable by this user)",
                missing.join(", ")
            )
        }
    );

    // The frame loop is the user-facing work: keep it on a performance core
    // and wake it on time, as macOS does for a player's frame thread.
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE, 0)
    };
    let per_minute = 60 * FPS as u64;
    let total = minutes * per_minute;
    let slot = Duration::from_secs(1) / FPS as u32;
    let start = Instant::now();
    let (mut n, mut late, mut minute_late, mut worst) = (0u64, 0u64, 0u64, Duration::ZERO);
    let mut made_before = vec![0u64; pipeline.encoders.len()];
    // From here, so setup and the warm-up aren't counted.
    let (cpu0, helpers0) = (cpu_seconds(), helpers_cpu(&helper_pids));
    let (mut cpu_before, mut helpers_before, mut minute_start) = (cpu0, helpers0, start);
    let (mut hottest, mut minute_hottest) = (thermal(), thermal());
    let is_late = |done: u64| Instant::now() > start + slot * (done as u32 + 2);

    while n < total {
        let due = start + slot * n as u32;
        let now = Instant::now();
        if now < due {
            std::thread::sleep(due - now);
            continue;
        }
        if now >= due + slot {
            // A whole slot behind: skip to the current one, and count what was skipped.
            let behind = ((now - due).as_nanos() / slot.as_nanos()) as u64;
            let skip = behind.min(total - n).min(per_minute - n % per_minute);
            late += skip;
            minute_late += skip;
            n += skip;
        } else {
            if popups.is_some() && start.elapsed().as_secs() >= said as u64 {
                say(&folder, said).map_err(|e| format!("can't write the bench's chat: {e}"))?;
                said += 1;
            }
            let began = Instant::now();
            autoreleasepool(|_| -> Result<(), String> {
                if let Some(drawn) = popups.as_ref().and_then(popups::Drawer::latest) {
                    pipeline.set_chat(drawn);
                    redrawn += 1;
                    slowest = slowest.max(began.elapsed());
                }
                let f = source.frame(n);
                if let Some((done, _)) = pipeline.frame(n, &f, Some(&f), false)?
                    && is_late(done)
                {
                    late += 1;
                    minute_late += 1;
                }
                Ok(())
            })?;
            worst = worst.max(began.elapsed());
            n += 1;
        }
        minute_hottest = minute_hottest.max(thermal());

        if n % per_minute == 0 && n > 0 {
            let now = Instant::now();
            let (cpu, help) = (cpu_seconds(), helpers_cpu(&helper_pids));
            let wall = (now - minute_start).as_secs_f64();
            hottest = hottest.max(minute_hottest);
            let made: Vec<String> = pipeline
                .layouts
                .iter()
                .zip(&pipeline.encoders)
                .zip(&mut made_before)
                .map(|((l, e), before)| {
                    let m = e.made();
                    let line = format!("{} {}", l.name, m - *before);
                    *before = m;
                    line
                })
                .collect();
            println!(
                "minute {:>2}: made {}, late {}, cpu {:.1} s ({:.2} cores), helpers {:.1} s ({:.2} cores), worst slot {:.1} ms, hottest thermal {}",
                n / per_minute,
                made.join(" / "),
                minute_late,
                cpu - cpu_before,
                (cpu - cpu_before) / wall,
                help - helpers_before,
                (help - helpers_before) / wall,
                worst.as_secs_f64() * 1000.0,
                minute_hottest.1
            );
            (cpu_before, helpers_before, minute_start) = (cpu, help, now);
            (minute_late, worst, minute_hottest) = (0, Duration::ZERO, thermal());
        }
    }

    if let Some((done, _)) = autoreleasepool(|_| pipeline.finish())?
        && is_late(done)
    {
        late += 1;
    }
    let wall = start.elapsed().as_secs_f64();
    let made: Vec<String> = pipeline
        .layouts
        .iter()
        .zip(&pipeline.encoders)
        .map(|(l, e)| format!("{} {}", l.name, e.made()))
        .collect();
    println!(
        "total: {total} slots, made {}, late {late} ({:.3}%), cpu {:.2} cores and helpers {:.2} cores on average, hottest thermal state {}",
        made.join(" / "),
        late as f64 * 100.0 / total as f64,
        (cpu_seconds() - cpu0) / wall,
        (helpers_cpu(&helper_pids) - helpers0) / wall,
        hottest.max(minute_hottest).1,
    );
    if chat {
        println!(
            "chat: {said} messages, pop-ups drawn again {redrawn} times, {:.2} ms of a slot at most",
            slowest.as_secs_f64() * 1000.0
        );
        let _ = std::fs::remove_dir_all(&folder);
    }
    Ok(())
}

/// Adds the bench's message `n` to the chat in `folder`.
fn say(folder: &std::path::Path, n: usize) -> std::io::Result<()> {
    use std::io::Write;
    let text = BENCH_CHAT[n % BENCH_CHAT.len()];
    let line = serde_json::json!({"id": n.to_string(), "author": "rifat", "text": text});
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(folder.join(studio_core::chat::FILE))?;
    f.write_all(format!("{line}\n").as_bytes())
}

#[cfg(test)]
mod tests {
    use super::parse;

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn bench_arguments() {
        assert_eq!(parse(&args("--bench 30")), Ok((30, false, false)));
        assert_eq!(
            parse(&args("--bench 2 --chat --source test")),
            Ok((2, true, true))
        );
        assert!(parse(&args("")).is_err());
        assert!(parse(&args("--bench 0")).is_err());
        assert!(parse(&args("--bench 5 --source camera")).is_err());
    }
}
