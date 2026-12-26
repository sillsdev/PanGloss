//! Every root, class, rule, environment, feature and category query of every admitted conformance grammar, alone: no panic, no lost reading, and decided yes/no floors.

use std::collections::{BTreeMap, BTreeSet};
use std::panic::{catch_unwind, AssertUnwindSafe};

use pg_cascade::budget::Interrupt;
use pg_cascade::query::QueryBase;
use pg_featstruct::{FeatId, FeatureStruct, FeatureValue};
use pg_grammar::model::{
    AffixAllomorphDef, EnvironmentDef, EnvironmentSource, MprId, SynFeatureKind,
};

use super::*;

/// Words read per case, and words with the object asked per query; the whole suite costs minutes of one core.
const CASE_WORDS: usize = 64;
const QUERY_POSITIVES: usize = 8;

/// Ratchet floors: the gate is vacuous if the suite stops being admitted, followed, or decided.
const MIN_QUERIES: u64 = 2800;
const MIN_POSITIVES: u64 = 6500;
const MIN_DECIDED_YES: u64 = 7000;
const MIN_DECIDED_NO: u64 = 2000;
const MIN_ENV_QUERIES: u64 = 30;
const MIN_FEATURE_QUERIES: u64 = 120;
const MIN_CATEGORY_QUERIES: u64 = 450;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum QueryKind {
    Root,
    Rule,
    Class,
    Environment,
    Feature,
    Category,
}

#[derive(Default, Debug)]
struct KindTally {
    queries: u64,
    positives: u64,
    yes: u64,
    no: u64,
    undecided: u64,
    pos_undecided: u64,
}

/// Independent ground truth for one word from plain HermitCrab.
struct CaseWord {
    word: String,
    tokens: Vec<Token>,
    truth: Option<(Truth, Vec<u64>)>,
}

enum Expected {
    Base,
    Env {
        entries: BTreeSet<u32>,
        rules: BTreeSet<u32>,
    },
    Mpr {
        entries: BTreeSet<u32>,
        rules: BTreeSet<u32>,
        phons: BTreeSet<u32>,
    },
    SynFeat {
        entries: BTreeSet<u32>,
        rules: BTreeSet<u32>,
    },
    Category {
        pos_mask: u64,
    },
}

struct QueryCase {
    kind: QueryKind,
    spec: GateSpec,
    expected: Expected,
}

impl QueryCase {
    fn uses(&self, g: &Grammar, cw: &CaseWord) -> bool {
        let Some((truth, pos_masks)) = &cw.truth else {
            return false;
        };
        match &self.expected {
            Expected::Base => truth_of(g, &self.spec, truth),
            Expected::Env { entries, rules } | Expected::SynFeat { entries, rules } => {
                entries.iter().any(|e| truth.roots.contains(e))
                    || rules.iter().any(|r| truth.rules.contains(r))
            }
            Expected::Mpr {
                entries,
                rules,
                phons,
            } => {
                entries.iter().any(|e| truth.roots.contains(e))
                    || rules.iter().any(|r| truth.rules.contains(r))
                    || phons.iter().any(|p| truth.changed.contains(p))
            }
            Expected::Category { pos_mask } => pos_masks.iter().any(|mask| (mask & pos_mask) != 0),
        }
    }
}

fn word_truth(g: &Grammar, morpher: &pg_parse::Morpher, word: &str) -> Option<(Truth, Vec<u64>)> {
    let out = morpher.parse_word_opts(word, &ParseOptions::default());
    if out.invalid_shape || out.timed_out || out.capped || out.word_mem_capped || out.capture_capped
    {
        return None;
    }
    let mut t = Truth::default();
    let mut pos_masks = Vec::new();
    for wa in &out.structured {
        if let Some(FeatureValue::Symbolic(bits)) = wa.syn_fs.get(g.syn_features.pos) {
            if bits.0 != 0 {
                pos_masks.push(bits.0);
            }
        } else if let Some(p) = wa.pos_id.filter(|&p| p < 64) {
            pos_masks.push(1u64 << p);
        }
        let used: BTreeSet<u32> = wa.morpheme_ids.iter().copied().collect();
        let mut stems = 0;
        for (i, e) in g.entries.iter().enumerate() {
            if used.contains(&e.morpheme.0) {
                t.roots.insert(i as u32);
                stems += 1;
            }
        }
        t.compound |= stems >= 2;
        for (i, r) in g.mrules.iter().enumerate() {
            if r.morpheme().is_some_and(|m| used.contains(&m.0)) {
                t.rules.insert(i as u32);
            }
        }
        let sink = TreeTraceSink::new();
        if morpher
            .generate_words_from_analysis_traced(wa, &sink)
            .is_ok()
        {
            for i in 0..sink.len() {
                sink.with_node(TraceHandle::from_index(i as u32), |n| {
                    if n.type_ == TraceType::PhonologicalRuleSynthesis && n.failure_reason.is_none()
                    {
                        if let (TraceSource::PhonRule(p), Some(a), Some(b)) =
                            (n.source, &n.input, &n.output)
                        {
                            if spelled(g, &a.shape) != spelled(g, &b.shape) {
                                t.changed.insert(p.0);
                            }
                        }
                    }
                });
            }
        }
    }
    Some((t, pos_masks))
}

fn env_key(e: &EnvironmentDef) -> Option<&str> {
    e.source
        .as_ref()
        .and_then(|s| s.guid.as_deref().or(s.id.as_deref()))
}

/// Conformance HC XML puts no `id` attribute on `<Environment>` elements; label each distinct shape so `environment` queries can address them without changing parse semantics.
fn label_anonymous_environments(g: &mut Grammar) {
    let mut ids: BTreeMap<(bool, String, String), String> = BTreeMap::new();
    let mut assign = |env: &mut EnvironmentDef| {
        if env_key(env).is_some() {
            return;
        }
        let key = (
            env.require,
            format!("{:?}", env.left),
            format!("{:?}", env.right),
        );
        let next = ids.len();
        let id = ids
            .entry(key)
            .or_insert_with(|| format!("env_gate_{next}"))
            .clone();
        let text = env.source.as_ref().and_then(|s| s.text.clone());
        env.source = Some(EnvironmentSource {
            id: Some(id),
            guid: None,
            text,
        });
    };
    for e in &mut g.entries {
        for a in &mut e.allomorphs {
            for env in &mut a.environments {
                assign(env);
            }
        }
    }
    for r in &mut g.mrules {
        let allos = match r {
            MorphRuleDef::AffixProcess(a) => &mut a.allomorphs,
            MorphRuleDef::Realizational(a) => &mut a.allomorphs,
            MorphRuleDef::Compounding(_) => continue,
        };
        for a in allos {
            for env in &mut a.environments {
                assign(env);
            }
        }
    }
}

fn env_holders(g: &Grammar, id: &str) -> (BTreeSet<u32>, BTreeSet<u32>) {
    let mut entries = BTreeSet::new();
    let mut rules = BTreeSet::new();
    for (i, e) in g.entries.iter().enumerate() {
        if e.allomorphs
            .iter()
            .flat_map(|a| a.environments.iter())
            .any(|env| env_key(env) == Some(id))
        {
            entries.insert(i as u32);
        }
    }
    for (i, r) in g.mrules.iter().enumerate() {
        let Some(allos) = r.affix_allomorphs() else {
            continue;
        };
        if allos.iter().any(|a| {
            a.environments.iter().any(|env| env_key(env) == Some(id))
                || a.env_guids.iter().any(|g| g == id)
        }) {
            rules.insert(i as u32);
        }
    }
    (entries, rules)
}

fn mpr_holders(g: &Grammar, bit: MprId) -> (BTreeSet<u32>, BTreeSet<u32>, BTreeSet<u32>) {
    let mut entries = BTreeSet::new();
    let mut rules = BTreeSet::new();
    let mut phons = BTreeSet::new();
    for (i, e) in g.entries.iter().enumerate() {
        if e.mpr.contains(bit) {
            entries.insert(i as u32);
        }
    }
    let allo_hit = |a: &AffixAllomorphDef| {
        a.required_mpr.contains(bit) || a.excluded_mpr.contains(bit) || a.out_mpr.contains(bit)
    };
    for (i, r) in g.mrules.iter().enumerate() {
        let hit = match r {
            MorphRuleDef::AffixProcess(a) => a.allomorphs.iter().any(allo_hit),
            MorphRuleDef::Realizational(a) => a.allomorphs.iter().any(allo_hit),
            MorphRuleDef::Compounding(c) => {
                c.head_prod_restrictions_mpr.contains(bit)
                    || c.non_head_prod_restrictions_mpr.contains(bit)
                    || c.output_prod_restrictions_mpr.contains(bit)
                    || c.subrules.iter().any(|s| {
                        s.required_mpr.contains(bit)
                            || s.excluded_mpr.contains(bit)
                            || s.out_mpr.contains(bit)
                    })
            }
        };
        if hit {
            rules.insert(i as u32);
        }
    }
    for (i, p) in g.prules.iter().enumerate() {
        if let PhonRuleDef::Rewrite(r) = p {
            if r.subrules
                .iter()
                .any(|s| s.required_mpr.contains(bit) || s.excluded_mpr.contains(bit))
            {
                phons.insert(i as u32);
            }
        }
    }
    (entries, rules, phons)
}

fn fs_mentions(fs: &FeatureStruct, feat: FeatId) -> bool {
    fs.entries().iter().any(|(f, v)| {
        *f == feat
            || match v {
                FeatureValue::Complex(inner) => fs_mentions(inner, feat),
                FeatureValue::Symbolic(_) => false,
            }
    })
}

fn syn_feat_holders(g: &Grammar, feat: FeatId) -> (BTreeSet<u32>, BTreeSet<u32>) {
    let in_fs = |fs| fs_mentions(g.fs_interner.get(fs), feat);
    let stem_names: BTreeSet<u32> = g
        .stem_names
        .iter()
        .enumerate()
        .filter(|(_, s)| s.regions.iter().any(|&r| in_fs(r)))
        .map(|(i, _)| i as u32)
        .collect();
    let mut entries = BTreeSet::new();
    let mut rules = BTreeSet::new();
    for (i, e) in g.entries.iter().enumerate() {
        if in_fs(e.syn_fs)
            || e.allomorphs
                .iter()
                .any(|a| a.stem_name.is_some_and(|s| stem_names.contains(&s.0)))
        {
            entries.insert(i as u32);
        }
    }
    for (i, r) in g.mrules.iter().enumerate() {
        let hit = match r {
            MorphRuleDef::AffixProcess(a) => {
                in_fs(a.required_syn_fs)
                    || in_fs(a.out_syn_fs)
                    || a.obligatory_features.contains(&feat)
                    || a.required_stem_name
                        .is_some_and(|s| stem_names.contains(&s.0))
                    || a.allomorphs.iter().any(|x| in_fs(x.required_syn_fs))
            }
            MorphRuleDef::Realizational(a) => {
                in_fs(a.required_syn_fs)
                    || in_fs(a.real_fs)
                    || a.allomorphs.iter().any(|x| in_fs(x.required_syn_fs))
            }
            MorphRuleDef::Compounding(c) => {
                in_fs(c.head_required_syn_fs)
                    || in_fs(c.non_head_required_syn_fs)
                    || in_fs(c.out_syn_fs)
                    || c.obligatory_features.contains(&feat)
            }
        };
        if hit {
            rules.insert(i as u32);
        }
    }
    (entries, rules)
}

fn categories_for(g: &Grammar) -> Vec<(String, u64)> {
    let pos_info = g.syn_features.pos_info();
    if !pos_info.is_empty() {
        let mut out = Vec::new();
        let mut seen = BTreeSet::new();
        for info in pos_info {
            let key = info.guid.as_deref().unwrap_or(&info.id).to_string();
            if !seen.insert(key.clone()) {
                continue;
            }
            let mut bits = BTreeSet::new();
            for other in pos_info {
                if other.guid.as_deref() == Some(&key) || other.id == key {
                    bits.insert(other.bit);
                }
            }
            loop {
                let before = bits.len();
                for other in pos_info {
                    if other.parent_bit.is_some_and(|pb| bits.contains(&pb)) {
                        bits.insert(other.bit);
                    }
                }
                if bits.len() == before {
                    break;
                }
            }
            let mut mask = 0u64;
            for b in bits {
                if b < 64 {
                    mask |= 1u64 << b;
                }
            }
            if mask != 0 {
                out.push((key, mask));
            }
        }
        return out;
    }
    let Some(pos_feat) = g.syn_features.features.get(g.syn_features.pos.0 as usize) else {
        return Vec::new();
    };
    let SynFeatureKind::Symbolic { symbols, .. } = &pos_feat.kind else {
        return Vec::new();
    };
    symbols
        .iter()
        .enumerate()
        .filter(|(idx, _)| *idx < 64)
        .map(|(idx, (sid, _))| (sid.clone(), 1u64 << idx))
        .collect()
}

fn specs_for(g: &Grammar, words: &[CaseWord]) -> Vec<QueryCase> {
    let mut specs = Vec::new();
    for (i, e) in g.entries.iter().enumerate() {
        let used = |w: &CaseWord| {
            w.truth
                .as_ref()
                .is_some_and(|(t, _)| t.roots.contains(&(i as u32)))
        };
        if words.iter().any(used) {
            specs.push(QueryCase {
                kind: QueryKind::Root,
                spec: GateSpec {
                    name: format!("root {}", e.authored_id),
                    roots: vec![e.authored_id.clone()],
                    ..GateSpec::default()
                },
                expected: Expected::Base,
            });
        }
    }
    for r in &g.mrules {
        if let Some(key) = rule_key(g, r).filter(|k| !k.is_empty()) {
            specs.push(QueryCase {
                kind: QueryKind::Rule,
                spec: GateSpec {
                    name: format!("rule {key}"),
                    rules: vec![key],
                    ..GateSpec::default()
                },
                expected: Expected::Base,
            });
        }
    }
    for c in &g.natural_classes {
        let (e, r, p) = ref_holders(g, "natural-class", &c.xml_id);
        if !(e.is_empty() && r.is_empty() && p.is_empty()) {
            specs.push(QueryCase {
                kind: QueryKind::Class,
                spec: GateSpec {
                    name: format!("class {}", c.xml_id),
                    refs: vec![("natural-class", c.xml_id.clone())],
                    ..GateSpec::default()
                },
                expected: Expected::Base,
            });
        }
    }
    let mut envs = BTreeSet::new();
    for a in g
        .entries
        .iter()
        .flat_map(|e| e.allomorphs.iter().flat_map(|a| a.environments.iter()))
        .chain(
            g.mrules
                .iter()
                .filter_map(|r| r.affix_allomorphs())
                .flatten()
                .flat_map(|a| a.environments.iter()),
        )
    {
        if let Some(key) = env_key(a) {
            envs.insert(key.to_string());
        }
    }
    for a in g
        .mrules
        .iter()
        .filter_map(|r| r.affix_allomorphs())
        .flatten()
    {
        for guid in &a.env_guids {
            envs.insert(guid.clone());
        }
    }
    for id in envs {
        let (entries, rules) = env_holders(g, &id);
        if !(entries.is_empty() && rules.is_empty()) {
            specs.push(QueryCase {
                kind: QueryKind::Environment,
                spec: GateSpec {
                    name: format!("environment {id}"),
                    refs: vec![("environment", id)],
                    ..GateSpec::default()
                },
                expected: Expected::Env { entries, rules },
            });
        }
    }
    for (i, f) in g.mpr_features.iter().enumerate() {
        let Ok(bit) = MprId::try_from(i) else {
            continue;
        };
        let (entries, rules, phons) = mpr_holders(g, bit);
        if !(entries.is_empty() && rules.is_empty() && phons.is_empty()) {
            specs.push(QueryCase {
                kind: QueryKind::Feature,
                spec: GateSpec {
                    name: format!("feature mpr {}", f.xml_id),
                    refs: vec![("feature", f.xml_id.clone())],
                    ..GateSpec::default()
                },
                expected: Expected::Mpr {
                    entries,
                    rules,
                    phons,
                },
            });
        }
    }
    for (i, f) in g.syn_features.features.iter().enumerate() {
        let feat = FeatId(i as u16);
        if feat == g.syn_features.pos {
            continue;
        }
        if matches!(
            &f.kind,
            SynFeatureKind::Symbolic {
                default_symbol: Some(_),
                ..
            }
        ) {
            continue;
        }
        let (entries, rules) = syn_feat_holders(g, feat);
        if !(entries.is_empty() && rules.is_empty()) {
            specs.push(QueryCase {
                kind: QueryKind::Feature,
                spec: GateSpec {
                    name: format!("feature syn {}", f.xml_id),
                    refs: vec![("feature", f.xml_id.clone())],
                    ..GateSpec::default()
                },
                expected: Expected::SynFeat { entries, rules },
            });
        }
    }
    for (id, pos_mask) in categories_for(g) {
        specs.push(QueryCase {
            kind: QueryKind::Category,
            spec: GateSpec {
                name: format!("category {id}"),
                refs: vec![("category", id)],
                ..GateSpec::default()
            },
            expected: Expected::Category { pos_mask },
        });
    }
    specs
}

fn record_answer(answer: QueryAnswer, positive: bool, tally: &mut KindTally) {
    match answer {
        QueryAnswer::Maybe => tally.yes += 1,
        QueryAnswer::No => tally.no += 1,
        QueryAnswer::Undecided(_) => {
            tally.undecided += 1;
            tally.pos_undecided += u64::from(positive);
        }
    }
}

#[test]
fn every_object_query_over_the_conformance_words_answers_and_loses_none() {
    let mut by_kind = [
        KindTally::default(),
        KindTally::default(),
        KindTally::default(),
        KindTally::default(),
        KindTally::default(),
        KindTally::default(),
    ];
    let (mut skipped_refused, mut skipped_undecided) = (0u64, 0u64);
    let (mut panics, mut misses) = (Vec::new(), Vec::new());
    for fixture in pg_conformance_fixtures::discover() {
        let label = fixture.label();
        let listed = fixture.load_words_yaml();
        if listed.expect_crash || listed.morpher.guess_roots == Some(true) {
            continue;
        }
        let Ok(mut loaded) = pg_grammar::load(&fixture.load_grammar_xml()) else {
            continue;
        };
        listed.morpher.apply_to(&mut loaded);
        label_anonymous_environments(&mut loaded);
        let g = std::sync::Arc::new(loaded);
        if !check_all(&g, false).is_empty() {
            continue;
        }
        let mut meter = BuildMeter::default_limits();
        let Ok((layers, _)) = build_cascade(&g, false, &mut meter) else {
            continue;
        };
        let morpher = pg_parse::EngineConfig::cli()
            .with_work_cap(2_000_000)
            .with_word_timeout(Some(std::time::Duration::from_secs(2)))
            .build(g.clone());
        // a word HermitCrab gives up on still has to be answered without a panic
        let words: Vec<CaseWord> = listed
            .words
            .iter()
            .filter(|e| !e.expect_skip)
            .take(CASE_WORDS)
            .filter_map(|e| {
                let tokens = pg_grammar::nfd::nfd(&e.word)
                    .chars()
                    .map(|c| layers.char_ids.get(&c).copied())
                    .collect::<Option<Vec<Token>>>()?;
                let truth = word_truth(&g, &morpher, &e.word);
                Some(CaseWord {
                    word: e.word.clone(),
                    tokens,
                    truth,
                })
            })
            .collect();
        let never = Interrupt::never();
        let base = QueryBase::new(&layers.layers, QueryCaps::default(), &never)
            .expect("a build that is never interrupted");
        for case in specs_for(&g, &words) {
            let resolved = resolve(&g, &layers.phonology, &query_of(&g, &case.spec));
            if resolved.code.is_some() {
                skipped_refused += 1;
                continue;
            }
            if resolved.undecided.is_some() {
                skipped_undecided += 1;
                continue;
            }
            let tally = &mut by_kind[case.kind as usize];
            tally.queries += 1;
            let asked = catch_unwind(AssertUnwindSafe(|| {
                let member = base
                    .build_query(&resolved.mark, &never)
                    .expect("a build that is never interrupted");
                let mut set = base.build_set(vec![member]);
                // the first word reaches the chain's reads even where no word uses the object
                if let Some(first) = words.first() {
                    let answer =
                        set.answer(&first.tokens, |_| true)[0].expect("the one query was asked");
                    record_answer(answer, case.uses(&g, first), tally);
                }
                for cw in words
                    .iter()
                    .filter(|cw| case.uses(&g, cw))
                    .take(QUERY_POSITIVES)
                {
                    tally.positives += 1;
                    let answer =
                        set.answer(&cw.tokens, |_| true)[0].expect("the one query was asked");
                    record_answer(answer, true, tally);
                    if answer == QueryAnswer::No {
                        misses.push(format!("{label} {} {}", case.spec.name, cw.word));
                    }
                }
            }));
            if asked.is_err() {
                panics.push(format!("{label} {}", case.spec.name));
            }
        }
    }
    let queries: u64 = by_kind.iter().map(|t| t.queries).sum();
    let positives: u64 = by_kind.iter().map(|t| t.positives).sum();
    let yes: u64 = by_kind.iter().map(|t| t.yes).sum();
    let no: u64 = by_kind.iter().map(|t| t.no).sum();
    let undecided: u64 = by_kind.iter().map(|t| t.undecided).sum();
    let pos_undecided: u64 = by_kind.iter().map(|t| t.pos_undecided).sum();
    println!(
        "queries {queries} positives {positives} yes {yes} no {no} undecided {undecided} pos_undecided {pos_undecided} skipped_refused {skipped_refused} skipped_undecided {skipped_undecided} panics {} misses {}",
        panics.len(),
        misses.len()
    );
    for (name, t) in [
        ("root", &by_kind[QueryKind::Root as usize]),
        ("rule", &by_kind[QueryKind::Rule as usize]),
        ("class", &by_kind[QueryKind::Class as usize]),
        ("environment", &by_kind[QueryKind::Environment as usize]),
        ("feature", &by_kind[QueryKind::Feature as usize]),
        ("category", &by_kind[QueryKind::Category as usize]),
    ] {
        println!(
            "  {name}: queries {} positives {} yes {} no {} undecided {} pos_undecided {}",
            t.queries, t.positives, t.yes, t.no, t.undecided, t.pos_undecided
        );
    }
    assert!(
        panics.is_empty(),
        "{} queries panicked: {panics:#?}",
        panics.len()
    );
    assert!(
        misses.is_empty(),
        "{} readings lost: {misses:#?}",
        misses.len()
    );
    assert!(
        queries >= MIN_QUERIES && positives >= MIN_POSITIVES,
        "the gate saw too little: {queries} queries, {positives} positives"
    );
    assert!(
        yes >= MIN_DECIDED_YES && no >= MIN_DECIDED_NO,
        "too few decided answers: {yes} yes (floor {MIN_DECIDED_YES}), {no} no (floor {MIN_DECIDED_NO})"
    );
    let env_q = by_kind[QueryKind::Environment as usize].queries;
    let feat_q = by_kind[QueryKind::Feature as usize].queries;
    let cat_q = by_kind[QueryKind::Category as usize].queries;
    assert!(
        env_q >= MIN_ENV_QUERIES && feat_q >= MIN_FEATURE_QUERIES && cat_q >= MIN_CATEGORY_QUERIES,
        "missing query kinds: env {env_q}, feature {feat_q}, category {cat_q}"
    );
    for (name, t) in [
        ("root", &by_kind[QueryKind::Root as usize]),
        ("rule", &by_kind[QueryKind::Rule as usize]),
        ("class", &by_kind[QueryKind::Class as usize]),
        ("environment", &by_kind[QueryKind::Environment as usize]),
        ("feature", &by_kind[QueryKind::Feature as usize]),
        ("category", &by_kind[QueryKind::Category as usize]),
    ] {
        assert!(
            t.yes > 0 && t.no > 0,
            "{name} queries lack decided yes/no answers: yes {}, no {}",
            t.yes,
            t.no
        );
    }
}
