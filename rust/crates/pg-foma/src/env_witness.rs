//! The surface-environment witness (#839, S0): could one compiled allomorph environment match anywhere in a typed word?
//!
//! HermitCrab tests an `AllomorphEnvironment` on the final word, after every stratum and rule, over the
//! non-deleted segments, boundaries and anchors around the morph. The typed word shows only spelled
//! letters, so the test here runs over the cascade's closure rows through their spellings:
//!
//! - a class or segment node matches the rows `JointClosure::node_members` gives it (classes by
//!   unification of the compiled feature structure, never by the authored member list), and each such
//!   row is read as any of its written forms, so every tokenization of a multigraph is tried;
//! - between any two nodes (and next to the word edges) any number of boundary rows and rows with an
//!   empty spelling may stand, because the typed word does not show them;
//! - the gap between the left side's last node and the right side's first node is free: the witness is
//!   span-free, a superset of any hull test.
//!
//! `witness` is `false` only when no word with that environment satisfied can be spelled as the typed
//! word, so a pass guarded by the environment is invalid on it. One function decides this for the
//! screen gate and for the conformance differential (`cascade_env_witness_gate`).

use std::collections::HashMap;

use pg_grammar::chardef::{CharDefId, CharDefKind};
use pg_grammar::model::{
    EnvironmentDef, Grammar, NaturalClassKind, Pattern, PatternNode, RewriteRuleDef, TableId,
};
use pg_shape::NodeKind;

use crate::cascade_intersect::build::private_row_forms;
use crate::cascade_intersect::phon;
use crate::cascade_intersect::spell::spell_table;
use crate::lower::JointClosure;
use pg_cascade::BuildMeter;

/// A planted unsoundness, so a gate can prove it notices. Production code uses `None`.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mutation {
    #[default]
    None,
    /// The right side must start exactly where the left side ends (no free gap).
    Adjacent,
    /// Boundary rows may not stand between nodes.
    NoBoundarySkip,
    /// Rows with an empty spelling may not stand between nodes or match a node.
    NoEmptySpelling,
    /// Closure rows beyond the table are ignored.
    AttestedRowsOnly,
    /// A class node stands for its authored member list instead of every row its feature structure unifies with.
    MemberListOnly,
    /// Only the longest written form of a row starting with a letter is tried.
    LongestFormOnly,
    /// A left word-edge anchor matches anywhere.
    DropLeftAnchor,
    /// A right word-edge anchor matches anywhere.
    DropRightAnchor,
}

/// One step of a compiled pattern.
#[derive(Debug, Clone)]
enum Step {
    /// One node: the written forms of the rows it matches, by first letter, and whether some row is written as nothing.
    Atom {
        by_first: HashMap<char, Vec<Vec<char>>>,
        empty: bool,
    },
    Repeat {
        min: u32,
        max: Option<u32>,
        body: Vec<Step>,
    },
    AnchorLeft,
    AnchorRight,
}

/// An environment compiled against the closure rows of one grammar.
#[derive(Debug, Clone)]
pub struct CompiledEnv {
    left: Option<Vec<Step>>,
    right: Option<Vec<Step>>,
}

impl Step {
    fn estimated_bytes(&self) -> usize {
        match self {
            Self::Atom { by_first, .. } => {
                let entries: usize = by_first
                    .values()
                    .map(|forms| {
                        forms
                            .capacity()
                            .saturating_mul(std::mem::size_of::<Vec<char>>())
                            .saturating_add(
                                forms
                                    .iter()
                                    .map(|f| {
                                        f.capacity().saturating_mul(std::mem::size_of::<char>())
                                    })
                                    .sum::<usize>(),
                            )
                    })
                    .sum();
                by_first
                    .capacity()
                    .saturating_mul(std::mem::size_of::<(char, Vec<Vec<char>>)>())
                    .saturating_add(entries)
            }
            Self::Repeat { body, .. } => steps_estimated_bytes(body),
            Self::AnchorLeft | Self::AnchorRight => 0,
        }
    }
}

fn steps_estimated_bytes(steps: &[Step]) -> usize {
    steps
        .len()
        .saturating_mul(std::mem::size_of::<Step>())
        .saturating_add(steps.iter().map(Step::estimated_bytes).sum::<usize>())
}

impl CompiledEnv {
    /// Conservative heap byte estimate for cache retention caps.
    pub fn estimated_bytes(&self) -> usize {
        self.left
            .as_deref()
            .map_or(0, steps_estimated_bytes)
            .saturating_add(self.right.as_deref().map_or(0, steps_estimated_bytes))
    }
}

/// The closure rows and their spellings of one grammar.
pub struct WitnessIndex {
    closure: JointClosure,
    table_len: usize,
    /// Written forms of every row token.
    forms: Vec<Vec<Vec<char>>>,
    /// The non-empty written forms of every boundary token.
    boundary_forms: Vec<Vec<char>>,
    /// An affix writes a `Modify` or `InsertContext`: the cascade may widen a row to an empty spelling that this index cannot see, so every node may match nothing and no environment is ever refuted.
    lenient: bool,
    mutation: Mutation,
}

impl WitnessIndex {
    /// Closes the grammar's rows under its rewrite rules and spells them as the cascade does; `Err` names why that is not possible.
    pub fn build(g: &Grammar) -> Result<Self, String> {
        if g.char_tables.len() != 1 {
            return Err("construct.multiple-character-tables".into());
        }
        let rules: Vec<RewriteRuleDef> = phon::closure_rules(g).map_err(|e| format!("{e:?}"))?;
        let refs: Vec<&RewriteRuleDef> = rules.iter().collect();
        let closure = JointClosure::build(g, TableId(0), &refs).map_err(|e| e.to_string())?;
        let table = &g.char_tables[0];
        let mut meter = BuildMeter::default_limits();
        let mut forms = spell_table(table, &mut meter)
            .map_err(|e| format!("budget.spelling: {e:?}"))?
            .forms;
        for (k, row) in closure.private_rows(g).iter().enumerate() {
            if row.id.0 as usize != table.len() + k {
                return Err("closure rows are not numbered after the table".into());
            }
            forms.push(private_row_forms(table, row));
        }
        let boundary_forms = table
            .iter()
            .filter(|(_, cd)| cd.kind() == CharDefKind::Boundary)
            .flat_map(|(id, _)| {
                forms[id.0 as usize]
                    .iter()
                    .filter(|f| !f.is_empty())
                    .cloned()
            })
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        Ok(Self {
            closure,
            table_len: table.len(),
            forms,
            boundary_forms,
            lenient: phon::has_morphology_rows(g),
            mutation: Mutation::None,
        })
    }

    #[doc(hidden)]
    pub fn with_mutation(mut self, mutation: Mutation) -> Self {
        self.mutation = mutation;
        self
    }

    /// Whether the index can refute an environment at all; false when it must answer `true` for every word.
    pub fn informative(&self) -> bool {
        !self.lenient
    }

    /// Conservative heap byte estimate for cache retention caps.
    pub fn estimated_bytes(&self) -> usize {
        let forms: usize = self
            .forms
            .iter()
            .map(|row| {
                row.capacity()
                    .saturating_mul(std::mem::size_of::<Vec<char>>())
                    .saturating_add(
                        row.iter()
                            .map(|f| f.capacity().saturating_mul(std::mem::size_of::<char>()))
                            .sum::<usize>(),
                    )
            })
            .sum();
        let boundary: usize = self
            .boundary_forms
            .iter()
            .map(|f| f.capacity().saturating_mul(std::mem::size_of::<char>()))
            .sum();
        self.closure
            .estimated_bytes()
            .saturating_add(
                self.forms
                    .capacity()
                    .saturating_mul(std::mem::size_of::<Vec<Vec<char>>>()),
            )
            .saturating_add(
                self.boundary_forms
                    .capacity()
                    .saturating_mul(std::mem::size_of::<Vec<char>>()),
            )
            .saturating_add(forms)
            .saturating_add(boundary)
    }

    fn atom(&self, members: &[CharDefId]) -> Step {
        let mut by_first: HashMap<char, Vec<Vec<char>>> = HashMap::new();
        let mut empty = self.lenient;
        for id in members {
            if self.mutation == Mutation::AttestedRowsOnly && id.0 as usize >= self.table_len {
                continue;
            }
            for form in &self.forms[id.0 as usize] {
                match form.first() {
                    None => empty |= self.mutation != Mutation::NoEmptySpelling,
                    Some(c) => {
                        let list = by_first.entry(*c).or_default();
                        if !list.contains(form) {
                            list.push(form.clone());
                        }
                    }
                }
            }
        }
        if self.mutation == Mutation::LongestFormOnly {
            for list in by_first.values_mut() {
                list.sort_by_key(|f| std::cmp::Reverse(f.len()));
                list.truncate(1);
            }
        }
        Step::Atom { by_first, empty }
    }

    fn node(&self, g: &Grammar, node: &PatternNode, out: &mut Vec<Step>) {
        match node {
            PatternNode::Context(_) | PatternNode::CharDef(_) => {
                let members = match node {
                    PatternNode::Context(context) if self.mutation == Mutation::MemberListOnly => {
                        match &g.natural_classes[context.nat_class.0 as usize].kind {
                            NaturalClassKind::Segments(listed)
                            | NaturalClassKind::SharedFeatures { listed, .. } => listed.clone(),
                            NaturalClassKind::Feature(_) => Vec::new(),
                        }
                    }
                    _ => self.closure.node_members(g, node).unwrap_or_default(),
                };
                out.push(self.atom(&members));
            }
            PatternNode::Quantifier { min, max, children } => {
                let mut body = Vec::new();
                for child in children {
                    self.node(g, child, &mut body);
                }
                out.push(Step::Repeat {
                    min: *min,
                    max: *max,
                    body,
                });
            }
            PatternNode::Segments { table, shape } => {
                let source = &g.char_tables[table.0 as usize];
                for (_, kind, cd, flags) in shape.shape.interior() {
                    let cd = CharDefId(cd);
                    let members = if kind == NodeKind::Boundary
                        || source.get(cd).kind() == CharDefKind::Boundary
                    {
                        self.closure.boundary_ids(g)
                    } else {
                        self.closure
                            .node_members(g, &PatternNode::CharDef(cd))
                            .unwrap_or_default()
                    };
                    let atom = self.atom(&members);
                    out.push(if flags.is_optional() || flags.is_iterative() {
                        Step::Repeat {
                            min: 0,
                            max: if flags.is_iterative() { None } else { Some(1) },
                            body: vec![atom],
                        }
                    } else {
                        atom
                    });
                }
            }
            PatternNode::Anchor(side) => out.push(match side {
                pg_grammar::model::AnchorSide::Left => Step::AnchorLeft,
                pg_grammar::model::AnchorSide::Right => Step::AnchorRight,
            }),
        }
    }

    fn side(&self, g: &Grammar, pattern: &Pattern) -> Vec<Step> {
        let mut steps = Vec::new();
        for node in &pattern.nodes {
            self.node(g, node, &mut steps);
        }
        steps
    }

    /// Compiles `env`'s two sides; an exclude environment compiles like a require one (the caller decides what that means).
    pub fn compile(&self, g: &Grammar, env: &EnvironmentDef) -> CompiledEnv {
        CompiledEnv {
            left: env.left.as_ref().map(|p| self.side(g, p)),
            right: env.right.as_ref().map(|p| self.side(g, p)),
        }
    }

    /// Adds every position reachable from a set member by boundary rows (rows written as nothing stay where they are).
    fn free(&self, set: &mut [bool], word: &[char]) {
        if self.mutation == Mutation::NoBoundarySkip || self.boundary_forms.is_empty() {
            return;
        }
        for p in 0..word.len() {
            if set[p] {
                for f in &self.boundary_forms {
                    if word[p..].starts_with(f) {
                        set[p + f.len()] = true;
                    }
                }
            }
        }
    }

    fn run(&self, steps: &[Step], mut set: Vec<bool>, word: &[char]) -> Vec<bool> {
        self.free(&mut set, word);
        for step in steps {
            set = self.step(step, set, word);
            self.free(&mut set, word);
        }
        set
    }

    fn step(&self, step: &Step, set: Vec<bool>, word: &[char]) -> Vec<bool> {
        let n = word.len();
        match step {
            Step::Atom { by_first, empty } => {
                let mut next = vec![false; n + 1];
                for p in 0..=n {
                    if !set[p] {
                        continue;
                    }
                    next[p] |= *empty;
                    if let Some(forms) = word.get(p).and_then(|c| by_first.get(c)) {
                        for f in forms {
                            if word[p..].starts_with(f) {
                                next[p + f.len()] = true;
                            }
                        }
                    }
                }
                next
            }
            Step::Repeat { min, max, body } => {
                let mut acc = if *min == 0 {
                    set.clone()
                } else {
                    vec![false; n + 1]
                };
                let mut cur = set;
                // positions repeat after at most n + 1 distinct sets, so an unbounded loop stops
                let cap = max.map_or(*min as usize + n + 2, |m| m as usize);
                for k in 1..=cap {
                    cur = self.run(body, cur, word);
                    if k >= *min as usize {
                        let mut grew = false;
                        for p in 0..=n {
                            if cur[p] && !acc[p] {
                                acc[p] = true;
                                grew = true;
                            }
                        }
                        if max.is_none() && !grew && k > *min as usize {
                            break;
                        }
                    }
                    if !cur.iter().any(|b| *b) {
                        break;
                    }
                }
                acc
            }
            Step::AnchorLeft => {
                if self.mutation == Mutation::DropLeftAnchor {
                    return set;
                }
                let mut start = vec![false; n + 1];
                start[0] = true;
                self.free(&mut start, word);
                set.iter().zip(&start).map(|(a, b)| *a && *b).collect()
            }
            Step::AnchorRight => {
                if self.mutation == Mutation::DropRightAnchor {
                    return set;
                }
                let mut end = vec![false; n + 1];
                end[n] = true;
                for p in (0..n).rev() {
                    end[p] = self
                        .boundary_forms
                        .iter()
                        .any(|f| word[p..].starts_with(f) && end[p + f.len()])
                        && self.mutation != Mutation::NoBoundarySkip;
                }
                end[n] = true;
                set.iter().zip(&end).map(|(a, b)| *a && *b).collect()
            }
        }
    }

    /// Whether some cut of `word` matches the left side ending at or before the point where the right side starts; a side that is absent matches everywhere.
    pub fn witness(&self, env: &CompiledEnv, word: &[char]) -> bool {
        let n = word.len();
        let all = vec![true; n + 1];
        let mut right_starts = all.clone();
        if let Some(left) = &env.left {
            let ends = self.run(left, all.clone(), word);
            let Some(first) = ends.iter().position(|b| *b) else {
                return false;
            };
            right_starts = if self.mutation == Mutation::Adjacent {
                ends
            } else {
                (0..=n).map(|p| p >= first).collect()
            };
        }
        match &env.right {
            Some(right) => self.run(right, right_starts, word).iter().any(|b| *b),
            None => true,
        }
    }
}

#[cfg(test)]
mod tests {
    //! The witness on small grammars built in code: each case holds, and the planted mutation that drops its path fails it.

    use pg_grammar::compile::test_support::compile_grammar;
    use pg_snapshot::feature::{
        ClosedFeature, FeatureStructure, FeatureSystems, FeatureValue, FeatureValueKind,
        FeatureValueSymbol,
    };
    use pg_snapshot::lexicon::{Allomorph, LexEntry, Lexicon, Msa, Sense};
    use pg_snapshot::morphology::{AffixSlot, AffixTemplate, MorphType, Morphology, PartOfSpeech};
    use pg_snapshot::phonology::{BoundaryMarker, Environment, NaturalClass, Phoneme, Phonology};
    use pg_snapshot::project::Project;
    use pg_snapshot::{Snapshot, WsForm};

    use super::*;

    fn ws(form: &str) -> WsForm {
        WsForm {
            ws: "sen".to_string(),
            form: form.to_string(),
        }
    }

    fn phoneme(rep: &str) -> Phoneme {
        Phoneme {
            guid: format!("ph-{rep}"),
            name: rep.to_string(),
            representations: vec![ws(rep)],
            features: None,
            basic_ipa_symbol: None,
        }
    }

    fn allomorph(guid: &str, morph_type: MorphType, form: &str, envs: &[&str]) -> Allomorph {
        Allomorph {
            guid: guid.to_string(),
            morph_type,
            is_abstract: false,
            forms: vec![ws(form)],
            environments: envs.iter().map(|e| e.to_string()).collect(),
            positions: Vec::new(),
            stem_name: None,
            inflection_classes: Vec::new(),
            ms_env_features: None,
            ms_env_part_of_speech: None,
            process: None,
        }
    }

    fn entry(guid: &str, msa: Msa, morph_type: MorphType, form: &str, envs: &[&str]) -> LexEntry {
        let msa_guid = format!("msa-{guid}");
        LexEntry {
            guid: guid.to_string(),
            citation_form: vec![ws(form)],
            lexeme_morph_type: morph_type,
            allomorphs: vec![allomorph(&format!("allo-{guid}"), morph_type, form, envs)],
            msas: vec![msa],
            senses: vec![Sense {
                guid: format!("sense-{guid}"),
                gloss: vec![WsForm {
                    ws: "en".to_string(),
                    form: guid.to_string(),
                }],
                definition: Vec::new(),
                msa: Some(msa_guid),
            }],
            entry_refs: Vec::new(),
        }
    }

    /// Phonemes `t`, `s`, `a`, the digraph `ts`, a class `[C]` of `t` and `ts`, a boundary `+`, and a suffix `-x` licensed by `representation`.
    fn grammar(representation: &str) -> Grammar {
        grammar_with(representation, |_| {})
    }

    fn grammar_with(representation: &str, edit: impl FnOnce(&mut Snapshot)) -> Grammar {
        let noun = PartOfSpeech {
            guid: "pos".to_string(),
            name: "Noun".to_string(),
            abbreviation: "n".to_string(),
            children: Vec::new(),
            inflection_classes: Vec::new(),
            default_inflection_class: None,
            inflectable_features: Vec::new(),
            stem_names: Vec::new(),
            affix_slots: vec![AffixSlot {
                guid: "slot".to_string(),
                name: "Pl".to_string(),
                optional: false,
            }],
            catalog_source_id: None,
            affix_templates: vec![AffixTemplate {
                guid: "tmpl".to_string(),
                name: "T".to_string(),
                disabled: false,
                prefix_slots: Vec::new(),
                suffix_slots: vec!["slot".to_string()],
                is_final: true,
            }],
        };
        let stem = entry(
            "stem",
            Msa::Stem {
                guid: "msa-stem".to_string(),
                part_of_speech: Some("pos".to_string()),
                inflection_class: None,
                features: None,
                exception_features: Vec::new(),
                from_parts_of_speech: Vec::new(),
                slots: Vec::new(),
            },
            MorphType::Stem,
            "ta",
            &[],
        );
        let suffix = entry(
            "suffix",
            Msa::Inflectional {
                guid: "msa-suffix".to_string(),
                part_of_speech: Some("pos".to_string()),
                slots: vec!["slot".to_string()],
                features: None,
                exception_features: Vec::new(),
            },
            MorphType::Suffix,
            "x",
            &["env"],
        );
        let mut snapshot = Snapshot::new(
            Project {
                name: "Test".to_string(),
                vernacular_writing_systems: vec!["sen".to_string()],
                analysis_writing_systems: vec!["en".to_string()],
                exemplar_characters: Vec::new(),
                writing_systems: Vec::new(),
            },
            FeatureSystems::default(),
            Phonology {
                phonemes: ["t", "s", "a", "ts"].iter().map(|p| phoneme(p)).collect(),
                boundary_markers: vec![BoundaryMarker {
                    guid: "bd-plus".to_string(),
                    name: "+".to_string(),
                    representations: vec![ws("+")],
                }],
                natural_classes: vec![NaturalClass::Segments {
                    guid: "nc-c".to_string(),
                    name: "C".to_string(),
                    display_name: None,
                    phonemes: vec!["ph-t".to_string(), "ph-ts".to_string()],
                }],
                environments: vec![Environment {
                    guid: "env".to_string(),
                    name: "e".to_string(),
                    representation: representation.to_string(),
                }],
                ..Phonology::default()
            },
            Morphology {
                parts_of_speech: vec![noun],
                ..Morphology::default()
            },
            Lexicon {
                msa_equality: None,
                homograph_numbers: Default::default(),
                missing_lexeme_forms: Default::default(),
                entries: vec![stem, suffix],
            },
        );
        edit(&mut snapshot);
        compile_grammar(&snapshot).expect("the fixture compiles").0
    }

    fn compiled(g: &Grammar) -> EnvironmentDef {
        g.mrules
            .iter()
            .filter_map(|r| r.affix_allomorphs())
            .flatten()
            .flat_map(|a| a.environments.iter())
            .next()
            .expect("the suffix has a compiled environment")
            .clone()
    }

    fn witness_of(g: &Grammar, m: Mutation, word: &str) -> bool {
        let index = WitnessIndex::build(g).unwrap().with_mutation(m);
        let env = compiled(g);
        index.witness(&index.compile(g, &env), &word.chars().collect::<Vec<_>>())
    }

    #[test]
    fn a_boundary_row_between_two_nodes_is_skipped() {
        let g = grammar("/_ta");
        assert!(witness_of(&g, Mutation::None, "ta"));
        assert!(witness_of(&g, Mutation::None, "t+a"));
        assert!(!witness_of(&g, Mutation::NoBoundarySkip, "t+a"));
    }

    #[test]
    fn a_digraph_and_its_letters_are_both_tried() {
        let g = grammar("/_[C]s");
        assert!(witness_of(&g, Mutation::None, "ts"));
        assert!(!witness_of(&g, Mutation::LongestFormOnly, "ts"));
    }

    #[test]
    fn the_witness_reads_the_compiled_environment_not_the_authored_text() {
        // `[C]` before the suffix is built into the affix rule, so only `s` remains to witness
        let g = grammar("/[C]_s");
        let env = compiled(&g);
        assert!(env.left.is_none(), "the left context lives in the rule");
        assert!(witness_of(&g, Mutation::None, "s"));
        assert!(!witness_of(&g, Mutation::None, "t"));
    }

    #[test]
    fn the_span_between_the_sides_is_free() {
        let g = grammar("/_ta");
        assert!(witness_of(&g, Mutation::None, "ta"));
        let both = grammar("/[C]_s");
        assert!(witness_of(&both, Mutation::None, "satas"));
    }

    fn closed(guid: &str, values: &[&str]) -> ClosedFeature {
        ClosedFeature {
            guid: guid.to_string(),
            name: guid.to_string(),
            abbreviation: guid.to_string(),
            values: values
                .iter()
                .map(|v| FeatureValueSymbol {
                    guid: format!("{guid}-{v}"),
                    name: v.to_string(),
                    abbreviation: v.to_string(),
                    catalog_source_id: None,
                    gloss_abbreviation: String::new(),
                })
                .collect(),
            catalog_source_id: None,
            gloss_abbreviation: String::new(),
        }
    }

    fn specified(values: &[(&str, &str)]) -> FeatureStructure {
        FeatureStructure {
            values: values
                .iter()
                .map(|(f, v)| FeatureValue {
                    feature: f.to_string(),
                    value: FeatureValueKind::Closed {
                        value: format!("{f}-{v}"),
                    },
                })
                .collect(),
        }
    }

    /// A feature grammar: `t` is [+cons, -voice, -strid], `z` is [+cons, +voice, +strid], `d` is [+cons, +voice, -strid], `a` is [-cons]; the class `[T]` lists `t` and `z`, so its feature structure (+cons, either voice, either strid) also unifies with the row of `d`.
    fn feature_grammar(representation: &str) -> Grammar {
        grammar_with(representation, |snapshot| {
            snapshot.feature_systems.phonological.closed_features = vec![
                closed("cons", &["pos", "neg"]),
                closed("voice", &["pos", "neg"]),
                closed("strid", &["pos", "neg"]),
            ];
            let phonemes = &mut snapshot.phonology.phonemes;
            phonemes.clear();
            for (rep, features) in [
                (
                    "t",
                    vec![("cons", "pos"), ("voice", "neg"), ("strid", "neg")],
                ),
                (
                    "z",
                    vec![("cons", "pos"), ("voice", "pos"), ("strid", "pos")],
                ),
                (
                    "d",
                    vec![("cons", "pos"), ("voice", "pos"), ("strid", "neg")],
                ),
                ("a", vec![("cons", "neg")]),
            ] {
                let mut p = phoneme(rep);
                p.features = Some(specified(&features));
                phonemes.push(p);
            }
            snapshot.phonology.natural_classes = vec![NaturalClass::Segments {
                guid: "nc-t".to_string(),
                name: "T".to_string(),
                display_name: None,
                phonemes: vec!["ph-t".to_string(), "ph-z".to_string()],
            }];
        })
    }

    #[test]
    fn a_class_stands_for_every_row_it_unifies_with_not_its_member_list() {
        let g = feature_grammar("/_[T]a");
        assert!(witness_of(&g, Mutation::None, "ta"));
        assert!(witness_of(&g, Mutation::MemberListOnly, "ta"));
        // `d` is not listed, but its features unify with the class's
        assert!(witness_of(&g, Mutation::None, "da"));
        assert!(
            !witness_of(&g, Mutation::MemberListOnly, "da"),
            "the member list alone drops the row the class unifies with"
        );
    }

    #[test]
    fn a_row_written_as_nothing_stands_between_two_nodes() {
        let g = grammar("/_ta");
        let mut index = WitnessIndex::build(&g).unwrap();
        // a closure row no attested segment spells, as a rule that changes voice can make
        index.forms.push(vec![Vec::new()]);
        let unspelled = CharDefId((index.forms.len() - 1) as u32);
        let t = g.char_tables[0]
            .iter()
            .find(|(_, cd)| cd.representations_nfd().iter().any(|r| r == "t"))
            .map(|(id, _)| id)
            .unwrap();
        let a = g.char_tables[0]
            .iter()
            .find(|(_, cd)| cd.representations_nfd().iter().any(|r| r == "a"))
            .map(|(id, _)| id)
            .unwrap();
        let env = |index: &WitnessIndex| CompiledEnv {
            left: None,
            right: Some(vec![
                index.atom(&[t]),
                index.atom(&[unspelled]),
                index.atom(&[a]),
            ]),
        };
        let word: Vec<char> = "ta".chars().collect();
        assert!(index.witness(&env(&index), &word));
        let index = index.with_mutation(Mutation::NoEmptySpelling);
        assert!(
            !index.witness(&env(&index), &word),
            "a row written as nothing must be skippable"
        );
    }

    /// A rule writes a `+cons +voice` sound that no letter spells between `k` and `a`, and the suffix `+k` needs it before `a`, so only a closure row past the table stands for it.
    const RULE_ONLY_SOUND: &str = r#"<HermitCrabInput><Language><Name>Probe</Name>
<PartsOfSpeech><PartOfSpeech id="posV"><Name>v</Name></PartOfSpeech></PartsOfSpeech>
<PhonologicalFeatureSystem>
<SymbolicFeature id="fcons"><Name>cons</Name><Symbols><Symbol id="consP">+</Symbol><Symbol id="consM">-</Symbol></Symbols></SymbolicFeature>
<SymbolicFeature id="fvoice"><Name>voice</Name><Symbols><Symbol id="voiceP">+</Symbol><Symbol id="voiceM">-</Symbol></Symbols></SymbolicFeature>
</PhonologicalFeatureSystem>
<CharacterDefinitionTable id="table1"><Name>Main</Name><SegmentDefinitions>
<SegmentDefinition id="ck"><Representations><Representation>k</Representation></Representations><FeatureValue feature="fcons" symbolValues="consP" /><FeatureValue feature="fvoice" symbolValues="voiceM" /></SegmentDefinition>
<SegmentDefinition id="ci"><Representations><Representation>i</Representation></Representations><FeatureValue feature="fcons" symbolValues="consM" /><FeatureValue feature="fvoice" symbolValues="voiceP" /></SegmentDefinition>
<SegmentDefinition id="cp"><Representations><Representation>p</Representation></Representations><FeatureValue feature="fcons" symbolValues="consM" /><FeatureValue feature="fvoice" symbolValues="voiceM" /></SegmentDefinition>
<SegmentDefinition id="ca"><Representations><Representation>a</Representation></Representations><FeatureValue feature="fcons" symbolValues="consM" /><FeatureValue feature="fvoice" symbolValues="voiceP" /></SegmentDefinition>
</SegmentDefinitions><BoundaryDefinitions><BoundaryDefinition id="bPlus"><Representations><Representation>+</Representation></Representations></BoundaryDefinition></BoundaryDefinitions></CharacterDefinitionTable>
<NaturalClasses>
<FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass>
<FeatureNaturalClass id="ncX"><Name>X</Name><FeatureValue feature="fcons" symbolValues="consP" /><FeatureValue feature="fvoice" symbolValues="voiceP" /></FeatureNaturalClass>
<FeatureNaturalClass id="ncK"><Name>K</Name><FeatureValue feature="fcons" symbolValues="consP" /><FeatureValue feature="fvoice" symbolValues="voiceM" /></FeatureNaturalClass>
<FeatureNaturalClass id="ncA"><Name>A</Name><FeatureValue feature="fcons" symbolValues="consM" /><FeatureValue feature="fvoice" symbolValues="voiceP" /></FeatureNaturalClass>
</NaturalClasses>
<PhonologicalRuleDefinitions><PhonologicalRule id="prE"><Name>epen</Name><PhoneticInput><PhoneticSequence /></PhoneticInput><PhonologicalSubrules><PhonologicalSubrule>
<PhoneticOutput><PhoneticSequence><SimpleContext naturalClass="ncX" /></PhoneticSequence></PhoneticOutput>
<Environment><LeftEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass="ncK" /></PhoneticSequence></PhoneticTemplate></LeftEnvironment><RightEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass="ncA" /></PhoneticSequence></PhoneticTemplate></RightEnvironment></Environment>
</PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule></PhonologicalRuleDefinitions>
<Strata><Stratum characterDefinitionTable="table1" morphologicalRuleOrder="unordered" morphologicalRules="mrK" phonologicalRules="prE"><Name>Main</Name>
<MorphologicalRuleDefinitions><MorphologicalRule id="mrK" requiredPartsOfSpeech="posV" outputPartOfSpeech="posV"><Name>K</Name><MorphologicalSubrules><MorphologicalSubrule id="subK">
<MorphologicalInput><PhoneticSequence id="stK"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
<MorphologicalOutput><CopyFromInput index="stK" /><InsertSegments><PhoneticShape>+k</PhoneticShape></InsertSegments></MorphologicalOutput>
<RequiredEnvironments><Environment><RightEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass="ncX" /><SimpleContext naturalClass="ncA" /></PhoneticSequence></PhoneticTemplate></RightEnvironment></Environment></RequiredEnvironments>
</MorphologicalSubrule></MorphologicalSubrules><MorphemeId>K</MorphemeId></MorphologicalRule></MorphologicalRuleDefinitions>
<LexicalEntries><LexicalEntry id="eR" partOfSpeech="posV"><Allomorphs><Allomorph id="aR"><PhoneticShape>pi</PhoneticShape></Allomorph></Allomorphs><MorphemeId>ROOT</MorphemeId></LexicalEntry></LexicalEntries>
</Stratum></Strata></Language></HermitCrabInput>"#;

    #[test]
    fn a_sound_only_a_rule_makes_witnesses_the_environment_that_needs_it() {
        let g = pg_grammar::load(RULE_ONLY_SOUND).expect("the probe grammar loads");
        assert!(witness_of(&g, Mutation::None, "pika"));
        assert!(
            !witness_of(&g, Mutation::AttestedRowsOnly, "pika"),
            "no letter's row satisfies the environment"
        );
    }

    /// The environment as authored, `[C]_s` on both sides, which a root keeps whole: what a gate reading the text instead of the compiled environment would test.
    fn authored_text_env() -> EnvironmentDef {
        let g = grammar_with("/[C]_s", |snapshot| {
            let entries = &mut snapshot.lexicon.entries;
            entries[0].allomorphs[0].environments = vec!["env".to_string()];
            entries[1].allomorphs[0].environments = Vec::new();
        });
        let env = g
            .entries
            .iter()
            .flat_map(|e| e.allomorphs.iter())
            .flat_map(|a| a.environments.iter())
            .next()
            .expect("the root keeps its environment")
            .clone();
        assert!(env.left.is_some() && env.right.is_some());
        env
    }

    #[test]
    fn authored_text_refutes_a_word_the_compiled_environment_admits() {
        // the suffix's `[C]` is built into its rule, so a word whose stem-side context a rule rewrote shows only `s`
        let g = grammar("/[C]_s");
        let index = WitnessIndex::build(&g).unwrap();
        let word: Vec<char> = "s".chars().collect();
        let compiled_env = compiled(&g);
        assert!(index.witness(&index.compile(&g, &compiled_env), &word));
        // the planted mutation: compile the authored two-sided text instead
        assert!(
            !index.witness(&index.compile(&g, &authored_text_env()), &word),
            "an environment read from the authored text would answer no for an analysis the grammar licenses"
        );
    }
}
