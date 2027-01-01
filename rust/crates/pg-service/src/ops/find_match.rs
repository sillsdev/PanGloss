//! Exact analysis matching for `find`: confirms only direct morpheme/supplied/compound evidence, never widened screen tags.

use std::collections::HashSet;

use pg_grammar::model::{Grammar, MorphRuleDef};
use pg_lexicon::{EntryAuthority, LexiconSnapshot, ValidationState};
use pg_parse::WordAnalysis;
use pg_snapshot::FwClass;

use crate::morpheme_index::{analysis_uses_any_in_set, MorphemeKeySet};
use crate::ops::query_words::resolve::entry_key;
use crate::ops::screen_query::ScreenQueryObject;
use crate::verdict::WordVerdict;

const DEFAULT_COMPOUNDING: [&str; 2] = [
    "Default Left Head Compounding",
    "Default Right Head Compounding",
];

#[derive(Default)]
pub(super) struct QueryMatcher {
    target_keys: MorphemeKeySet,
    compound_rule_ids: HashSet<u32>,
    pub(super) refused: bool,
    exact_decidable: bool,
    has_non_morpheme_constraint: bool,
}

pub(super) enum AnalysisMatch {
    Confirmed(Vec<usize>),
    Maybe,
    No,
}

impl QueryMatcher {
    pub(super) fn match_verdict(&self, verdict: &WordVerdict) -> AnalysisMatch {
        if self.refused {
            return AnalysisMatch::Maybe;
        }
        if verdict.guessed || verdict.structured.is_empty() {
            return AnalysisMatch::No;
        }
        let mut matched = Vec::new();
        let mut saw_non_guessed = false;
        for (idx, analysis) in verdict.structured.iter().enumerate() {
            if analysis.guessed {
                continue;
            }
            saw_non_guessed = true;
            if self.analysis_hits(analysis) {
                matched.push(idx);
            }
        }
        if !matched.is_empty() {
            return AnalysisMatch::Confirmed(matched);
        }
        if saw_non_guessed && (!self.exact_decidable || self.has_non_morpheme_constraint) {
            return AnalysisMatch::Maybe;
        }
        AnalysisMatch::No
    }

    fn analysis_hits(&self, analysis: &WordAnalysis) -> bool {
        if analysis.guessed {
            return false;
        }
        if analysis_uses_any_in_set(analysis, &self.target_keys) {
            return true;
        }
        if !self.compound_rule_ids.is_empty() {
            if let Some(plan) = &analysis.compound_plan {
                if plan
                    .head_rules
                    .iter()
                    .flatten()
                    .any(|rid| self.compound_rule_ids.contains(rid))
                {
                    return true;
                }
            }
        }
        false
    }
}

fn is_stem(grammar: &Grammar, m: u32) -> bool {
    grammar.morphemes[m as usize].source_msa_class == Some(FwClass::MoStemMsa)
}

fn is_variant_copy(grammar: &Grammar, m: u32) -> bool {
    grammar.morphemes[m as usize]
        .owner
        .as_ref()
        .is_some_and(|o| o.keys_by_infl_type)
}

fn has_source_guid(grammar: &Grammar, m: u32) -> bool {
    let info = &grammar.morphemes[m as usize];
    info.source_msa_guid.is_some() || info.source_infl_type_guid.is_some() || info.owner.is_some()
}

fn is_default_compounding(c: &pg_grammar::model::CompoundingRuleDef) -> bool {
    c.source_guid.is_none() && DEFAULT_COMPOUNDING.contains(&c.xml_id.as_str())
}

fn collect_exact_root_keys(
    grammar: &Grammar,
    snapshot: Option<&LexiconSnapshot>,
    id: &str,
    out: &mut MorphemeKeySet,
) -> bool {
    let mut found = false;
    let mut msas: Vec<&str> = Vec::new();
    for entry in &grammar.entries {
        if entry_key(entry) == id {
            let m = entry.morpheme.0;
            out.insert_grammar(m);
            found = true;
            if is_stem(grammar, m) && !is_variant_copy(grammar, m) {
                if let Some(msa) = grammar.morphemes[m as usize].source_msa_guid.as_deref() {
                    msas.push(msa);
                }
            }
        }
    }
    for (m, info) in grammar.morphemes.iter().enumerate() {
        let m = m as u32;
        if info.owner.as_ref().is_some_and(|o| o.entry_guid == id)
            && is_stem(grammar, m)
            && !is_variant_copy(grammar, m)
        {
            if let Some(msa) = info.source_msa_guid.as_deref() {
                msas.push(msa);
            }
        }
    }
    for (entry, msa) in grammar.sense_msas.values() {
        if entry == id {
            msas.push(msa);
            msas.push(grammar.representative_msa(msa));
        }
    }
    for entry in &grammar.entries {
        let m = entry.morpheme.0;
        let shared = is_stem(grammar, m)
            && grammar.morphemes[m as usize]
                .source_msa_guid
                .as_deref()
                .is_some_and(|msa| msas.contains(&msa));
        if shared {
            out.insert_grammar(m);
            found = true;
        }
    }
    // Clitic entries and their variants are also compiled as rules sharing the entry's stem MSA.
    for rule in &grammar.mrules {
        let Some(m) = rule.morpheme() else { continue };
        let info = &grammar.morphemes[m.0 as usize];
        let owned = info.owner.as_ref().is_some_and(|o| o.entry_guid == id);
        let shared = is_stem(grammar, m.0)
            && info
                .source_msa_guid
                .as_deref()
                .is_some_and(|msa| msas.contains(&msa));
        if owned || shared {
            out.insert_grammar(m.0);
            found = true;
        }
    }
    if let Some(snap) = snapshot {
        for sup in snap.entries() {
            if !matches!(sup.state, ValidationState::Active) {
                continue;
            }
            if let EntryAuthority::SuppliedOverride {
                official_entry_id, ..
            } = &sup.authority
            {
                if official_entry_id.eq_ignore_ascii_case(id) {
                    out.insert_supplied(sup.id.as_str());
                    found = true;
                }
            }
        }
    }
    found
}

fn collect_exact_affix_keys(grammar: &Grammar, id: &str, out: &mut MorphemeKeySet) -> bool {
    let rep = grammar.representative_msa(id);
    let mut found = false;
    for (m, info) in grammar.morphemes.iter().enumerate() {
        let m = m as u32;
        let by_msa = info
            .source_msa_guid
            .as_deref()
            .is_some_and(|s| s == id || grammar.representative_msa(s) == rep)
            && !is_stem(grammar, m);
        let by_type = info.source_infl_type_guid.as_deref() == Some(id);
        let by_key = !has_source_guid(grammar, m)
            && info.xml_key == id
            && grammar
                .mrules
                .iter()
                .any(|r| r.morpheme().is_some_and(|x| x.0 == m));
        if by_msa || by_type || by_key {
            out.insert_grammar(m);
            found = true;
        }
    }
    found
}

fn non_morpheme_object_exists(grammar: &Grammar, kind: &str, id: &str) -> bool {
    use pg_grammar::model::{PhonRuleDef, SynFeatureKind};
    match kind {
        "phon-rule" => grammar.prules.iter().any(|r| match r {
            PhonRuleDef::Rewrite(x) => x.xml_id == id,
            PhonRuleDef::Metathesis(x) => x.xml_id == id,
        }),
        "natural-class" => grammar.natural_classes.iter().any(|c| c.xml_id == id),
        "environment" => {
            if grammar.unplaced_environments.contains(id) {
                return true;
            }
            let env_matches = |env: &pg_grammar::model::EnvironmentDef| {
                env.source.as_ref().is_some_and(|s| match &s.guid {
                    Some(guid) => guid == id,
                    None => s.id.as_deref() == Some(id),
                })
            };
            grammar.entries.iter().any(|e| {
                e.allomorphs
                    .iter()
                    .any(|a| a.environments.iter().any(env_matches))
            }) || grammar.mrules.iter().any(|r| {
                r.affix_allomorphs().is_some_and(|allos| {
                    allos.iter().any(|a| {
                        a.environments.iter().any(env_matches)
                            || a.env_guids.iter().any(|g| g == id)
                    })
                })
            })
        }
        "feature" => {
            if grammar.mpr_features.iter().any(|f| f.xml_id == id) {
                return true;
            }
            if grammar.syn_features.features.iter().any(|f| {
                f.xml_id == id
                    || matches!(&f.kind, SynFeatureKind::Symbolic { symbols, .. } if symbols.iter().any(|(sid, _)| sid == id))
            }) {
                return true;
            }
            let phon = &grammar.phon_features;
            (0..phon.len()).any(|i| {
                let flat = pg_grammar::featsys::FlatIndex(i as u32);
                phon.feature_xml_id(flat) == id || phon.symbol_index(flat, id).is_some()
            })
        }
        "template" => grammar
            .templates
            .iter()
            .any(|t| t.source_guid.as_deref() == Some(id)),
        "slot" => grammar
            .templates
            .iter()
            .any(|t| t.slots.iter().any(|s| s.source_guid.as_deref() == Some(id))),
        "category" | "part-of-speech" => {
            let pos_info = grammar.syn_features.pos_info();
            if pos_info
                .iter()
                .any(|info| info.guid.as_deref() == Some(id) || info.id == id)
            {
                return true;
            }
            grammar
                .syn_features
                .features
                .get(grammar.syn_features.pos.0 as usize)
                .is_some_and(|f| {
                    matches!(&f.kind, SynFeatureKind::Symbolic { symbols, .. } if symbols.iter().any(|(sid, _)| sid == id))
                })
        }
        _ => false,
    }
}

fn insert_default_compounding(grammar: &Grammar, out: &mut HashSet<u32>) -> bool {
    let mut found = false;
    for (i, r) in grammar.mrules.iter().enumerate() {
        if matches!(r, MorphRuleDef::Compounding(c) if is_default_compounding(c)) {
            out.insert(i as u32);
            found = true;
        }
    }
    found
}

pub(super) fn resolve_matcher_exact(
    grammar: &Grammar,
    objects: &[ScreenQueryObject],
    snapshot: Option<&LexiconSnapshot>,
    has_non_exact_screen_state: bool,
    compound_default_fallback: bool,
) -> QueryMatcher {
    let mut matcher = QueryMatcher {
        exact_decidable: !has_non_exact_screen_state,
        ..QueryMatcher::default()
    };
    if compound_default_fallback {
        insert_default_compounding(grammar, &mut matcher.compound_rule_ids);
        matcher.exact_decidable = false;
        matcher.has_non_morpheme_constraint = true;
    }
    // Check objects directly so widened screen reachability and narrow_null_rules tags never falsely confirm.
    for obj in objects {
        match (obj.kind.as_str(), obj.id.as_deref()) {
            ("root", Some(id)) => {
                let found =
                    match snapshot.and_then(|s| s.entries().iter().find(|e| e.id.as_str() == id)) {
                        Some(sup) => match &sup.state {
                            ValidationState::Active => {
                                matcher.target_keys.insert_supplied(id);
                                true
                            }
                            ValidationState::Superseded { official_entry_id } => {
                                collect_exact_root_keys(
                                    grammar,
                                    snapshot,
                                    official_entry_id,
                                    &mut matcher.target_keys,
                                )
                            }
                            ValidationState::Inactive { .. } => true,
                        },
                        None => {
                            collect_exact_root_keys(grammar, snapshot, id, &mut matcher.target_keys)
                        }
                    };
                if !found && !obj.may_be_absent.unwrap_or(false) {
                    matcher.refused = true;
                    matcher.exact_decidable = false;
                }
            }
            ("affix", Some(id)) => {
                let found = collect_exact_affix_keys(grammar, id, &mut matcher.target_keys);
                if !found && !obj.may_be_absent.unwrap_or(false) {
                    matcher.refused = true;
                    matcher.exact_decidable = false;
                }
            }
            ("compound-rule", Some(id)) => {
                let mut found = false;
                for (i, r) in grammar.mrules.iter().enumerate() {
                    if matches!(r, MorphRuleDef::Compounding(c) if match &c.source_guid {
                        Some(guid) => guid == id,
                        None => !is_default_compounding(c) && c.xml_id == id,
                    }) {
                        matcher.compound_rule_ids.insert(i as u32);
                        found = true;
                    }
                }
                if found {
                    matcher.exact_decidable = false;
                    matcher.has_non_morpheme_constraint = true;
                } else if obj.may_be_absent.unwrap_or(false) {
                    if insert_default_compounding(grammar, &mut matcher.compound_rule_ids) {
                        matcher.exact_decidable = false;
                        matcher.has_non_morpheme_constraint = true;
                    }
                } else {
                    matcher.refused = true;
                    matcher.exact_decidable = false;
                }
            }
            ("compound-default", None) => {
                if insert_default_compounding(grammar, &mut matcher.compound_rule_ids) {
                    matcher.exact_decidable = false;
                    matcher.has_non_morpheme_constraint = true;
                }
            }
            (
                kind @ ("phon-rule" | "natural-class" | "environment" | "feature" | "template"
                | "slot" | "category" | "part-of-speech"),
                Some(id),
            ) => {
                if non_morpheme_object_exists(grammar, kind, id) {
                    matcher.exact_decidable = false;
                    matcher.has_non_morpheme_constraint = true;
                } else if !obj.may_be_absent.unwrap_or(false) {
                    matcher.refused = true;
                    matcher.exact_decidable = false;
                }
            }
            _ => {
                matcher.refused = true;
                matcher.exact_decidable = false;
            }
        }
    }
    matcher
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn matcher_from_resolved(
    grammar: &Grammar,
    spec: &pg_foma::cascade_intersect::query::QuerySpec,
    objects: &[ScreenQueryObject],
    resolved: &pg_foma::cascade_intersect::query::ResolvedQuery,
    snapshot: Option<&LexiconSnapshot>,
) -> QueryMatcher {
    use pg_foma::cascade_intersect::query::MemberStatus;
    if resolved.status == MemberStatus::Refused {
        return QueryMatcher {
            refused: true,
            exact_decidable: false,
            ..QueryMatcher::default()
        };
    }
    if resolved.status == MemberStatus::Absent {
        return QueryMatcher {
            exact_decidable: true,
            ..QueryMatcher::default()
        };
    }
    let has_non_exact_screen_state = resolved.expands.phon_rules > 0
        || !resolved.mark.changed_layers.is_empty()
        || resolved.mark.any_nonhead
        || resolved.undecided.is_some();
    let compound_default_fallback = spec.objects.iter().zip(&resolved.members).any(|(o, m)| {
        o.kind == "compound-rule" && o.may_be_absent && m.status == MemberStatus::Absent
    });
    resolve_matcher_exact(
        grammar,
        objects,
        snapshot,
        has_non_exact_screen_state,
        compound_default_fallback,
    )
}
