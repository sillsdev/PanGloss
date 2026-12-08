//! Reading and latching cgroup memory events.

use super::*;

#[derive(Default, Clone, Copy)]
pub(super) struct MemoryEvents {
    max: u64,
    oom_kill: u64,
}

pub(super) fn latch_memory_evidence_at(
    child: RawFd,
    baseline: MemoryEvents,
    effective_memory_max_bytes: u64,
    peak_memory_charge_bytes: u64,
    memory_evidence: &mut Option<MemoryLimitEvidence>,
    events: MemoryEvents,
) -> Result<(), ContainmentError> {
    if memory_evidence.is_some() {
        return Ok(());
    }
    let max_delta = events.max.saturating_sub(baseline.max);
    let oom_delta = events.oom_kill.saturating_sub(baseline.oom_kill);
    let (Some(max_delta), Some(oom_delta)) = (
        std::num::NonZeroU64::new(max_delta),
        std::num::NonZeroU64::new(oom_delta),
    ) else {
        return Ok(());
    };
    *memory_evidence = Some(MemoryLimitEvidence::LinuxCgroupV2MemoryLimitViolation {
        effective_memory_max_bytes,
        memory_peak_bytes: peak_memory_charge_bytes,
        oom_kill_count_delta: oom_delta,
        max_event_count_delta: max_delta,
    });
    write_at(child, "cgroup.kill", b"1")
}

pub(super) fn read_cgroup_event(dir: RawFd, wanted: &str) -> Result<u64, ContainmentError> {
    parse_cgroup_event_value(&read_text_at(dir, "cgroup.events")?, wanted)
        .map_err(|detail| failed(format!("cgroup.events {detail} for {wanted}")))
}

pub(super) fn parse_cgroup_event_value(text: &str, wanted: &str) -> Result<u64, &'static str> {
    let mut value = None;
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let mut fields = line.split_whitespace();
        let Some(name) = fields.next() else {
            return Err("contains a malformed record");
        };
        let Some(raw_value) = fields.next() else {
            return Err("contains a truncated record");
        };
        if fields.next().is_some() {
            return Err("contains an extra field");
        }
        let numeric = raw_value
            .parse()
            .map_err(|_| "record value is not numeric")?;
        if name == wanted {
            if value.is_some() {
                return Err("contains a duplicate requested record");
            }
            value = Some(numeric);
        }
    }
    value.ok_or("has no requested record")
}

pub(super) fn read_events(dir: RawFd) -> Result<MemoryEvents, ContainmentError> {
    parse_memory_events(&read_text_at(dir, "memory.events")?)
        .map_err(|detail| failed(format!("memory.events {detail}")))
}

pub(super) fn parse_memory_events(text: &str) -> Result<MemoryEvents, &'static str> {
    let mut events = MemoryEvents::default();
    let mut saw_max = false;
    let mut saw_oom_kill = false;
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let mut fields = line.split_whitespace();
        let Some(name) = fields.next() else {
            return Err("contains a malformed record");
        };
        let Some(value) = fields.next() else {
            return Err("contains a truncated record");
        };
        if fields.next().is_some() {
            return Err("contains an invalid record");
        }
        let numeric = value.parse().map_err(|_| "record value is not numeric")?;
        match name {
            "max" => {
                if saw_max {
                    return Err("contains duplicate max records");
                }
                events.max = numeric;
                saw_max = true;
            }
            "oom_kill" => {
                if saw_oom_kill {
                    return Err("contains duplicate oom_kill records");
                }
                events.oom_kill = numeric;
                saw_oom_kill = true;
            }
            _ => {}
        }
    }
    if !saw_max || !saw_oom_kill {
        return Err("lacks required max and oom_kill records");
    }
    Ok(events)
}
