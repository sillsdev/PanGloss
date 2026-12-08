//! Lexc lexicon header and entry writers.

use super::lexc_text::escape_lexc_text;
use super::*;

pub(crate) fn write_lexicon_header(out: &mut String, name: &str) {
    out.push_str("\nLEXICON ");
    out.push_str(name);
    out.push('\n');
}

/// A bare continuation-only line (standard lexc idiom for a pure structural redirect — no symbols
/// consumed on either tape).
pub(crate) fn write_bare(out: &mut String, continuation: &str, counts: &mut EmitCounts) {
    out.push_str(continuation);
    out.push_str(" ;\n");
    counts.lexc_lines += 1;
}

/// Every emitted entry funnels through this one function, which is what lets `PrecisionEmit::tagged_lower` gate the ENVIRONMENT family without touching each call site's own logic; byte-identical to the pre-precision-knob emitter under `PrecisionConfig::Strip` (pinned by `precision_emit_tagged_lower_is_passthrough_under_strip`).
#[allow(clippy::too_many_arguments)]
pub(super) fn write_tag_entry(
    out: &mut String,
    tag_lexc: &str,
    surface: &str,
    continuation: &str,
    counts: &mut EmitCounts,
    pk: &mut PrecisionEmit,
    owner: Option<AllomorphId>,
) {
    let escaped = escape_lexc_text(surface);
    let lower = pk.tagged_lower(surface, &escaped, owner);
    out.push_str(tag_lexc);
    out.push(':');
    out.push_str(&lower);
    out.push(' ');
    out.push_str(continuation);
    out.push_str(" ;\n");
    counts.lexc_lines += 1;
}

/// A surface-only entry for a circumfix's non-tag-bearing half.
pub(super) fn write_untagged_entry(
    out: &mut String,
    text: &str,
    continuation: &str,
    counts: &mut EmitCounts,
) {
    if text.is_empty() {
        out.push_str(continuation);
        out.push_str(" ;\n");
        counts.lexc_lines += 1;
        return;
    }
    out.push_str("0:");
    out.push_str(&escape_lexc_text(text));
    out.push(' ');
    out.push_str(continuation);
    out.push_str(" ;\n");
    counts.lexc_lines += 1;
}
