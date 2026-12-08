//! The per-word work units and wall clock `match`, `inventory` and `effects` take from a request.

use std::time::Duration;

use pg_parse::Morpher;

use crate::envelope::{ErrorBody, ErrorCode};

/// Per-word matcher work units when the request names none; the server's own `--work-cap` is the ceiling.
pub const DEFAULT_MAX_WORK: usize = 50_000_000;
/// Per-word wall clock when neither the request nor `--word-timeout-ms` names one.
pub const DEFAULT_WORD_TIMEOUT_MS: u64 = 10_000;
/// The longest per-word wall clock a request may name.
pub const MAX_WORD_TIMEOUT_MS: u64 = 600_000;

/// A request's work and time budget, bounded by the server's ceilings.
pub(crate) fn request_budget(
    max_work: Option<u64>,
    word_timeout_ms: Option<u64>,
    morpher: &Morpher<'_>,
) -> Result<(usize, Duration), ErrorBody> {
    let server_cap = morpher.work_cap().max(1);
    let max_work = match max_work {
        None => DEFAULT_MAX_WORK.min(server_cap),
        Some(n) if n >= 1 && n as usize <= server_cap => n as usize,
        Some(_) => return Err(out_of_range("maxWork", server_cap)),
    };
    let word_timeout = match word_timeout_ms {
        None | Some(0) => morpher
            .word_timeout()
            .unwrap_or(Duration::from_millis(DEFAULT_WORD_TIMEOUT_MS)),
        Some(n) if n <= MAX_WORD_TIMEOUT_MS => Duration::from_millis(n),
        Some(_) => return Err(out_of_range("wordTimeoutMs", MAX_WORD_TIMEOUT_MS as usize)),
    };
    Ok((max_work, word_timeout))
}

/// The refusal of an integer request field outside `1..=hard`.
pub(crate) fn out_of_range(field: &str, hard: usize) -> ErrorBody {
    ErrorBody::new(
        ErrorCode::BadRequest,
        format!("\"{field}\" must be an integer from 1 to {hard}"),
    )
}
