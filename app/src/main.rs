use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Only no arguments opens the window, so the others show no dock icon.
    match args.first().map(String::as_str) {
        Some("mcp") => studio_core::mcp::run(),
        // Keep this before anything opens a file: close_inherited relies on it.
        Some("runner") => studio_core::jobs::run_runner(),
        Some("setup") => studio_core::setup::run(&args[1..]),
        Some("mockingbird-call") => studio_core::mockingbird::run_call(&args[1..]),
        Some("prep") => studio_core::prep::run(&args[1..]),
        Some("render") => studio_core::render::run(&args[1..]),
        Some("youtube-upload") => studio_core::upload::run(&args[1..]),
        Some("permissions") => studio_core::sources::print_permissions(),
        // The encoder process itself was let start by `preview` or
        // `stream_start`, under the live file's lock. Started through
        // LaunchServices, it can't tell the `open` waiting on it from a
        // second encoder, and the lock refuses one anyway.
        Some("encoder") if args.len() == 1 => studio_encoder::run(&[]),
        Some("encoder") => match studio_core::live::held() {
            // Nothing heavy starts while a stream is live (AGENTS.md).
            Some(why) => {
                eprintln!("the encoder can't start now: {why}");
                ExitCode::FAILURE
            }
            None => studio_encoder::run(&args[1..]),
        },
        Some(_) => studio_core::cli::run(&args),
        None => mockingbird_studio::ui::run(),
    }
}
