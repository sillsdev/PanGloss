//! The accumulator the compile owners append to as they walk the snapshot.

use std::collections::HashSet;

use hashbrown::HashMap;

use pg_featstruct::{FeatureStruct, Interner};

use crate::model::*;

/// Everything the compiler appends to as it walks the snapshot's strata-worth of content.
pub(crate) struct Acc {
    pub fs_interner: Interner<FeatureStruct>,
    pub mrules: Vec<MorphRuleDef>,
    pub morphemes: Vec<MorphemeInfo>,
    pub allomorph_owners: Vec<AllomorphOwner>,
    pub allomorph_sources: Vec<AllomorphSource>,
    pub templates: Vec<AffixTemplateDef>,
    pub entries: Vec<LexEntryDef>,
    /// Allomorph guid -> every registry id compiled for it (one per stem MSA copy of its entry, as HCLoader's `m_allomorphs` lists), for ad-hoc allomorph-prohibition resolution.
    pub allomorph_guid_index: HashMap<String, Vec<AllomorphId>>,
    /// Allomorphs already keyed per form-guid base, so `snapshot_allomorph_key` can number repeats.
    pub allomorph_key_counts: HashMap<String, u32>,
    /// Prefix and suffix half guids of circumfix entries: HCLoader registers only the lexeme form, so a prohibition naming a half finds nothing and emits no rule.
    pub circumfix_half_guids: HashSet<String>,
    /// MSA guid -> every morpheme id built from it, rebuilt from `morphemes[*].source_msa_guid` just before ad-hoc co-occurrence resolution.
    pub msa_guid_index: HashMap<String, Vec<MorphemeId>>,
    /// Affix-template slot guid -> the inflectional-affix rules whose MSA declared that slot, in build order (HCLoader.cs:1704's `slot.Affixes` walk).
    pub slot_rules: HashMap<String, Vec<MRuleId>>,
}

impl Acc {
    /// The `xml_key` of a snapshot-built allomorph: its source form guid(s) plus how many allomorphs this build already keyed under those guids. A form builds one allomorph per environment pass and a variant entry repeats its main entry's forms, so the guid alone is not unique; the count follows compile order, so the key does not depend on registry ids that reachability compaction later renumbers. Opaque outside one compiled grammar.
    pub(super) fn snapshot_allomorph_key(&mut self, form_guids: &str) -> String {
        let n = self
            .allomorph_key_counts
            .entry(form_guids.to_string())
            .or_insert(0);
        let key = format!("{form_guids}#{n}");
        *n += 1;
        key
    }
}
