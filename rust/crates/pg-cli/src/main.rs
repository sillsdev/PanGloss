//! The `pangloss` binary: installs the global allocator and runs `pg_cli::main`.
//!
//! The allocator lives here, not in the library, so the library compiles once for the binary and every test target.

#[cfg(feature = "alloc-trace")]
#[global_allocator]
static GLOBAL_ALLOC: pg_cli::alloc_trace::CountingAlloc = pg_cli::alloc_trace::CountingAlloc;

/// Inert until `--cost-column` or `cost-calibrate` turns counting on.
#[cfg(not(feature = "alloc-trace"))]
#[global_allocator]
static GLOBAL_ALLOC: pg_cost::CountingAllocator = pg_cost::CountingAllocator;

fn main() -> std::process::ExitCode {
    pg_cli::main()
}
