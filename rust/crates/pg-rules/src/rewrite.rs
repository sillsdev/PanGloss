//! Rewrite (phonological) rule application: `synthesize` applies a rule forward, `analyze`
//! un-applies it. The three rewrite shapes — feature-change, deletion/narrowing, and epenthesis —
//! are dispatched by C#'s LHS-vs-RHS child-count rule.
//!
//! HermitCrab threads three engine-only symbolic features through matching that the frozen
//! `pg_shape`/`pg_fst` contracts do not encode as lanes, so each has a local stand-in:
//! - **`Type`** becomes `NodeKind` plus which nodes reach the matcher at all (synthesis feeds
//!   segments and boundaries, analysis only segments) plus the anchor endpoints;
//! - **`Modified`** becomes `MutNode::dirty`. The iterative loop's primary termination is still the
//!   cursor advance; `dirty` only provides the re-match guard C#'s `Modified=Clean` LHS gives;
//! - **`Deletion`** becomes `MutNode::deleted` on synthesis, a physical delete on analysis.
//!
//! `pg_fst` can bind neither alpha variables nor `UseDefaults` feature defaults, so a compiled FST
//! here is an over-approximation: every site that matches one must re-check the candidate span
//! against real node lanes afterwards.

use pg_fst::{Direction, Fst};
use pg_grammar_model::model::{Grammar, Pattern, RewriteRuleDef, TableId};

use self::mut_shape::full_mask;
use crate::bridge::{CompiledPattern, PatternBridge, UNCONSTRAINED};

pub mod agreement;
pub mod analysis;
pub mod analysis_narrowing;
mod deletion_condition;
pub mod deletion_shapes;
pub mod deletion_star;
pub mod deletion_tail;
pub mod env;
pub mod gating;
pub mod joint_deletion;
pub mod mut_shape;
pub mod prule_cache;
pub mod site_filter;
pub(crate) mod star_set;
mod suffix_order;
pub mod synthesis;

// Mutable working shape — C# `Shape` plus the Optional/Deleted/Dirty flags `pg_shape` omits.

pub(super) fn dir_of(rule: &RewriteRuleDef) -> Direction {
    dir_from_model(rule.dir)
}

/// `pg_grammar_model::model::Dir` → `pg_fst::Direction`. `pub(crate)` so `pg_rules::metathesis` (whose
/// `MetathesisRuleDef.dir` is the same model `Dir`) can reuse it instead of duplicating the match.
pub(crate) fn dir_from_model(d: pg_grammar_model::model::Dir) -> Direction {
    match d {
        pg_grammar_model::model::Dir::LeftToRight => Direction::LeftToRight,
        pg_grammar_model::model::Dir::RightToLeft => Direction::RightToLeft,
    }
}

pub(crate) fn reverse(d: Direction) -> Direction {
    match d {
        Direction::LeftToRight => Direction::RightToLeft,
        Direction::RightToLeft => Direction::LeftToRight,
    }
}

/// Convert driver full-mask lanes to FST-facing lanes (unconstrained `full_mask` → `u64::MAX`) so the compiled constraint canonicalizes and matches identically.
pub(super) fn to_fst_lanes(g: &Grammar, lanes: &[u64]) -> Vec<u64> {
    lanes
        .iter()
        .enumerate()
        .map(|(f, &l)| {
            if l == full_mask(g, f) {
                UNCONSTRAINED
            } else {
                l
            }
        })
        .collect()
}

/// Compile an LHS `Pattern` to a target FST via the bridge (deterministic for synthesis).
pub(super) fn lhs_fst(
    g: &Grammar,
    table_id: TableId,
    lhs: &Pattern,
    dir: Direction,
    deterministic: bool,
) -> Fst {
    let mut compiled = lhs_pattern(g, table_id, lhs, deterministic);
    // `pg_fst` never reorders internally (see `compile_lane_fst`); unreversed, a right-to-left multi-segment LHS matches only its own mirror image.
    if dir == Direction::RightToLeft {
        compiled.input.nodes.reverse();
    }
    compiled.input.compile_with_direction(dir)
}

/// `lhs_fst` before compilation, its nodes in document order.
pub(super) fn lhs_pattern(
    g: &Grammar,
    table_id: TableId,
    lhs: &Pattern,
    deterministic: bool,
) -> CompiledPattern {
    PatternBridge::new(g)
        .with_table(table_id)
        .strrep(true)
        .deterministic(deterministic)
        .compile_pattern(lhs)
        .expect("LHS compiles")
}

/// Regression pins for `compile_lane_fst_grouped`'s per-row `Group` capture: it recovers each row's REAL matched position across an interposed Optional non-matching segment, and WHICH tag half (start vs end) is reliable flips with compile direction, matching `ana_feature`'s `recover_pos` assumption.
#[cfg(test)]
mod group_probe_diag;

mod block;
pub use block::{focus_outputs, BlockNode};

#[cfg(test)]
#[path = "rewrite_synthesis_tests.rs"]
mod rewrite_synthesis_tests;
