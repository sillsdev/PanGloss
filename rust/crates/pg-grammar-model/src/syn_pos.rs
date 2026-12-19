//! The syntactic feature system, and its part-of-speech side.

use pg_featstruct::FeatId;

use crate::model::SynFeature;

/// Authored metadata for one part of speech, parallel to the POS feature's symbols (`bit` index).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PosInfo {
    /// Symbol bit index in `SynFeatureSystem::pos`.
    pub bit: u32,
    /// FieldWorks `PartOfSpeech.Guid`; `None` for HC XML, whose POS elements carry only a local `id`.
    pub guid: Option<String>,
    /// Authored identifier (FieldWorks GUID or HC XML `id` attribute).
    pub id: String,
    /// Authored full name (`PartOfSpeech.Name`), when present.
    pub name: Option<String>,
    /// Authored abbreviation (`PartOfSpeech.Abbreviation` for FieldWorks; `<Name>` for HC XML).
    pub abbreviation: String,
    /// Parent POS symbol bit index, when this POS is a subcategory.
    pub parent_bit: Option<u32>,
    /// Parent POS GUID, when this POS is a FieldWorks subcategory.
    pub parent_guid: Option<String>,
}

/// Display metadata for a compiled part of speech (`xml_id` matches the POS symbol id).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PosDisplayInfo {
    pub xml_id: String,
    pub abbreviation: Option<String>,
    pub description: Option<String>,
}

/// The syntactic feature system: POS plus the head and foot complex features.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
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
    /// Authored metadata for each POS symbol, indexed by symbol bit when populated.
    pos_info: Vec<PosInfo>,
    /// Display-only abbreviation and description per POS id (empty for HC XML grammars).
    pos_display: Vec<PosDisplayInfo>,
}

impl SynFeatureSystem {
    /// A system with no proper-noun parts of speech, as an HC XML grammar has.
    pub fn new(
        features: Vec<SynFeature>,
        pos: FeatId,
        head: Option<FeatId>,
        foot: Option<FeatId>,
    ) -> Self {
        let pos_info = match features.get(pos.0 as usize).map(|f| &f.kind) {
            Some(crate::model::SynFeatureKind::Symbolic { symbols, .. }) => symbols
                .iter()
                .enumerate()
                .map(|(i, (id, label))| PosInfo {
                    bit: i as u32,
                    guid: None,
                    id: id.clone(),
                    name: (!label.is_empty()).then(|| label.clone()),
                    abbreviation: if label.is_empty() {
                        id.clone()
                    } else {
                        label.clone()
                    },
                    parent_bit: None,
                    parent_guid: None,
                })
                .collect(),
            _ => Vec::new(),
        };
        Self {
            features,
            pos,
            head,
            foot,
            proper_noun_pos: Vec::new(),
            pos_info,
            pos_display: Vec::new(),
        }
    }

    /// Records the authored metadata for each POS symbol.
    pub fn set_pos_info(&mut self, info: Vec<PosInfo>) {
        self.pos_info = info;
    }

    /// Authored metadata for the POS symbols, parallel to `features[pos].kind` symbols when populated.
    pub fn pos_info(&self) -> &[PosInfo] {
        &self.pos_info
    }

    /// Records the ids of the POS symbols that are GOLD ProperNoun or under one.
    pub fn set_proper_noun_pos(&mut self, ids: Vec<String>) {
        self.proper_noun_pos = ids;
    }

    /// Records display-only abbreviation and description metadata for parts of speech.
    pub fn set_pos_display(&mut self, display: Vec<PosDisplayInfo>) {
        self.pos_display = display;
    }

    /// Returns `(abbreviation, description)` for `pos_id` when recorded.
    pub fn pos_display(&self, pos_id: &str) -> (Option<&str>, Option<&str>) {
        self.pos_display
            .iter()
            .find(|info| info.xml_id == pos_id)
            .map_or((None, None), |info| {
                (info.abbreviation.as_deref(), info.description.as_deref())
            })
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
