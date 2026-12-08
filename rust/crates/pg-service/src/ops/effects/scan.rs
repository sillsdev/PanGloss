//! Matching one rule's left-hand side against an allomorph's form, under a matcher budget.

use super::*;

/// Matches one rule's left-hand side against every run of `form`, under a matcher budget.
#[cfg(test)]
pub(super) fn scan_form(
    g: &Grammar,
    compiled: &CompiledLhs,
    form: &AllomorphForm,
    deadline: Instant,
    work: usize,
) -> LhsVerdict {
    scan_form_with(g, compiled, form, deadline, work, None)
}

/// [`scan_form`] that also stops when `cancel` is set.
pub(super) fn scan_form_with(
    g: &Grammar,
    compiled: &CompiledLhs,
    form: &AllomorphForm,
    deadline: Instant,
    work: usize,
    cancel: Option<pg_fst::work::CancelFlag>,
) -> LhsVerdict {
    let table = &g.char_tables[compiled.table.0 as usize];
    let remaining = deadline.saturating_duration_since(Instant::now());
    let budget = WorkBudget::new(work)
        .with_timeout(Some(remaining))
        .with_cancel(cancel);
    let mut spans = Vec::new();
    let mut straddles = false;
    let mut offset = 0usize;
    let mut underspecified = false;
    {
        let _scope = budget.enter();
        for run in &form.runs {
            let Ok(shape) = segment_with_features(g, table, run) else {
                return LhsVerdict::Unknown("form_not_segmentable_in_stratum");
            };
            let count = segment_count(&shape);
            underspecified |= has_underspecified_segment(g, compiled.table, &shape);
            spans.extend(
                compiled
                    .full
                    .matches(g, &shape)
                    .into_iter()
                    .map(|m| (m.start + offset, m.end + offset)),
            );
            if let (false, Ok(probes)) = (straddles, &compiled.straddle) {
                straddles = probes.may_straddle(g, &shape);
            }
            offset += count;
        }
    }
    if budget.stopped() || budget.retained_capped() {
        return if budget.cancelled() {
            LhsVerdict::Cancelled
        } else if budget.timed_out() {
            LhsVerdict::Deadline
        } else {
            LhsVerdict::Unknown("lhs_match_budget")
        };
    }
    spans.retain(|(start, end)| start < end);
    if !spans.is_empty() {
        spans.sort_unstable();
        spans.dedup();
        LhsVerdict::Inside(spans)
    } else if straddles {
        LhsVerdict::Straddles
    } else if let Err(reason) = compiled.straddle {
        LhsVerdict::Unknown(reason)
    } else if form.opaque {
        LhsVerdict::Unknown("form_partly_unmodelled")
    } else if underspecified {
        LhsVerdict::Unknown("underspecified_segments")
    } else {
        LhsVerdict::NotOnForm
    }
}
