//! The spawn guard, cgroup creation and cleanup.

use super::cgroup_hierarchy::DelegatedRoot;
use super::*;

pub(super) struct CreatedCgroup {
    pub(super) parent: OwnedFd,
    pub(super) child: OwnedFd,
    pub(super) name: CString,
    pub(super) effective_memory_max_bytes: u64,
}

pub(super) struct SpawnGuard {
    cgroup: Option<CreatedCgroup>,
    process_id: Option<libc::pid_t>,
    // Explicit failures consume the emergency cleanup attempt; Drop handles only unwinds.
    cleanup_claimed: bool,
}

impl SpawnGuard {
    pub(super) fn new(cgroup: CreatedCgroup) -> Self {
        Self {
            cgroup: Some(cgroup),
            process_id: None,
            cleanup_claimed: false,
        }
    }

    pub(super) fn child_fd(&self) -> RawFd {
        self.cgroup
            .as_ref()
            .expect("spawn guard retains cgroup")
            .child
            .as_raw_fd()
    }

    pub(super) fn record_process(&mut self, process_id: libc::pid_t) {
        self.process_id = Some(process_id);
    }

    pub(super) fn fail(&mut self, initiating: ContainmentError) -> ContainmentError {
        self.cleanup_claimed = true;
        combine_initiating_cleanup(initiating, self.cleanup())
    }

    pub(super) fn disarm(mut self) -> CreatedCgroup {
        self.cgroup.take().expect("spawn guard retains cgroup")
    }

    fn cleanup(&mut self) -> Result<(), ContainmentError> {
        let Some(cgroup) = self.cgroup.as_ref() else {
            return Ok(());
        };
        if let Some(process_id) = self.process_id {
            let report = CleanupContext {
                parent: cgroup.parent.as_raw_fd(),
                child: cgroup.child.as_raw_fd(),
                name: &cgroup.name,
                process_id: Some(process_id),
                direct_exit: None,
                baseline_events: None,
                effective_memory_max_bytes: None,
                memory_evidence: None,
                peak_memory_charge_bytes: 0,
                removed: false,
            }
            .run(Instant::now() + Duration::from_secs(5));
            if report.removed {
                self.cgroup.take();
            }
            report.result
        } else {
            let result = remove_named_cgroup(cgroup.parent.as_raw_fd(), &cgroup.name);
            if result.is_ok() {
                self.cgroup.take();
            }
            result
        }
    }
}

impl Drop for SpawnGuard {
    fn drop(&mut self) {
        if !self.cleanup_claimed {
            let _ = self.cleanup();
        }
    }
}

pub(super) struct CleanupReport {
    pub(super) result: Result<(), ContainmentError>,
    pub(super) direct_exit: Option<DirectChildExit>,
    pub(super) memory_evidence: Option<MemoryLimitEvidence>,
    pub(super) peak_memory_charge_bytes: u64,
    pub(super) removed: bool,
}

pub(super) struct CleanupContext<'a> {
    pub(super) parent: RawFd,
    pub(super) child: RawFd,
    pub(super) name: &'a CString,
    pub(super) process_id: Option<libc::pid_t>,
    pub(super) direct_exit: Option<DirectChildExit>,
    pub(super) baseline_events: Option<MemoryEvents>,
    pub(super) effective_memory_max_bytes: Option<u64>,
    pub(super) memory_evidence: Option<MemoryLimitEvidence>,
    pub(super) peak_memory_charge_bytes: u64,
    pub(super) removed: bool,
}

impl CleanupContext<'_> {
    pub(super) fn run(mut self, deadline: Instant) -> CleanupReport {
        let mut failures = Vec::new();
        if self.removed {
            if self.direct_exit.is_none() {
                match self.process_id {
                    Some(process_id) => match reap_process(process_id, deadline) {
                        Ok(status) => match decode_wait_status(status) {
                            Ok(termination) => {
                                self.direct_exit = Some(DirectChildExit {
                                    process_id: process_id as u32,
                                    termination,
                                });
                            }
                            Err(error) => failures.push(error.to_string()),
                        },
                        Err(error) => failures.push(error.to_string()),
                    },
                    None => failures.push("removed worker has no process identity".to_string()),
                }
            }
            return CleanupReport {
                result: if failures.is_empty() {
                    Ok(())
                } else {
                    Err(failed(format!(
                        "worker cleanup failed: {}",
                        failures.join("; ")
                    )))
                },
                direct_exit: self.direct_exit,
                memory_evidence: self.memory_evidence,
                peak_memory_charge_bytes: self.peak_memory_charge_bytes,
                removed: true,
            };
        }
        if let Some(process_id) = self.process_id {
            if let Err(error) = write_at(self.child, "cgroup.kill", b"1") {
                failures.push(error.to_string());
            }
            if let Err(error) = wait_cgroup_empty(self.child, deadline) {
                failures.push(error.to_string());
            }
            if self.direct_exit.is_none() {
                match reap_process(process_id, deadline) {
                    Ok(status) => match decode_wait_status(status) {
                        Ok(termination) => {
                            self.direct_exit = Some(DirectChildExit {
                                process_id: process_id as u32,
                                termination,
                            });
                        }
                        Err(error) => failures.push(error.to_string()),
                    },
                    Err(error) => failures.push(error.to_string()),
                }
            }
            match read_u64_at(self.child, "memory.peak") {
                Ok(peak) => self.peak_memory_charge_bytes = self.peak_memory_charge_bytes.max(peak),
                Err(error) => failures.push(error.to_string()),
            }
            match read_events(self.child) {
                Ok(events) => {
                    if let (Some(baseline), Some(effective)) =
                        (self.baseline_events, self.effective_memory_max_bytes)
                    {
                        if let Err(error) = latch_memory_evidence_at(
                            self.child,
                            baseline,
                            effective,
                            self.peak_memory_charge_bytes,
                            &mut self.memory_evidence,
                            events,
                        ) {
                            failures.push(error.to_string());
                        }
                    }
                }
                Err(error) => failures.push(error.to_string()),
            }
        }
        if !self.removed {
            if let Err(error) = remove_named_cgroup(self.parent, self.name) {
                failures.push(error.to_string());
            } else {
                self.removed = true;
            }
        }
        let result = if failures.is_empty() {
            Ok(())
        } else {
            Err(failed(format!(
                "worker cleanup failed: {}",
                failures.join("; ")
            )))
        };
        CleanupReport {
            result,
            direct_exit: self.direct_exit,
            memory_evidence: self.memory_evidence,
            peak_memory_charge_bytes: self.peak_memory_charge_bytes,
            removed: self.removed,
        }
    }
}

pub(super) fn create_cgroup(memory_limit: u64) -> Result<CreatedCgroup, ContainmentError> {
    let delegated = DelegatedRoot::resolve()?;
    let parent = delegated.directory;
    let mut id = NEXT_CGROUP_ID.fetch_add(1, Ordering::Relaxed);
    let (name, child) = loop {
        let candidate = CString::new(format!(
            "{CHILD_CGROUP_PREFIX}{}-{}",
            // SAFETY: getpid has no pointer arguments and is safe to call in the parent.
            unsafe { libc::getpid() },
            id
        ))
        .map_err(|_| failed("generated cgroup name contains NUL"))?;
        // SAFETY: parent fd is owned and candidate remains live and NUL-terminated for the call.
        let made = unsafe { libc::mkdirat(parent.as_raw_fd(), candidate.as_ptr(), 0o700) };
        if made == 0 {
            let fd = match open_at(
                parent.as_raw_fd(),
                &candidate,
                libc::O_RDONLY | libc::O_DIRECTORY,
            ) {
                Ok(fd) => fd,
                Err(error) => {
                    return Err(combine_initiating_cleanup(
                        error,
                        remove_named_cgroup(parent.as_raw_fd(), &candidate),
                    ));
                }
            };
            break (candidate, fd);
        }
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::EEXIST) {
            id = id.wrapping_add(1);
            continue;
        }
        return Err(unavailable(format!(
            "creating delegated worker cgroup: {error}"
        )));
    };
    let effective = match configure_child_cgroup(child.as_raw_fd(), memory_limit) {
        Ok(effective) => effective,
        Err(error) => {
            return Err(combine_initiating_cleanup(
                error,
                remove_named_cgroup(parent.as_raw_fd(), &name),
            ));
        }
    };
    Ok(CreatedCgroup {
        parent,
        child,
        name,
        effective_memory_max_bytes: effective,
    })
}
