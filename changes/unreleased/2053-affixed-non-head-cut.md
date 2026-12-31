---
breaking: true
---
- Compound non-head depth check now requires `member_can_finish` before reporting a word capped, and reports the fixed depth bound explicitly as `depth_capped` (`depthCapped` in JSON verdicts and CLI completion metadata, `LimitReason::DepthCapped`, `FailureStatus::DepthCap`, `depth_limit` in diagnostic evidence and `record-v1.schema.json`) while keeping `capped` true for compatibility; Rust callers constructing `ParseOutcome`, `StopReasons`, or `WordVerdict` must initialize `depth_capped`, and exhaustive matches on `LimitReason` or `FailureStatus` must handle the new variant (#2053)
