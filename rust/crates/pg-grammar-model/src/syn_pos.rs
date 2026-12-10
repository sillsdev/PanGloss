//! The syntactic feature system, and its part-of-speech side.

use pg_featstruct::FeatId;

use crate::model::SynFeature;

/// The syntactic feature system: POS plus the head and foot complex features.
#[derive(Debug)]
pub struct SynFeatureSystem {
    /// Feature defs indexed by `FeatId.0`.
    pub features: Vec<SynFeature>,
    /// The POS feature, always present; its symbols are the declared parts of speech in order.
    pub pos: pg_featstruct::FeatId,
    /// The head complex feature, present iff the grammar has `<HeadFeatures>`.
    pub head: Option<pg_featstruct::FeatId>,
    /// The foot complex feature, present iff the grammar has `<FootFeatures>`.
    pub foot: Option<pg_featstruct::FeatId>,
    /// Ids of the POS symbols that are GOLD ProperNoun or under one; empty without catalog ids.
    proper_noun_pos: Vec<String>,
}

impl SynFeatureSystem {
    /// A system with no proper-noun parts of speech, as an HC XML grammar has.
    pub fn new(
        features: Vec<SynFeature>,
        pos: FeatId,
        head: Option<FeatId>,
        foot: Option<FeatId>,
    ) -> Self {
        Self {
            features,
            pos,
            head,
            foot,
            proper_noun_pos: Vec::new(),
        }
    }

    /// Records the ids of the POS symbols that are GOLD ProperNoun or under one.
    pub fn set_proper_noun_pos(&mut self, ids: Vec<String>) {
        self.proper_noun_pos = ids;
    }

    /// Whether any POS symbol is a proper noun.
    pub fn has_proper_noun_pos(&self) -> bool {
        !self.proper_noun_pos.is_empty()
    }

    /// Whether the POS symbol with this id is GOLD ProperNoun or a descendant of it.
    pub fn is_proper_noun_pos(&self, pos_id: &str) -> bool {
        self.proper_noun_pos.iter().any(|id| id == pos_id)
    }
}
