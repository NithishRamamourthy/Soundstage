//! The windowless engine process the Tauri app talks to over stdin and stdout.

pub mod app;
pub mod auto_profiles;
pub mod device_choice;
pub mod headphones;
pub mod hp_correction;
pub mod output_route;
pub mod profiles;
pub mod protocol;
pub mod settings;
pub mod update;
pub mod use_defaults;
pub mod validate;

use protocol::{log, protocol_error, Args, CmdError, Code, Line, Request, Responder};
use serde_json::json;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Most app commands waiting for the command thread at once. Beyond this, new commands
/// are refused with `busy` instead of queueing without limit.
pub const MAX_PENDING: usize = 256;
/// How often the `health` event is sent.
const HEALTH_PERIOD: Duration = Duration::from_secs(5);

/// Counts one queued app command until its last job has run (or been dropped).
pub struct PendingGuard(Arc<AtomicUsize>);

impl Drop for PendingGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Runs until the app asks the engine to shut down or closes its stdin.
pub fn run() -> i32 {
    serve(std::io::BufReader::new(std::io::stdin()))
}

/// The same with the commands read from `reader`.
pub fn serve(mut reader: impl std::io::BufRead + Send + 'static) -> i32 {
    std::panic::set_hook(Box::new(|info| {
        // Commands that panic are caught and reported by the command loop; this only
        // records where it happened.
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "unknown error".into());
        log(&format!("panic: {} at {:?}", message, info.location()));
    }));
    protocol::mark_started();

    let (app, rx) = app::AppService::new();
    let poster = app.poster();
    let headphones = app.headphones.clone();
    let pending = Arc::new(AtomicUsize::new(0));
    let stopped = Arc::new(AtomicBool::new(false));

    {
        // Sent from its own thread, so it keeps coming even if the command thread is stuck;
        // a growing pendingCommands then shows it.
        let (pending, stopped) = (pending.clone(), stopped.clone());
        let _ = std::thread::Builder::new()
            .name("health".into())
            .spawn(move || {
                let step = Duration::from_millis(250);
                let mut waited = Duration::ZERO;
                while !stopped.load(Ordering::Relaxed) {
                    std::thread::sleep(step);
                    waited += step;
                    if waited >= HEALTH_PERIOD && !stopped.load(Ordering::Relaxed) {
                        waited = Duration::ZERO;
                        protocol::emit(
                            "health",
                            protocol::health("rust", pending.load(Ordering::SeqCst)),
                        );
                    }
                }
            });
    }

    let _ = std::thread::Builder::new()
        .name("stdin".into())
        .spawn(move || {
            let mut buf = Vec::new();
            loop {
                match protocol::read_line_capped(&mut reader, protocol::MAX_LINE_BYTES, &mut buf) {
                    Ok(Line::Eof) | Err(_) => break,
                    Ok(Line::TooLong(n)) => protocol_error(&CmdError::new(
                        Code::LineTooLong,
                        format!(
                            "A command of {} bytes was skipped; the limit is {}.",
                            n,
                            protocol::MAX_LINE_BYTES
                        ),
                    )),
                    Ok(Line::NotUtf8) => protocol_error(&CmdError::new(
                        Code::BadJson,
                        "A command was not UTF-8 text.",
                    )),
                    Ok(Line::Text(line)) => {
                        if line.trim().is_empty() {
                            continue;
                        }
                        // A bug in one command must not end the loop that reads all the others.
                        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            dispatch(&line, &poster, &headphones, &pending)
                        }));
                        if result.is_err() {
                            protocol::record_error("internal", "a command could not be read");
                            log("a command could not be read");
                        }
                    }
                }
            }
            // The app closed our stdin: it has exited (or crashed). Shut down cleanly so the
            // Windows output is restored and the headphones are released.
            app::AppService::handle(&poster, &headphones, Args(json!({ "cmd": "shutdown" })));
        });
    app.run(rx);
    stopped.store(true, Ordering::Relaxed);
    0
}

/// Parses, checks and routes one command line. Runs on the stdin thread and never blocks
/// on the command thread.
fn dispatch(
    line: &str,
    poster: &app::Poster,
    headphones: &headphones::HeadphonesService,
    pending: &Arc<AtomicUsize>,
) {
    let Request { cmd, id, args } = match protocol::parse_request(line) {
        Ok(r) => r,
        Err(rejected) => {
            match rejected.id {
                // The id could be read: answer it (with a null id if the id itself was bad).
                Some(id) => {
                    protocol::count_command();
                    Responder::new(Some(id)).err(rejected.error);
                }
                None => protocol_error(&rejected.error),
            }
            return;
        }
    };
    protocol::count_command();
    let r = Responder::new(id);
    let map = args.0.as_object().cloned().unwrap_or_default();
    if let Err(e) = protocol::check_args(&cmd, &map) {
        if r.has_id() {
            r.err(e);
            return;
        }
        // Protocol 1 commands carry on exactly as before (missing values get their
        // defaults); the problem is only noted in the log.
        log(&format!("{}: {}", cmd, e.message));
    }

    if cmd.starts_with("hp.") {
        if !protocol::is_known(&cmd) && r.has_id() {
            r.err(CmdError::new(
                Code::UnknownCommand,
                format!("unknown command: {}", cmd),
            ));
            return;
        }
        // Headphone commands go to their own Bluetooth queue; the result arrives as the
        // next `headphones` event (or an `error` event if the headphones refuse).
        headphones.handle(&args);
        r.ok(json!({ "accepted": true }));
        return;
    }

    if pending.load(Ordering::SeqCst) >= MAX_PENDING {
        r.err(CmdError::new(
            Code::Busy,
            "The engine is busy; try again in a moment.",
        ));
        return;
    }
    pending.fetch_add(1, Ordering::SeqCst);
    let guard = PendingGuard(pending.clone());
    app::AppService::handle_request(poster, headphones, args, r, guard);
}
