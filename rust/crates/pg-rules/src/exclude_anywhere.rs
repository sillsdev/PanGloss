//! Early pruning index for `Exclude + Anywhere` morpheme and allomorph co-occurrence rules.
//!
//! Only `type="exclude"` with `adjacency="anywhere"` is monotonic under adding morphs: once the
//! owner and every listed partner are present, no later rule can undo the match (except suppletive
//! family blocking, which analysis guards via `family_below` and `LookupReplay` via `entry.family`).
//! `Require` rules and directional adjacency rules depend on the complete synthesized word order and
//! are never pruned here.

use pg_grammar_model::model::{
    AffixProcessRuleDef, AllomorphCoOccurrenceRuleDef, AllomorphId, AllomorphOwner,
    CoOccurrenceAdjacency, Grammar, MorphemeCoOccurrenceRuleDef, MorphemeId,
};
use smallvec::SmallVec;

use crate::trail::Trail;

#[cfg(test)]
thread_local! {
    static TEST_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static REJECT_RULE_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Disable early `Exclude + Anywhere` pruning on this thread so tests can compare on vs off.
#[cfg(test)]
pub(crate) fn test_disable(disabled: bool) {
    TEST_DISABLED.with(|value| value.set(disabled));
}

#[cfg(test)]
#[inline]
fn disabled() -> bool {
    TEST_DISABLED.with(std::cell::Cell::get)
}

#[cfg(not(test))]
#[inline]
fn disabled() -> bool {
    false
}

/// Compact bitset over dense grammar IDs.
#[derive(Clone, Debug, Default)]
struct IdBits {
    words: Vec<u64>,
}

impl IdBits {
    fn set(&mut self, id: u32) {
        let word = (id / 64) as usize;
        if word >= self.words.len() {
            self.words.resize(word + 1, 0);
        }
        self.words[word] |= 1u64 << (id % 64);
    }

    #[inline]
    fn contains(&self, id: u32) -> bool {
        self.words
            .get((id / 64) as usize)
            .is_some_and(|w| w & (1u64 << (id % 64)) != 0)
    }

    #[inline]
    fn is_empty(&self) -> bool {
        self.words.is_empty()
    }
}

/// Which `Exclude + Anywhere` rule rejected a lexical-lookup candidate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LookupExclusion {
    /// An allomorph-level rule owned by this allomorph fired.
    Allomorph(AllomorphId),
    /// A morpheme-level rule owned by this morpheme fired; `Option<AllomorphId>` is its morph if known.
    Morpheme(MorphemeId, Option<AllomorphId>),
}

/// Precomputed membership index of morphemes and allomorphs mentioned by `Exclude + Anywhere` rules.
#[derive(Clone, Debug)]
pub struct ExcludeAnywhereIndex {
    mentioned_morphemes: IdBits,
    mentioned_allomorphs: IdBits,
}

impl ExcludeAnywhereIndex {
    /// Build the index for `g`, returning `None` when `g` has no `Exclude + Anywhere` rules.
    pub fn build(g: &Grammar) -> Option<Self> {
        let mut mentioned_morphemes = IdBits::default();
        let mut mentioned_allomorphs = IdBits::default();

        for (idx, m) in g.morphemes.iter().enumerate() {
            for rule in &m.co_occurrence {
                if is_exclude_anywhere_morpheme(rule) {
                    mentioned_morphemes.set(idx as u32);
                    for &other in &rule.others {
                        mentioned_morphemes.set(other.0);
                    }
                }
            }
        }

        for entry in &g.entries {
            for allo in &entry.allomorphs {
                mark_allomorph_rules(&mut mentioned_allomorphs, allo.id, &allo.co_occurrence);
            }
        }

        for mr in &g.mrules {
            if let Some(allos) = mr.affix_allomorphs() {
                for allo in allos {
                    mark_allomorph_rules(&mut mentioned_allomorphs, allo.id, &allo.co_occurrence);
                }
            }
        }

        if mentioned_morphemes.is_empty() && mentioned_allomorphs.is_empty() {
            None
        } else {
            Some(Self {
                mentioned_morphemes,
                mentioned_allomorphs,
            })
        }
    }

    /// True when the grammar has at least one morpheme-level `Exclude + Anywhere` rule.
    #[inline]
    pub fn has_morpheme_rules(&self) -> bool {
        !self.mentioned_morphemes.is_empty()
    }

    /// True when the grammar has at least one allomorph-level `Exclude + Anywhere` rule.
    #[inline]
    pub fn has_allomorph_rules(&self) -> bool {
        !self.mentioned_allomorphs.is_empty()
    }

    /// True when `id` appears as owner or partner of a morpheme-level `Exclude + Anywhere` rule.
    #[inline]
    pub fn mentions_morpheme(&self, id: MorphemeId) -> bool {
        self.mentioned_morphemes.contains(id.0)
    }

    /// True when `id` appears as owner or partner of an allomorph-level `Exclude + Anywhere` rule.
    #[inline]
    pub fn mentions_allomorph(&self, id: AllomorphId) -> bool {
        self.mentioned_allomorphs.contains(id.0)
    }

    fn collect_trail_morphemes(
        &self,
        g: &Grammar,
        trail: &Trail,
        out: &mut SmallVec<[MorphemeId; 8]>,
    ) {
        for (rule, _) in trail.slots_rev() {
            if let Some(m) = rule.and_then(|id| g.mrules.get(id.0 as usize)?.morpheme()) {
                if self.mentions_morpheme(m) {
                    out.push(m);
                }
            }
        }
    }

    fn collect_trail_allomorphs(&self, trail: &Trail, out: &mut SmallVec<[AllomorphId; 8]>) {
        for (_, allo) in trail.slots_rev() {
            if let Some(a) = allo {
                if self.mentions_allomorph(a) {
                    out.push(a);
                }
            }
        }
    }

    /// Returns the owning morpheme if combining `new_morpheme` with `trail` violates any morpheme-level `Exclude + Anywhere` rule.
    pub fn morpheme_violated(
        &self,
        g: &Grammar,
        trail: &Trail,
        new_morpheme: MorphemeId,
    ) -> Option<MorphemeId> {
        if disabled() || !self.has_morpheme_rules() {
            return None;
        }
        let mut present: SmallVec<[MorphemeId; 8]> = SmallVec::new();
        if self.mentions_morpheme(new_morpheme) {
            present.push(new_morpheme);
        }
        self.collect_trail_morphemes(g, trail, &mut present);
        first_violating_morpheme(g, &present)
    }

    /// Returns the owning allomorph if combining `new_allomorph` with `trail` violates any allomorph-level `Exclude + Anywhere` rule.
    pub fn allomorph_violated(
        &self,
        g: &Grammar,
        trail: &Trail,
        new_allomorph: AllomorphId,
    ) -> Option<AllomorphId> {
        if disabled() || !self.has_allomorph_rules() {
            return None;
        }
        let mut present: SmallVec<[AllomorphId; 8]> = SmallVec::new();
        if self.mentions_allomorph(new_allomorph) {
            present.push(new_allomorph);
        }
        self.collect_trail_allomorphs(trail, &mut present);
        first_violating_allomorph(g, &present)
    }

    /// True when `rule` cannot be unapplied from `trail` because its morpheme or every one of its allomorphs violates an `Exclude + Anywhere` rule.
    pub fn rule_violated(&self, g: &Grammar, trail: &Trail, rule: &AffixProcessRuleDef) -> bool {
        self.rule_exclusion(g, trail, rule).is_some()
    }

    /// Returns the owning allomorph (when known) if `rule` cannot be unapplied from `trail` under `Exclude + Anywhere` rules.
    pub fn rule_exclusion(
        &self,
        g: &Grammar,
        trail: &Trail,
        rule: &AffixProcessRuleDef,
    ) -> Option<Option<AllomorphId>> {
        if disabled() {
            return None;
        }
        if let Some(owner) = self.morpheme_violated(g, trail, rule.morpheme) {
            let allo = (owner != rule.morpheme).then(|| {
                trail.slots_rev().find_map(|(r, a)| {
                    (r.and_then(|id| g.mrules.get(id.0 as usize)?.morpheme()) == Some(owner))
                        .then_some(a)
                        .flatten()
                })
            });
            return Some(allo.flatten());
        }
        if self.has_allomorph_rules() && !rule.allomorphs.is_empty() {
            // Reserve slot 0 so each mentioned candidate is checked before trail owners, matching `allomorph_violated`.
            let mut present: SmallVec<[AllomorphId; 8]> = SmallVec::new();
            present.push(AllomorphId(0));
            self.collect_trail_allomorphs(trail, &mut present);
            let trail_owner = first_violating_allomorph(g, &present[1..]);
            let mut first_owner = None;
            for allo in &rule.allomorphs {
                let owner = if self.mentions_allomorph(allo.id) {
                    present[0] = allo.id;
                    first_violating_allomorph(g, &present)?
                } else {
                    trail_owner?
                };
                first_owner.get_or_insert(owner);
            }
            return Some(first_owner);
        }
        None
    }

    /// True when at least one allomorph of `rule` violates an allomorph-level `Exclude + Anywhere` rule with `trail`.
    pub fn any_allomorph_violated(
        &self,
        g: &Grammar,
        trail: &Trail,
        rule: &AffixProcessRuleDef,
    ) -> bool {
        if disabled() || !self.has_allomorph_rules() {
            return false;
        }
        if !rule
            .allomorphs
            .iter()
            .any(|allo| self.mentions_allomorph(allo.id))
        {
            return false;
        }
        let mut present: SmallVec<[AllomorphId; 8]> = SmallVec::new();
        self.collect_trail_allomorphs(trail, &mut present);
        if first_violating_allomorph(g, &present).is_some() {
            return true;
        }
        for allo in &rule.allomorphs {
            if self.mentions_allomorph(allo.id) {
                present.push(allo.id);
                let violated = first_violating_allomorph(g, &present).is_some();
                present.pop();
                if violated {
                    return true;
                }
            }
        }
        false
    }

    /// Drops replayed words whose matched allomorph violates an allomorph-level `Exclude + Anywhere` rule with `trail`.
    pub(crate) fn retain_allowed(
        &self,
        g: &Grammar,
        trail: &Trail,
        words: &mut Vec<crate::word::Word>,
    ) {
        if disabled() || !self.has_allomorph_rules() {
            return;
        }
        let mut present: SmallVec<[AllomorphId; 8]> = SmallVec::new();
        present.push(AllomorphId(0));
        self.collect_trail_allomorphs(trail, &mut present);
        let trail_violated = first_violating_allomorph(g, &present[1..]).is_some();
        words.retain(|w| match w.analysis_allomorph {
            Some(a) if self.mentions_allomorph(a) => {
                present[0] = a;
                first_violating_allomorph(g, &present).is_none()
            }
            Some(_) => !trail_violated,
            None => true,
        });
    }

    /// True when `allo` violates an allomorph-level `Exclude + Anywhere` rule with `word.trail`; records `ValidityRejected` when observed.
    pub(crate) fn skip_allomorph(
        &self,
        g: &Grammar,
        word: &crate::word::Word,
        allo: AllomorphId,
        recorder: Option<&dyn crate::observations::Recorder>,
    ) -> bool {
        let Some(owner) = self.allomorph_violated(g, &word.trail, allo) else {
            return false;
        };
        if let Some(recorder) = recorder {
            crate::observations::record_terminal_or_cut(
                recorder,
                word,
                crate::observations::Decision::ValidityRejected {
                    stratum: word.stratum,
                    allomorph: Some(owner),
                },
            );
        }
        true
    }

    /// Checks allomorph-level and morpheme-level `Exclude + Anywhere` rules for a root combined with an analysis trail, checking both directions.
    pub fn lookup_violated(
        &self,
        g: &Grammar,
        trail: &Trail,
        root_allomorph: AllomorphId,
        root_morpheme: MorphemeId,
    ) -> Option<LookupExclusion> {
        if disabled() {
            return None;
        }
        if self.has_allomorph_rules() {
            let mut present: SmallVec<[AllomorphId; 8]> = SmallVec::new();
            if self.mentions_allomorph(root_allomorph) {
                present.push(root_allomorph);
            }
            self.collect_trail_allomorphs(trail, &mut present);
            if let Some(owner) = first_violating_allomorph(g, &present) {
                return Some(LookupExclusion::Allomorph(owner));
            }
        }
        if self.has_morpheme_rules() {
            let mut present: SmallVec<[(MorphemeId, Option<AllomorphId>); 8]> = SmallVec::new();
            let mut ids: SmallVec<[MorphemeId; 8]> = SmallVec::new();
            if self.mentions_morpheme(root_morpheme) {
                present.push((root_morpheme, Some(root_allomorph)));
                ids.push(root_morpheme);
            }
            for (rule, allo) in trail.slots_rev() {
                if let Some(m) = rule.and_then(|id| g.mrules.get(id.0 as usize)?.morpheme()) {
                    if self.mentions_morpheme(m) {
                        present.push((m, allo));
                        ids.push(m);
                    }
                }
            }
            if let Some(owner) = first_violating_morpheme(g, &ids) {
                let owner_allo = present
                    .iter()
                    .find_map(|&(m, a)| (m == owner).then_some(a).flatten());
                return Some(LookupExclusion::Morpheme(owner, owner_allo));
            }
        }
        None
    }
}

/// True when `rule` is rejected by `Exclude + Anywhere` rules for `word`; records `ValidityRejected` when observed.
pub(crate) fn reject_rule(
    cache: &crate::cache::RuleCache,
    g: &Grammar,
    word: &crate::word::Word,
    rule: &AffixProcessRuleDef,
    recorder: Option<&dyn crate::observations::Recorder>,
) -> bool {
    #[cfg(test)]
    REJECT_RULE_CALLS.with(|c| c.set(c.get() + 1));
    let Some(allomorph) = cache.exclude_anywhere_rule_exclusion(g, word.stratum, &word.trail, rule)
    else {
        return false;
    };
    if let Some(recorder) = recorder {
        crate::observations::record_terminal_or_cut(
            recorder,
            word,
            crate::observations::Decision::ValidityRejected {
                stratum: word.stratum,
                allomorph,
            },
        );
    }
    true
}

#[inline]
fn is_exclude_anywhere_morpheme(rule: &MorphemeCoOccurrenceRuleDef) -> bool {
    !rule.require && rule.adjacency == CoOccurrenceAdjacency::Anywhere
}

#[inline]
fn is_exclude_anywhere_allomorph(rule: &AllomorphCoOccurrenceRuleDef) -> bool {
    !rule.require && rule.adjacency == CoOccurrenceAdjacency::Anywhere
}

fn mark_allomorph_rules(
    bits: &mut IdBits,
    owner: AllomorphId,
    rules: &[AllomorphCoOccurrenceRuleDef],
) {
    for rule in rules {
        if is_exclude_anywhere_allomorph(rule) {
            bits.set(owner.0);
            for &other in &rule.others {
                bits.set(other.0);
            }
        }
    }
}

fn allomorph_rules(g: &Grammar, id: AllomorphId) -> &[AllomorphCoOccurrenceRuleDef] {
    match g.allomorph_owners.get(id.0 as usize) {
        Some(&AllomorphOwner::Root(le, idx)) => {
            &g.entries[le.0 as usize].allomorphs[idx as usize].co_occurrence
        }
        Some(&AllomorphOwner::Affix(mr, idx)) => g.mrules[mr.0 as usize]
            .affix_allomorphs()
            .map_or(&[], |allos| &allos[idx as usize].co_occurrence),
        None => &[],
    }
}

fn first_violating_morpheme(g: &Grammar, present: &[MorphemeId]) -> Option<MorphemeId> {
    if present.is_empty() {
        return None;
    }
    present.iter().copied().find(|&m| {
        g.morphemes.get(m.0 as usize).is_some_and(|info| {
            info.co_occurrence.iter().any(|rule| {
                is_exclude_anywhere_morpheme(rule) && contains_multiset(&rule.others, present)
            })
        })
    })
}

fn first_violating_allomorph(g: &Grammar, present: &[AllomorphId]) -> Option<AllomorphId> {
    if present.is_empty() {
        return None;
    }
    present.iter().copied().find(|&a| {
        allomorph_rules(g, a).iter().any(|rule| {
            is_exclude_anywhere_allomorph(rule) && contains_multiset(&rule.others, present)
        })
    })
}

/// True when `list` contains every element of `others` with at least the same multiplicity.
fn contains_multiset<T: Copy + PartialEq>(others: &[T], list: &[T]) -> bool {
    match others {
        [] => true,
        [only] => list.contains(only),
        _ if others.len() > list.len() => false,
        _ => {
            let mut rest: SmallVec<[T; 8]> = SmallVec::from_slice(others);
            for &cur in list {
                if let Some(pos) = rest.iter().position(|&o| o == cur) {
                    rest.swap_remove(pos);
                    if rest.is_empty() {
                        return true;
                    }
                }
            }
            rest.is_empty()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::RuleCache;
    use crate::morph::analyze_cached;
    use crate::shape_graph::ShapeGraph;
    use crate::shared_values::SharedValues;
    use crate::stratum::{
        analyze_last_stratum, analyzer::twins, AnalyzerConfig, FinalTemplateAnalysisPolicy,
        WordBudget,
    };
    use crate::trace::{NoopSink, TraceHandle};
    use crate::word::Word;
    use pg_fst::work::WorkBudget;
    use pg_grammar_model::model::{MRuleId, StratumId};

    const SEG: &str = r#"<SegmentDefinition id="cM"><Representations><Representation>m</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cI"><Representations><Representation>i</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cD"><Representations><Representation>d</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cT"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>"#;

    const ANY: &str = r#"<PhoneticSequence id="stem"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence>"#;

    fn suffix_rule(id: &str, subs: &[(&str, &str)]) -> String {
        let mut body = String::new();
        for (sub_id, form) in subs {
            body.push_str(&format!(
                r#"<MorphologicalSubrule id="{sub_id}"><MorphologicalInput>{ANY}</MorphologicalInput><MorphologicalOutput><CopyFromInput index="stem" /><InsertSegments><PhoneticShape>{form}</PhoneticShape></InsertSegments></MorphologicalOutput></MorphologicalSubrule>"#
            ));
        }
        format!(
            r#"<MorphologicalRule id="{id}" outputPartOfSpeech="posN"><Name>{id}</Name><MorphemeId>{id}</MorphemeId><MorphologicalSubrules>{body}</MorphologicalSubrules></MorphologicalRule>"#
        )
    }

    fn build_grammar(cooc_xml: &str, order: &str, templates_xml: &str, rule_list: &str) -> Grammar {
        let mr_d = suffix_rule("mrD", &[("mrD1", "d"), ("mrD2", "d")]);
        let mr_t = suffix_rule("mrT", &[("mrT1", "t"), ("mrT2", "t")]);
        let xml = format!(
            r#"<HermitCrabInput><Language><Name>ExclAnywhereTest</Name>
<PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
<CharacterDefinitionTable id="t1"><Name>Main</Name><SegmentDefinitions>{SEG}</SegmentDefinitions></CharacterDefinitionTable>
<NaturalClasses><SegmentNaturalClass id="ncAny"><Name>Any</Name><Segment segment="cM" /><Segment segment="cI" /><Segment segment="cD" /><Segment segment="cT" /><Segment segment="cA" /></SegmentNaturalClass></NaturalClasses>
<Strata><Stratum characterDefinitionTable="t1" morphologicalRuleOrder="{order}" morphologicalRules="{rule_list}">
<Name>S</Name>
<MorphologicalRuleDefinitions>{mr_d}{mr_t}</MorphologicalRuleDefinitions>
{templates_xml}
<LexicalEntries>
<LexicalEntry id="e1" partOfSpeech="posN"><MorphemeId>R1</MorphemeId><Allomorphs><Allomorph id="a1"><PhoneticShape>mi</PhoneticShape></Allomorph></Allomorphs></LexicalEntry>
</LexicalEntries>
</Stratum></Strata>{cooc_xml}</Language></HermitCrabInput>"#
        );
        pg_grammar::load(&xml).expect("grammar loads")
    }

    fn mrule_id(g: &Grammar, xml_id: &str) -> MRuleId {
        let idx = g
            .mrules
            .iter()
            .position(|r| match r {
                pg_grammar_model::model::MorphRuleDef::AffixProcess(d) => {
                    d.name.as_deref() == Some(xml_id)
                }
                _ => false,
            })
            .expect("rule exists");
        MRuleId(idx as u32)
    }

    fn allo_id(g: &Grammar, rule_id: MRuleId, sub_idx: usize) -> AllomorphId {
        g.mrules[rule_id.0 as usize]
            .affix_allomorphs()
            .expect("affix rule")[sub_idx]
            .id
    }

    type AnalysisTrails = (Vec<Vec<(Option<MRuleId>, Option<AllomorphId>)>>, usize);

    fn analyze_words(
        g: &Grammar,
        cache: &RuleCache,
        text: &str,
        prune: bool,
        use_twins: bool,
    ) -> AnalysisTrails {
        test_disable(!prune);
        twins::test_disable(!use_twins);
        let shape = pg_grammar_model::segment::segment(&g.char_tables[0], text).unwrap();
        let budget = WordBudget::new(usize::MAX);
        let res = analyze_last_stratum(
            g,
            StratumId(0),
            Word::new(shape, StratumId(0)),
            &AnalyzerConfig::default(),
            None,
            None,
            Some(cache),
            &budget,
            &SharedValues::default(),
            None,
            FinalTemplateAnalysisPolicy::default(),
            None,
            &NoopSink,
            TraceHandle::DUMMY,
            None,
        );
        test_disable(false);
        twins::test_disable(false);
        let trails = res
            .words
            .words()
            .flat_map(|w| w.expand_alternatives())
            .map(|w| w.trail.slots_rev().collect::<Vec<_>>())
            .collect();
        (trails, budget.work_steps())
    }

    #[test]
    fn grammar_facts_flag_tracks_only_exclude_anywhere_rules() {
        let none = build_grammar("", "linear", "", "mrD mrT");
        let cache = RuleCache::build(&none);
        assert!(!cache.facts().has_exclude_anywhere_cooccurrence());
        assert!(cache.facts().exclude_anywhere().is_none());

        for non_prunable in [
            r#"<MorphemeCoOccurrenceRules><MorphemeCoOccurrenceRule type="require" primaryMorpheme="mrD" otherMorphemes="mrT" adjacency="anywhere" /></MorphemeCoOccurrenceRules>"#,
            r#"<MorphemeCoOccurrenceRules><MorphemeCoOccurrenceRule type="exclude" primaryMorpheme="mrD" otherMorphemes="mrT" adjacency="adjacentToLeft" /></MorphemeCoOccurrenceRules>"#,
            r#"<MorphemeCoOccurrenceRules><MorphemeCoOccurrenceRule type="exclude" primaryMorpheme="mrD" otherMorphemes="mrT" adjacency="adjacentToRight" /></MorphemeCoOccurrenceRules>"#,
            r#"<AllomorphCoOccurrenceRules><AllomorphCoOccurrenceRule type="require" primaryAllomorph="mrD1" otherAllomorphs="mrT1" adjacency="anywhere" /></AllomorphCoOccurrenceRules>"#,
            r#"<AllomorphCoOccurrenceRules><AllomorphCoOccurrenceRule type="exclude" primaryAllomorph="mrD1" otherAllomorphs="mrT1" adjacency="somewhereToRight" /></AllomorphCoOccurrenceRules>"#,
        ] {
            let g = build_grammar(non_prunable, "linear", "", "mrD mrT");
            let c = RuleCache::build(&g);
            assert!(
                !c.facts().has_exclude_anywhere_cooccurrence(),
                "{non_prunable}"
            );
            assert!(c.facts().exclude_anywhere().is_none(), "{non_prunable}");
        }

        let excl = r#"<MorphemeCoOccurrenceRules><MorphemeCoOccurrenceRule type="exclude" primaryMorpheme="mrD" otherMorphemes="mrT" adjacency="anywhere" /></MorphemeCoOccurrenceRules>"#;
        let g = build_grammar(excl, "linear", "", "mrD mrT");
        let c = RuleCache::build(&g);
        assert!(c.facts().has_exclude_anywhere_cooccurrence());
        assert!(c.facts().exclude_anywhere().is_some());
    }

    #[test]
    fn affix_affix_exclude_anywhere_is_pruned_during_analysis_and_saves_work() {
        let excl = r#"<MorphemeCoOccurrenceRules><MorphemeCoOccurrenceRule type="exclude" primaryMorpheme="mrD" otherMorphemes="mrT" adjacency="anywhere" /></MorphemeCoOccurrenceRules>"#;
        let g = build_grammar(excl, "linear", "", "mrD mrT");
        let cache = RuleCache::build(&g);
        let d = mrule_id(&g, "mrD");
        let t = mrule_id(&g, "mrT");

        let (trails_off, work_off) = analyze_words(&g, &cache, "midt", false, false);
        let (trails_on, work_on) = analyze_words(&g, &cache, "midt", true, false);

        let has_both = |trails: &[Vec<(Option<MRuleId>, Option<AllomorphId>)>]| {
            trails.iter().any(|tr| {
                tr.iter().any(|(r, _)| *r == Some(d)) && tr.iter().any(|(r, _)| *r == Some(t))
            })
        };
        assert!(
            has_both(&trails_off),
            "control: unpruned analysis produces mrD+mrT"
        );
        assert!(!has_both(&trails_on), "pruned analysis must drop mrD+mrT");
        assert!(work_on < work_off, "on={work_on} off={work_off}");
    }

    #[test]
    fn require_and_directional_exclude_are_not_pruned_during_analysis() {
        for cooc in [
            r#"<MorphemeCoOccurrenceRules><MorphemeCoOccurrenceRule type="require" primaryMorpheme="mrD" otherMorphemes="mrT" adjacency="anywhere" /></MorphemeCoOccurrenceRules>"#,
            r#"<MorphemeCoOccurrenceRules><MorphemeCoOccurrenceRule type="exclude" primaryMorpheme="mrD" otherMorphemes="mrT" adjacency="adjacentToLeft" /></MorphemeCoOccurrenceRules>"#,
            r#"<MorphemeCoOccurrenceRules><MorphemeCoOccurrenceRule type="exclude" primaryMorpheme="mrD" otherMorphemes="mrT" adjacency="adjacentToRight" /></MorphemeCoOccurrenceRules>"#,
        ] {
            let g = build_grammar(cooc, "linear", "", "mrD mrT");
            let cache = RuleCache::build(&g);
            let d = mrule_id(&g, "mrD");
            let t = mrule_id(&g, "mrT");
            let (trails, _) = analyze_words(&g, &cache, "midt", true, false);
            assert!(
                trails.iter().any(|tr| {
                    tr.iter().any(|(r, _)| *r == Some(d)) && tr.iter().any(|(r, _)| *r == Some(t))
                }),
                "must not prune early: {cooc}"
            );
        }
    }

    #[test]
    fn shape_graph_is_not_poisoned_by_partial_allomorph_exclusion() {
        let excl = r#"<AllomorphCoOccurrenceRules><AllomorphCoOccurrenceRule type="exclude" primaryAllomorph="mrT1" otherAllomorphs="mrD1" adjacency="anywhere" /></AllomorphCoOccurrenceRules>"#;
        let g = build_grammar(excl, "linear", "", "mrD mrT");
        let cache = RuleCache::build(&g);
        let d = mrule_id(&g, "mrD");
        let t = mrule_id(&g, "mrT");
        let d1 = allo_id(&g, d, 0);
        let d2 = allo_id(&g, d, 1);
        let t1 = allo_id(&g, t, 0);
        let t2 = allo_id(&g, t, 1);
        let shape = pg_grammar_model::segment::segment(&g.char_tables[0], "mid").unwrap();
        let budget = WorkBudget::new(usize::MAX);
        let _scope = budget.enter();
        let graph = ShapeGraph::new(budget);

        let mut excluded_parent = Word::new(shape.clone(), StratumId(0));
        excluded_parent.trail.push(Some(t), Some(t1));
        let mut allowed_parent = Word::new(shape, StratumId(0));
        allowed_parent.trail.push(Some(t), Some(t2));

        let mr_d = &g.mrules[d.0 as usize];
        let first_pruned = analyze_cached(
            &g,
            d,
            &excluded_parent,
            mr_d,
            &cache,
            None,
            true,
            Some(&graph),
        );
        let first_ids: Vec<_> = first_pruned
            .iter()
            .filter_map(|w| w.analysis_allomorph)
            .collect();
        assert_eq!(first_ids, vec![d2], "mrT1 must prune only mrD1");

        let allowed_out = analyze_cached(
            &g,
            d,
            &allowed_parent,
            mr_d,
            &cache,
            None,
            true,
            Some(&graph),
        );
        let allowed_ids: Vec<_> = allowed_out
            .iter()
            .filter_map(|w| w.analysis_allomorph)
            .collect();
        assert_eq!(
            allowed_ids,
            vec![d1, d2],
            "mrT2 must still see both mrD1 and mrD2"
        );

        let replay_pruned = analyze_cached(
            &g,
            d,
            &excluded_parent,
            mr_d,
            &cache,
            None,
            true,
            Some(&graph),
        );
        let replay_ids: Vec<_> = replay_pruned
            .iter()
            .filter_map(|w| w.analysis_allomorph)
            .collect();
        assert_eq!(
            replay_ids,
            vec![d2],
            "replaying populated row must still prune mrD1"
        );
        assert!(graph.hits() > 0, "expected ShapeGraph hit on replay");
    }

    #[test]
    fn twins_and_cascade_twins_do_not_poison_siblings_under_allomorph_exclude_anywhere() {
        let excl = r#"<AllomorphCoOccurrenceRules><AllomorphCoOccurrenceRule type="exclude" primaryAllomorph="mrD1" otherAllomorphs="mrT2" adjacency="anywhere" /></AllomorphCoOccurrenceRules>"#;
        let templates = r#"<AffixTemplates><AffixTemplate requiredPartsOfSpeech="posN"><Name>tpl</Name><Slot optional="true" morphologicalRules="mrD"><Name>s1</Name></Slot><Slot optional="true" morphologicalRules="mrT"><Name>s2</Name></Slot></AffixTemplate></AffixTemplates>"#;

        for (name, order, tpl, rules) in [
            ("template twins", "unordered", templates, ""),
            ("cascade twins", "linear", "", "mrD mrT"),
        ] {
            let g = build_grammar(excl, order, tpl, rules);
            let cache = RuleCache::build(&g);
            let d = mrule_id(&g, "mrD");
            let t = mrule_id(&g, "mrT");
            let d1 = allo_id(&g, d, 0);
            let d2 = allo_id(&g, d, 1);
            let t2 = allo_id(&g, t, 1);

            let (no_twins, _) = analyze_words(&g, &cache, "midt", true, false);
            let (with_twins, _) = analyze_words(&g, &cache, "midt", true, true);
            assert_eq!(with_twins, no_twins, "{name}: twin replay changed results");
            assert!(
                !with_twins.iter().any(
                    |tr| tr.contains(&(Some(d), Some(d1))) && tr.contains(&(Some(t), Some(t2)))
                ),
                "{name}: excluded pair mrD1+mrT2 must be pruned"
            );
            assert!(
                with_twins.iter().any(
                    |tr| tr.contains(&(Some(d), Some(d2))) && tr.contains(&(Some(t), Some(t2)))
                ),
                "{name}: allowed sibling mrD2+mrT2 must survive"
            );
        }
    }

    #[test]
    fn lookup_violated_covers_both_directions_and_multiset_duplicates() {
        let cooc = r#"<AllomorphCoOccurrenceRules>
<AllomorphCoOccurrenceRule type="exclude" primaryAllomorph="a1" otherAllomorphs="mrD1" adjacency="anywhere" />
<AllomorphCoOccurrenceRule type="exclude" primaryAllomorph="mrT1" otherAllomorphs="a1" adjacency="anywhere" />
<AllomorphCoOccurrenceRule type="exclude" primaryAllomorph="mrD2" otherAllomorphs="mrD2 mrD2" adjacency="anywhere" />
</AllomorphCoOccurrenceRules>"#;
        let g = build_grammar(cooc, "linear", "", "mrD mrT");
        let cache = RuleCache::build(&g);
        let ex = cache.facts().exclude_anywhere().expect("index built");
        let d = mrule_id(&g, "mrD");
        let t = mrule_id(&g, "mrT");
        let d1 = allo_id(&g, d, 0);
        let d2 = allo_id(&g, d, 1);
        let t1 = allo_id(&g, t, 0);
        let root = g.entries[0].allomorphs[0].id;
        let root_m = g.entries[0].morpheme;

        let mut root_owned = Trail::default();
        root_owned.push(Some(d), Some(d1));
        assert_eq!(
            ex.lookup_violated(&g, &root_owned, root, root_m),
            Some(LookupExclusion::Allomorph(root))
        );

        let mut affix_owned = Trail::default();
        affix_owned.push(Some(t), Some(t1));
        assert_eq!(
            ex.lookup_violated(&g, &affix_owned, root, root_m),
            Some(LookupExclusion::Allomorph(t1))
        );

        let mut one_d2 = Trail::default();
        one_d2.push(Some(d), Some(d2));
        assert_eq!(ex.lookup_violated(&g, &one_d2, root, root_m), None);

        let mut two_d2 = Trail::default();
        two_d2.push(Some(d), Some(d2));
        two_d2.push(Some(d), Some(d2));
        assert_eq!(
            ex.lookup_violated(&g, &two_d2, root, root_m),
            Some(LookupExclusion::Allomorph(d2))
        );
    }

    #[test]
    fn analyze_cached_traced_does_not_double_check_exclude_anywhere() {
        let excl = r#"<MorphemeCoOccurrenceRules><MorphemeCoOccurrenceRule type="exclude" primaryMorpheme="mrD" otherMorphemes="mrT" adjacency="anywhere" /></MorphemeCoOccurrenceRules>"#;
        let g = build_grammar(excl, "linear", "", "mrD mrT");
        let cache = RuleCache::build(&g);
        let d = mrule_id(&g, "mrD");
        let t = mrule_id(&g, "mrT");
        let shape = pg_grammar_model::segment::segment(&g.char_tables[0], "midt").unwrap();
        let mut word = Word::new(shape, StratumId(0));
        word.trail.push(Some(t), None);

        REJECT_RULE_CALLS.with(|c| c.set(0));
        let _ = crate::morph::analyze_cached_traced(
            &g,
            d,
            &word,
            &g.mrules[d.0 as usize],
            &cache,
            None,
            &NoopSink,
            TraceHandle::DUMMY,
            true,
            None,
            None,
        );
        assert_eq!(
            REJECT_RULE_CALLS.with(|c| c.get()),
            0,
            "analyze_cached_traced relies on analyzer.rs having already called reject_rule"
        );

        REJECT_RULE_CALLS.with(|c| c.set(0));
        let _ = analyze_cached(
            &g,
            d,
            &word,
            &g.mrules[d.0 as usize],
            &cache,
            None,
            true,
            None,
        );
        assert_eq!(
            REJECT_RULE_CALLS.with(|c| c.get()),
            1,
            "direct analyze_cached callers still run reject_rule once"
        );
    }

    #[test]
    fn match_affix_cached_skips_recording_when_recorder_is_saturated() {
        use std::cell::Cell;

        struct SaturatedRecorder {
            recorded: Cell<usize>,
            skipped_replays: Cell<usize>,
        }

        impl crate::observations::Recorder for SaturatedRecorder {
            fn is_saturated(&self) -> bool {
                true
            }
            fn note_skipped_replay(&self) {
                self.skipped_replays.set(self.skipped_replays.get() + 1);
            }
            fn record(&self, _decision: crate::observations::Decision<'_>) {
                self.recorded.set(self.recorded.get() + 1);
            }
            fn record_at(&self, _word: &Word, _decision: crate::observations::Decision<'_>) {
                self.recorded.set(self.recorded.get() + 1);
            }
            fn record_terminal(&self, _word: &Word, _decision: crate::observations::Decision<'_>) {
                self.recorded.set(self.recorded.get() + 1);
            }
        }

        let excl = r#"<AllomorphCoOccurrenceRules><AllomorphCoOccurrenceRule type="exclude" primaryAllomorph="mrT1" otherAllomorphs="mrD1" adjacency="anywhere" /></AllomorphCoOccurrenceRules>"#;
        let g = build_grammar(excl, "linear", "", "mrD mrT");
        let cache = RuleCache::build(&g);
        let d = mrule_id(&g, "mrD");
        let t = mrule_id(&g, "mrT");
        let d2 = allo_id(&g, d, 1);
        let t1 = allo_id(&g, t, 0);
        let shape = pg_grammar_model::segment::segment(&g.char_tables[0], "mid").unwrap();
        let mut word = Word::new(shape, StratumId(0));
        word.trail.push(Some(t), Some(t1));

        let recorder = SaturatedRecorder {
            recorded: Cell::new(0),
            skipped_replays: Cell::new(0),
        };
        let pg_grammar_model::model::MorphRuleDef::AffixProcess(def) = &g.mrules[d.0 as usize]
        else {
            panic!("expected affix rule");
        };
        let out = crate::morph::match_affix_for_test(&g, d, &word, def, &cache, Some(&recorder));
        let ids: Vec<_> = out.iter().filter_map(|w| w.analysis_allomorph).collect();
        assert_eq!(ids, vec![d2]);
        assert_eq!(recorder.recorded.get(), 0);
        assert_eq!(recorder.skipped_replays.get(), 1);
    }
}
