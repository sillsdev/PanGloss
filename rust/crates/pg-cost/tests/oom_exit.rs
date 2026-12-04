//! Allocation failure ends the process with the documented status and one `pangloss.error` line on stderr.

use std::alloc::System;
use std::process::Command;

use pg_cost::oom::{OomExit, OUT_OF_MEMORY_EXIT};

#[global_allocator]
static ALLOCATOR: OomExit<System> = OomExit(System);

const ROLE: &str = "PG_COST_OOM_ROLE";

fn oversized() -> Vec<u8> {
    std::hint::black_box(Vec::with_capacity(isize::MAX as usize))
}

#[test]
fn child_roles() {
    match std::env::var(ROLE).as_deref() {
        Ok("fatal") => {
            pg_cost::oom::set_command("batch");
            drop(oversized());
            unreachable!("the allocation failure must end the process");
        }
        Ok("race") => {
            pg_cost::oom::set_command("batch");
            let gate = std::sync::Arc::new(std::sync::Barrier::new(4));
            let threads: Vec<_> = (0..4)
                .map(|_| {
                    let gate = gate.clone();
                    std::thread::spawn(move || {
                        gate.wait();
                        drop(oversized());
                    })
                })
                .collect();
            for thread in threads {
                let _ = thread.join();
            }
            unreachable!("the allocation failure must end the process");
        }
        Ok("recoverable") => {
            let mut buffer: Vec<u8> = Vec::new();
            let refused =
                pg_cost::oom::recoverable(|| buffer.try_reserve_exact(isize::MAX as usize));
            assert!(refused.is_err());
            std::process::exit(0);
        }
        _ => {}
    }
}

fn run_role(role: &str) -> std::process::Output {
    Command::new(std::env::current_exe().unwrap())
        .args(["child_roles", "--exact", "--nocapture"])
        .env(ROLE, role)
        .output()
        .unwrap()
}

#[test]
fn allocation_failure_exits_with_the_reserved_status_and_record() {
    let output = run_role("fatal");
    assert_eq!(output.status.code(), Some(i32::from(OUT_OF_MEMORY_EXIT)));
    let stderr = String::from_utf8(output.stderr).unwrap();
    let line = stderr
        .lines()
        .find(|line| line.starts_with('{'))
        .unwrap_or_else(|| panic!("no record in {stderr:?}"));
    let record: serde_json::Value = serde_json::from_str(line).unwrap();
    assert_eq!(record["schema"], "pangloss.error");
    assert_eq!(record["command"], "batch");
    assert_eq!(record["code"], "run.out-of-memory");
    assert_eq!(record["detail"]["requestedBytes"], isize::MAX as u64);
}

#[test]
fn recoverable_allocation_returns_the_refusal() {
    let output = run_role("recoverable");
    assert_eq!(output.status.code(), Some(0), "{:?}", output);
}

#[test]
fn concurrent_failures_write_one_record() {
    let output = run_role("race");
    assert_eq!(output.status.code(), Some(i32::from(OUT_OF_MEMORY_EXIT)));
    let stderr = String::from_utf8(output.stderr).unwrap();
    let records = stderr
        .lines()
        .filter(|line| line.contains("run.out-of-memory"))
        .count();
    assert_eq!(records, 1, "{stderr:?}");
}
