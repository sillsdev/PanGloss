//! Candidate stem collection, `preferredFrames` / `Shape`-guided affix-sequence planning, and bounded `Morpher` synthesis.

use std::collections::{BTreeSet, HashMap};

use pg_grammar::model::{Grammar, LexEntryId, MRuleId, TemplateSlotZone};
use pg_lexicon::{ClassCatalog, ClassPartKind};
use pg_parse::{Morpher, SuppliedRoot, SynthesisBudget};
use unicode_normalization::UnicodeNormalization;

use super::prefix_index::{MatchedChain, RuleSlotMeta};
use super::types::{PredictAffixMeta, PredictRootMeta, PreferredFrame};
use crate::morpheme_stats::{LiveShape, Shape, ShapeMapper};

/// One matched official or supplied stem ready for affix-sequence expansion and synthesis.
#[derive(Debug, Clone)]
pub enum MatchedStem {
    Official {
        entry: LexEntryId,
        allo_idx: usize,
        stem_class: Option<String>,
        dense_root: Option<u32>,
        dense_class: Option<u32>,
        root_freq: u64,
        preferred_rank: usize,
        edits: u8,
        edit_cost_units: u64,
        meta: PredictRootMeta,
    },
    Supplied {
        data: pg_rules::word::SuppliedRootData,
        stem_class: Option<String>,
        dense_class: Option<u32>,
        preferred_rank: usize,
        edits: u8,
        edit_cost_units: u64,
        meta: PredictRootMeta,
    },
}

impl MatchedStem {
    pub fn stem_class(&self) -> Option<&str> {
        match self {
            Self::Official { stem_class, .. } | Self::Supplied { stem_class, .. } => {
                stem_class.as_deref()
            }
        }
    }

    pub fn is_supplied(&self) -> bool {
        matches!(self, Self::Supplied { .. })
    }

    pub fn meta(&self) -> &PredictRootMeta {
        match self {
            Self::Official { meta, .. } | Self::Supplied { meta, .. } => meta,
        }
    }

    pub fn dense_root(&self) -> Option<u32> {
        match self {
            Self::Official { dense_root, .. } => *dense_root,
            Self::Supplied { .. } => None,
        }
    }

    pub fn dense_class(&self) -> Option<u32> {
        match self {
            Self::Official { dense_class, .. } | Self::Supplied { dense_class, .. } => *dense_class,
        }
    }

    pub fn root_freq(&self) -> u64 {
        match self {
            Self::Official { root_freq, .. } => *root_freq,
            Self::Supplied { .. } => 0,
        }
    }

    pub fn preferred_rank(&self) -> usize {
        match self {
            Self::Official { preferred_rank, .. } | Self::Supplied { preferred_rank, .. } => {
                *preferred_rank
            }
        }
    }

    pub fn edits(&self) -> u8 {
        match self {
            Self::Official { edits, .. } | Self::Supplied { edits, .. } => *edits,
        }
    }

    pub fn edit_cost_units(&self) -> u64 {
        match self {
            Self::Official {
                edit_cost_units, ..
            }
            | Self::Supplied {
                edit_cost_units, ..
            } => *edit_cost_units,
        }
    }

    pub fn sort_key(&self) -> (u8, u64, usize, std::cmp::Reverse<u64>, bool, &str) {
        let key = match self {
            Self::Official { meta, .. } => meta.entry_guid.as_deref().unwrap_or(""),
            Self::Supplied { data, .. } => data.entry_id.as_str(),
        };
        (
            self.edits(),
            self.edit_cost_units(),
            self.preferred_rank(),
            std::cmp::Reverse(self.root_freq()),
            self.is_supplied(),
            key,
        )
    }
}

/// Builds `PredictRootMeta` (including `stemClass`, `pos`, `inflectionClass`) for an official grammar entry.
pub fn official_root_meta(
    grammar: &Grammar,
    catalog: Option<&ClassCatalog>,
    entry_id: LexEntryId,
) -> (PredictRootMeta, Option<String>) {
    let entry = &grammar.entries[entry_id.0 as usize];
    let info = grammar.morphemes.get(entry.morpheme.0 as usize);
    let entry_guid = entry
        .source_guid
        .clone()
        .or_else(|| info.map(|m| m.xml_key.clone()).filter(|k| !k.is_empty()));
    let msa_guid = info.and_then(|m| m.source_msa_guid.clone());
    let mut stem_class = None;
    let mut pos = None;
    let mut inflection_class = None;
    if let Some(cat) = catalog {
        if let Some(sig) = cat.exact_for_pattern_entry(grammar, entry) {
            stem_class = Some(sig.id.as_str().to_string());
            for (sid, class_info) in cat.infos_with([]) {
                if sid == sig.id {
                    for part in &class_info.parts {
                        match part.kind {
                            ClassPartKind::Pos if pos.is_none() => {
                                pos = Some(part.id.clone());
                            }
                            ClassPartKind::InflectionClass if inflection_class.is_none() => {
                                inflection_class = Some(part.id.clone());
                            }
                            _ => {}
                        }
                    }
                    break;
                }
            }
        }
    }
    if pos.is_none() {
        pos = extract_pos_abbr(grammar, grammar.fs_interner.get(entry.syn_fs));
    }
    let meta = PredictRootMeta {
        entry_guid,
        msa_guid,
        supplied_entry: None,
        stem_class: stem_class.clone(),
        pos,
        inflection_class,
    };
    (meta, stem_class)
}

/// Builds `PredictRootMeta` for a supplied (`pgl_...`) root.
pub fn supplied_root_meta(
    grammar: &Grammar,
    catalog: Option<&ClassCatalog>,
    data: &pg_rules::word::SuppliedRootData,
) -> (PredictRootMeta, Option<String>) {
    let stem_class = data
        .realization_id
        .rsplit_once(':')
        .map(|(_, sig)| sig.to_string())
        .filter(|s| !s.is_empty());
    let mut pos = None;
    let mut inflection_class = None;
    if let (Some(cat), Some(sig_id)) = (catalog, stem_class.as_deref()) {
        for (sid, class_info) in cat.infos_with([]) {
            if sid.as_str() == sig_id {
                for part in &class_info.parts {
                    match part.kind {
                        ClassPartKind::Pos if pos.is_none() => {
                            pos = Some(part.id.clone());
                        }
                        ClassPartKind::InflectionClass if inflection_class.is_none() => {
                            inflection_class = Some(part.id.clone());
                        }
                        _ => {}
                    }
                }
                break;
            }
        }
    }
    if pos.is_none() {
        pos = extract_pos_abbr(grammar, &data.syn_fs);
    }
    let meta = PredictRootMeta {
        entry_guid: None,
        msa_guid: None,
        supplied_entry: Some(data.entry_id.clone()),
        stem_class: stem_class.clone(),
        pos,
        inflection_class,
    };
    (meta, stem_class)
}

pub(crate) fn extract_pos_abbr(
    grammar: &Grammar,
    fs: &pg_featstruct::FeatureStruct,
) -> Option<String> {
    let pos_feat = grammar.syn_features.pos;
    let Some(pg_featstruct::FeatureValue::Symbolic(bits)) = fs.get(pos_feat) else {
        return None;
    };
    let def = grammar.syn_features.features.get(pos_feat.0 as usize)?;
    if let pg_grammar::model::SynFeatureKind::Symbolic { symbols, .. } = &def.kind {
        for (bit, (id, label)) in symbols.iter().enumerate() {
            if bits.get(bit as u32) {
                return Some(if !label.is_empty() {
                    label.clone()
                } else {
                    id.clone()
                });
            }
        }
    }
    None
}

/// Reserves `>= max(4, max_stems / 4)` slots for `pgl_...` supplied roots, keeping exact (`edits == 0`) supplied stems ahead of official edit-1 stems.
pub fn merge_stems_with_quota(
    official: Vec<MatchedStem>,
    supplied: Vec<MatchedStem>,
    max_stems: usize,
) -> Vec<MatchedStem> {
    let (mut off_exact, mut off_edit): (Vec<_>, Vec<_>) =
        official.into_iter().partition(|s| s.edits() == 0);
    let (mut sup_exact, mut sup_edit): (Vec<_>, Vec<_>) =
        supplied.into_iter().partition(|s| s.edits() == 0);
    off_exact.sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
    off_edit.sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
    sup_exact.sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
    sup_edit.sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));

    let quota = (max_stems / 4).max(4).min(max_stems);
    let take_sup_exact = sup_exact.len().min(quota);
    let take_sup_edit = sup_edit.len().min(quota.saturating_sub(take_sup_exact));
    let reserved_sup = take_sup_exact + take_sup_edit;
    let max_official = max_stems.saturating_sub(reserved_sup);
    let take_off_exact = off_exact.len().min(max_official);
    let take_off_edit = off_edit
        .len()
        .min(max_official.saturating_sub(take_off_exact));

    let mut out = Vec::with_capacity(max_stems);
    // Exact supplied stems go first so multi-chain synthesis caps never starve them behind official edit-1 stems.
    out.extend(sup_exact.drain(..take_sup_exact));
    out.extend(off_exact.drain(..take_off_exact));
    out.extend(sup_edit.drain(..take_sup_edit));
    out.extend(off_edit.drain(..take_off_edit));
    // Fill any leftover slots if one pool had fewer matches than its share.
    for pool in [&mut sup_exact, &mut off_exact, &mut sup_edit, &mut off_edit] {
        if out.len() >= max_stems {
            break;
        }
        let take = pool.len().min(max_stems - out.len());
        out.extend(pool.drain(..take));
    }
    out
}

/// Builds a lookup from morpheme `xml_key` / `rule_id` to candidate `MRuleId`s.
pub fn build_affix_id_lookup(
    rule_meta: &HashMap<u32, RuleSlotMeta>,
) -> HashMap<String, Vec<MRuleId>> {
    let mut map: HashMap<String, Vec<MRuleId>> = HashMap::new();
    let mut keys: Vec<u32> = rule_meta.keys().copied().collect();
    keys.sort_unstable();
    for idx in keys {
        let meta = &rule_meta[&idx];
        let id = MRuleId(idx);
        map.entry(meta.id.clone()).or_default().push(id);
        if meta.rule_id != meta.id {
            map.entry(meta.rule_id.clone()).or_default().push(id);
        }
    }
    map
}

/// Collects candidate affix sequences in surface order: `preferredFrames`, `Shape::top_root_seqs`, `Shape::top_class_seqs`, then cold fallback.
fn push_unique_seq(
    planned: &mut Vec<Vec<MRuleId>>,
    seen: &mut BTreeSet<Vec<u32>>,
    chain: &MatchedChain,
    limit: usize,
    seq: Vec<MRuleId>,
) {
    if planned.len() >= limit {
        return;
    }
    if !chain.rules.is_empty() && !seq.starts_with(&chain.rules) {
        return;
    }
    let key: Vec<u32> = seq.iter().map(|r| r.0).collect();
    if seen.insert(key) {
        planned.push(seq);
    }
}

/// Shared read-only planning inputs for [`plan_affix_sequences`].
pub struct PlanContext<'a> {
    pub grammar: &'a Grammar,
    pub preferred_frames: &'a [PreferredFrame],
    pub affix_lookup: &'a HashMap<String, Vec<MRuleId>>,
    pub rule_meta: &'a HashMap<u32, RuleSlotMeta>,
    pub shape: Option<&'a Shape>,
    pub mapper: Option<&'a ShapeMapper>,
    pub live_shape: Option<&'a LiveShape>,
}

pub fn plan_affix_sequences(
    ctx: &PlanContext<'_>,
    stem: &MatchedStem,
    chain: &MatchedChain,
    limit: usize,
) -> Vec<Vec<MRuleId>> {
    let mut planned: Vec<Vec<MRuleId>> = Vec::new();
    let mut seen: BTreeSet<Vec<u32>> = BTreeSet::new();

    // 1. Caller-supplied preferredFrames (filtered by stemClass when given).
    for frame in ctx.preferred_frames {
        if planned.len() >= limit {
            break;
        }
        if let Some(sc) = frame.stem_class.as_deref() {
            if stem.stem_class() != Some(sc) {
                continue;
            }
        }
        if let Some(seq) = resolve_frame_rules(&frame.affix_ids, ctx.affix_lookup) {
            push_unique_seq(&mut planned, &mut seen, chain, limit, seq);
        }
    }

    // 2. Shape::top_root_seqs (official roots only, static training then live doc).
    if let (Some(dense_root), Some(map)) = (stem.dense_root(), ctx.mapper) {
        if let Some(s) = ctx.shape {
            for (dense_seq, _) in s.top_root_seqs(dense_root, limit) {
                if let Some(seq) = resolve_dense_seq(dense_seq, map, ctx.affix_lookup) {
                    push_unique_seq(&mut planned, &mut seen, chain, limit, seq);
                }
            }
        }
        if let Some(live) = ctx.live_shape {
            for (dense_seq, _) in live.shape().top_root_seqs(dense_root, limit) {
                if let Some(seq) = resolve_dense_seq(dense_seq, live.mapper(), ctx.affix_lookup) {
                    push_unique_seq(&mut planned, &mut seen, chain, limit, seq);
                }
            }
        }
    }

    // 3. Shape::top_class_seqs (supplied/rare roots and official backoff).
    if let (Some(dense_class), Some(map)) = (stem.dense_class(), ctx.mapper) {
        if let Some(s) = ctx.shape {
            for (dense_seq, _) in s.top_class_seqs(dense_class, limit) {
                if let Some(seq) = resolve_dense_seq(dense_seq, map, ctx.affix_lookup) {
                    push_unique_seq(&mut planned, &mut seen, chain, limit, seq);
                }
            }
        }
        if let Some(live) = ctx.live_shape {
            for (dense_seq, _) in live.shape().top_class_seqs(dense_class, limit) {
                if let Some(seq) = resolve_dense_seq(dense_seq, live.mapper(), ctx.affix_lookup) {
                    push_unique_seq(&mut planned, &mut seen, chain, limit, seq);
                }
            }
        }
    }

    // 4. Cold fallback: bare stem (or chain alone) + deterministic single-slot template affixes.
    if chain.rules.is_empty() {
        push_unique_seq(&mut planned, &mut seen, chain, limit, Vec::new());
    } else {
        push_unique_seq(&mut planned, &mut seen, chain, limit, chain.rules.clone());
    }
    for rule_id in cold_fallback_rules(ctx.grammar, chain, ctx.rule_meta) {
        if planned.len() >= limit {
            break;
        }
        let mut seq = chain.rules.clone();
        if !seq.contains(&rule_id) {
            seq.push(rule_id);
        }
        push_unique_seq(&mut planned, &mut seen, chain, limit, seq);
    }

    planned
}

fn resolve_frame_rules(
    affix_ids: &[String],
    affix_lookup: &HashMap<String, Vec<MRuleId>>,
) -> Option<Vec<MRuleId>> {
    let mut seq = Vec::with_capacity(affix_ids.len());
    for id in affix_ids {
        let rules = affix_lookup.get(id)?;
        seq.push(*rules.first()?);
    }
    Some(seq)
}

fn resolve_dense_seq(
    dense_seq: &[u32],
    mapper: &ShapeMapper,
    affix_lookup: &HashMap<String, Vec<MRuleId>>,
) -> Option<Vec<MRuleId>> {
    let mut seq = Vec::with_capacity(dense_seq.len());
    for &dense_id in dense_seq {
        let key = mapper.affix_key(dense_id)?;
        let rules = affix_lookup.get(key)?;
        seq.push(*rules.first()?);
    }
    Some(seq)
}

fn cold_fallback_rules(
    grammar: &Grammar,
    chain: &MatchedChain,
    rule_meta: &HashMap<u32, RuleSlotMeta>,
) -> Vec<MRuleId> {
    let mut out = Vec::new();
    for template in &grammar.templates {
        for slot in &template.slots {
            // When a prefix chain is already matched, prioritize suffix slots next.
            if !chain.rules.is_empty() && slot.zone == TemplateSlotZone::Prefix {
                continue;
            }
            for &r in &slot.rules {
                if rule_meta.contains_key(&r.0) && !out.contains(&r) {
                    out.push(r);
                }
            }
        }
    }
    if out.is_empty() {
        let mut ids: Vec<u32> = rule_meta.keys().copied().collect();
        ids.sort_unstable();
        for id in ids {
            out.push(MRuleId(id));
        }
    }
    out
}

/// Converts surface left-to-right affix rules to `Queueing::Outermost` order (prefixes forward, suffixes reversed).
pub fn to_outermost_order(seq: &[MRuleId], rule_meta: &HashMap<u32, RuleSlotMeta>) -> Vec<MRuleId> {
    let mut prefixes = Vec::new();
    let mut suffixes = Vec::new();
    for &r in seq {
        let is_prefix = rule_meta
            .get(&r.0)
            .is_some_and(|m| m.zone == "prefix" || m.side == "prefix");
        if is_prefix {
            prefixes.push(r);
        } else {
            suffixes.push(r);
        }
    }
    suffixes.reverse();
    prefixes.extend(suffixes);
    prefixes
}

/// Synthesizes all valid surface strings (NFC) for `(stem, seq)` under `budget`.
pub fn synthesize_sequence(
    _grammar: &Grammar,
    morpher: &Morpher,
    stem: &MatchedStem,
    seq: &[MRuleId],
    rule_meta: &HashMap<u32, RuleSlotMeta>,
    budget: &SynthesisBudget,
) -> Vec<String> {
    let ordered = to_outermost_order(seq, rule_meta);
    let raw = match stem {
        MatchedStem::Official {
            entry, allo_idx, ..
        } => morpher.synthesize_official_root_bounded(*entry, *allo_idx, &ordered, budget),
        MatchedStem::Supplied { data, .. } => morpher.synthesize_supplied_stem_bounded(
            &data.lexical_spelling,
            &data.syn_fs,
            &data.mpr,
            data.stratum,
            &ordered,
            budget,
        ),
    };
    raw.into_iter().map(|s| s.nfc().collect()).collect()
}

/// Builds `PredictAffixMeta[]` in surface left-to-right order from `seq`.
pub fn affix_meta_for_seq(
    seq: &[MRuleId],
    rule_meta: &HashMap<u32, RuleSlotMeta>,
) -> Vec<PredictAffixMeta> {
    seq.iter()
        .filter_map(|r| {
            let m = rule_meta.get(&r.0)?;
            Some(PredictAffixMeta {
                id: m.id.clone(),
                rule_id: m.rule_id.clone(),
                msa_guid: m.msa_guid.clone(),
                msa_class: m.msa_class.clone(),
                slot: m.slot.clone(),
                side: m.side.clone(),
                zone: m.zone.clone(),
                gloss: m.gloss.clone(),
            })
        })
        .collect()
}

/// Extracts `PredictRootMeta` and `PredictAffixMeta[]` from a verified `WordAnalysis`.
pub fn reading_meta_from_analysis(
    grammar: &Grammar,
    catalog: Option<&ClassCatalog>,
    rule_meta: &HashMap<u32, RuleSlotMeta>,
    morph_to_rule: &HashMap<u32, u32>,
    analysis: &pg_parse::WordAnalysis,
) -> (Option<PredictRootMeta>, Vec<PredictAffixMeta>) {
    let mut root_meta = None;
    let mut affixes = Vec::new();
    for (idx, &morph_id) in analysis.morpheme_ids.iter().enumerate() {
        if morph_id == u32::MAX {
            if root_meta.is_none() {
                if let Some(supplied) = analysis
                    .morpheme_roots
                    .get(idx)
                    .and_then(Option::as_ref)
                    .or(analysis.supplied_root.as_ref())
                {
                    let data = pg_rules::word::SuppliedRootData {
                        entry_id: supplied.entry_id.clone(),
                        realization_id: supplied.realization_id.clone(),
                        authority: match &supplied.authority {
                            pg_parse::RootAuthority::Supplied => {
                                pg_rules::word::SuppliedAuthorityData::Supplied
                            }
                            pg_parse::RootAuthority::SuppliedOverride { official_entry_id } => {
                                pg_rules::word::SuppliedAuthorityData::Override {
                                    official_entry_id: official_entry_id.clone(),
                                }
                            }
                        },
                        lexical_spelling: supplied.lexical_spelling.clone(),
                        gloss: supplied.gloss.clone(),
                        syn_fs: supplied.syn_fs.clone(),
                        mpr: supplied.mpr.clone(),
                        stratum: supplied.stratum,
                    };
                    let (meta, _) = supplied_root_meta(grammar, catalog, &data);
                    root_meta = Some(meta);
                }
            }
            continue;
        }
        if let Some(entry_pos) = grammar
            .entries
            .iter()
            .position(|e| e.morpheme.0 == morph_id)
        {
            if root_meta.is_none() {
                let (meta, _) = official_root_meta(grammar, catalog, LexEntryId(entry_pos as u32));
                root_meta = Some(meta);
            }
            continue;
        }
        if let Some(&rule_idx) = morph_to_rule.get(&morph_id) {
            if let Some(m) = rule_meta.get(&rule_idx) {
                affixes.push(PredictAffixMeta {
                    id: m.id.clone(),
                    rule_id: m.rule_id.clone(),
                    msa_guid: m.msa_guid.clone(),
                    msa_class: m.msa_class.clone(),
                    slot: m.slot.clone(),
                    side: m.side.clone(),
                    zone: m.zone.clone(),
                    gloss: m.gloss.clone(),
                });
            }
        }
    }
    (root_meta, affixes)
}

/// Builds a lightweight surface-ordered `WordAnalysis` for `(stem, seq)` so `score_predict` applies the real `Shape` surprise penalty.
pub fn build_synth_analysis(
    grammar: &Grammar,
    stem: &MatchedStem,
    seq: &[MRuleId],
    rule_meta: &HashMap<u32, RuleSlotMeta>,
) -> pg_parse::WordAnalysis {
    let mut prefix_ids = Vec::new();
    let mut suffix_ids = Vec::new();
    for &rule_id in seq {
        let Some(morph_ord) = grammar
            .mrules
            .get(rule_id.0 as usize)
            .and_then(|d| d.morpheme())
            .map(|m| m.0)
        else {
            continue;
        };
        let is_prefix = rule_meta
            .get(&rule_id.0)
            .is_some_and(|m| m.zone == "prefix" || m.side == "prefix");
        if is_prefix {
            prefix_ids.push(morph_ord);
        } else {
            suffix_ids.push(morph_ord);
        }
    }
    let root_idx = prefix_ids.len() as i32;
    let mut morpheme_ids = prefix_ids;
    let (supplied_root, syn_fs, mpr, provenance) = match stem {
        MatchedStem::Official { entry, .. } => {
            let lex = &grammar.entries[entry.0 as usize];
            morpheme_ids.push(lex.morpheme.0);
            (
                None,
                grammar.fs_interner.get(lex.syn_fs).clone(),
                lex.mpr.clone(),
                pg_parse::AnalysisProvenance::Grammar,
            )
        }
        MatchedStem::Supplied { data, .. } => {
            morpheme_ids.push(u32::MAX);
            let sr = SuppliedRoot {
                entry_id: data.entry_id.clone(),
                realization_id: data.realization_id.clone(),
                lexical_spelling: data.lexical_spelling.clone(),
                gloss: data.gloss.clone(),
                syn_fs: data.syn_fs.clone(),
                mpr: data.mpr.clone(),
                stratum: data.stratum,
                authority: match &data.authority {
                    pg_rules::word::SuppliedAuthorityData::Supplied => {
                        pg_parse::RootAuthority::Supplied
                    }
                    pg_rules::word::SuppliedAuthorityData::Override { official_entry_id } => {
                        pg_parse::RootAuthority::SuppliedOverride {
                            official_entry_id: official_entry_id.clone(),
                        }
                    }
                },
            };
            let prov = sr.provenance();
            (Some(sr), data.syn_fs.clone(), data.mpr.clone(), prov)
        }
    };
    morpheme_ids.extend(suffix_ids);
    let mut morpheme_roots = vec![None; morpheme_ids.len()];
    if let Some(ref sr) = supplied_root {
        morpheme_roots[root_idx as usize] = Some(sr.clone());
    }
    pg_parse::WordAnalysis {
        morpheme_ids,
        morph_occurrences: Vec::new(),
        root_morpheme_index: root_idx,
        pos_id: None,
        syn_fs,
        mpr,
        guessed: false,
        guessed_string: None,
        guessed_pattern: None,
        provenance,
        supplied_root,
        morpheme_roots,
        compound_plan: None,
    }
}

/// Maps `SuppliedRoot` from `pg_lexicon::SuppliedLexiconRuntime` into `SuppliedRootData` for direct single-root synthesis.
pub fn supplied_to_data(root: &SuppliedRoot) -> pg_rules::word::SuppliedRootData {
    pg_rules::word::SuppliedRootData {
        entry_id: root.entry_id.clone(),
        realization_id: root.realization_id.clone(),
        authority: match &root.authority {
            pg_parse::RootAuthority::Supplied => pg_rules::word::SuppliedAuthorityData::Supplied,
            pg_parse::RootAuthority::SuppliedOverride { official_entry_id } => {
                pg_rules::word::SuppliedAuthorityData::Override {
                    official_entry_id: official_entry_id.clone(),
                }
            }
        },
        lexical_spelling: root.lexical_spelling.clone(),
        gloss: root.gloss.clone(),
        syn_fs: root.syn_fs.clone(),
        mpr: root.mpr.clone(),
        stratum: root.stratum,
    }
}
