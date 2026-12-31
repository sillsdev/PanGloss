//! Which suffix can stand directly outside which, from what synthesis enforces: parts of speech, the order of a template's slots, no ordinary rule after a final template, and the order of the strata. It only ever allows too much.
use pg_featstruct::{FeatureValue, FsId};
use pg_grammar_model::model::{Grammar, MRuleId, MorphRuleDef, TemplateId};
use rustc_hash::FxHashSet as HashSet;

/// A set of small numbers.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(in crate::rewrite) struct Bits(Vec<u64>);

impl Bits {
    pub(in crate::rewrite) fn of(n: usize) -> Bits {
        Bits(vec![0; n.div_ceil(64)])
    }

    pub(in crate::rewrite) fn insert(&mut self, i: usize) {
        self.0[i / 64] |= 1 << (i % 64);
    }

    /// Adds the numbers of `other`, a set of the same size; whether any was new.
    pub(in crate::rewrite) fn add(&mut self, other: &Bits) -> bool {
        let mut new = false;
        for (a, b) in self.0.iter_mut().zip(&other.0) {
            new |= *b & !*a != 0;
            *a |= b;
        }
        new
    }

    pub(in crate::rewrite) fn meet(&self, other: &Bits) -> Bits {
        Bits(self.0.iter().zip(&other.0).map(|(a, b)| a & b).collect())
    }

    pub(in crate::rewrite) fn is_empty(&self) -> bool {
        self.0.iter().all(|w| *w == 0)
    }

    pub(in crate::rewrite) fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        self.0.iter().enumerate().flat_map(|(i, word)| {
            let mut left = *word;
            std::iter::from_fn(move || {
                (left != 0).then(|| {
                    let bit = left.trailing_zeros() as usize;
                    left &= left - 1;
                    i * 64 + bit
                })
            })
        })
    }
}

/// Where a rule applies: on its own in a stratum, or in a slot of a template.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
enum Site {
    Rule {
        stratum: usize,
    },
    Slot {
        stratum: usize,
        template: TemplateId,
        slot: usize,
    },
}

/// One rule at one site; `suffix` and `bare` say whether an allomorph of it adds something behind the base, or nothing.
#[derive(Clone, Debug)]
pub(in crate::rewrite) struct Use {
    pub(in crate::rewrite) rule: MRuleId,
    site: Site,
    suffix: bool,
    bare: bool,
}

/// How far synthesis has got with a word that has the parts of speech `pos`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
struct Reached {
    stratum: usize,
    at: At,
    pos: u64,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
enum At {
    Open,
    /// A final template is done, so no ordinary affix or compound can follow in this stratum.
    Closed,
    /// Inside a template, slots before this one done.
    Slot(TemplateId, usize),
}

const ANY: u64 = u64::MAX;
/// More uses than this and every suffix may follow every other.
const MAX_USES: usize = 4096;

fn pos(g: &Grammar, fs: FsId) -> Option<u64> {
    match g.fs_interner.get(fs).get(g.syn_features.pos) {
        Some(FeatureValue::Symbolic(bits)) => Some(bits.raw()),
        _ => None,
    }
}

/// Input PoS bits from which applying rule `r` can yield a PoS meeting `goal`.
fn can_reach(g: &Grammar, r: MRuleId, goal: u64) -> u64 {
    let (required, out) = match &g.mrules[r.0 as usize] {
        MorphRuleDef::AffixProcess(d) => (pos(g, d.required_syn_fs), pos(g, d.out_syn_fs)),
        MorphRuleDef::Realizational(d) => (pos(g, d.required_syn_fs), None),
        MorphRuleDef::Compounding(d) => (pos(g, d.head_required_syn_fs), pos(g, d.out_syn_fs)),
    };
    let req = required.unwrap_or(ANY);
    match out {
        Some(o) if o & goal != 0 => req,
        Some(_) => 0,
        None => req & goal,
    }
}

/// The parts of speech left when rule `r` applies to a word with `word`; `None` when it cannot.
fn after(g: &Grammar, r: MRuleId, word: u64) -> Option<u64> {
    let (required, out) = match &g.mrules[r.0 as usize] {
        MorphRuleDef::AffixProcess(d) => (pos(g, d.required_syn_fs), pos(g, d.out_syn_fs)),
        MorphRuleDef::Realizational(d) => (pos(g, d.required_syn_fs), None),
        MorphRuleDef::Compounding(d) => (pos(g, d.head_required_syn_fs), pos(g, d.out_syn_fs)),
    };
    let left = word & required.unwrap_or(ANY);
    (left != 0).then(|| out.unwrap_or(left))
}

/// Every use of a rule that adds a suffix, and for each the uses that can stand directly inside it.
pub(in crate::rewrite) struct SuffixOrder {
    pub(in crate::rewrite) uses: Vec<Use>,
    pub(in crate::rewrite) inside: Vec<Bits>,
}

/// What a head-final compounding rule with non-head affixation lets end a non-head, and everything that can stand inside it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::rewrite) struct NonHeadExit {
    pub(in crate::rewrite) outermost: Bits,
    pub(in crate::rewrite) allowed: Bits,
}

/// Deduplicated non-head exits for head-final compounding rules that allow affixation.
pub(in crate::rewrite) fn non_head_exits(g: &Grammar, order: &SuffixOrder) -> Vec<NonHeadExit> {
    let mut exits: Vec<NonHeadExit> = Vec::new();
    let is_affix =
        |rule: MRuleId| matches!(g.mrules[rule.0 as usize], MorphRuleDef::AffixProcess(_));
    for (st, sd) in g.strata.iter().enumerate() {
        for &mrid in &sd.mrules {
            let MorphRuleDef::Compounding(c) = &g.mrules[mrid.0 as usize] else {
                continue;
            };
            if !c.inflect_before_compounding && !c.derive_before_compounding {
                continue;
            }
            let mut allowed = Bits::of(order.uses.len());
            for (i, u) in order.uses.iter().enumerate() {
                let ok = is_affix(u.rule)
                    && match u.site {
                        Site::Rule { stratum } => stratum == st && c.derive_before_compounding,
                        Site::Slot {
                            stratum, template, ..
                        } => {
                            stratum == st
                                && c.inflect_before_compounding
                                && !g.templates[template.0 as usize].is_final
                        }
                    };
                if ok {
                    allowed.insert(i);
                }
            }
            // Expand target backward over allowed non-suffixing rules (prefix or null) that can supply the compound's PoS after the outermost suffix.
            let mut goal = pos(g, c.non_head_required_syn_fs).unwrap_or(ANY);
            loop {
                let mut next = goal;
                for i in allowed.iter() {
                    let u = &order.uses[i];
                    if u.bare {
                        next |= can_reach(g, u.rule, goal);
                    }
                }
                if next == goal {
                    break;
                }
                goal = next;
            }
            let mut outermost = Bits::of(order.uses.len());
            for i in allowed.iter() {
                let u = &order.uses[i];
                if !u.suffix {
                    continue;
                }
                // `ANY`, not `goal`: a template step does not itself supply the part of speech (`template_admits`).
                if after(g, u.rule, ANY).is_some_and(|p| p & goal != 0) {
                    outermost.insert(i);
                }
            }
            if outermost.is_empty() {
                continue;
            }
            let exit = NonHeadExit { outermost, allowed };
            if !exits.contains(&exit) {
                exits.push(exit);
            }
        }
    }
    exits
}

impl SuffixOrder {
    /// `adds` says of a rule whether an allomorph adds a suffix and whether one adds none; `free` allows every order.
    pub(in crate::rewrite) fn of(
        g: &Grammar,
        adds: impl Fn(MRuleId) -> (bool, bool),
        free: bool,
    ) -> Option<SuffixOrder> {
        let mut uses = Vec::new();
        for (stratum, s) in g.strata.iter().enumerate() {
            let mut add = |rule: MRuleId, site: Site| {
                let (suffix, bare) = adds(rule);
                uses.push(Use {
                    rule,
                    site,
                    suffix,
                    bare,
                });
            };
            for r in &s.mrules {
                add(*r, Site::Rule { stratum });
            }
            for t in &s.templates {
                for (slot, d) in g.templates[t.0 as usize].slots.iter().enumerate() {
                    for r in &d.rules {
                        add(
                            *r,
                            Site::Slot {
                                stratum,
                                template: *t,
                                slot,
                            },
                        );
                    }
                }
            }
        }
        if uses.len() > MAX_USES {
            return None;
        }
        let mut inside = vec![Bits::of(uses.len()); uses.len()];
        for (a, inner) in uses.iter().enumerate().filter(|(_, u)| u.suffix) {
            if free {
                inside.iter_mut().for_each(|i| i.insert(a));
                continue;
            }
            let Some(pos) = after(g, inner.rule, ANY) else {
                continue;
            };
            for b in next_suffixes(g, &uses, inner.site, pos) {
                inside[b].insert(a);
            }
        }
        Some(SuffixOrder { uses, inside })
    }
}

/// The uses that can add the next suffix to a word whose last one was added at `site`.
fn next_suffixes(g: &Grammar, uses: &[Use], site: Site, pos: u64) -> HashSet<usize> {
    // Nothing after a final template refuses a partial word: one a partial rule made, or one a partial relative took the place of. A partial root itself takes no template.
    let partial = g
        .mrules
        .iter()
        .any(|r| matches!(r, MorphRuleDef::AffixProcess(d) if d.is_partial()))
        || g.entries
            .iter()
            .any(|e| e.is_partial() && e.family.is_some());
    let landed = |site: Site, pos: u64| match site {
        Site::Rule { stratum } => Reached {
            stratum,
            at: At::Open,
            pos,
        },
        Site::Slot {
            stratum,
            template,
            slot,
        } => Reached {
            stratum,
            at: At::Slot(template, slot + 1),
            pos,
        },
    };
    let mut found = HashSet::default();
    let mut seen = HashSet::default();
    let mut todo = vec![landed(site, pos)];
    while let Some(r) = todo.pop() {
        if !seen.insert(r) {
            continue;
        }
        for (i, u) in uses.iter().enumerate() {
            let open = match (u.site, r.at) {
                (Site::Rule { stratum }, At::Open) => stratum == r.stratum,
                (Site::Rule { stratum }, At::Closed) => {
                    stratum == r.stratum
                        && match &g.mrules[u.rule.0 as usize] {
                            MorphRuleDef::AffixProcess(d) => g.affix_rule_is_clitic(d),
                            // Not refused there.
                            MorphRuleDef::Realizational(_) => true,
                            MorphRuleDef::Compounding(_) => false,
                        }
                }
                (Site::Slot { template, slot, .. }, At::Slot(t, from)) => {
                    template == t && slot >= from
                }
                _ => false,
            };
            let Some(pos) = open.then(|| after(g, u.rule, r.pos)).flatten() else {
                continue;
            };
            if u.suffix {
                found.insert(i);
            }
            if u.bare {
                todo.push(landed(u.site, pos));
            }
        }
        match r.at {
            At::Slot(t, _) => {
                let closed = g.templates[t.0 as usize].is_final && !partial;
                todo.push(Reached {
                    at: if closed { At::Closed } else { At::Open },
                    ..r
                });
            }
            At::Open => {
                for t in &g.strata[r.stratum].templates {
                    let required = self::pos(g, g.templates[t.0 as usize].required_syn_fs);
                    // Synthesis only asks whether the two can agree and passes the word's parts of speech on unchanged.
                    if r.pos & required.unwrap_or(ANY) != 0 {
                        todo.push(Reached {
                            at: At::Slot(*t, 0),
                            ..r
                        });
                    }
                }
            }
            At::Closed => {}
        }
        if !matches!(r.at, At::Slot(..)) && r.stratum + 1 < g.strata.len() {
            todo.push(Reached {
                stratum: r.stratum + 1,
                at: At::Open,
                ..r
            });
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use crate::cache::RuleCache;
    use crate::rewrite::mut_shape::MutNode;
    use pg_grammar_model::chardef::CharDefId;
    use pg_grammar_model::model::PRuleId;
    use pg_shape::{CdSet, NodeKind};
    use std::sync::Arc;

    fn seg_node(g: &pg_grammar_model::model::Grammar, ch: &str) -> MutNode {
        let table = &g.char_tables[0];
        let (id, cd) = table
            .iter()
            .find(|(_, cd)| cd.representations().first().map(String::as_str) == Some(ch))
            .unwrap();
        MutNode {
            kind: NodeKind::Segment,
            char_def: id.0,
            from_input: true,
            cd_set: CdSet::Unrestricted,
            lanes: cd.feature_lanes().to_vec(),
            explicit_full: Vec::new(),
            generated_full: Vec::new(),
            unresolved_variables: Vec::new(),
            optional: false,
            iterative: false,
            deleted: false,
            dirty: false,
            input_key: None,
            replaced_key: None,
            restored_by: 0,
            pinned: false,
        }
    }

    fn leak_grammar(inflect: bool, derive: bool) -> Arc<pg_grammar_model::model::Grammar> {
        let xml = format!(
            r#"<HermitCrabInput><Language><Name>Leak</Name><PartsOfSpeech><PartOfSpeech id="n"><Name>n</Name></PartOfSpeech></PartsOfSpeech><CharacterDefinitionTable id="t"><Name>Main</Name><SegmentDefinitions><SegmentDefinition id="ck"><Representations><Representation>k</Representation></Representations></SegmentDefinition><SegmentDefinition id="ca"><Representations><Representation>a</Representation></Representations></SegmentDefinition><SegmentDefinition id="ci"><Representations><Representation>i</Representation></Representations></SegmentDefinition><SegmentDefinition id="cx"><Representations><Representation>x</Representation></Representations></SegmentDefinition></SegmentDefinitions></CharacterDefinitionTable><NaturalClasses><FeatureNaturalClass id="any"><Name>Any</Name></FeatureNaturalClass></NaturalClasses><PhonologicalRuleDefinitions><PhonologicalRule id="p0" multipleApplicationOrder="leftToRightIterative"><Name>p0</Name><PhoneticInput><PhoneticSequence><Segment segment="ca"/></PhoneticSequence></PhoneticInput><PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence><Segment segment="ci"/></PhoneticSequence></PhoneticOutput><Environment><RightEnvironment><PhoneticTemplate><PhoneticSequence><Segment segment="cx"/></PhoneticSequence></PhoneticTemplate></RightEnvironment></Environment></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule><PhonologicalRule id="p1" multipleApplicationOrder="leftToRightIterative"><Name>p1</Name><PhoneticInput><PhoneticSequence><Segment segment="cx"/></PhoneticSequence></PhoneticInput><PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence/></PhoneticOutput><Environment/></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule></PhonologicalRuleDefinitions><Strata><Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" morphologicalRules="md c" phonologicalRules="p0 p1"><Name>S0</Name><MorphologicalRuleDefinitions><MorphologicalRule id="md" requiredPartsOfSpeech="n" outputPartOfSpeech="n" partial="false" multipleApplication="1"><Name>md</Name><MorphologicalSubrules><MorphologicalSubrule id="mds"><MorphologicalInput><PhoneticSequence id="mdb"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="any"/></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput><MorphologicalOutput><CopyFromInput index="mdb"/><InsertSegments><PhoneticShape>x</PhoneticShape></InsertSegments></MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules><MorphemeId>md</MorphemeId></MorphologicalRule><MorphologicalRule id="mnf" requiredPartsOfSpeech="n" outputPartOfSpeech="n" partial="false" multipleApplication="1"><Name>mnf</Name><MorphologicalSubrules><MorphologicalSubrule id="mnfs"><MorphologicalInput><PhoneticSequence id="mnfb"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="any"/></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput><MorphologicalOutput><CopyFromInput index="mnfb"/><InsertSegments><PhoneticShape>k</PhoneticShape></InsertSegments></MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules><MorphemeId>mnf</MorphemeId></MorphologicalRule><CompoundingRule id="c" headPartsOfSpeech="n" nonHeadPartsOfSpeech="n" outputPartOfSpeech="n" inflectBeforeCompounding="{inflect}" deriveBeforeCompounding="{derive}"><Name>c</Name><CompoundingSubrules><CompoundingSubrule><HeadMorphologicalInput><PhoneticSequence id="ch"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="any"/></OptionalSegmentSequence></PhoneticSequence></HeadMorphologicalInput><NonHeadMorphologicalInput><PhoneticSequence id="cn"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="any"/></OptionalSegmentSequence></PhoneticSequence></NonHeadMorphologicalInput><MorphologicalOutput><CopyFromInput index="cn"/><CopyFromInput index="ch"/></MorphologicalOutput></CompoundingSubrule></CompoundingSubrules></CompoundingRule></MorphologicalRuleDefinitions><AffixTemplates><AffixTemplate requiredPartsOfSpeech="n" final="false"><Name>TNF</Name><Slot morphologicalRules="mnf" optional="true"><Name>0</Name></Slot></AffixTemplate></AffixTemplates><LexicalEntries><LexicalEntry id="eak" partOfSpeech="n" partial="false"><Allomorphs><Allomorph id="aak"><PhoneticShape>ak</PhoneticShape></Allomorph></Allomorphs><MorphemeId>ak</MorphemeId></LexicalEntry></LexicalEntries></Stratum></Strata></Language></HermitCrabInput>"#
        );
        Arc::new(pg_grammar::load(&xml).unwrap())
    }

    #[test]
    fn deletion_tail_nonhead_exit_caps_order_inside_against_leaks() {
        let find_x = |g: &pg_grammar_model::model::Grammar| -> u32 {
            g.char_tables[0]
                .iter()
                .find(|(_, cd)| cd.representations().first().map(String::as_str) == Some("x"))
                .map(|(CharDefId(id), _)| id)
                .unwrap()
        };
        let check_fits = |inflect: bool, derive: bool| -> (bool, bool) {
            let g = leak_grammar(inflect, derive);
            let cache = RuleCache::build(&g);
            let tail = cache.prule_rewrite(PRuleId(1)).subrules[0]
                .tail
                .as_ref()
                .expect("tail installed");
            // Trailing `a` stops the end-of-word state, so gap 1 before `k` is reachable only via `anywhere`.
            let nodes = vec![seg_node(&g, "i"), seg_node(&g, "k"), seg_node(&g, "a")];
            let fits = tail.fits(&g.char_tables[0], &nodes);
            let x = find_x(&g);
            (fits[1].contains(x), fits[2].contains(x))
        };
        assert_eq!(check_fits(false, false), (false, false));
        assert_eq!(check_fits(true, false), (false, false));
        assert_eq!(check_fits(false, true), (true, true));
        assert_eq!(check_fits(true, true), (true, true));
    }
}
