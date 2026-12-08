//! Grammar identity and finished-net digests.

use super::*;

pub(super) fn corpus_hash(words: &[String]) -> String {
    let mut hash = Sha256::new();
    for word in words {
        hash.update((word.len() as u64).to_le_bytes());
        hash.update(word.as_bytes());
    }
    format!("{:x}", hash.finalize())
}

// Identity digests: grammar and finished network

/// "These bytes are the whole state of one FINISHED proposer network."
///
/// The preimage is everything `foma::types::Fsm` carries that `apply_up` can observe — see
/// `finished_net_digest` for the field-by-field account and the two deliberate exclusions.
pub const FINISHED_NET_PROJECTION: &str = "pangloss.foma.finished-net/v1";

/// "This is the same loaded grammar." Preimage is the grammar's own derived `Debug` projection; see
/// `grammar_identity`.
pub const GRAMMAR_IDENTITY_PROJECTION: &str = "pangloss.foma.grammar-identity/v1";

/// Feeds `part` into `hash` length-prefixed, so no two different tuples of parts can share a preimage — unprefixed, `("ab", "c")` and `("a", "bc")` would hash alike.
pub(super) fn framed(hash: &mut Sha256, part: &[u8]) {
    hash.update((part.len() as u64).to_le_bytes());
    hash.update(part);
}

/// A `std::fmt::Write` sink that hashes instead of allocating, so `grammar_identity` never materializes a multi-hundred-megabyte `Debug` string just to hash and drop it.
pub(super) struct DigestWriter(Sha256);

impl std::fmt::Write for DigestWriter {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        self.0.update(s.as_bytes());
        Ok(())
    }
}

/// The identity of a LOADED grammar: domain-framed SHA-256 over its derived `Debug` projection.
///
/// # Why `Debug` and not a hand-written field list
/// This digest's whole job is to stop one grammar's cached measurement being served to another, so
/// the failure mode that matters is a MISSED field: two grammars differing only in something the
/// projection forgot would collide, silently, and in the reassuring direction. A hand-written list
/// of "the fields that matter" is exactly the artifact that goes stale — `Grammar` gains fields, and
/// nothing fails. `Grammar` and every type it contains derive `Debug` (no hand-written `Debug` impl
/// exists anywhere in `pg-grammar` or `pg-featstruct`), so `{:?}` covers every field by
/// construction, including ones added after this line was written.
///
/// The residual hazard is stated rather than hidden: if some future member of the grammar tree
/// acquires a hand-written `Debug` that elides content, this digest silently narrows with it. That is
/// checked, not assumed — `grammar_identity_gate` in the dedup gate asserts that two grammars which
/// differ in a single allomorph shape get different identities.
///
/// # Why the cost is affordable
/// It is O(grammar), and it is only ever computed on a path that has just compiled the same grammar
/// into an FST — a strictly more
/// expensive O(grammar) operation. So it can never be more than a small fraction of work already
/// spent, and it is computed once per evaluator CALL, never once per plan.
pub fn grammar_identity(grammar: &Grammar) -> String {
    use std::fmt::Write as _;
    let mut writer = DigestWriter(Sha256::new());
    framed(&mut writer.0, GRAMMAR_IDENTITY_PROJECTION.as_bytes());
    write!(writer, "{grammar:?}").expect("a DigestWriter cannot fail to accept bytes");
    format!("{:x}", writer.0.finalize())
}

/// The identity of a finished proposer network: domain-framed SHA-256 over everything `apply_up` can observe about it, so any two nets sharing a digest must return identical raw paths for any query.
/// See `docs/research/pg-foma-recipe-runtime-design-notes.md` for the preimage completeness argument and the two deliberate exclusions.
pub(crate) fn finished_net_digest(net: &foma::types::Fsm) -> String {
    let mut hash = Sha256::new();
    framed(&mut hash, FINISHED_NET_PROJECTION.as_bytes());
    hash.update(net.arity.to_le_bytes());
    hash.update(net.arccount.to_le_bytes());
    hash.update(net.statecount.to_le_bytes());
    hash.update(net.linecount.to_le_bytes());
    hash.update(net.finalcount.to_le_bytes());
    hash.update(net.pathcount.to_le_bytes());
    for tern in [
        net.is_deterministic,
        net.is_pruned,
        net.is_minimized,
        net.is_epsilon_free,
        net.is_loop_free,
        net.is_completed,
    ] {
        hash.update((tern as i32).to_le_bytes());
    }
    hash.update([u8::from(net.arcs_sorted_in), u8::from(net.arcs_sorted_out)]);
    hash.update((net.sigma.len() as u64).to_le_bytes());
    for symbol in &net.sigma {
        hash.update(symbol.number.to_le_bytes());
        framed(&mut hash, symbol.symbol.as_bytes());
    }
    match &net.medlookup {
        None => hash.update([0u8]),
        Some(medlookup) => {
            hash.update([1u8]);
            hash.update((medlookup.confusion_matrix.len() as u64).to_le_bytes());
            for cell in &medlookup.confusion_matrix {
                hash.update(cell.to_le_bytes());
            }
        }
    }
    // Native CSR traversal, not `LineTable::rows()`: avoids materializing the whole flat row sequence into a fresh `Vec<FsmState>`.
    hash.update((net.states.blocks().len() as u64).to_le_bytes());
    for (block, arcs) in net.states.iter_blocks() {
        hash.update(block.state_no.to_le_bytes());
        hash.update(block.arc_len.to_le_bytes());
        hash.update([block.final_state as u8, block.start_state as u8]);
        hash.update((arcs.len() as u64).to_le_bytes());
        for arc in arcs {
            hash.update(arc.r#in.to_le_bytes());
            hash.update(arc.out.to_le_bytes());
            hash.update(arc.target.to_le_bytes());
        }
    }
    format!("{:x}", hash.finalize())
}
