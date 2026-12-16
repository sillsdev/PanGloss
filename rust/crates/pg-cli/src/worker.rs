//! The worker thread that runs the whole CLI, and how its end is reported.

use std::process::ExitCode;

/// Exit code when the worker thread panics (EX_SOFTWARE), distinct from the panic runtime's 101.
const WORKER_PANIC_EXIT: u8 = 70;

/// Runs `run` on a big-stack thread (the analysis cascade recurses deeply); a closed stdout pipe ends the process quietly, and a worker panic is reported once (the panic hook prints it) with its own exit code.
pub(crate) fn run_on_worker(run: fn() -> ExitCode) -> ExitCode {
    pg_cost::oom::die_quietly_on_broken_pipe();
    std::thread::Builder::new()
        .stack_size(pg_service::WORKER_STACK_BYTES)
        .spawn(run)
        .expect("spawn worker")
        .join()
        // The panic hook has already printed the one panic message.
        .unwrap_or(ExitCode::from(WORKER_PANIC_EXIT))
}
