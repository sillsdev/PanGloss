//! Training and live-document counts in `suggest`'s order: each candidate's score carries the surprise of its word.

use crate::morpheme_stats::{blended_penalty, LiveShape, ShapeMapper, Training};
use crate::session::Session;
use crate::suggest_weights::Frequency;
use crate::verdict::WordVerdict;

/// Resolved ranking context for one grammar group: optional static training and/or live open-document counts.
pub(super) struct CountRanker<'a> {
    training: Option<&'a Training>,
    doc: Option<&'a LiveShape>,
    mapper: &'a ShapeMapper,
    added: Vec<u32>,
}

impl<'a> CountRanker<'a> {
    pub(super) fn new_for_slot(
        session: &Session,
        slot_idx: usize,
        training: Option<&'a Training>,
        doc: Option<&'a LiveShape>,
    ) -> Option<Self> {
        let mapper = training
            .map(Training::mapper)
            .or_else(|| doc.map(LiveShape::mapper))?;
        let added = mapper.added_roots_of(session, slot_idx);
        Some(Self {
            training,
            doc,
            mapper,
            added,
        })
    }

    /// What `training` and/or `doc` add to the score of the word `verdict` accepted: the surprise of all its readings together, ignoring guessed ones; a supplied root is scored as an Added stem in its class.
    pub(super) fn penalty_of(&self, verdict: &WordVerdict, weights: &Frequency) -> u64 {
        blended_penalty(
            self.mapper,
            self.training.map(Training::shape),
            self.doc.map(LiveShape::shape),
            verdict.structured.iter().filter(|a| !a.guessed),
            &self.added,
            weights,
        )
    }
}

#[cfg(test)]
#[path = "suggest_rank_tests.rs"]
mod tests;
