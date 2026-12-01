//! studio-encoder: capture, compositing and encoding for Studio's own
//! stream encoder (docs/ENCODER.md). macOS only.
//!
//! E-S1 builds the measuring half: `mockingbird-studio encoder --bench
//! <minutes>` captures, composites both built-in layouts, encodes each with
//! VideoToolbox and throws the output away. No sound, no file, no network.

mod capture;
mod compose;
mod encode;
mod test_source;

use std::process::ExitCode;
use std::time::{Duration, Instant};

use objc2::rc::autoreleasepool;
use objc2_core_image::CIImage;
use objc2_foundation::{NSProcessInfo, NSProcessInfoThermalState};

use compose::Compositor;
use encode::{Encoder, FPS};

const USAGE: &str = "usage: mockingbird-studio encoder --bench <minutes> [--source display|test]";

pub fn run(args: &[String]) -> ExitCode {
    match parse(args).and_then(|(minutes, test)| bench(minutes, test)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

/// `(minutes, test source)` from the arguments.
fn parse(args: &[String]) -> Result<(u64, bool), String> {
    let mut minutes = None;
    let mut test = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match (a.as_str(), it.next().map(String::as_str)) {
            ("--bench", Some(m)) => minutes = m.parse().ok().filter(|&m| m > 0),
            ("--source", Some("display")) => test = false,
            ("--source", Some("test")) => test = true,
            _ => return Err(USAGE.into()),
        }
    }
    minutes.map(|m| (m, test)).ok_or(USAGE.into())
}

/// The process's CPU time so far, user and system.
fn cpu_seconds() -> f64 {
    let mut u: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) };
    let t = |v: libc::timeval| v.tv_sec as f64 + v.tv_usec as f64 / 1e6;
    t(u.ru_utime) + t(u.ru_stime)
}

/// The thermal state, mildest first.
fn thermal() -> (u8, &'static str) {
    match NSProcessInfo::processInfo().thermalState() {
        NSProcessInfoThermalState::Nominal => (0, "nominal"),
        NSProcessInfoThermalState::Fair => (1, "fair"),
        NSProcessInfoThermalState::Serious => (2, "serious"),
        NSProcessInfoThermalState::Critical => (3, "critical"),
        _ => (4, "unknown"),
    }
}

fn bench(minutes: u64, test: bool) -> Result<(), String> {
    let layouts = compose::built_in();
    let compositor = Compositor::new();
    let encoders = layouts
        .iter()
        .map(|l| Encoder::new(l.width, l.height, l.kbps))
        .collect::<Result<Vec<_>, _>>()?;
    let pattern = test.then(test_source::TestSource::new);
    let display = if test {
        None
    } else {
        Some(capture::Display::start(1920)?)
    };
    if let Some(d) = &display {
        let waited = Instant::now();
        while d.latest().is_none() {
            if waited.elapsed() > Duration::from_secs(5) {
                return Err("no frame from the display in 5 seconds".into());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    let frame_at = |n| match (&pattern, &display) {
        (Some(p), _) => p.frame(n),
        (_, Some(d)) => unsafe { CIImage::imageWithCVPixelBuffer(&d.latest().expect("a frame")) },
        _ => unreachable!(),
    };
    // Core Image compiles its kernels on the first draw: do that before the clock starts.
    autoreleasepool(|_| -> Result<(), String> {
        for (layout, encoder) in layouts.iter().zip(&encoders) {
            compositor.draw(layout, &frame_at(0), &*encoder.buffer()?);
        }
        Ok(())
    })?;
    let source = if test {
        "the test source"
    } else {
        "the main display"
    };
    println!(
        "E-S1 bench: {minutes} min from {source}, horizontal 1920×1080 and vertical 1080×1920 at {FPS} fps"
    );
    println!(
        "A frame is late when it reaches both encoders after its 1/{FPS} s slot ends, or its slot is skipped."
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
    let mut made_before = vec![0u64; encoders.len()];
    let (mut cpu_before, mut minute_start) = (cpu_seconds(), start);
    let mut hottest = thermal();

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
            let began = Instant::now();
            autoreleasepool(|_| -> Result<(), String> {
                let frame = frame_at(n);
                for (layout, encoder) in layouts.iter().zip(&encoders) {
                    let buffer = encoder.buffer()?;
                    compositor.draw(layout, &frame, &buffer);
                    encoder.encode(&buffer, n)?;
                }
                Ok(())
            })?;
            let end = Instant::now();
            worst = worst.max(end - began);
            if end > due + slot {
                late += 1;
                minute_late += 1;
            }
            n += 1;
        }

        if n % per_minute == 0 && n > 0 {
            let now = Instant::now();
            let cpu = cpu_seconds();
            let wall = (now - minute_start).as_secs_f64();
            let state = thermal();
            hottest = hottest.max(state);
            let made: Vec<String> = layouts
                .iter()
                .zip(&encoders)
                .zip(&mut made_before)
                .map(|((l, e), before)| {
                    let m = e.made();
                    let line = format!("{} {}", l.name, m - *before);
                    *before = m;
                    line
                })
                .collect();
            println!(
                "minute {:>2}: made {}, late {}, cpu {:.1} s ({:.2} cores), worst frame {:.1} ms, thermal {}",
                n / per_minute,
                made.join(" / "),
                minute_late,
                cpu - cpu_before,
                (cpu - cpu_before) / wall,
                worst.as_secs_f64() * 1000.0,
                state.1
            );
            (cpu_before, minute_start, minute_late, worst) = (cpu, now, 0, Duration::ZERO);
        }
    }

    for e in &encoders {
        e.finish();
    }
    let wall = start.elapsed().as_secs_f64();
    let made: Vec<String> = layouts
        .iter()
        .zip(&encoders)
        .map(|(l, e)| format!("{} {}", l.name, e.made()))
        .collect();
    println!(
        "total: {total} slots, made {}, late {late} ({:.3}%), cpu {:.2} cores on average, hottest thermal state {}",
        made.join(" / "),
        late as f64 * 100.0 / total as f64,
        cpu_seconds() / wall,
        hottest.1,
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::parse;

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn bench_arguments() {
        assert_eq!(parse(&args("--bench 30")), Ok((30, false)));
        assert_eq!(parse(&args("--bench 2 --source test")), Ok((2, true)));
        assert!(parse(&args("")).is_err());
        assert!(parse(&args("--bench 0")).is_err());
        assert!(parse(&args("--bench 5 --source camera")).is_err());
    }
}
