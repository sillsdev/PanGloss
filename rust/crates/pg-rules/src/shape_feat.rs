//! Constructs shapes with phonological lanes and the shared natural-class eligibility lane.

use pg_grammar_model::chardef::{CharDefId, CharDefKind, CharDefTable};
use pg_grammar_model::model::Grammar;
use pg_grammar_model::segment::InvalidShape;
use pg_shape::{Shape, ShapeBuilder};

/// Segments text and attaches the model-owned matching lanes.
pub fn segment_with_features(
    grammar: &Grammar,
    table: &CharDefTable,
    word: &str,
) -> Result<Shape, InvalidShape> {
    // Reuses the vetted greedy longest-match segmentation for the node/char-def sequence, then re-emits it with feature lanes; segmenting twice is fine since that segmenter is the single source of truth for which char-defs a word decomposes into.
    let bare = pg_grammar_model::segment::segment(table, word)?;
    Ok(attach_lanes(grammar, table, &bare))
}

/// NFD character index where `segment_with_features` stopped on `word`.
///
/// Cold error path: `segment()` remaps `InvalidShape.position` through an NFC heuristic that shifts
/// mixed NFD+NFC prefixes and misses NFC-excluded precomposed scalars, so callers mapping back to
/// sent coordinates via NFD ask for the exact NFD position here.
pub fn nfd_error_position(table: &CharDefTable, word: &str, err: &InvalidShape) -> usize {
    if pg_grammar_model::nfd::is_nfd(word) {
        return err.position;
    }
    let nfd = pg_grammar_model::nfd::nfd(word);
    pg_grammar_model::segment::segment(table, &nfd)
        .map_or_else(|nfd_err| nfd_err.position, |_| err.position)
}

fn attach_lanes(grammar: &Grammar, table: &CharDefTable, bare: &Shape) -> Shape {
    let w = pg_grammar_model::membership::width(&grammar.phon_features) as u32;
    let mut b = ShapeBuilder::with_features_capacity(w, bare.len());
    for (_, kind, char_def, _flags) in bare.interior() {
        let lanes = lanes_for(table, CharDefId(char_def), w as usize);
        match kind {
            pg_shape::NodeKind::Segment => {
                b.push_segment_with_lanes(char_def, &lanes);
            }
            pg_shape::NodeKind::Boundary => {
                b.push_boundary_with_lanes(char_def, &lanes);
            }
            _ => unreachable!("interior() never yields anchors"),
        }
    }
    b.finish()
}

/// A char-def's feature lanes, padded/truncated to exactly `w`; the pad-with-full-mask fallback exists only in case `w` doesn't match the table's own grammar (never true in production, kept for robustness — mirrors `morph.rs`'s `fit`).
fn lanes_for(table: &CharDefTable, cd: CharDefId, w: usize) -> Vec<u64> {
    let raw = table.get(cd).matching_lanes();
    if raw.len() == w {
        raw.to_vec()
    } else {
        let mut v = vec![u64::MAX; w];
        v[..raw.len().min(w)].copy_from_slice(&raw[..raw.len().min(w)]);
        v
    }
}

/// Whether a char-def is a boundary (helper for the drivers' filter logic).
pub fn is_boundary(table: &CharDefTable, cd: CharDefId) -> bool {
    table.get(cd).kind() == CharDefKind::Boundary
}
