//! Counts root-allomorph spelling variants without enumerating them.

use super::xre_fragments::node_alternatives;
use super::*;

/// What one root allomorph's shape would cost to enumerate, measured WITHOUT enumerating it.
#[cfg(feature = "test-support")]
pub struct RootVariantFact {
    /// `entry<id>(morpheme=<name>)#allo<n>`, the same label `collect_roots` reports uncovered items under.
    pub label: String,
    /// The authored surface text of the shape, for reading a census row back to a grammar.
    pub text: String,
    pub is_pattern: bool,
    /// Interior nodes excluding `Boundary`, i.e. how many factors the product below has.
    pub nodes: usize,
    /// The product of every node's alternative count, saturating at `u128::MAX`. `None` when a
    /// Kleene-star node makes the TRUE count unbounded -- which no cap can make representable by
    /// enumeration, however large.
    pub variants: Option<u128>,
}

#[cfg(feature = "test-support")]
impl RootVariantFact {
    /// Unbounded, or past [`REP_VARIANT_WARN_THRESHOLD`] -- i.e. worth a census row. Only the
    /// unbounded half means spellings are actually missing; breadth alone costs memory, not recall.
    pub fn notable(&self) -> bool {
        self.variants
            .is_none_or(|n| n > REP_VARIANT_WARN_THRESHOLD as u128)
    }

    /// Whether this shape can never be fully enumerated, at any budget.
    pub fn unbounded(&self) -> bool {
        self.variants.is_none()
    }
}

/// Every root allomorph's true enumeration cost, to answer whether [`REP_VARIANT_WARN_THRESHOLD`] is a
/// realistic ceiling or the wrong shape of control entirely.
///
/// Computes the magnitude symbolically -- multiplying per-node alternative counts rather than
/// materializing strings -- so measuring a grammar that would exhaust memory under enumeration
/// costs no more than one that fits. It walks strata and entries in `collect_roots`'s order and
/// shares `node_alternatives` with `pattern_variants`, so a row here describes the shape the
/// emitter really faces.
#[cfg(feature = "test-support")]
pub fn root_variant_census(g: &Grammar) -> Vec<RootVariantFact> {
    let mut out = Vec::new();
    for sd in &g.strata {
        let table = &g.char_tables[sd.table.0 as usize];
        for &entry_id in &sd.entries {
            let entry = &g.entries[entry_id.0 as usize];
            let morpheme_name = g
                .morphemes
                .get(entry.morpheme.0 as usize)
                .map(|m| m.xml_key.as_str())
                .unwrap_or("?");
            for (allo_idx, allo) in entry.allomorphs.iter().enumerate() {
                let shape = &allo.shape.shape;
                let mut product: u128 = 1;
                let mut unbounded = false;
                let mut nodes = 0usize;
                for (i, kind, char_def, flags) in shape.interior() {
                    if kind == NodeKind::Boundary {
                        continue;
                    }
                    nodes += 1;
                    // The emitter approximates a star with `PATTERN_ITER_CAP` repetitions; the shape's own semantics do not stop there.
                    unbounded |= flags.is_iterative();
                    let count = node_alternatives(table, shape, i, char_def, flags).len() as u128;
                    product = product.saturating_mul(count.max(1));
                }
                out.push(RootVariantFact {
                    label: format!(
                        "entry{}(morpheme={morpheme_name})#allo{allo_idx}",
                        entry_id.0
                    ),
                    text: allo.shape.text.clone(),
                    is_pattern: allo.is_pattern,
                    nodes,
                    variants: (!unbounded).then_some(product),
                });
            }
        }
    }
    out
}
