//! Cell formatting and the optional-sum rules for the stats report tables.

pub(super) fn fmt_ms(ns: Option<i64>) -> String {
    match ns {
        Some(v) => format!("{:.3}", v as f64 / 1e6),
        None => "-".to_string(),
    }
}

pub(super) fn fmt_pct(v: Option<i64>, total: Option<i64>) -> String {
    match (v, total) {
        (Some(v), Some(total)) if total > 0 => {
            format!("{:.1}%", v as f64 / total as f64 * 100.0)
        }
        _ => "-".to_string(),
    }
}

pub(super) fn fmt_amp(attempts: Option<i64>, outputs: Option<i64>) -> String {
    match (attempts, outputs) {
        (Some(a), Some(o)) if a > 0 => format!("{:.2}", o as f64 / a as f64),
        _ => "-".to_string(),
    }
}

pub(super) fn fmt_opt_i64(v: Option<i64>) -> String {
    v.map(|v| v.to_string()).unwrap_or_else(|| "-".to_string())
}

// Sum the measured subset, but preserve the difference between no measurement and measured zero.
pub(super) fn sum_optional<I>(values: I) -> Option<i64>
where
    I: IntoIterator<Item = Option<i64>>,
{
    let mut total = 0;
    let mut any = false;
    for value in values.into_iter().flatten() {
        any = true;
        total += value;
    }
    any.then_some(total)
}

// A subtotal is unavailable when any row lacks the measurement.
pub(super) fn sum_complete<I>(values: I) -> Option<i64>
where
    I: IntoIterator<Item = Option<i64>>,
{
    let mut total = 0;
    let mut any = false;
    for value in values {
        let value = value?;
        any = true;
        total += value;
    }
    any.then_some(total)
}
