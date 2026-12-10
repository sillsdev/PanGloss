//! The part-of-speech side of [`SynFeatureSystem`](crate::model::SynFeatureSystem).

use pg_featstruct::FeatId;

use crate::model::{SynFeature, SynFeatureSystem};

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

    /// Whether the POS symbol with this id is GOLD ProperNoun or a descendant of it.
    pub fn is_proper_noun_pos(&self, pos_id: &str) -> bool {
        self.proper_noun_pos.iter().any(|id| id == pos_id)
    }
}
