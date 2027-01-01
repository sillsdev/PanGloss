//! Seeded synthetic-grammar generator: a [`Plan`] picks the switches, [`generate`] renders the XML.

use std::collections::{BTreeMap, BTreeSet};

use super::alphabet::{Alphabet, FEATURES};
use super::features::{width, CharKind, Feature, FeatureSet, Refusal, WidthClass};
use super::rng::Rng;

const POS: &str = "posV";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlphabetKind {
    Small,
    Large,
    SpellerKinds,
}

/// What to draw. Everything else about a grammar follows from the seed.
#[derive(Clone, Debug)]
pub struct Plan {
    pub seed: u64,
    pub features: FeatureSet,
    pub refusal: Option<Refusal>,
    pub alphabet: AlphabetKind,
    /// Generate the over-bound variant of the grammar (more rules, `max_apps` 2).
    pub wide: bool,
}

impl Plan {
    /// The plan the gate uses for `seed`: a rotating primary switch, random extras, periodic refusals.
    pub fn for_seed(seed: u64) -> Plan {
        let mut rng = Rng::new(seed ^ 0x9e37_79b9);
        if seed % 5 == 4 {
            let refusal = Refusal::ALL[((seed / 5) as usize) % Refusal::ALL.len()];
            return Plan {
                seed,
                features: FeatureSet::new(),
                refusal: Some(refusal),
                alphabet: AlphabetKind::Small,
                wide: false,
            };
        }
        let normal_index = (seed - seed / 5) as usize;
        let mut features = FeatureSet::new();
        let primary = Feature::ALL[normal_index % Feature::ALL.len()];
        features.insert(primary);
        // These switches fall out of the in-bound set when mixed, so they are drawn alone (reduplication on three rounds in four).
        let redup_round = (normal_index / Feature::ALL.len()) % 4 != 3;
        let alone = matches!(
            primary,
            Feature::Circumfix
                | Feature::MaxAppsTwo
                | Feature::TwoNullAffixesOneZone
                | Feature::Infix
                | Feature::BoundedTruncation
                | Feature::Reordering
                | Feature::RedupBetween
                | Feature::RedupBeforeSource
                | Feature::RedupInInteriorRule
                | Feature::RedupModify
                | Feature::ModifyLast
        ) || (redup_round
            && matches!(
                primary,
                Feature::PartialReduplication | Feature::FullReduplication
            ));
        for _ in 0..if alone { 0 } else { rng.below(3) } {
            features.insert(*rng.pick(&Feature::ALL));
        }
        let mut extras = Rng::new(seed ^ 0x7e57_7e57);
        if !alone && extras.chance(20) {
            features.insert(Feature::TemplateSeveralSlots);
            for f in [
                Feature::TemplateNonFinal,
                Feature::AlwaysEnforceFinalTemplates,
            ] {
                // Non-final grammars lose most words to the refusal, so they are drawn more often.
                let odds = if f == Feature::TemplateNonFinal {
                    75
                } else {
                    40
                };
                if extras.chance(odds) {
                    features.insert(f);
                    if f == Feature::TemplateNonFinal {
                        // Only an unordered stratum lets a rule follow the pass.
                        features.remove(&Feature::LinearStratum);
                        features.insert(Feature::UnorderedStratum);
                    }
                }
            }
        }
        let interior_only = matches!(
            primary,
            Feature::Infix
                | Feature::BoundedTruncation
                | Feature::Reordering
                | Feature::RedupBetween
                | Feature::RedupBeforeSource
                | Feature::RedupInInteriorRule
                | Feature::RedupModify
                | Feature::ModifyLast
        );
        // An interior rule may read a closure row an earlier stratum's phonology made.
        if interior_only {
            features.insert(Feature::MultipleStrata);
            features.insert(Feature::PhonologyInSeveralStrata);
        }
        let alphabet = if interior_only {
            AlphabetKind::Small
        } else if normal_index % 11 == 10 {
            AlphabetKind::SpellerKinds
        } else if rng.chance(20) {
            AlphabetKind::Large
        } else {
            AlphabetKind::Small
        };
        Plan {
            seed,
            features,
            refusal: None,
            alphabet,
            wide: !alone && (normal_index + normal_index / Feature::ALL.len()) % 7 == 6,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuleKind {
    Affix,
    Realizational,
    Compounding,
}

#[derive(Clone, Debug)]
pub struct RuleInfo {
    pub id: String,
    pub kind: RuleKind,
    pub features: Vec<Feature>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MorpherConfig {
    pub max_stem_count: u32,
    pub merge_equivalent_analyses: bool,
    pub always_enforce_final_templates: bool,
}

/// Counts the width class is decided from.
#[derive(Clone, Debug, Default)]
pub struct ShapeStats {
    pub strata: usize,
    pub max_interior_rules_per_stratum: usize,
    pub phonological_rules: usize,
    pub max_rule_automaton_states: usize,
    pub alphabet_letters: usize,
}

#[derive(Clone, Debug)]
pub struct Generated {
    pub plan: Plan,
    pub xml: String,
    /// Every switch some emitted rule actually realises.
    pub features: FeatureSet,
    pub refusal: Option<Refusal>,
    pub supplied_roots: bool,
    /// The text each realizational rule inserts after the stem.
    pub real_suffixes: Vec<String>,
    pub width: WidthClass,
    /// Rule and phonological-rule ids (and their morpheme ids) to the switches they realise.
    pub tags: BTreeMap<String, Vec<Feature>>,
    pub rules: Vec<RuleInfo>,
    pub roots: Vec<String>,
    pub morpher: MorpherConfig,
    pub kinds: BTreeSet<CharKind>,
    pub stats: ShapeStats,
}

impl Generated {
    pub fn describe(&self) -> String {
        format!(
            "seed {} alphabet {:?} width {:?} refusal {:?} features {:?}",
            self.plan.seed, self.plan.alphabet, self.width, self.refusal, self.features
        )
    }
}

struct Stratum {
    table: String,
    order: &'static str,
    all_ids: Vec<String>,
    rule_defs: String,
    rule_ids: Vec<String>,
    phon_ids: Vec<String>,
    templates: String,
    entries: String,
    interior: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Cons,
    Vowel,
    Stop,
    Fric,
    Voiced,
    BackVowel,
    FrontVowel,
}

struct Builder<'a> {
    plan: &'a Plan,
    rng: Rng,
    alpha: Alphabet,
    featured: bool,
    n: usize,
    strata: Vec<Stratum>,
    phon_defs: String,
    tags: BTreeMap<String, Vec<Feature>>,
    rules: Vec<RuleInfo>,
    features: FeatureSet,
    roots: Vec<String>,
    stats: ShapeStats,
    table: String,
    need_mpr: bool,
    need_stem_name: bool,
    need_head_feat: bool,
    need_family: bool,
    mpr_gate: Option<&'static str>,
    real_texts: Vec<String>,
}

fn nc_id(role: Role, by_segments: bool) -> &'static str {
    match (role, by_segments) {
        (Role::Cons, false) => "ncC",
        (Role::Vowel, false) => "ncV",
        (Role::Stop, false) => "ncStop",
        (Role::Fric, false) => "ncFric",
        (Role::Voiced, false) => "ncVoiced",
        (Role::BackVowel, false) => "ncBack",
        (Role::FrontVowel, false) => "ncFront",
        (Role::Cons, true) => "sC",
        (Role::Vowel, true) => "sV",
        (Role::Stop, true) => "sStop",
        (Role::Fric, true) => "sFric",
        (Role::Voiced, true) => "sVoiced",
        (Role::BackVowel, true) => "sBack",
        (Role::FrontVowel, true) => "sFront",
    }
}

fn members(alpha: &Alphabet, role: Role) -> Vec<usize> {
    alpha
        .segs
        .iter()
        .enumerate()
        .filter(|(_, s)| {
            let f = s.feats;
            match role {
                Role::Cons => !s.vowel && f[0] == Some(true),
                Role::Vowel => s.vowel,
                Role::Stop => f[0] == Some(true) && f[2] == Some(false),
                Role::Fric => f[0] == Some(true) && f[2] == Some(true),
                Role::Voiced => f[0] == Some(true) && f[1] == Some(true),
                Role::BackVowel => s.vowel && f[3] == Some(true),
                Role::FrontVowel => s.vowel && f[3] == Some(false),
            }
        })
        .map(|(i, _)| i)
        .collect()
}

fn seq_any(id: &str, min: u8) -> String {
    format!(
        "<PhoneticSequence id=\"{id}\"><OptionalSegmentSequence min=\"{min}\" max=\"-1\">\
         <SimpleContext naturalClass=\"ncAny\" /></OptionalSegmentSequence></PhoneticSequence>"
    )
}

fn seq_one(id: &str, nc: &str) -> String {
    format!(
        "<PhoneticSequence id=\"{id}\"><SimpleContext naturalClass=\"{nc}\" /></PhoneticSequence>"
    )
}

fn seq_star(id: &str, nc: &str) -> String {
    format!(
        "<PhoneticSequence id=\"{id}\"><OptionalSegmentSequence min=\"0\" max=\"-1\">\
         <SimpleContext naturalClass=\"{nc}\" /></OptionalSegmentSequence></PhoneticSequence>"
    )
}

fn copy(id: &str) -> String {
    format!("<CopyFromInput index=\"{id}\" />")
}

fn ins(shape: &str) -> String {
    format!("<InsertSegments><PhoneticShape>{shape}</PhoneticShape></InsertSegments>")
}

fn sc(nc: &str) -> String {
    format!("<SimpleContext naturalClass=\"{nc}\" />")
}

impl<'a> Builder<'a> {
    fn next(&mut self, prefix: &str) -> String {
        self.n += 1;
        format!("{prefix}{}", self.n)
    }

    fn tag(&mut self, key: &str, feats: &[Feature]) {
        let entry = self.tags.entry(key.to_string()).or_default();
        for f in feats {
            if !entry.contains(f) {
                entry.push(*f);
            }
            self.features.insert(*f);
        }
    }

    fn wants(&self, f: Feature) -> bool {
        self.plan.features.contains(&f)
    }

    fn pick_stratum(&mut self) -> usize {
        let n = self.strata.len();
        self.rng.below(n)
    }

    fn class(&mut self, role: Role, feats: &mut Vec<Feature>) -> String {
        if !self.featured {
            feats.push(Feature::ClassBySegments);
            return nc_id(role, true).to_string();
        }
        let by_seg = match (
            self.wants(Feature::ClassByFeature),
            self.wants(Feature::ClassBySegments),
        ) {
            (true, true) => self.rng.chance(50),
            (false, true) => true,
            _ => false,
        };
        feats.push(if by_seg {
            Feature::ClassBySegments
        } else {
            Feature::ClassByFeature
        });
        nc_id(role, by_seg).to_string()
    }

    fn text(&mut self, units: usize) -> String {
        let cons = self.alpha.consonants();
        let vows = self.alpha.vowels();
        let mut out = String::new();
        for i in 0..units {
            let pool = if i % 2 == 0 { &cons } else { &vows };
            let pool = if pool.is_empty() { &cons } else { pool };
            let idx = *self.rng.pick(pool);
            out.push_str(self.alpha.segs[idx].spelled());
        }
        out
    }

    fn rule_wrapper(
        &mut self,
        kind: RuleKind,
        subs: &str,
        attrs: &str,
        children: &str,
        feats: &[Feature],
    ) -> (String, String) {
        let id = self.next("mr");
        let morph = format!("M{id}");
        let name = format!("<Name>{id}</Name>");
        let real_features = if kind == RuleKind::Realizational {
            self.need_head_feat = true;
            "<RealizationalFeatures><FeatureValue feature=\"featT\" symbolValues=\"symT1\" /></RealizationalFeatures>"
        } else {
            ""
        };
        let xml = match kind {
            RuleKind::Realizational => format!(
                "\n          <RealizationalRule id=\"{id}\"{attrs}>{name}<MorphologicalSubrules>{subs}\
                 </MorphologicalSubrules>{children}{real_features}<MorphemeId>{morph}</MorphemeId></RealizationalRule>"
            ),
            _ => format!(
                "\n          <MorphologicalRule id=\"{id}\" requiredPartsOfSpeech=\"{POS}\" outputPartOfSpeech=\"{POS}\"{attrs}>\
                 {name}<MorphologicalSubrules>{subs}</MorphologicalSubrules>{children}<MorphemeId>{morph}</MorphemeId></MorphologicalRule>"
            ),
        };
        self.tag(&id, feats);
        self.tag(&morph, feats);
        self.rules.push(RuleInfo {
            id: id.clone(),
            kind,
            features: feats.to_vec(),
        });
        (id, xml)
    }

    fn sub(&mut self, input: &str, input_attrs: &str, output: &str, extra: &str) -> String {
        let sid = self.next("sub");
        format!(
            "<MorphologicalSubrule id=\"{sid}\"><MorphologicalInput{input_attrs}>{input}</MorphologicalInput>\
             <MorphologicalOutput>{output}</MorphologicalOutput>{extra}</MorphologicalSubrule>"
        )
    }

    fn input_attrs(&self) -> String {
        match self.mpr_gate {
            Some(m) => format!(" requiredMPRFeatures=\"{m}\""),
            None => String::new(),
        }
    }

    /// One affix-style rule of `shape`, placed in `stratum`'s rule list or returned unplaced.
    fn affix(&mut self, shape: Shape, stratum: usize, in_list: bool) -> (String, Vec<Feature>) {
        let kind = if matches!(shape, Shape::Realizational | Shape::RealizationalList) {
            RuleKind::Realizational
        } else {
            RuleKind::Affix
        };
        let mut feats: Vec<Feature> = Vec::new();
        let stem = self.next("stem");
        let ia = self.input_attrs();
        let mut children = String::new();
        let mut attrs = String::new();
        let mut interior = false;
        let sub = match shape {
            Shape::Suffix | Shape::Realizational | Shape::RealizationalList => {
                feats.push(match shape {
                    Shape::Suffix => Feature::Suffix,
                    Shape::Realizational => Feature::RealizationalRule,
                    _ => Feature::RealizationalInRuleList,
                });
                let t = self.text(2);
                if shape != Shape::Suffix {
                    self.real_texts.push(t.clone());
                }
                self.sub(
                    &seq_any(&stem, 1),
                    &ia,
                    &format!("{}{}", copy(&stem), ins(&t)),
                    "",
                )
            }
            Shape::Prefix => {
                feats.push(Feature::Prefix);
                let t = self.text(2);
                self.sub(
                    &seq_any(&stem, 1),
                    &ia,
                    &format!("{}{}", ins(&t), copy(&stem)),
                    "",
                )
            }
            Shape::BoundarySuffix => {
                feats.extend([Feature::Suffix, Feature::BoundaryAtJunction]);
                let t = self.text(2);
                self.sub(
                    &seq_any(&stem, 1),
                    &ia,
                    &format!("{}{}", copy(&stem), ins(&format!("+{t}"))),
                    "",
                )
            }
            Shape::BoundaryInsert => {
                feats.extend([Feature::Suffix, Feature::BoundaryInAffixInsert]);
                let (a, b) = (self.text(1), self.text(2));
                self.sub(
                    &seq_any(&stem, 1),
                    &ia,
                    &format!("{}{}", copy(&stem), ins(&format!("{a}+{b}"))),
                    "",
                )
            }
            Shape::Circumfix => {
                feats.push(Feature::Circumfix);
                let (a, b) = (self.text(2), self.text(1));
                self.sub(
                    &seq_any(&stem, 1),
                    &ia,
                    &format!("{}{}{}", ins(&a), copy(&stem), ins(&b)),
                    "",
                )
            }
            Shape::Infix => {
                interior = true;
                feats.push(Feature::Infix);
                let rest = self.next("rest");
                let c = self.class(Role::Cons, &mut feats);
                let t = self.text(2);
                self.sub(
                    &format!("{}{}", seq_one(&stem, &c), seq_any(&rest, 1)),
                    &ia,
                    &format!("{}{}{}", copy(&stem), ins(&t), copy(&rest)),
                    "",
                )
            }
            Shape::Truncation => {
                interior = true;
                feats.push(Feature::BoundedTruncation);
                let last = self.next("last");
                let v = self.class(Role::Vowel, &mut feats);
                let t = self.text(2);
                self.sub(
                    &format!("{}{}", seq_any(&stem, 1), seq_one(&last, &v)),
                    &ia,
                    &format!("{}{}", copy(&stem), ins(&t)),
                    "",
                )
            }
            Shape::UnboundedTruncation => {
                interior = true;
                let keep = self.next("keep");
                let drop = self.next("drop");
                self.sub(
                    &format!("{}{}", seq_one(&keep, "ncC"), seq_any(&drop, 1)),
                    &ia,
                    &copy(&keep),
                    "",
                )
            }
            Shape::Modify | Shape::Transparent => {
                interior = true;
                feats.push(if shape == Shape::Modify {
                    Feature::Modify
                } else {
                    Feature::SurfaceTransparentInterior
                });
                let (pc, pv, rest) = (self.next("pc"), self.next("pv"), self.next("rest"));
                let cc = self.class(Role::Cons, &mut feats);
                let vc = self.class(Role::Vowel, &mut feats);
                let image = if shape == Shape::Transparent {
                    vc.clone()
                } else {
                    self.class(Role::BackVowel, &mut feats)
                };
                let t = if shape == Shape::Modify {
                    self.text(1)
                } else {
                    String::new()
                };
                self.sub(
                    &format!(
                        "{}{}{}",
                        seq_one(&pc, &cc),
                        seq_one(&pv, &vc),
                        seq_star(&rest, "ncAny")
                    ),
                    &ia,
                    &format!(
                        "{}<ModifyFromInput index=\"{pv}\">{}</ModifyFromInput>{}{}",
                        copy(&pc),
                        sc(&image),
                        copy(&rest),
                        if t.is_empty() { String::new() } else { ins(&t) }
                    ),
                    "",
                )
            }
            Shape::InsertContext => {
                feats.push(Feature::InsertContext);
                let c = self.class(Role::Vowel, &mut feats);
                self.sub(
                    &seq_any(&stem, 1),
                    &ia,
                    &format!(
                        "{}<InsertSimpleContext>{}</InsertSimpleContext>",
                        copy(&stem),
                        sc(&c)
                    ),
                    "",
                )
            }
            Shape::PartialRedup => {
                interior = true;
                feats.push(Feature::PartialReduplication);
                let (pc, pv, rest) = (self.next("pc"), self.next("pv"), self.next("rest"));
                let cc = self.class(Role::Cons, &mut feats);
                let vc = self.class(Role::Vowel, &mut feats);
                self.sub(
                    &format!(
                        "{}{}{}",
                        seq_one(&pc, &cc),
                        seq_one(&pv, &vc),
                        seq_star(&rest, "ncAny")
                    ),
                    &ia,
                    &format!(
                        "{}{}{}{}{}",
                        copy(&pc),
                        copy(&pv),
                        copy(&pc),
                        copy(&pv),
                        copy(&rest)
                    ),
                    "",
                )
            }
            Shape::FullRedup => {
                feats.push(Feature::FullReduplication);
                self.sub(
                    &seq_any(&stem, 1),
                    &ia,
                    &format!("{}{}", copy(&stem), copy(&stem)),
                    "",
                )
            }
            Shape::PartialRedupSuffix => {
                feats.push(Feature::PartialReduplication);
                let (rest, pc, pv) = (self.next("rest"), self.next("pc"), self.next("pv"));
                let cc = self.class(Role::Cons, &mut feats);
                let vc = self.class(Role::Vowel, &mut feats);
                self.sub(
                    &format!(
                        "{}{}{}",
                        seq_star(&rest, "ncAny"),
                        seq_one(&pc, &cc),
                        seq_one(&pv, &vc)
                    ),
                    &ia,
                    &format!(
                        "{}{}{}{}{}",
                        copy(&rest),
                        copy(&pc),
                        copy(&pv),
                        copy(&pc),
                        copy(&pv)
                    ),
                    "",
                )
            }
            Shape::FullRedupInsert => {
                feats.push(Feature::FullReduplication);
                let t = self.text(2);
                self.sub(
                    &seq_any(&stem, 1),
                    &ia,
                    &format!("{}{}{}", copy(&stem), ins(&t), copy(&stem)),
                    "",
                )
            }
            Shape::FullRedupAffix => {
                feats.push(Feature::FullReduplication);
                let t = self.text(2);
                self.sub(
                    &seq_any(&stem, 1),
                    &ia,
                    &format!("{}{}{}", ins(&t), copy(&stem), copy(&stem)),
                    "",
                )
            }
            Shape::RedupBetween => {
                interior = true;
                feats.push(Feature::RedupBetween);
                let (pc, pv, rest) = (self.next("pc"), self.next("pv"), self.next("rest"));
                let cc = self.class(Role::Cons, &mut feats);
                let vc = self.class(Role::Vowel, &mut feats);
                let t = self.text(1);
                self.sub(
                    &format!(
                        "{}{}{}",
                        seq_one(&pc, &cc),
                        seq_one(&pv, &vc),
                        seq_star(&rest, "ncAny")
                    ),
                    &ia,
                    &format!(
                        "{}{}{}{}{}",
                        copy(&pc),
                        copy(&pv),
                        ins(&t),
                        copy(&pv),
                        copy(&rest)
                    ),
                    "",
                )
            }
            Shape::RedupBeforeSource => {
                interior = true;
                feats.push(Feature::RedupBeforeSource);
                let (pc, pv, rest) = (self.next("pc"), self.next("pv"), self.next("rest"));
                let cc = self.class(Role::Cons, &mut feats);
                let vc = self.class(Role::Vowel, &mut feats);
                let t = self.text(1);
                self.sub(
                    &format!(
                        "{}{}{}",
                        seq_one(&pc, &cc),
                        seq_one(&pv, &vc),
                        seq_star(&rest, "ncAny")
                    ),
                    &ia,
                    &format!(
                        "{}{}{}{}{}",
                        copy(&pv),
                        ins(&t),
                        copy(&pc),
                        copy(&pv),
                        copy(&rest)
                    ),
                    "",
                )
            }
            Shape::RedupInInteriorRule => {
                interior = true;
                feats.extend([Feature::RedupInInteriorRule, Feature::Infix]);
                let rest = self.next("rest");
                let c = self.class(Role::Cons, &mut feats);
                let t = self.text(2);
                let s2 = self.next("stem");
                let infix = self.sub(
                    &format!("{}{}", seq_one(&stem, &c), seq_any(&rest, 1)),
                    &ia,
                    &format!("{}{}{}", copy(&stem), ins(&t), copy(&rest)),
                    "",
                );
                let redup = self.sub(
                    &seq_any(&s2, 1),
                    &ia,
                    &format!("{}{}", copy(&s2), copy(&s2)),
                    "",
                );
                format!("{infix}{redup}")
            }
            Shape::RedupModify => {
                interior = true;
                feats.extend([Feature::RedupModify, Feature::Modify]);
                let (pc, pv, rest) = (self.next("pc"), self.next("pv"), self.next("rest"));
                let cc = self.class(Role::Cons, &mut feats);
                let vc = self.class(Role::Vowel, &mut feats);
                let image = self.class(Role::BackVowel, &mut feats);
                self.sub(
                    &format!(
                        "{}{}{}",
                        seq_one(&pc, &cc),
                        seq_one(&pv, &vc),
                        seq_star(&rest, "ncAny")
                    ),
                    &ia,
                    &format!(
                        "{}{}<ModifyFromInput index=\"{pv}\">{}</ModifyFromInput>{}",
                        copy(&pc),
                        copy(&pv),
                        sc(&image),
                        copy(&rest)
                    ),
                    "",
                )
            }
            Shape::ModifyLast => {
                interior = true;
                feats.extend([Feature::ModifyLast, Feature::Modify]);
                let (rest, last) = (self.next("rest"), self.next("last"));
                let cc = self.class(Role::Vowel, &mut feats);
                let image = self.class(Role::BackVowel, &mut feats);
                self.sub(
                    &format!("{}{}", seq_star(&rest, "ncAny"), seq_one(&last, &cc)),
                    &ia,
                    &format!(
                        "{}<ModifyFromInput index=\"{last}\">{}</ModifyFromInput>",
                        copy(&rest),
                        sc(&image)
                    ),
                    "",
                )
            }
            Shape::Reorder => {
                interior = true;
                feats.push(Feature::Reordering);
                let (p1, p2, rest) = (self.next("p"), self.next("p"), self.next("rest"));
                self.sub(
                    &format!(
                        "{}{}{}",
                        seq_one(&p1, "ncAny"),
                        seq_one(&p2, "ncAny"),
                        seq_star(&rest, "ncAny")
                    ),
                    &ia,
                    &format!("{}{}{}", copy(&p2), copy(&p1), copy(&rest)),
                    "",
                )
            }
            Shape::Null => {
                feats.push(Feature::NullAffix);
                self.sub(
                    &seq_any(&stem, 1),
                    &ia,
                    &format!("{}{}", copy(&stem), ins("")),
                    "",
                )
            }
            Shape::DoubleDerivation => {
                feats.extend([Feature::Suffix, Feature::TwoDerivationsOneIdentity]);
                let t = self.text(2);
                let s2 = self.next("stem");
                let first = self.sub(
                    &seq_any(&stem, 1),
                    &ia,
                    &format!("{}{}", copy(&stem), ins(&t)),
                    "",
                );
                let second = self.sub(
                    &seq_any(&s2, 1),
                    &ia,
                    &format!("{}{}", copy(&s2), ins(&t)),
                    "",
                );
                format!("{first}{second}")
            }
            Shape::EnvSuffix => {
                feats.extend([Feature::Suffix, Feature::DropEnvironments]);
                let t = self.text(2);
                let c = self.class(Role::Cons, &mut feats);
                let env_extra = format!(
                    "<RequiredEnvironments><Environment><LeftEnvironment><PhoneticTemplate><PhoneticSequence>{}\
                     </PhoneticSequence></PhoneticTemplate></LeftEnvironment></Environment></RequiredEnvironments>",
                    sc(&c)
                );
                self.sub(
                    &seq_any(&stem, 1),
                    &ia,
                    &format!("{}{}", copy(&stem), ins(&t)),
                    &env_extra,
                )
            }
            Shape::StemNameSuffix => {
                feats.extend([Feature::Suffix, Feature::DropStemNames]);
                attrs.push_str(" requiredStemName=\"snA\"");
                self.need_stem_name = true;
                let t = self.text(2);
                self.sub(
                    &seq_any(&stem, 1),
                    &ia,
                    &format!("{}{}", copy(&stem), ins(&t)),
                    "",
                )
            }
            Shape::SyntacticSuffix(provides) => {
                feats.extend([Feature::Suffix, Feature::DropSyntacticFeatures]);
                self.need_head_feat = true;
                let t = self.text(2);
                children = if provides {
                    "<OutputHeadFeatures><FeatureValue feature=\"featT\" symbolValues=\"symT1\" /></OutputHeadFeatures>".into()
                } else {
                    "<RequiredHeadFeatures><FeatureValue feature=\"featT\" symbolValues=\"symT1\" /></RequiredHeadFeatures>".into()
                };
                self.sub(
                    &seq_any(&stem, 1),
                    &ia,
                    &format!("{}{}", copy(&stem), ins(&t)),
                    "",
                )
            }
            Shape::MprSuffix => {
                feats.extend([Feature::Suffix, Feature::DropMprFeatures]);
                self.need_mpr = true;
                let t = self.text(2);
                self.sub(
                    &seq_any(&stem, 1),
                    " requiredMPRFeatures=\"mprA\"",
                    &format!("{}{}", copy(&stem), ins(&t)),
                    "",
                )
            }
            Shape::MaxAppsSuffix => {
                feats.extend([Feature::Suffix, Feature::MaxAppsTwo]);
                attrs.push_str(" multipleApplication=\"2\"");
                let t = self.text(1);
                self.sub(
                    &seq_any(&stem, 1),
                    &ia,
                    &format!("{}{}", copy(&stem), ins(&t)),
                    "",
                )
            }
        };
        let subs = sub;
        if self.wants(Feature::MaxAppsTwo) && self.plan.wide && shape == Shape::Transparent {
            attrs.push_str(" multipleApplication=\"2\"");
            feats.push(Feature::MaxAppsTwo);
        }
        let (id, xml) = self.rule_wrapper(kind, &subs, &attrs, &children, &feats);
        if interior {
            self.strata[stratum].interior += 1;
        }
        self.strata[stratum].rule_defs.push_str(&xml);
        self.strata[stratum].all_ids.push(id.clone());
        if in_list {
            self.strata[stratum].rule_ids.push(id.clone());
        }
        (id, feats)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    Suffix,
    Prefix,
    BoundarySuffix,
    BoundaryInsert,
    Circumfix,
    Infix,
    Truncation,
    UnboundedTruncation,
    Modify,
    Transparent,
    InsertContext,
    PartialRedup,
    FullRedup,
    /// Reduplication written after the stem: `rest c v c v`.
    PartialRedupSuffix,
    /// `stem ins stem`: a copy, an inserted affix and a copy.
    FullRedupInsert,
    /// `ins stem stem`: an affix and a copy before the stem.
    FullRedupAffix,
    /// `0 1 i 1 2`: a copy between the faithful parts.
    RedupBetween,
    /// `1 i 0 1 2`: a copy of a part before its source.
    RedupBeforeSource,
    /// An interior infix allomorph beside a reduplicating one.
    RedupInInteriorRule,
    /// `0 1 i m(1) 2`: the copy is modified.
    RedupModify,
    /// The last segment of the stem is modified.
    ModifyLast,
    Reorder,
    Null,
    DoubleDerivation,
    EnvSuffix,
    StemNameSuffix,
    SyntacticSuffix(bool),
    MprSuffix,
    MaxAppsSuffix,
    Realizational,
    RealizationalList,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Substitute,
    Delete,
    Insert,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Order {
    Simultaneous,
    LeftToRight,
    RightToLeft,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Focus {
    Single,
    Multi,
    Quantified,
    Overlapping,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AlphaUse {
    None,
    Direct,
    AcrossGap,
}

struct PhonSpec {
    kind: Kind,
    order: Order,
    focus: Focus,
    anchor: Option<bool>,
    alpha: AlphaUse,
    boundary_ctx: bool,
    /// No default left context, so the rule fires on any matching focus.
    free: bool,
    /// A simultaneous substitution whose left environment is its own focus class, so its rhs is not unifiable with the environment and the loader marks it self-opaquing.
    opaque: bool,
    /// Voiced fricative to voiceless fricative, respelling a private stop-made-fricative row to `s`.
    respell: bool,
    /// A second subrule whose environment overlaps the first, so both hold at one position and the first match decides (simultaneous one-token rules only).
    overlap: bool,
}

fn template(nodes: &str, initial: bool, final_: bool) -> String {
    let mut attrs = String::new();
    if initial {
        attrs.push_str(" initialBoundaryCondition=\"true\"");
    }
    if final_ {
        attrs.push_str(" finalBoundaryCondition=\"true\"");
    }
    format!(
        "<PhoneticTemplate{attrs}><PhoneticSequence>{nodes}</PhoneticSequence></PhoneticTemplate>"
    )
}

impl Builder<'_> {
    fn alpha_node(nc: &str) -> String {
        format!(
            "<SimpleContext naturalClass=\"{nc}\"><AlphaVariables><AlphaVariable variableFeature=\"varA\" />\
             </AlphaVariables></SimpleContext>"
        )
    }

    fn phon_rule(&mut self, spec: &PhonSpec, stratum: usize) {
        let id = self.next("pr");
        let mut feats: Vec<Feature> = vec![match spec.kind {
            Kind::Substitute => Feature::RewriteSubstitute,
            Kind::Delete => Feature::RewriteDelete,
            Kind::Insert => Feature::RewriteInsert,
        }];
        let mut nodes = 1usize;
        if spec.kind == Kind::Insert && spec.order != Order::Simultaneous {
            feats.push(Feature::IterativeEpenthesis);
        }
        let order_attr = match spec.order {
            Order::Simultaneous => {
                feats.push(Feature::ModeSimultaneous);
                "simultaneous"
            }
            Order::LeftToRight => {
                feats.extend([Feature::ModeIterative, Feature::DirLeftToRight]);
                "leftToRightIterative"
            }
            Order::RightToLeft => {
                feats.extend([Feature::ModeIterative, Feature::DirRightToLeft]);
                "rightToLeftIterative"
            }
        };
        let (focus_in, focus_out, env_left, env_right);
        let mut variable = String::new();
        let bnd = self.alpha.boundary_id(&self.table);
        match spec.kind {
            Kind::Insert => {
                focus_in = "<PhoneticInput />".to_string();
                let v = self.class(Role::Vowel, &mut feats);
                focus_out = format!(
                    "<PhoneticOutput><PhoneticSequence>{}</PhoneticSequence></PhoneticOutput>",
                    sc(&v)
                );
                let c1 = self.class(Role::Cons, &mut feats);
                let c2 = self.class(Role::Cons, &mut feats);
                env_left = Some(template(&sc(&c1), spec.anchor == Some(false), false));
                env_right = Some(template(&sc(&c2), false, spec.anchor == Some(true)));
                nodes += 2;
            }
            Kind::Delete => {
                // Every seventh seed pairs `back-` with `back+`: consonants leave `back` unset, so one segment can satisfy both nodes of a feature-class pair.
                let split_on_unset_lane = spec.focus == Focus::Multi && self.plan.seed % 7 == 3;
                let c = self.class(
                    if split_on_unset_lane {
                        Role::FrontVowel
                    } else {
                        Role::Cons
                    },
                    &mut feats,
                );
                let mut focus = sc(&c);
                if spec.focus == Focus::Multi {
                    feats.extend([Feature::FocusMultiToken, Feature::MultiTokenDelete]);
                    let v = self.class(
                        if split_on_unset_lane {
                            Role::BackVowel
                        } else {
                            Role::Vowel
                        },
                        &mut feats,
                    );
                    focus.push_str(&sc(&v));
                    nodes += 1;
                }
                focus_in = format!(
                    "<PhoneticInput><PhoneticSequence>{focus}</PhoneticSequence></PhoneticInput>"
                );
                focus_out = "<PhoneticOutput><PhoneticSequence /></PhoneticOutput>".to_string();
                let v = self.class(Role::Vowel, &mut feats);
                let side = self.rng.below(3);
                env_left = (side != 2 || spec.anchor == Some(false))
                    .then(|| template(&sc(&v), spec.anchor == Some(false), false));
                env_right = (side != 1 || spec.anchor == Some(true))
                    .then(|| template(&sc(&v), false, spec.anchor == Some(true)));
                nodes += 2;
            }
            Kind::Substitute => {
                let (in_nc, out_nc) = if spec.respell && self.featured {
                    feats.push(Feature::ClassByFeature);
                    ("ncVoicedFric".to_string(), "ncVoicelessFric".to_string())
                } else {
                    let a = self.class(Role::Stop, &mut feats);
                    let b = self.class(Role::Fric, &mut feats);
                    (a, b)
                };
                let mut left: Vec<String> = Vec::new();
                let mut right: Vec<String> = Vec::new();
                if spec.alpha != AlphaUse::None {
                    feats.push(Feature::AlphaVariable);
                    variable = format!(
                        "<VariableFeatures><VariableFeature id=\"varA\" name=\"a\" phonologicalFeature=\"{}\" /></VariableFeatures>",
                        FEATURES[1].1
                    );
                }
                let (fin, fout) = match (spec.focus, spec.alpha) {
                    (Focus::Multi, _) => {
                        feats.push(Feature::FocusMultiToken);
                        let v = self.class(Role::Vowel, &mut feats);
                        nodes += 1;
                        (
                            format!("{}{}", sc(&in_nc), sc(&v)),
                            format!("{}{}", sc(&out_nc), sc(&v)),
                        )
                    }
                    (Focus::Overlapping, _) => {
                        nodes += 1;
                        (format!("{}{}", sc(&in_nc), sc(&in_nc)), sc(&out_nc))
                    }
                    (Focus::Quantified, _) => {
                        feats.push(Feature::FocusQuantified);
                        nodes += 1;
                        (
                            format!(
                                "<OptionalSegmentSequence min=\"1\" max=\"2\">{}</OptionalSegmentSequence>",
                                sc(&in_nc)
                            ),
                            sc(&out_nc),
                        )
                    }
                    (_, AlphaUse::Direct) => (Self::alpha_node(&in_nc), Self::alpha_node(&out_nc)),
                    (_, AlphaUse::AcrossGap) => {
                        feats.push(Feature::AlphaAcrossGap);
                        let v = self.class(Role::Vowel, &mut feats);
                        left.push(Self::alpha_node(&in_nc));
                        left.push(format!(
                            "<OptionalSegmentSequence min=\"0\" max=\"1\">{}</OptionalSegmentSequence>",
                            sc(&v)
                        ));
                        nodes += 2;
                        (sc(&in_nc), Self::alpha_node(&in_nc))
                    }
                    _ => (sc(&in_nc), sc(&out_nc)),
                };
                if left.is_empty()
                    && spec.focus == Focus::Single
                    && spec.alpha == AlphaUse::None
                    && !spec.free
                    && spec.order != Order::Simultaneous
                {
                    let v = self.class(Role::Vowel, &mut feats);
                    left.push(sc(&v));
                    nodes += 1;
                }
                // `boundary_ctx` replaces `env_left` with a boundary marker, which C# skips in the self-opaquing check (only segment constraints are tested).
                if spec.opaque && left.is_empty() && !(spec.boundary_ctx && bnd.is_some()) {
                    feats.push(Feature::SelfOpaquingSimultaneous);
                    left.push(sc(&in_nc));
                    nodes += 1;
                }
                if spec.anchor == Some(true) {
                    right.clear();
                }
                focus_in = format!(
                    "<PhoneticInput><PhoneticSequence>{fin}</PhoneticSequence></PhoneticInput>"
                );
                focus_out = format!(
                    "<PhoneticOutput><PhoneticSequence>{fout}</PhoneticSequence></PhoneticOutput>"
                );
                env_left = (!left.is_empty() || spec.anchor == Some(false))
                    .then(|| template(&left.concat(), spec.anchor == Some(false), false));
                env_right = (!right.is_empty() || spec.anchor == Some(true))
                    .then(|| template(&right.concat(), false, spec.anchor == Some(true)));
            }
        }
        if spec.anchor.is_some() {
            feats.push(Feature::FocusAnchored);
        }
        let mut env_left = env_left;
        if spec.boundary_ctx {
            if let Some(b) = &bnd {
                feats.push(Feature::BoundaryInRuleContext);
                let body = format!("<BoundaryMarker boundary=\"{b}\" />");
                env_left = Some(template(&body, false, false));
                nodes += 1;
            }
        }
        let (env_left_s, env_right_s) = (env_left.clone(), env_right.clone());
        let env = if env_left.is_some() || env_right.is_some() {
            let l = env_left
                .map(|t| format!("<LeftEnvironment>{t}</LeftEnvironment>"))
                .unwrap_or_default();
            let r = env_right
                .map(|t| format!("<RightEnvironment>{t}</RightEnvironment>"))
                .unwrap_or_default();
            format!("<Environment>{l}{r}</Environment>")
        } else {
            String::new()
        };
        // Overlap: the first subrule gains a left vowel and the second a right vowel, so both hold between two vowels.
        let (env, second) = if spec.overlap {
            let v = self.class(Role::Vowel, &mut feats);
            let out2 = match spec.kind {
                Kind::Delete => String::new(),
                Kind::Insert => {
                    let c = self.class(Role::Cons, &mut feats);
                    sc(&c)
                }
                Kind::Substitute => {
                    let f = self.class(Role::Fric, &mut feats);
                    if spec.alpha == AlphaUse::Direct {
                        Self::alpha_node(&f)
                    } else {
                        sc(&f)
                    }
                }
            };
            let l = format!(
                "<LeftEnvironment>{}</LeftEnvironment>",
                env_left_s.unwrap_or_else(|| template(&sc(&v), false, false))
            );
            let r1 = env_right_s
                .map(|t| format!("<RightEnvironment>{t}</RightEnvironment>"))
                .unwrap_or_default();
            let env1 = format!("<Environment>{l}{r1}</Environment>");
            let env2 = format!(
                "<Environment><RightEnvironment>{}</RightEnvironment></Environment>",
                template(&sc(&v), false, false)
            );
            (
                env1,
                format!(
                    "<PhonologicalSubrule><PhoneticOutput><PhoneticSequence>{out2}</PhoneticSequence></PhoneticOutput>{env2}</PhonologicalSubrule>"
                ),
            )
        } else {
            (env, String::new())
        };
        let xml = format!(
            "\n      <PhonologicalRule id=\"{id}\" multipleApplicationOrder=\"{order_attr}\"><Name>{id}</Name>{variable}\
             {focus_in}<PhonologicalSubrules><PhonologicalSubrule>{focus_out}{env}</PhonologicalSubrule>{second}</PhonologicalSubrules></PhonologicalRule>"
        );
        self.phon_defs.push_str(&xml);
        self.strata[stratum].phon_ids.push(id.clone());
        self.tag(&id, &feats);
        self.stats.phonological_rules += 1;
        self.stats.max_rule_automaton_states = self.stats.max_rule_automaton_states.max(nodes + 2);
    }

    fn metathesis(&mut self, stratum: usize, swapped: bool, middle: bool) {
        let id = self.next("mt");
        let c = self.class(Role::Cons, &mut Vec::new());
        let v = self.class(Role::Vowel, &mut Vec::new());
        let (nodes, left, right) = if middle {
            (
                format!(
                    "<SimpleContext id=\"x0\" naturalClass=\"{c}\" /><SimpleContext id=\"x1\" naturalClass=\"{v}\" />\
                     <SimpleContext id=\"x2\" naturalClass=\"{c}\" />"
                ),
                "x2",
                "x0",
            )
        } else {
            (
                format!(
                    "<SimpleContext id=\"x0\" naturalClass=\"{c}\" /><SimpleContext id=\"x1\" naturalClass=\"{v}\" />"
                ),
                if swapped { "x1" } else { "x0" },
                if swapped { "x0" } else { "x1" },
            )
        };
        self.phon_defs.push_str(&format!(
            "\n      <MetathesisRule id=\"{id}\" leftSwitch=\"{left}\" rightSwitch=\"{right}\"><Name>{id}</Name>\
             <StructuralDescription><PhoneticTemplate><PhoneticSequence>{nodes}</PhoneticSequence></PhoneticTemplate>\
             </StructuralDescription></MetathesisRule>"
        ));
        self.strata[stratum].phon_ids.push(id.clone());
        if !middle {
            self.tag(&id, &[Feature::AdjacentMetathesis]);
        }
        self.stats.phonological_rules += 1;
        self.stats.max_rule_automaton_states = self.stats.max_rule_automaton_states.max(5);
    }

    /// An interior rule that sits after an earlier stratum's phonology, so it reads rows no segment has.
    fn private_row_shape(&self) -> bool {
        self.strata.len() > 1
            && self.wants(Feature::PhonologyInSeveralStrata)
            && [
                Feature::Infix,
                Feature::BoundedTruncation,
                Feature::Reordering,
            ]
            .iter()
            .any(|f| self.wants(*f))
    }

    fn phonology(&mut self) {
        let w = |b: &Self, f: Feature| b.wants(f);
        let mut specs: Vec<PhonSpec> = Vec::new();
        let new_spec = |kind| PhonSpec {
            kind,
            order: Order::LeftToRight,
            focus: Focus::Single,
            anchor: None,
            alpha: AlphaUse::None,
            boundary_ctx: false,
            free: false,
            opaque: false,
            respell: false,
            overlap: false,
        };
        for (f, kind) in [
            (Feature::RewriteSubstitute, Kind::Substitute),
            (Feature::RewriteDelete, Kind::Delete),
            (Feature::RewriteInsert, Kind::Insert),
        ] {
            if w(self, f) {
                let mut spec = new_spec(kind);
                if kind == Kind::Insert {
                    // Three seeds in four insert iteratively: the new shapes took draws, and IterativeEpenthesis fell under its W6 floor.
                    spec.order = match self.plan.seed % 4 {
                        1 | 2 => Order::LeftToRight,
                        3 => Order::RightToLeft,
                        _ => Order::Simultaneous,
                    };
                }
                specs.push(spec);
            }
        }
        let sub_spec = |specs: &mut Vec<PhonSpec>, ok: &dyn Fn(&PhonSpec) -> bool| -> usize {
            if let Some(i) = specs.iter().position(ok) {
                return i;
            }
            specs.push(new_spec(Kind::Substitute));
            specs.len() - 1
        };
        if w(self, Feature::FocusMultiToken) {
            let i = sub_spec(&mut specs, &|s| {
                s.kind == Kind::Substitute && s.focus == Focus::Single && s.alpha == AlphaUse::None
            });
            specs[i].focus = Focus::Multi;
        }
        if w(self, Feature::FocusMultiToken) && !self.plan.seed.is_multiple_of(4) {
            // A deletion of a consonant and the vowel after it, beside the substitution above.
            let mut spec = new_spec(Kind::Delete);
            spec.focus = Focus::Multi;
            specs.push(spec);
        }
        if w(self, Feature::FocusQuantified) {
            let i = sub_spec(&mut specs, &|s| {
                s.kind == Kind::Substitute && s.focus == Focus::Single && s.alpha == AlphaUse::None
            });
            specs[i].focus = Focus::Quantified;
        }
        if w(self, Feature::AlphaVariable) {
            let i = sub_spec(&mut specs, &|s| {
                s.kind == Kind::Substitute && s.focus == Focus::Single && s.alpha == AlphaUse::None
            });
            specs[i].alpha = AlphaUse::Direct;
        }
        if w(self, Feature::AlphaAcrossGap) {
            let i = sub_spec(&mut specs, &|s| {
                s.kind == Kind::Substitute && s.focus == Focus::Single && s.alpha == AlphaUse::None
            });
            specs[i].alpha = AlphaUse::AcrossGap;
        }
        if w(self, Feature::FocusAnchored) || self.wants(Feature::CliticsLayout) {
            if specs.is_empty() {
                specs.push(new_spec(Kind::Substitute));
            }
            specs[0].anchor = Some(self.rng.chance(60));
            if self.wants(Feature::CliticsLayout) {
                specs[0].anchor = Some(true);
            }
        }
        if w(self, Feature::BoundaryInRuleContext) {
            if specs.is_empty() {
                specs.push(new_spec(Kind::Substitute));
            }
            let last = specs.len() - 1;
            specs[last].boundary_ctx = true;
        }
        let needs_rule = w(self, Feature::ClassByFeature)
            || w(self, Feature::ClassBySegments)
            || w(self, Feature::ModeSimultaneous)
            || w(self, Feature::ModeIterative)
            || w(self, Feature::DirLeftToRight)
            || w(self, Feature::DirRightToLeft);
        if specs.is_empty() && needs_rule {
            specs.push(new_spec(Kind::Substitute));
        }
        let mut orders = Vec::new();
        if w(self, Feature::ModeSimultaneous) {
            orders.push(Order::Simultaneous);
        }
        if w(self, Feature::DirLeftToRight)
            || (w(self, Feature::ModeIterative) && !w(self, Feature::DirRightToLeft))
        {
            orders.push(Order::LeftToRight);
        }
        if w(self, Feature::DirRightToLeft) {
            orders.push(Order::RightToLeft);
        }
        for (i, order) in orders.iter().enumerate() {
            if i >= specs.len() {
                specs.push(new_spec(Kind::Substitute));
            }
            specs[i].order = *order;
        }
        for spec in &mut specs {
            // The multi-token deletion is the iterative shape; a simultaneous one is the refused overlapping focus the substitution already covers.
            if spec.kind == Kind::Delete
                && spec.focus == Focus::Multi
                && spec.order == Order::Simultaneous
            {
                spec.order = Order::RightToLeft;
            }
            if spec.kind == Kind::Delete && spec.focus != Focus::Multi && self.plan.seed % 2 == 1 {
                // Odd seeds delete simultaneously, keeping the environment in the net.
                spec.order = Order::Simultaneous;
            }
        }
        if !self.plan.seed.is_multiple_of(4) {
            for spec in &mut specs {
                spec.opaque = spec.kind == Kind::Substitute
                    && spec.order == Order::Simultaneous
                    && spec.focus == Focus::Single
                    && spec.alpha == AlphaUse::None;
            }
        }
        if (self.plan.seed / 2).is_multiple_of(2) {
            for spec in &mut specs {
                spec.overlap = spec.order == Order::Simultaneous
                    && match spec.kind {
                        Kind::Insert => true,
                        Kind::Substitute => {
                            spec.focus == Focus::Single && spec.alpha != AlphaUse::AcrossGap
                        }
                        Kind::Delete => spec.focus == Focus::Single,
                    };
            }
        }
        let mut meta = Vec::new();
        if w(self, Feature::AdjacentMetathesis) {
            meta.push(false);
            if self.plan.seed.is_multiple_of(2) {
                meta.push(true);
            }
        }
        if self.plan.wide {
            for _ in 0..3 {
                let mut s = new_spec(Kind::Substitute);
                s.order = *self.rng.pick(&[Order::LeftToRight, Order::RightToLeft]);
                specs.push(s);
            }
        }
        let several = w(self, Feature::PhonologyInSeveralStrata) && self.strata.len() > 1;
        if several {
            while specs.len() + meta.len() < self.strata.len() + 1 {
                specs.push(new_spec(Kind::Substitute));
            }
            for spec in specs.iter_mut().skip(1) {
                spec.free = true;
            }
            if self.private_row_shape() {
                // Make a private voiced fricative before the interior rule and respell it to `s` afterward.
                specs[0].free = true;
                let last = self.strata.len() - 1;
                specs[last].respell = true;
            }
        }
        let total = specs.len() + meta.len();
        for i in 0..total {
            let stratum = if self.wants(Feature::CliticsLayout) {
                if i == 0 {
                    0
                } else {
                    self.rng.below(self.strata.len() - 1)
                }
            } else if self.private_row_shape() && i < specs.len() {
                // Keep Stop->Fric before stratum 1's interior rule and respelling in the last stratum.
                if specs[i].respell {
                    self.strata.len() - 1
                } else {
                    0
                }
            } else if several {
                i % self.strata.len()
            } else {
                0
            };
            if i < specs.len() {
                self.phon_rule(&specs[i], stratum);
            } else {
                self.metathesis(stratum, meta[i - specs.len()], false);
            }
        }
        if several {
            self.features.insert(Feature::PhonologyInSeveralStrata);
        }
    }

    fn entries(&mut self) {
        let private_row = self.private_row_shape() && self.alpha.kind_roots.is_empty();
        let n_roots = if private_row {
            0
        } else if self.alpha.kind_roots.is_empty() {
            self.rng.range(3, 5)
        } else {
            0
        };
        let mut shapes: Vec<Vec<String>> = Vec::new();
        for _ in 0..n_roots {
            let pattern = *self.rng.pick(&["CV", "CVC", "VC", "CVCV", "VCV", "CCV"]);
            let mut units = Vec::new();
            for ch in pattern.chars() {
                let pool = if ch == 'C' {
                    self.alpha.consonants()
                } else {
                    self.alpha.vowels()
                };
                let idx = *self.rng.pick(&pool);
                units.push(self.alpha.segs[idx].spelled().to_string());
            }
            shapes.push(units);
        }
        shapes.extend(self.alpha.kind_roots.clone());
        if private_row {
            // Only roots whose stop becomes a row no segment has, so every word reaches the interior rule through it.
            let voiced = self.alpha.segs[members(&self.alpha, Role::Voiced)[0]]
                .spelled()
                .to_string();
            let vowel = self.alpha.segs[self.alpha.vowels()[0]]
                .spelled()
                .to_string();
            shapes.push(vec![voiced.clone(), vowel.clone(), voiced.clone()]);
            shapes.push(vec![voiced.clone(), vowel.clone()]);
            shapes.push(vec![vowel, voiced]);
        }
        if self.wants(Feature::RewriteDelete) && self.alpha.kind_roots.is_empty() {
            // Target runs `x y^n` in both orientations: a deletion must see the edited string.
            let c = self.alpha.consonants();
            let v = self.alpha.vowels();
            for orient in [false, true] {
                let n = self.rng.range(2, 4);
                let ci = *self.rng.pick(&c);
                let vi = *self.rng.pick(&v);
                let run: Vec<String> = (0..n)
                    .map(|_| self.alpha.segs[ci].spelled().to_string())
                    .collect();
                let x = self.alpha.segs[vi].spelled().to_string();
                shapes.push(if orient {
                    run.into_iter().chain([x]).collect()
                } else {
                    std::iter::once(x).chain(run).collect()
                });
            }
        }
        if self.wants(Feature::FocusMultiToken)
            && !self.plan.seed.is_multiple_of(4)
            && self.alpha.kind_roots.is_empty()
        {
            // A vowel, a consonant and two vowels: the multi-token deletion's consonant-vowel focus meets either anchor.
            let c = *self.rng.pick(&self.alpha.consonants());
            let v = self.alpha.vowels();
            let (v1, v2) = (*self.rng.pick(&v), *self.rng.pick(&v));
            let sp = |i: usize| self.alpha.segs[i].spelled().to_string();
            shapes.push(vec![sp(v1), sp(c), sp(v2), sp(v1)]);
        }
        if self.plan.refusal == Some(Refusal::OverlappingSimultaneousFocus) {
            let stop = self.alpha.segs[members(&self.alpha, Role::Stop)[0]]
                .spelled()
                .to_string();
            shapes.push(vec![stop.clone(), stop.clone(), stop]);
        }
        shapes.sort();
        shapes.dedup();
        let upper = self.wants(Feature::RootsInUpperStrata) && self.strata.len() > 1;
        for (i, units) in shapes.iter().enumerate() {
            let id = self.next("e");
            let stratum = if upper && i % 2 == 1 { 1 } else { 0 };
            let mut attrs = String::new();
            let mut extra = String::new();
            let mut allos = vec![units.concat()];
            if self.plan.refusal == Some(Refusal::RootClassNode) && i == 0 {
                allos[0].push_str("[Any]");
            }
            if self.plan.refusal == Some(Refusal::BlockableFamily) && i < 2 {
                attrs.push_str(" family=\"famA\"");
                self.need_family = true;
            }
            if self.wants(Feature::DropMprFeatures) && i % 2 == 0 {
                attrs.push_str(" ruleFeatures=\"mprA\"");
                self.need_mpr = true;
            }
            if self.wants(Feature::DropSyntacticFeatures) && i == 0 {
                extra.push_str("<AssignedHeadFeatures><FeatureValue feature=\"featT\" symbolValues=\"symT1\" /></AssignedHeadFeatures>");
                self.need_head_feat = true;
            }
            let two = (self.wants(Feature::CompoundTwoAllomorphs) && i == 0)
                || (self.wants(Feature::DropEnvironments) && i == 0);
            if two {
                let alt = format!(
                    "{}{}",
                    units.concat(),
                    self.alpha.segs[self.alpha.vowels()[0]].spelled()
                );
                allos.push(alt);
                if self.wants(Feature::CompoundTwoAllomorphs) {
                    self.features.insert(Feature::CompoundTwoAllomorphs);
                }
            }
            let mut allo_xml = String::new();
            for (k, shape) in allos.iter().enumerate() {
                let aid = format!("{id}a{k}");
                let mut a_attrs = String::new();
                let mut a_extra = String::new();
                if self.wants(Feature::DropStemNames) && i % 2 == 0 {
                    a_attrs.push_str(" stemName=\"snA\"");
                    self.need_stem_name = true;
                }
                if self.wants(Feature::DropEnvironments) && allos.len() == 2 {
                    let c = self.class(Role::Cons, &mut Vec::new());
                    let nc = if k == 0 { c } else { "ncV".to_string() };
                    a_extra = format!(
                        "<RequiredEnvironments><Environment><RightEnvironment><PhoneticTemplate><PhoneticSequence>{}\
                         </PhoneticSequence></PhoneticTemplate></RightEnvironment></Environment></RequiredEnvironments>",
                        sc(&nc)
                    );
                    self.features.insert(Feature::DropEnvironments);
                }
                allo_xml.push_str(&format!(
                    "<Allomorph id=\"{aid}\"{a_attrs}><PhoneticShape>{shape}</PhoneticShape>{a_extra}</Allomorph>"
                ));
            }
            let entry = format!(
                "\n          <LexicalEntry id=\"{id}\" partOfSpeech=\"{POS}\"{attrs}><Allomorphs>{allo_xml}</Allomorphs>{extra}\
                 <MorphemeId>R{id}</MorphemeId></LexicalEntry>"
            );
            self.strata[stratum].entries.push_str(&entry);
            if upper && stratum == 1 {
                self.tag(&id, &[Feature::RootsInUpperStrata]);
            }
            self.roots.push(id);
            let letters = units.len();
            self.stats.alphabet_letters = self.alpha.segs.len();
            let _ = letters;
        }
    }

    fn morphology(&mut self) {
        let last = self.strata.len() - 1;
        let pick = |b: &mut Self| {
            if b.wants(Feature::CliticsLayout) {
                last
            } else {
                b.pick_stratum()
            }
        };
        let simple: [(Feature, Shape); 20] = [
            (Feature::Suffix, Shape::Suffix),
            (Feature::Prefix, Shape::Prefix),
            (Feature::Circumfix, Shape::Circumfix),
            (Feature::Infix, Shape::Infix),
            (Feature::BoundedTruncation, Shape::Truncation),
            (Feature::Modify, Shape::Modify),
            (Feature::InsertContext, Shape::InsertContext),
            (Feature::PartialReduplication, Shape::PartialRedup),
            (Feature::FullReduplication, Shape::FullRedup),
            (Feature::RedupBetween, Shape::RedupBetween),
            (Feature::RedupBeforeSource, Shape::RedupBeforeSource),
            (Feature::RedupInInteriorRule, Shape::RedupInInteriorRule),
            (Feature::RedupModify, Shape::RedupModify),
            (Feature::ModifyLast, Shape::ModifyLast),
            (Feature::Reordering, Shape::Reorder),
            (Feature::BoundaryAtJunction, Shape::BoundarySuffix),
            (Feature::BoundaryInRuleContext, Shape::BoundarySuffix),
            (Feature::BoundaryInAffixInsert, Shape::BoundaryInsert),
            (Feature::TwoDerivationsOneIdentity, Shape::DoubleDerivation),
            (Feature::MaxAppsTwo, Shape::MaxAppsSuffix),
        ];
        for (f, shape) in simple {
            if self.wants(f) {
                let interior = matches!(
                    f,
                    Feature::Infix
                        | Feature::BoundedTruncation
                        | Feature::Reordering
                        | Feature::RedupBetween
                        | Feature::RedupBeforeSource
                        | Feature::RedupInInteriorRule
                        | Feature::RedupModify
                        | Feature::ModifyLast
                );
                let s = if interior && self.private_row_shape() {
                    1
                } else {
                    pick(self)
                };
                self.affix(shape, s, true);
            }
        }
        // Reduplications in prefix and suffix position, then plain affixes declared after them.
        let redup_stratum = if self.wants(Feature::PartialReduplication)
            || self.wants(Feature::FullReduplication)
        {
            let s = pick(self);
            if self.wants(Feature::PartialReduplication) {
                self.affix(Shape::PartialRedupSuffix, s, true);
            }
            if self.wants(Feature::FullReduplication) {
                self.affix(Shape::FullRedupInsert, s, true);
                self.affix(Shape::FullRedupAffix, s, true);
            }
            Some(s)
        } else {
            None
        };
        if let Some(s) = redup_stratum {
            self.affix(Shape::Suffix, s, true);
            self.affix(Shape::Prefix, s, true);
        }
        if self.wants(Feature::NullAffix) || self.wants(Feature::TwoNullAffixesOneZone) {
            let s = pick(self);
            self.affix(Shape::Null, s, true);
            if self.wants(Feature::TwoNullAffixesOneZone) {
                self.tag_last_rule(Feature::TwoNullAffixesOneZone);
                self.affix(Shape::Null, s, true);
                self.tag_last_rule(Feature::TwoNullAffixesOneZone);
            }
        }
        if self.wants(Feature::SurfaceTransparentInterior) {
            let s = pick(self);
            let count = if self.plan.wide { 4 } else { 2 };
            for _ in 0..count {
                self.affix(Shape::Transparent, s, true);
            }
        }
        if self.wants(Feature::DropEnvironments) {
            let s = pick(self);
            self.affix(Shape::EnvSuffix, s, true);
        }
        if self.wants(Feature::DropStemNames) {
            let s = pick(self);
            self.affix(Shape::StemNameSuffix, s, true);
        }
        if self.wants(Feature::DropSyntacticFeatures) {
            let s = pick(self);
            self.affix(Shape::SyntacticSuffix(true), s, true);
            self.affix(Shape::SyntacticSuffix(false), s, true);
        }
        if self.wants(Feature::DropMprFeatures) {
            let s = pick(self);
            self.affix(Shape::MprSuffix, s, true);
        }
        if self.wants(Feature::RealizationalInRuleList) {
            let s = pick(self);
            self.affix(Shape::RealizationalList, s, true);
        }
        let optional = self.wants(Feature::TemplateOptionalSlot);
        let required = self.wants(Feature::TemplateRequiredSlot);
        let in_slot_realizational = self.wants(Feature::RealizationalRule);
        if optional || required || in_slot_realizational {
            let s = pick(self);
            let mut slots = String::new();
            if optional {
                let (id, _) = self.affix(Shape::Suffix, s, false);
                self.tag_last_rule(Feature::TemplateOptionalSlot);
                slots.push_str(&format!(
                    "<Slot optional=\"true\" morphologicalRules=\"{id}\"><Name>opt</Name></Slot>"
                ));
            }
            if required {
                let (id, _) = self.affix(Shape::Prefix, s, false);
                self.tag_last_rule(Feature::TemplateRequiredSlot);
                slots.push_str(&format!(
                    "<Slot morphologicalRules=\"{id}\"><Name>req</Name></Slot>"
                ));
            }
            if in_slot_realizational {
                let (id, _) = self.affix(Shape::Realizational, s, false);
                slots.push_str(&format!(
                    "<Slot optional=\"true\" morphologicalRules=\"{id}\"><Name>real</Name></Slot>"
                ));
            }
            self.strata[s].templates.push_str(&format!(
                "<AffixTemplate><Name>t{}</Name>{slots}</AffixTemplate>",
                self.n
            ));
        }
        if self.wants(Feature::TemplateSeveralSlots)
            || self.wants(Feature::TemplateNonFinal)
            || self.wants(Feature::AlwaysEnforceFinalTemplates)
        {
            let s = pick(self);
            self.several_slot_templates(s);
        }
        if self.wants(Feature::BlockCompounding) || self.wants(Feature::CompoundTwoAllomorphs) {
            self.compounding(false);
        }
    }

    // Two templates of one stratum: three slots (the middle one holds two rules), and one slot reusing two of those rules.
    fn several_slot_templates(&mut self, s: usize) {
        let all: Vec<Feature> = [
            Feature::TemplateSeveralSlots,
            Feature::TemplateNonFinal,
            Feature::AlwaysEnforceFinalTemplates,
        ]
        .into_iter()
        .filter(|f| self.wants(*f))
        .collect();
        let rule = |me: &mut Self, shape, in_list| {
            let (id, _) = me.affix(shape, s, in_list);
            let last = me.rules.last().map(|r| r.id.clone()).unwrap();
            for &f in &all {
                me.tag(&last, &[f]);
                me.tag(&format!("M{last}"), &[f]);
                me.rules.last_mut().unwrap().features.push(f);
            }
            id
        };
        let a = rule(self, Shape::Suffix, false);
        let b = rule(self, Shape::Prefix, false);
        let c = rule(self, Shape::Suffix, false);
        let d = rule(self, Shape::Suffix, false);
        if self.wants(Feature::TemplateNonFinal) {
            // A rule listed in the stratum may follow a non-final template.
            rule(self, Shape::Suffix, true);
        }
        let fin = if self.wants(Feature::TemplateNonFinal) {
            " final=\"false\""
        } else {
            ""
        };
        let opt2 = if self.rng.chance(50) {
            " optional=\"true\""
        } else {
            ""
        };
        self.strata[s].templates.push_str(&format!(
            "<AffixTemplate{fin}><Name>ts{n}</Name>\
             <Slot optional=\"true\" morphologicalRules=\"{a}\"><Name>s1</Name></Slot>\
             <Slot{opt2} morphologicalRules=\"{b} {c}\"><Name>s2</Name></Slot>\
             <Slot optional=\"true\" morphologicalRules=\"{d}\"><Name>s3</Name></Slot>\
             </AffixTemplate>\
             <AffixTemplate{fin}><Name>tu{n}</Name>\
             <Slot morphologicalRules=\"{c} {d}\"><Name>u1</Name></Slot></AffixTemplate>",
            n = self.n
        ));
    }

    fn tag_last_rule(&mut self, f: Feature) {
        let id = self.rules.last().map(|r| r.id.clone()).unwrap();
        self.tag(&id, &[f]);
        self.tag(&format!("M{id}"), &[f]);
        self.rules.last_mut().unwrap().features.push(f);
    }

    fn compounding(&mut self, edit_stem: bool) {
        let id = self.next("cr");
        let subrules = if edit_stem || !self.rng.chance(35) {
            1
        } else {
            2
        };
        let mut xml = String::new();
        for k in 0..subrules {
            let (h, n) = (self.next("h"), self.next("n"));
            let modify = if edit_stem {
                format!(
                    "<ModifyFromInput index=\"{h}\">{}</ModifyFromInput>",
                    sc("sV")
                )
            } else {
                copy(&h)
            };
            // Subrule 0 stays head-first; later ones vary order and inserts.
            let nh_first = k > 0 && self.rng.chance(60);
            let (lead, trail) = if k > 0 && self.rng.chance(40) {
                (ins(&self.text(1)), ins(&self.text(1)))
            } else {
                (String::new(), String::new())
            };
            let body = if nh_first {
                format!("{lead}{}{}{modify}{trail}", copy(&n), ins("+"))
            } else {
                format!("{lead}{modify}{}{}{trail}", ins("+"), copy(&n))
            };
            xml.push_str(&format!(
                "<CompoundingSubrule>\
                 <HeadMorphologicalInput>{}</HeadMorphologicalInput><NonHeadMorphologicalInput>{}</NonHeadMorphologicalInput>\
                 <MorphologicalOutput>{body}</MorphologicalOutput></CompoundingSubrule>",
                seq_any(&h, 1),
                seq_any(&n, 1),
            ));
        }
        let apps = if !edit_stem && self.rng.chance(50) {
            2
        } else {
            1
        };
        self.strata[0].rule_defs.push_str(&format!(
            "\n          <CompoundingRule id=\"{id}\" blockable=\"false\" multipleApplication=\"{apps}\" headPartsOfSpeech=\"{POS}\" nonHeadPartsOfSpeech=\"{POS}\">\
             <Name>{id}</Name><CompoundingSubrules>{xml}</CompoundingSubrules></CompoundingRule>",
        ));
        self.strata[0].rule_ids.push(id.clone());
        let mut feats = vec![Feature::BlockCompounding];
        if self.wants(Feature::CompoundTwoAllomorphs) {
            feats.push(Feature::CompoundTwoAllomorphs);
        }
        self.tag(&id, &feats);
        self.rules.push(RuleInfo {
            id,
            kind: RuleKind::Compounding,
            features: feats,
        });
    }
}

fn classes_xml(alpha: &Alphabet, table: &str, featured: bool) -> String {
    let mut xml = String::from(
        "\n      <FeatureNaturalClass id=\"ncAny\"><Name>Any</Name></FeatureNaturalClass>",
    );
    let value = |f: usize, plus: bool| {
        let id = FEATURES[f].1;
        format!(
            "<FeatureValue feature=\"{id}\" symbolValues=\"{id}{}\" />",
            if plus { "P" } else { "M" }
        )
    };
    if featured {
        let defs: [(&str, Vec<String>); 9] = [
            ("ncC", vec![value(0, true)]),
            ("ncV", vec![value(0, false)]),
            ("ncStop", vec![value(0, true), value(2, false)]),
            ("ncFric", vec![value(0, true), value(2, true)]),
            ("ncVoiced", vec![value(0, true), value(1, true)]),
            (
                "ncVoicedFric",
                vec![value(0, true), value(1, true), value(2, true)],
            ),
            (
                "ncVoicelessFric",
                vec![value(0, true), value(1, false), value(2, true)],
            ),
            ("ncBack", vec![value(3, true)]),
            ("ncFront", vec![value(3, false)]),
        ];
        for (id, values) in defs {
            xml.push_str(&format!(
                "\n      <FeatureNaturalClass id=\"{id}\"><Name>{id}</Name>{}</FeatureNaturalClass>",
                values.concat()
            ));
        }
    }
    for role in [
        Role::Cons,
        Role::Vowel,
        Role::Stop,
        Role::Fric,
        Role::Voiced,
        Role::BackVowel,
        Role::FrontVowel,
    ] {
        let segs: String = members(alpha, role)
            .into_iter()
            .map(|i| format!("<Segment segment=\"{}\" />", alpha.seg_id(i, table)))
            .collect();
        let id = nc_id(role, true);
        xml.push_str(&format!(
            "\n      <SegmentNaturalClass id=\"{id}\"><Name>{id}</Name>{segs}</SegmentNaturalClass>"
        ));
    }
    xml
}

pub fn generate(plan: &Plan) -> Generated {
    let alpha = match plan.alphabet {
        AlphabetKind::Small => Alphabet::small(),
        AlphabetKind::Large => Alphabet::large(),
        AlphabetKind::SpellerKinds => Alphabet::speller_kinds(),
    };
    let featured = plan.refusal != Some(Refusal::ClassModifyWithoutFeatureLanes);
    let two_tables = plan.refusal == Some(Refusal::TwoCharacterTables);
    let wants = |f: Feature| plan.features.contains(&f);
    let n_strata = if two_tables {
        2
    } else if wants(Feature::MultipleStrata)
        || wants(Feature::CliticsLayout)
        || wants(Feature::RootsInUpperStrata)
        || wants(Feature::PhonologyInSeveralStrata)
    {
        2 + (plan.seed as usize % 2)
    } else {
        1
    };
    let mut b = Builder {
        plan,
        rng: Rng::new(plan.seed),
        alpha,
        featured,
        n: 0,
        strata: Vec::new(),
        phon_defs: String::new(),
        tags: BTreeMap::new(),
        rules: Vec::new(),
        features: FeatureSet::new(),
        roots: Vec::new(),
        stats: ShapeStats::default(),
        table: "t1".into(),
        need_mpr: false,
        need_stem_name: false,
        need_head_feat: false,
        need_family: false,
        mpr_gate: None,
        real_texts: Vec::new(),
    };
    for i in 0..n_strata {
        let order = match (
            wants(Feature::LinearStratum),
            wants(Feature::UnorderedStratum),
        ) {
            (true, false) => "linear",
            (false, true) => "unordered",
            (true, true) => {
                if i % 2 == 0 {
                    "linear"
                } else {
                    "unordered"
                }
            }
            (false, false) => {
                if b.rng.chance(50) {
                    "linear"
                } else {
                    "unordered"
                }
            }
        };
        b.strata.push(Stratum {
            table: if two_tables && i == 1 {
                "t2".into()
            } else {
                "t1".into()
            },
            order,
            all_ids: Vec::new(),
            rule_defs: String::new(),
            rule_ids: Vec::new(),
            phon_ids: Vec::new(),
            templates: String::new(),
            entries: String::new(),
            interior: 0,
        });
    }
    b.entries();
    let phon_wanted = Feature::ALL
        .iter()
        .any(|f| f.is_phonological() && plan.features.contains(f));
    match plan.refusal {
        None => {
            b.morphology();
            if phon_wanted {
                b.phonology();
            }
        }
        Some(Refusal::BlockableFamily)
        | Some(Refusal::SuppliedRoots)
        | Some(Refusal::RootClassNode)
        | Some(Refusal::TwoCharacterTables) => {
            for s in 0..n_strata {
                b.affix(Shape::Suffix, s, true);
            }
        }
        Some(Refusal::StemEditingCompounding) => b.compounding(true),
        Some(Refusal::MetathesisMiddleNode) => {
            b.affix(Shape::Suffix, 0, true);
            b.metathesis(0, false, true);
        }
        Some(Refusal::OverlappingSimultaneousFocus) => {
            b.affix(Shape::Suffix, 0, true);
            let spec = PhonSpec {
                kind: Kind::Substitute,
                order: Order::Simultaneous,
                focus: Focus::Overlapping,
                anchor: None,
                alpha: AlphaUse::None,
                boundary_ctx: false,
                free: false,
                opaque: false,
                respell: false,
                overlap: false,
            };
            b.phon_rule(&spec, 0);
        }
        Some(Refusal::ClassModifyWithoutFeatureLanes) => {
            b.affix(Shape::Modify, 0, true);
        }
        Some(Refusal::UnboundedTruncation) => {
            b.affix(Shape::UnboundedTruncation, 0, true);
        }
    }
    if plan.refusal.is_none() && b.rules.is_empty() {
        let s = if wants(Feature::CliticsLayout) {
            n_strata - 1
        } else {
            0
        };
        b.affix(Shape::Suffix, s, true);
    }
    for si in 0..b.strata.len() {
        let order_feature = if b.strata[si].order == "linear" {
            Feature::LinearStratum
        } else {
            Feature::UnorderedStratum
        };
        let ids = b.strata[si].all_ids.clone();
        for id in ids {
            let mut feats = vec![order_feature];
            if n_strata > 1 {
                feats.push(Feature::MultipleStrata);
                if wants(Feature::CliticsLayout) && si == n_strata - 1 {
                    feats.push(Feature::CliticsLayout);
                }
            }
            b.tag(&id, &feats);
            b.tag(&format!("M{id}"), &feats);
            for r in b.rules.iter_mut().filter(|r| r.id == id) {
                r.features.extend(feats.iter().copied());
            }
        }
    }
    if wants(Feature::PhonologyInSeveralStrata) && n_strata > 1 {
        for si in 1..n_strata {
            for id in b.strata[si].phon_ids.clone() {
                b.tag(&id, &[Feature::PhonologyInSeveralStrata]);
            }
        }
    }
    if wants(Feature::CliticsLayout) && n_strata > 1 {
        b.features.insert(Feature::CliticsLayout);
    }
    if wants(Feature::RootsInUpperStrata) && n_strata > 1 {
        b.features.insert(Feature::RootsInUpperStrata);
    }
    b.stats.strata = n_strata;
    b.stats.alphabet_letters = b.alpha.segs.len();
    b.stats.max_interior_rules_per_stratum = b.strata.iter().map(|s| s.interior).max().unwrap_or(0);
    let inbound = !plan.wide
        && b.stats.alphabet_letters <= width::MAX_ALPHABET
        && b.stats.max_interior_rules_per_stratum <= width::MAX_INTERIOR_RULES_PER_STRATUM
        && b.stats.phonological_rules <= width::MAX_PHONOLOGICAL_RULES
        && b.stats.max_rule_automaton_states <= width::MAX_RULE_AUTOMATON_STATES;

    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<HermitCrabInput>\n  <Language>\n",
    );
    xml.push_str(&format!(
        "    <Name>fuzz{}</Name>\n    <PartsOfSpeech><PartOfSpeech id=\"{POS}\"><Name>v</Name></PartOfSpeech></PartsOfSpeech>",
        plan.seed
    ));
    if featured {
        xml.push_str(&b.alpha.feature_system_xml());
    }
    if b.need_head_feat {
        xml.push_str(
            "\n    <HeadFeatures><SymbolicFeature id=\"featT\"><Name>t</Name><Symbols>\
             <Symbol id=\"symT1\">t1</Symbol><Symbol id=\"symT2\">t2</Symbol></Symbols></SymbolicFeature></HeadFeatures>",
        );
    }
    if b.need_mpr {
        xml.push_str(
            "\n    <MorphologicalPhonologicalRuleFeatures><MorphologicalPhonologicalRuleFeature id=\"mprA\">A\
             </MorphologicalPhonologicalRuleFeature></MorphologicalPhonologicalRuleFeatures>",
        );
    }
    if b.need_stem_name {
        xml.push_str(&format!(
            "\n    <StemNames><StemName id=\"snA\" partsOfSpeech=\"{POS}\"><Name>A</Name><Regions><Region></Region></Regions></StemName></StemNames>"
        ));
    }
    let mut alpha_for_table = b.alpha.clone();
    let tables = if featured {
        alpha_for_table.table_xml("t1")
    } else {
        strip_feature_values(&alpha_for_table.table_xml("t1"))
    };
    xml.push_str(&tables);
    if two_tables {
        alpha_for_table.boundary = None;
        xml.push_str(&alpha_for_table.table_xml("t2"));
    }
    xml.push_str("\n    <NaturalClasses>");
    xml.push_str(&classes_xml(&b.alpha, "t1", featured));
    xml.push_str("\n    </NaturalClasses>");
    if b.need_family {
        xml.push_str("\n    <Families><Family id=\"famA\">FamA</Family></Families>");
    }
    xml.push_str(&format!(
        "\n    <PhonologicalRuleDefinitions>{}\n    </PhonologicalRuleDefinitions>\n    <Strata>",
        b.phon_defs
    ));
    for (i, s) in b.strata.iter().enumerate() {
        let morph = if s.rule_ids.is_empty() {
            String::new()
        } else {
            format!(" morphologicalRules=\"{}\"", s.rule_ids.join(" "))
        };
        let phon = if s.phon_ids.is_empty() {
            String::new()
        } else {
            format!(" phonologicalRules=\"{}\"", s.phon_ids.join(" "))
        };
        let templates = if s.templates.is_empty() {
            String::new()
        } else {
            format!("<AffixTemplates>{}</AffixTemplates>", s.templates)
        };
        xml.push_str(&format!(
            "\n      <Stratum characterDefinitionTable=\"{}\" morphologicalRuleOrder=\"{}\"{morph}{phon}><Name>S{i}</Name>\
             <MorphologicalRuleDefinitions>{}</MorphologicalRuleDefinitions>{templates}<LexicalEntries>{}</LexicalEntries></Stratum>",
            s.table, s.order, s.rule_defs, s.entries
        ));
    }
    xml.push_str("\n    </Strata>\n  </Language>\n</HermitCrabInput>\n");

    let mut cfg_rng = Rng::new(plan.seed ^ 0xabcd);
    let morpher = MorpherConfig {
        max_stem_count: if b.features.contains(&Feature::BlockCompounding) {
            cfg_rng.range(2, 4) as u32
        } else if cfg_rng.chance(25) {
            3
        } else {
            2
        },
        merge_equivalent_analyses: !cfg_rng.chance(25),
        always_enforce_final_templates: b.features.contains(&Feature::AlwaysEnforceFinalTemplates),
    };
    let kinds = b.alpha.kinds.clone();
    let features = if plan.refusal.is_some() {
        FeatureSet::new()
    } else {
        b.features.clone()
    };
    Generated {
        plan: plan.clone(),
        xml,
        features,
        refusal: plan.refusal,
        supplied_roots: plan.refusal == Some(Refusal::SuppliedRoots),
        real_suffixes: b.real_texts,
        width: if inbound {
            WidthClass::InBound
        } else {
            WidthClass::Wide
        },
        tags: b.tags,
        rules: b.rules,
        roots: b.roots,
        morpher,
        kinds,
        stats: b.stats,
    }
}

fn strip_feature_values(xml: &str) -> String {
    let mut out = String::new();
    let mut rest = xml;
    while let Some(i) = rest.find("<FeatureValue") {
        out.push_str(&rest[..i]);
        let j = rest[i..]
            .find("/>")
            .map(|k| i + k + 2)
            .unwrap_or(rest.len());
        rest = &rest[j..];
    }
    out.push_str(rest);
    out
}
