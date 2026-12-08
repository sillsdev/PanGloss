use crate::{
    ChildTermination, ContainedStdio, ContainmentError, DirectChildExit, ExecutionLimits,
    FinalEvidence, LaunchOptions, MemoryLimitEvidence,
};
use libc::{c_char, c_int, c_void};
use std::ffi::{CString, OsStr, OsString};
use std::fs;
use std::io::{Read, Write};
use std::mem::size_of;
use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

mod cgroup_hierarchy;
mod exec_prep;
mod memory_events;
mod spawn_guard;
use self::exec_prep::{
    child_exec, cstring, failed, open_at, open_optional_at, pipe, prepare_exec, read_text_at,
    read_u64_at, unavailable, write_at,
};
use self::memory_events::{latch_memory_evidence_at, read_cgroup_event, read_events, MemoryEvents};
use self::spawn_guard::{create_cgroup, CleanupContext, SpawnGuard};

pub(crate) fn process_rss_bytes(pid: u32) -> Option<u64> {
    let statm = fs::read_to_string(format!("/proc/{pid}/statm")).ok()?;
    let resident_pages = statm.split_whitespace().nth(1)?.parse::<u64>().ok()?;
    // SAFETY: sysconf reads a system constant and has no preconditions.
    let page_size = u64::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).ok()?;
    resident_pages.checked_mul(page_size)
}

const CLONE_PIDFD: u64 = 0x0000_1000;
const CLONE_INTO_CGROUP: u64 = 1u64 << 33;
const O_NOFOLLOW: c_int = 0o00400000;
const AT_REMOVEDIR: c_int = 0x200;
const PR_SET_PDEATHSIG: c_int = 1;
const CHILD_CGROUP_PREFIX: &str = ".pangloss-worker-";
static NEXT_CGROUP_ID: AtomicU64 = AtomicU64::new(1);

#[repr(C)]
struct CloneArgs {
    flags: u64,
    pidfd: u64,
    child_tid: u64,
    parent_tid: u64,
    exit_signal: u64,
    stack: u64,
    stack_size: u64,
    tls: u64,
    set_tid: u64,
    set_tid_size: u64,
    cgroup: u64,
}

/// Linux cgroup-v2 containment beneath the explicitly configured delegated root.
pub(crate) struct ContainedWorkerProcess {
    parent_cgroup: OwnedFd,
    cgroup: OwnedFd,
    cgroup_name: CString,
    process_id: libc::pid_t,
    _pidfd: OwnedFd,
    stdio: Option<ContainedStdio>,
    direct_exit: Option<DirectChildExit>,
    memory_evidence: Option<MemoryLimitEvidence>,
    baseline_events: MemoryEvents,
    effective_memory_max_bytes: u64,
    peak_memory_charge_bytes: u64,
    removed: bool,
}

impl ContainedWorkerProcess {
    pub(crate) fn spawn(
        executable: &Path,
        args: &[OsString],
        options: &LaunchOptions,
        limits: ExecutionLimits,
    ) -> Result<Self, ContainmentError> {
        let cgroup = create_cgroup(limits.max_committed_memory_bytes())?;
        let mut guard = SpawnGuard::new(cgroup);
        let baseline_events = match read_events(guard.child_fd()) {
            Ok(events) => events,
            Err(error) => {
                return Err(guard.fail(error));
            }
        };
        let mut spec = match prepare_exec(executable, args, options) {
            Ok(spec) => spec,
            Err(error) => {
                return Err(guard.fail(error));
            }
        };
        let stdin = match pipe() {
            Ok(pipe) => pipe,
            Err(error) => {
                return Err(guard.fail(error));
            }
        };
        let stdout = match pipe() {
            Ok(pipe) => pipe,
            Err(error) => {
                return Err(guard.fail(error));
            }
        };
        let stderr = match pipe() {
            Ok(pipe) => pipe,
            Err(error) => {
                return Err(guard.fail(error));
            }
        };
        let error_pipe = match pipe() {
            Ok(pipe) => pipe,
            Err(error) => {
                return Err(guard.fail(error));
            }
        };
        // SAFETY: getpid has no pointer arguments and is safe to call in the launching parent.
        let parent_pid = unsafe { libc::getpid() };
        let mut pidfd: c_int = -1;
        let clone_args = CloneArgs {
            flags: CLONE_INTO_CGROUP | CLONE_PIDFD,
            pidfd: (&mut pidfd as *mut c_int) as u64,
            child_tid: 0,
            parent_tid: 0,
            exit_signal: libc::SIGCHLD as u64,
            stack: 0,
            stack_size: 0,
            tls: 0,
            set_tid: 0,
            set_tid_size: 0,
            cgroup: guard.child_fd() as u64,
        };
        // SAFETY: clone_args points to live, repr(C) storage and all referenced fds remain open
        // until the synchronous syscall returns; the kernel copies the structure immediately.
        let result = unsafe {
            libc::syscall(
                libc::SYS_clone3,
                &clone_args as *const CloneArgs,
                size_of::<CloneArgs>(),
            )
        };
        if result == 0 {
            // Allocation or locking here could deadlock before exec.
            // SAFETY: clone3 preserves the live allocations/fds; child_exec uses only prebuilt
            // pointers and async-signal-safe raw operations.
            unsafe {
                child_exec(
                    &mut spec,
                    stdin.read.as_raw_fd(),
                    stdout.write.as_raw_fd(),
                    stderr.write.as_raw_fd(),
                    [
                        stdin.write.as_raw_fd(),
                        stdout.read.as_raw_fd(),
                        stderr.read.as_raw_fd(),
                        error_pipe.read.as_raw_fd(),
                    ],
                    parent_pid,
                    error_pipe.write.as_raw_fd(),
                )
            }
        }
        if result < 0 {
            let error = std::io::Error::last_os_error();
            let initiating = unavailable(format!("clone3 with cgroup placement failed: {error}"));
            return Err(guard.fail(initiating));
        }
        let process_id = result as libc::pid_t;
        guard.record_process(process_id);
        let pidfd = if pidfd >= 0 {
            // SAFETY: clone3 returned this as a new owned pidfd, and no other owner exists.
            unsafe { OwnedFd::from_raw_fd(pidfd) }
        } else {
            let initiating = unavailable("clone3 did not return a pidfd");
            return Err(guard.fail(initiating));
        };
        drop(stdin.read);
        drop(stdout.write);
        drop(stderr.write);
        drop(error_pipe.write);
        // SAFETY: into_raw_fd transfers sole ownership of the live read end to File.
        let mut error_file = unsafe { std::fs::File::from_raw_fd(error_pipe.read.into_raw_fd()) };
        let mut launch_error = Vec::new();
        if let Err(error) = error_file.read_to_end(&mut launch_error) {
            let initiating = failed(format!("reading child launch status: {error}"));
            return Err(guard.fail(initiating));
        }
        if !launch_error.is_empty() {
            let errno = launch_error
                .get(..size_of::<c_int>())
                .and_then(|bytes| bytes.try_into().ok())
                .map(c_int::from_ne_bytes)
                .unwrap_or(libc::EIO);
            let initiating = failed(format!(
                "worker failed before exec: {}",
                std::io::Error::from_raw_os_error(errno)
            ));
            return Err(guard.fail(initiating));
        }
        let stdio = ContainedStdio {
            // SAFETY: each into_raw_fd transfers sole ownership of its live parent endpoint.
            stdin: unsafe { std::fs::File::from_raw_fd(stdin.write.into_raw_fd()) },
            // SAFETY: each into_raw_fd transfers sole ownership of its live parent endpoint.
            stdout: unsafe { std::fs::File::from_raw_fd(stdout.read.into_raw_fd()) },
            // SAFETY: each into_raw_fd transfers sole ownership of its live parent endpoint.
            stderr: unsafe { std::fs::File::from_raw_fd(stderr.read.into_raw_fd()) },
        };
        let cgroup = guard.disarm();
        let effective_memory_max_bytes = cgroup.effective_memory_max_bytes;
        let parent_cgroup = cgroup.parent;
        let child_cgroup = cgroup.child;
        let cgroup_name = cgroup.name;
        Ok(Self {
            parent_cgroup,
            cgroup: child_cgroup,
            cgroup_name,
            process_id,
            _pidfd: pidfd,
            stdio: Some(stdio),
            direct_exit: None,
            memory_evidence: None,
            baseline_events,
            effective_memory_max_bytes,
            peak_memory_charge_bytes: 0,
            removed: false,
        })
    }

    pub(crate) fn take_stdio(&mut self) -> Option<ContainedStdio> {
        self.stdio.take()
    }

    pub(crate) fn try_wait_direct_child(
        &mut self,
        deadline: Instant,
    ) -> Result<Option<DirectChildExit>, ContainmentError> {
        match self.try_wait_direct_child_raw() {
            Ok(result) => Ok(result),
            Err(error) => Err(combine_initiating_cleanup(error, self.cleanup(deadline))),
        }
    }

    fn try_wait_direct_child_raw(&mut self) -> Result<Option<DirectChildExit>, ContainmentError> {
        if let Some(exit) = self.direct_exit {
            return Ok(Some(exit));
        }
        let mut status = 0;
        loop {
            // SAFETY: process_id is the live direct child and status points to writable storage.
            let result = unsafe { libc::waitpid(self.process_id, &mut status, libc::WNOHANG) };
            if result == 0 {
                return Ok(None);
            }
            if result == self.process_id {
                return Ok(Some(self.record_exit(status)?));
            }
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            return Err(failed(format!("polling direct child: {error}")));
        }
    }

    pub(crate) fn poll_containment(
        &mut self,
        deadline: Instant,
    ) -> Result<Option<MemoryLimitEvidence>, ContainmentError> {
        match self.poll_containment_raw() {
            Ok(result) => Ok(result),
            Err(error) => Err(combine_initiating_cleanup(error, self.cleanup(deadline))),
        }
    }

    fn poll_containment_raw(&mut self) -> Result<Option<MemoryLimitEvidence>, ContainmentError> {
        self.observe_memory_peak()?;
        let events = read_events(self.cgroup.as_raw_fd())?;
        self.latch_memory_evidence(events)?;
        Ok(self.memory_evidence)
    }

    pub(crate) fn terminate_tree(&mut self, deadline: Instant) -> Result<(), ContainmentError> {
        if let Err(error) = self.terminate_tree_raw(deadline) {
            return Err(combine_initiating_cleanup(error, self.cleanup(deadline)));
        }
        Ok(())
    }

    fn terminate_tree_raw(&mut self, deadline: Instant) -> Result<(), ContainmentError> {
        write_at(self.cgroup.as_raw_fd(), "cgroup.kill", b"1")?;
        self.wait_tree_empty_raw(deadline)
    }

    pub(crate) fn wait_tree_empty(&mut self, deadline: Instant) -> Result<(), ContainmentError> {
        match self.wait_tree_empty_raw(deadline) {
            Ok(()) => Ok(()),
            Err(error) => Err(combine_initiating_cleanup(error, self.cleanup(deadline))),
        }
    }

    fn wait_tree_empty_raw(&mut self, deadline: Instant) -> Result<(), ContainmentError> {
        loop {
            let populated = read_cgroup_event(self.cgroup.as_raw_fd(), "populated")?;
            if populated == 0 {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(ContainmentError::DeadlineExceeded {
                    operation: "waiting for worker cgroup",
                });
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    pub(crate) fn reap_direct_child(
        &mut self,
        deadline: Instant,
    ) -> Result<DirectChildExit, ContainmentError> {
        match self.reap_direct_child_raw(deadline) {
            Ok(result) => Ok(result),
            Err(error) => Err(combine_initiating_cleanup(error, self.cleanup(deadline))),
        }
    }

    fn reap_direct_child_raw(
        &mut self,
        deadline: Instant,
    ) -> Result<DirectChildExit, ContainmentError> {
        if let Some(exit) = self.direct_exit {
            return Ok(exit);
        }
        loop {
            if let Some(exit) = self.try_wait_direct_child_raw()? {
                return Ok(exit);
            }
            if Instant::now() >= deadline {
                return Err(ContainmentError::DeadlineExceeded {
                    operation: "reaping direct worker child",
                });
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    pub(crate) fn final_evidence_and_peak(
        &mut self,
        deadline: Instant,
    ) -> Result<FinalEvidence, ContainmentError> {
        match self.final_evidence_and_peak_raw() {
            Ok(result) => Ok(result),
            Err(error) => Err(combine_initiating_cleanup(error, self.cleanup(deadline))),
        }
    }

    fn final_evidence_and_peak_raw(&mut self) -> Result<FinalEvidence, ContainmentError> {
        let mut failures = Vec::new();
        if self.direct_exit.is_none() {
            failures.push("direct worker child has not been reaped".to_string());
        }
        if let Err(error) = self.observe_memory_peak() {
            failures.push(error.to_string());
        }
        match read_events(self.cgroup.as_raw_fd()) {
            Ok(events) => {
                if let Err(error) = self.latch_memory_evidence(events) {
                    failures.push(error.to_string());
                }
            }
            Err(error) => failures.push(error.to_string()),
        }
        match read_cgroup_event(self.cgroup.as_raw_fd(), "populated") {
            Ok(0) => {}
            Ok(_) => failures.push("worker cgroup is still populated during finalization".into()),
            Err(error) => failures.push(error.to_string()),
        }
        if failures.is_empty() {
            if let Err(error) = self.remove_cgroup() {
                failures.push(error.to_string());
            }
        }
        if failures.is_empty() {
            Ok(FinalEvidence {
                memory_limit: self.memory_evidence,
                peak_memory_charge_bytes: self.peak_memory_charge_bytes,
            })
        } else {
            Err(failed(format!(
                "worker finalization failed: {}",
                failures.join("; ")
            )))
        }
    }

    fn cleanup(&mut self, deadline: Instant) -> Result<(), ContainmentError> {
        let report = {
            let context = CleanupContext {
                parent: self.parent_cgroup.as_raw_fd(),
                child: self.cgroup.as_raw_fd(),
                name: &self.cgroup_name,
                process_id: Some(self.process_id),
                direct_exit: self.direct_exit,
                baseline_events: Some(self.baseline_events),
                effective_memory_max_bytes: Some(self.effective_memory_max_bytes),
                memory_evidence: self.memory_evidence,
                peak_memory_charge_bytes: self.peak_memory_charge_bytes,
                removed: self.removed,
            };
            context.run(deadline)
        };
        self.direct_exit = report.direct_exit;
        self.memory_evidence = report.memory_evidence;
        self.peak_memory_charge_bytes = report.peak_memory_charge_bytes;
        self.removed = report.removed;
        report.result
    }

    fn record_exit(&mut self, status: c_int) -> Result<DirectChildExit, ContainmentError> {
        let termination = decode_wait_status(status)?;
        let exit = DirectChildExit {
            process_id: self.process_id as u32,
            termination,
        };
        self.direct_exit = Some(exit);
        Ok(exit)
    }

    fn observe_memory_peak(&mut self) -> Result<(), ContainmentError> {
        self.peak_memory_charge_bytes = self
            .peak_memory_charge_bytes
            .max(read_u64_at(self.cgroup.as_raw_fd(), "memory.peak")?);
        Ok(())
    }

    fn latch_memory_evidence(&mut self, events: MemoryEvents) -> Result<(), ContainmentError> {
        latch_memory_evidence_at(
            self.cgroup.as_raw_fd(),
            self.baseline_events,
            self.effective_memory_max_bytes,
            self.peak_memory_charge_bytes,
            &mut self.memory_evidence,
            events,
        )
    }

    fn remove_cgroup(&mut self) -> Result<(), ContainmentError> {
        if self.removed {
            return Ok(());
        }
        // SAFETY: parent_cgroup is an owned directory fd and cgroup_name is a live NUL-terminated
        // name; unlinkat performs no ownership transfer of either pointer.
        let result = unsafe {
            libc::unlinkat(
                self.parent_cgroup.as_raw_fd(),
                self.cgroup_name.as_ptr(),
                AT_REMOVEDIR,
            )
        };
        if result != 0 {
            let error = std::io::Error::last_os_error();
            return Err(failed(format!("removing worker cgroup: {error}")));
        }
        self.removed = true;
        Ok(())
    }
}

impl Drop for ContainedWorkerProcess {
    fn drop(&mut self) {
        if !self.removed {
            let _ = self.cleanup(Instant::now() + Duration::from_secs(5));
        }
    }
}

fn configure_child_cgroup(child: RawFd, requested: u64) -> Result<u64, ContainmentError> {
    if read_text_at(child, "cgroup.type")?.trim() != "domain" {
        return Err(unavailable(
            "generated worker cgroup is not a domain cgroup",
        ));
    }
    for surface in [
        "memory.max",
        "memory.oom.group",
        "cgroup.events",
        "memory.events",
        "memory.peak",
    ] {
        let _ = open_at(child, &cstring(surface)?, libc::O_RDONLY)?;
    }
    let _ = open_at(child, &cstring("cgroup.procs")?, libc::O_WRONLY)?;
    let _ = open_at(child, &cstring("cgroup.kill")?, libc::O_WRONLY)?;
    write_at(child, "memory.max", requested.to_string().as_bytes())?;
    write_at(child, "memory.oom.group", b"1")?;
    if let Some(swap) = open_optional_at(child, &cstring("memory.swap.max")?, libc::O_WRONLY)? {
        // SAFETY: into_raw_fd transfers sole ownership of the opened swap control file.
        let mut file = unsafe { std::fs::File::from_raw_fd(swap.into_raw_fd()) };
        file.write_all(b"0").map_err(|error| {
            unavailable(format!("writing cgroup surface memory.swap.max: {error}"))
        })?;
    }
    let effective = read_u64_at(child, "memory.max")?;
    if effective == 0 || effective > requested {
        return Err(unavailable(format!(
            "kernel effective memory.max {effective} is outside requested positive cap {requested}"
        )));
    }
    Ok(effective)
}

fn remove_named_cgroup(parent: RawFd, name: &CString) -> Result<(), ContainmentError> {
    // SAFETY: cgroup parent fd and name are owned/live and the kernel reads the name immediately.
    let result = unsafe { libc::unlinkat(parent, name.as_ptr(), AT_REMOVEDIR) };
    if result != 0 {
        return Err(failed(format!(
            "removing worker cgroup: {}",
            std::io::Error::last_os_error()
        )));
    }
    Ok(())
}

fn combine_initiating_cleanup(
    initiating: ContainmentError,
    cleanup: Result<(), ContainmentError>,
) -> ContainmentError {
    match cleanup {
        Ok(()) => initiating,
        Err(error) => failed(format!("{initiating}; cleanup failed: {error}")),
    }
}

fn wait_cgroup_empty(cgroup: RawFd, deadline: Instant) -> Result<(), ContainmentError> {
    loop {
        if read_cgroup_event(cgroup, "populated")? == 0 {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(ContainmentError::DeadlineExceeded {
                operation: "waiting for failed worker cgroup",
            });
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn decode_wait_status(status: c_int) -> Result<ChildTermination, ContainmentError> {
    if libc::WIFEXITED(status) {
        Ok(ChildTermination::Exited(libc::WEXITSTATUS(status) as u32))
    } else if libc::WIFSIGNALED(status) {
        Ok(ChildTermination::Signaled(libc::WTERMSIG(status) as i32))
    } else {
        Err(failed("waitpid returned a non-terminal child status"))
    }
}

fn reap_process(process_id: libc::pid_t, deadline: Instant) -> Result<c_int, ContainmentError> {
    let mut status = 0;
    loop {
        // SAFETY: process_id is the owned direct child and status points to writable storage.
        let result = unsafe { libc::waitpid(process_id, &mut status, libc::WNOHANG) };
        if result == process_id {
            return Ok(status);
        }
        if result == 0 {
            if Instant::now() >= deadline {
                return Err(ContainmentError::DeadlineExceeded {
                    operation: "reaping worker child",
                });
            }
            std::thread::sleep(Duration::from_millis(2));
            continue;
        }
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::EINTR) {
            if Instant::now() >= deadline {
                return Err(ContainmentError::DeadlineExceeded {
                    operation: "reaping worker child",
                });
            }
            continue;
        }
        return Err(failed(format!("reaping worker child: {error}")));
    }
}

#[cfg(test)]
mod tests;
