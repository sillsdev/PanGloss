//! The summary's `queries` object: one entry per query, keyed by query name.

use std::collections::BTreeMap;

use pg_foma::cascade_intersect::query::MemberStatus;
use serde_json::{json, Value};

use super::query_run::{Cell, QueryRun, Reasons};

fn member_json(m: &pg_foma::cascade_intersect::query::MemberReport) -> Value {
    let mut o = serde_json::Map::new();
    o.insert("kind".into(), json!(m.kind));
    if let Some(id) = &m.id {
        o.insert("id".into(), json!(id));
    }
    o.insert("status".into(), json!(m.status.label()));
    if let Some(code) = m.code {
        o.insert("code".into(), json!(code));
    }
    o.insert("matched".into(), json!(m.matched));
    Value::Object(o)
}

/// The summary's `queries` object: one object per query, keyed by query name (names are unique).
pub(super) fn summary_json(
    runs: &[QueryRun],
    reasons: &Reasons,
    counts: &[u64],
    plain_no: &[bool],
    staged_no_limit: usize,
) -> Value {
    let list: serde_json::Map<String, Value> = runs
        .iter()
        .map(|run| {
            let mut rows = [0u64; 3];
            let mut tokens = [0u64; 3];
            let mut by_reason: BTreeMap<&str, u64> = BTreeMap::new();
            for (i, count) in counts.iter().enumerate() {
                let override_no = i < staged_no_limit && plain_no.get(i).copied().unwrap_or(false);
                let cell = run.cell_code(i, reasons, override_no);
                let slot = match cell.0 {
                    Cell::Maybe => 0,
                    Cell::No => 1,
                    Cell::Undecided => 2,
                };
                rows[slot] += 1;
                tokens[slot] = tokens[slot].saturating_add(*count);
                if let Some(r) = cell.1 {
                    *by_reason.entry(r).or_default() += 1;
                }
            }
            let status = if run.refused() {
                MemberStatus::Refused
            } else {
                run.resolved.status
            };
            let expands = &run.resolved.expands;
            let mut object = json!({
                "status": status.label(),
                "expands": {
                    "roots": expands.roots,
                    "rules": expands.rules,
                    "phonRules": expands.phon_rules,
                    "layers": run.carriers,
                },
                "members": run.resolved.members.iter().map(member_json).collect::<Vec<_>>(),
                "counts": {"maybe": rows[0], "no": rows[1], "undecided": rows[2]},
                "tokenCounts": {"maybe": tokens[0], "no": tokens[1], "undecided": tokens[2]},
                "undecidedByReason": by_reason,
                "carrierLayers": run.carriers,
                "buildSeconds": run.build_seconds,
                "runSeconds": run.run_seconds,
                "screen": run.stats.map(|(preimages, cycle_skips, table_bytes)| json!({
                    "preimages": preimages, "cycleSkips": cycle_skips, "tableBytes": table_bytes,
                })),
            });
            if let (Some(code), Some(map)) = (&run.refusal, object.as_object_mut()) {
                map.insert("code".into(), json!(code));
            }
            if let (Some(gate), Some(map)) = (&run.env_gate, object.as_object_mut()) {
                map.insert("envGate".into(), gate.clone());
            }
            if let (Some(head), Some(map)) = (&run.head, object.as_object_mut()) {
                map.insert("headRoots".into(), head.clone());
            }
            (run.name.clone(), object)
        })
        .collect();
    Value::Object(list)
}
