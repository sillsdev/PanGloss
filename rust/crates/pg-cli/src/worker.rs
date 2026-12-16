//! The worker thread that runs the whole CLI, and how its end is reported.

use std::process::ExitCode;

/// Exit code when the worker thread panics (EX_SOFTWARE), distinct from the panic runtime's 101.
const WORKER_PANIC_EXIT: u8 = 70;

/// Runs `run` on a big-stack thread (the analysis cascade recurses deeply); a closed stdout pipe ends the process quietly, and a worker panic is reported once with its own exit code.
#[allow(clippy::print_stderr, clippy::disallowed_methods)]
pub(crate) fn run_on_worker(run: fn() -> ExitCode) -> ExitCode {
    pg_cost::oom::die_quietly_on_broken_pipe();
    std::thread::Builder::new()
        .stack_size(pg_service::WORKER_STACK_BYTES)
        .spawn(run)
        .expect("spawn worker")
        .join()
        .unwrap_or_else(|_| {
            // The panic hook has already printed the panic message.
            eprintln!("pangloss: the worker thread panicked; see the message above");
            ExitCode::from(WORKER_PANIC_EXIT)
        })
}
