//! The marked screen against plain HermitCrab and against the tag projection of the same layers: 0 misses, equal answers, and every planted defect goes red.

mod cascade_fuzz;

use pg_conformance_fixtures::{CaseRef, SuiteCell};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use cascade_fuzz::alphabet::Alphabet;
use cascade_fuzz::features::Feature;
use cascade_fuzz::gen::{generate, AlphabetKind, Generated, Plan};
use cascade_fuzz::hc;
use pg_cascade::layer::MarkFault;
use pg_cascade::product::{Outcome, Product, ProductScratch, Request};
use pg_cascade::query::with_query_screen_fault;
use pg_cascade::CascadeLayers;
use pg_cascade::{
    BuildMeter, Input, Layer, LayerScratch, MarkSpec, NfaBuilder, NfaLayer, Output, QueryAnswer,
    QueryCaps, Tag, TagKind, Token, WordBudget,
};
use pg_foma::cascade_intersect::query::{
    deletes_with_partial_rules, resolve, QueryObject, QuerySpec, ResolvedQuery,
};
use pg_foma::cascade_intersect::{build_cascade, check_all};
use pg_grammar::model::{Grammar, MorphRuleDef, PhonRuleDef};
use pg_parse::ParseOptions;
use pg_rules::trace::{TraceHandle, TraceSource, TraceType, TreeTraceSink};

/// What a gate query asks, by authored id: the members are ORed. `compound` asks for every compounding rule.
#[derive(Clone, Debug, Default)]
struct GateSpec {
    name: String,
    roots: Vec<String>,
    rules: Vec<String>,
    phon_rules: Vec<String>,
    compound: bool,
    /// Reference objects (`natural-class`, `environment`, `feature`) by kind and authored id.
    refs: Vec<(&'static str, String)>,
}

fn object(kind: &str, id: &str) -> QueryObject {
    QueryObject {
        kind: kind.to_string(),
        id: Some(id.to_string()),
        may_be_absent: false,
    }
}

/// Resolves a gate query through the production resolver (the gate is what proves phonological rules).
fn resolve_gate(
    g: &Grammar,
    phonology: &[pg_cascade::PhonologyLayer],
    spec: &GateSpec,
) -> ResolvedQuery {
    let resolved = resolve(g, phonology, &query_of(g, spec));
    assert!(
        resolved.code.is_none(),
        "{}: refused {:?}: {:?}",
        spec.name,
        resolved.code,
        resolved.members
    );
    resolved
}

fn query_of(g: &Grammar, spec: &GateSpec) -> QuerySpec {
    let mut objects: Vec<QueryObject> = Vec::new();
    objects.extend(spec.roots.iter().map(|id| object("root", id)));
    for id in &spec.rules {
        let compounding = g
            .mrules
            .iter()
            .any(|r| matches!(r, MorphRuleDef::Compounding(c) if c.xml_id == *id));
        objects.push(object(
            if compounding {
                "compound-rule"
            } else {
                "affix"
            },
            id,
        ));
    }
    objects.extend(spec.phon_rules.iter().map(|id| object("phon-rule", id)));
    objects.extend(spec.refs.iter().map(|(kind, id)| object(kind, id)));
    if spec.compound {
        for r in &g.mrules {
            if let MorphRuleDef::Compounding(c) = r {
                objects.push(object("compound-rule", &c.xml_id));
            }
        }
    }
    QuerySpec {
        name: spec.name.clone(),
        objects,
    }
}

/// A tag nothing builds: the reference marks a changed pair with it.
const CHANGED: Tag = Tag(3 << 30 | 1);

fn forms(generated: &Generated) -> Vec<String> {
    let alpha = match generated.plan.alphabet {
        AlphabetKind::Small => Alphabet::small(),
        AlphabetKind::Large => Alphabet::large(),
        AlphabetKind::SpellerKinds => Alphabet::speller_kinds(),
    };
    alpha.segs.iter().flat_map(|s| s.reps.clone()).collect()
}

/// What plain HermitCrab used in some analysis of one word.
#[derive(Default)]
struct Truth {
    roots: BTreeSet<u32>,
    rules: BTreeSet<u32>,
    compound: bool,
    changed: BTreeSet<u32>,
}

struct Corpus {
    seed: u64,
    grammar: &'static std::sync::Arc<Grammar>,
    layers: CascadeLayers,
    /// Complete words HC parsed (or rejected) with their tokens.
    words: Vec<(String, Vec<Token>, Truth)>,
    queries: Vec<GateSpec>,
}

fn rule_key(g: &Grammar, rule: &MorphRuleDef) -> Option<String> {
    match rule {
        MorphRuleDef::Compounding(c) => Some(c.xml_id.clone()),
        other => other
            .morpheme()
            .map(|m| g.morphemes[m.0 as usize].xml_key.clone()),
    }
}

/// What the word reads as on the surface: a segment HermitCrab marks deleted but keeps is not a change the cascade sees.
fn spelled(g: &Grammar, shape: &pg_shape::Shape) -> String {
    let table = &g.char_tables[g.strata.last().unwrap().table.0 as usize];
    pg_rules::surface_probe::render_shape(table, shape).unwrap_or_else(|| format!("{shape:?}"))
}

/// Collects phonological rules that changed a derivation whose final stratum output matches `word` (falls back to all nodes if none matches).
fn collect_changed_for_word(
    g: &Grammar,
    sink: &TreeTraceSink,
    word: &str,
    changed: &mut BTreeSet<u32>,
) {
    let target = pg_grammar::nfd::nfd(word);
    let last_stratum = g.strata.len().checked_sub(1).map(|i| i as u8);
    let mut matched_any = false;
    if let Some(root) = sink.root() {
        walk_changed_for_word(
            g,
            sink,
            root,
            &target,
            last_stratum,
            &[],
            &mut matched_any,
            changed,
        );
    }
    if !matched_any {
        for i in 0..sink.len() {
            sink.with_node(TraceHandle::from_index(i as u32), |n| {
                if n.type_ == TraceType::PhonologicalRuleSynthesis && n.failure_reason.is_none() {
                    if let (TraceSource::PhonRule(p), Some(a), Some(b)) =
                        (n.source, &n.input, &n.output)
                    {
                        if spelled(g, &a.shape) != spelled(g, &b.shape) {
                            changed.insert(p.0);
                        }
                    }
                }
            });
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn walk_changed_for_word(
    g: &Grammar,
    sink: &TreeTraceSink,
    node: TraceHandle,
    target: &str,
    last_stratum: Option<u8>,
    ancestor_changed: &[u32],
    matched_any: &mut bool,
    changed: &mut BTreeSet<u32>,
) {
    let children = sink.with_node(node, |n| n.children.clone());
    let mut local: Vec<u32> = ancestor_changed.to_vec();
    let mut stratum_marks: std::collections::BTreeMap<u8, usize> =
        std::collections::BTreeMap::new();
    for child in children {
        let (ck, csrc, cfail, cin, cout, has_children) = sink.with_node(child, |n| {
            (
                n.type_,
                n.source,
                n.failure_reason,
                n.input.as_ref().map(|w| spelled(g, &w.shape)),
                n.output.as_ref().map(|w| spelled(g, &w.shape)),
                !n.children.is_empty(),
            )
        });
        match (ck, csrc, cfail) {
            (TraceType::StratumSynthesisInput, TraceSource::Stratum(s), _) => {
                if let Some(&prev) = stratum_marks.get(&s.0) {
                    local.truncate(prev);
                    stratum_marks.retain(|&k, _| k <= s.0);
                } else {
                    stratum_marks.insert(s.0, local.len());
                }
            }
            (TraceType::PhonologicalRuleSynthesis, TraceSource::PhonRule(p), None) => {
                if let (Some(a), Some(b)) = (cin, cout) {
                    if a != b {
                        local.push(p.0);
                    }
                }
            }
            (TraceType::StratumSynthesisOutput, TraceSource::Stratum(s), None) => {
                if Some(s.0) == last_stratum {
                    if let Some(out) = cout {
                        if pg_grammar::nfd::nfd(&out) == target {
                            *matched_any = true;
                            changed.extend(local.iter().copied());
                        }
                    }
                }
            }
            _ if has_children => {
                walk_changed_for_word(
                    g,
                    sink,
                    child,
                    target,
                    last_stratum,
                    &local,
                    matched_any,
                    changed,
                );
            }
            _ => {}
        }
    }
}

fn hc_truth(g: &Grammar, morpher: &pg_parse::Morpher, word: &str, trace: bool) -> Option<Truth> {
    let out = morpher.parse_word_opts(word, &ParseOptions::default());
    if out.invalid_shape || out.timed_out || out.capped || out.word_mem_capped || out.capture_capped
    {
        return None;
    }
    let mut t = Truth::default();
    for wa in &out.structured {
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
        if trace {
            let sink = TreeTraceSink::new();
            if morpher
                .generate_words_from_analysis_traced(wa, &sink)
                .is_ok()
            {
                collect_changed_for_word(g, &sink, word, &mut t.changed);
            }
        }
    }
    Some(t)
}

fn queries_for(
    g: &Grammar,
    layers: &CascadeLayers,
    words: &[(String, Vec<Token>, Truth)],
) -> Vec<GateSpec> {
    let mut used_roots: BTreeMap<u32, usize> = BTreeMap::new();
    let mut used_rules: BTreeMap<u32, usize> = BTreeMap::new();
    for (_, _, t) in words {
        for &r in &t.roots {
            *used_roots.entry(r).or_default() += 1;
        }
        for &r in &t.rules {
            *used_rules.entry(r).or_default() += 1;
        }
    }
    let ranked = |m: &BTreeMap<u32, usize>| {
        let mut v: Vec<u32> = m.keys().copied().collect();
        v.sort_by_key(|k| std::cmp::Reverse(m[k]));
        v
    };
    let mut roots: Vec<u32> = ranked(&used_roots).into_iter().take(3).collect();
    if let Some(unused) = (0..g.entries.len() as u32).find(|e| !used_roots.contains_key(e)) {
        roots.push(unused);
    }
    let mut rules: Vec<u32> = ranked(&used_rules)
        .into_iter()
        .filter(|r| rule_key(g, &g.mrules[*r as usize]).is_some_and(|k| !k.is_empty()))
        .take(3)
        .collect();
    if let Some(unused) = (0..g.mrules.len() as u32).find(|r| {
        !used_rules.contains_key(r)
            && rule_key(g, &g.mrules[*r as usize]).is_some_and(|k| !k.is_empty())
    }) {
        rules.push(unused);
    }
    let entry_id = |e: u32| g.entries[e as usize].authored_id.clone();
    let key = |r: u32| rule_key(g, &g.mrules[r as usize]).unwrap();
    let mut out = Vec::new();
    for &e in &roots {
        out.push(GateSpec {
            name: format!("root {e}"),
            roots: vec![entry_id(e)],
            ..GateSpec::default()
        });
    }
    for &r in &rules {
        out.push(GateSpec {
            name: format!("rule {r}"),
            rules: vec![key(r)],
            ..GateSpec::default()
        });
    }
    if roots.len() >= 2 && !rules.is_empty() {
        out.push(GateSpec {
            name: "or set".into(),
            roots: roots.iter().take(2).map(|&e| entry_id(e)).collect(),
            rules: vec![key(rules[0])],
            ..GateSpec::default()
        });
    }
    out.push(GateSpec {
        name: "compound".into(),
        compound: true,
        ..GateSpec::default()
    });
    for c in &g.natural_classes {
        let (e, r, p) = ref_holders(g, "natural-class", &c.xml_id);
        if !(e.is_empty() && r.is_empty() && p.is_empty()) {
            out.push(GateSpec {
                name: format!("class {}", c.xml_id),
                refs: vec![("natural-class", c.xml_id.clone())],
                ..GateSpec::default()
            });
        }
    }
    for (i, f) in g.mpr_features.iter().enumerate() {
        let (e, r, p) = ref_holders(g, "feature", &f.xml_id);
        if !(e.is_empty() && r.is_empty() && p.is_empty()) {
            // a feature whose only holder is a phonological subrule: the marked phon layer alone must carry it
            let name = if e.is_empty() && r.is_empty() {
                format!("feature phon {i}")
            } else {
                format!("feature {i}")
            };
            out.push(GateSpec {
                name,
                refs: vec![("feature", f.xml_id.clone())],
                ..GateSpec::default()
            });
        }
    }
    let mut envs: BTreeSet<String> = BTreeSet::new();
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
        if let Some(id) = a.source.as_ref().and_then(|s| s.id.clone()) {
            envs.insert(id);
        }
    }
    for id in envs {
        out.push(GateSpec {
            name: format!("environment {id}"),
            refs: vec![("environment", id)],
            ..GateSpec::default()
        });
    }
    for p in &layers.phonology {
        let PhonRuleDef::Rewrite(r) = &g.prules[p.rule.0 as usize] else {
            continue;
        };
        out.push(GateSpec {
            name: format!("phon {}", r.xml_id),
            phon_rules: vec![r.xml_id.clone()],
            ..GateSpec::default()
        });
    }
    out
}

fn truth_of(g: &Grammar, spec: &GateSpec, t: &Truth) -> bool {
    let root_hit = spec.roots.iter().any(|id| {
        g.entries
            .iter()
            .enumerate()
            .any(|(i, e)| e.authored_id == *id && t.roots.contains(&(i as u32)))
    });
    let rule_hit = spec.rules.iter().any(|id| {
        g.mrules
            .iter()
            .enumerate()
            .any(|(i, r)| rule_key(g, r).as_deref() == Some(id) && t.rules.contains(&(i as u32)))
    });
    let phon_hit = spec.phon_rules.iter().any(|id| {
        g.prules.iter().enumerate().any(|(i, r)| {
            let xml = match r {
                PhonRuleDef::Rewrite(r) => &r.xml_id,
                PhonRuleDef::Metathesis(m) => &m.xml_id,
            };
            xml == id && t.changed.contains(&(i as u32))
        })
    });
    let ref_hit = spec.refs.iter().any(|(kind, id)| {
        let (entries, rules, phons) = ref_holders(g, kind, id);
        entries.iter().any(|e| t.roots.contains(e))
            || rules.iter().any(|r| t.rules.contains(r))
            || phons.iter().any(|p| t.changed.contains(p))
    });
    root_hit || rule_hit || phon_hit || ref_hit || (spec.compound && t.compound)
}

/// The holders of a reference, found by reading the model's `Debug` text rather than through the index under test: a class by its `NatClassId(n)`, an environment by its source id.
fn ref_holders(g: &Grammar, kind: &str, id: &str) -> (Vec<u32>, Vec<u32>, Vec<u32>) {
    let (mut entries, mut rules, mut phons) = (Vec::new(), Vec::new(), Vec::new());
    if kind == "natural-class" {
        let needle: Vec<String> = g
            .natural_classes
            .iter()
            .enumerate()
            .filter(|(_, c)| c.xml_id == id)
            .map(|(i, _)| format!("NatClassId({i})"))
            .collect();
        let hit = |text: String| needle.iter().any(|n| text.contains(n));
        for (i, e) in g.entries.iter().enumerate() {
            if hit(format!(
                "{:?}",
                e.allomorphs
                    .iter()
                    .map(|a| format!("{:?}", a.environments))
                    .collect::<Vec<_>>()
            )) {
                entries.push(i as u32);
            }
        }
        for (i, r) in g.mrules.iter().enumerate() {
            if hit(format!("{r:?}")) {
                rules.push(i as u32);
            }
        }
        for (i, p) in g.prules.iter().enumerate() {
            if hit(format!("{p:?}")) {
                phons.push(i as u32);
            }
        }
    } else if kind == "feature" {
        // an MPR feature, read through the holders' sets directly (not the index under test)
        let Some(f) = g
            .mpr_features
            .iter()
            .position(|f| f.xml_id == id)
            .and_then(|i| pg_grammar::model::MprId::try_from(i).ok())
        else {
            return (entries, rules, phons);
        };
        for (i, p) in g.prules.iter().enumerate() {
            if let PhonRuleDef::Rewrite(r) = p {
                if r.subrules
                    .iter()
                    .any(|s| s.required_mpr.contains(f) || s.excluded_mpr.contains(f))
                {
                    phons.push(i as u32);
                }
            }
        }
        let allo = |a: &pg_grammar::model::AffixAllomorphDef| {
            a.required_mpr.contains(f) || a.excluded_mpr.contains(f) || a.out_mpr.contains(f)
        };
        for (i, e) in g.entries.iter().enumerate() {
            if e.mpr.contains(f) {
                entries.push(i as u32);
            }
        }
        for (i, r) in g.mrules.iter().enumerate() {
            let hit = match r {
                MorphRuleDef::AffixProcess(a) => a.allomorphs.iter().any(allo),
                MorphRuleDef::Realizational(a) => a.allomorphs.iter().any(allo),
                MorphRuleDef::Compounding(c) => c.subrules.iter().any(|s| {
                    s.required_mpr.contains(f)
                        || s.excluded_mpr.contains(f)
                        || s.out_mpr.contains(f)
                }),
            };
            if hit {
                rules.push(i as u32);
            }
        }
    } else {
        let holds = |envs: &[pg_grammar::model::EnvironmentDef]| {
            envs.iter().any(|e| {
                e.source
                    .as_ref()
                    .is_some_and(|s| s.id.as_deref() == Some(id))
            })
        };
        for (i, e) in g.entries.iter().enumerate() {
            if e.allomorphs.iter().any(|a| holds(&a.environments)) {
                entries.push(i as u32);
            }
        }
        for (i, r) in g.mrules.iter().enumerate() {
            if r.affix_allomorphs()
                .is_some_and(|a| a.iter().any(|a| holds(&a.environments)))
            {
                rules.push(i as u32);
            }
        }
    }
    (entries, rules, phons)
}

/// The seeds every corpus run covers; the compounding corpora come after them.
fn base_seeds() -> u64 {
    std::env::var("CASCADE_QUERY_SEEDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(24)
}

/// The MPR feature only a phonological subrule holds in the gate corpora.
const PHON_MPR: &str = "mprPhonGate";

/// The same grammar with its first phonological subrule excluding a feature no entry, affix or other rule holds: HC parses exactly as before, and a query on that feature has a phonological rule as its only holder.
fn with_phon_mpr_holder(xml: &str) -> Option<String> {
    const SUBRULE: &str = "<PhonologicalSubrule>";
    const BLOCK_END: &str = "</MorphologicalPhonologicalRuleFeatures>";
    let feature = format!(
        "<MorphologicalPhonologicalRuleFeature id=\"{PHON_MPR}\">P</MorphologicalPhonologicalRuleFeature>"
    );
    let at = xml.find(SUBRULE)?;
    let mut out = xml.to_string();
    out.replace_range(
        at..at + SUBRULE.len(),
        &format!("<PhonologicalSubrule excludedMPRFeatures=\"{PHON_MPR}\">"),
    );
    if let Some(end) = out.find(BLOCK_END) {
        out.insert_str(end, &feature);
    } else {
        let at = out.find("\n    <NaturalClasses>")?;
        out.insert_str(
            at,
            &format!("\n    <MorphologicalPhonologicalRuleFeatures>{feature}{BLOCK_END}"),
        );
    }
    Some(out)
}

fn corpora() -> &'static Vec<Corpus> {
    static CORPORA: OnceLock<Vec<Corpus>> = OnceLock::new();
    CORPORA.get_or_init(|| {
        let seeds = base_seeds();
        let started = std::time::Instant::now();
        let mut out = Vec::new();
        let compounding = (seeds..600)
            .filter(|&n| {
                let f = Plan::for_seed(n).features;
                f.contains(&Feature::BlockCompounding)
                    || f.contains(&Feature::CompoundTwoAllomorphs)
            })
            .take(12);
        for seed in (0..seeds).chain(compounding) {
            let mut generated = generate(&Plan::for_seed(seed));
            if let Some(xml) = with_phon_mpr_holder(&generated.xml) {
                generated.xml = xml;
            }
            let Ok(grammar) = hc::load(&generated) else {
                continue;
            };
            let grammar: &'static std::sync::Arc<Grammar> =
                Box::leak(Box::new(std::sync::Arc::new(grammar)));
            if !check_all(grammar, generated.supplied_roots).is_empty() {
                continue;
            }
            let mut meter = BuildMeter::default_limits();
            let Ok((layers, _)) = build_cascade(grammar, generated.supplied_roots, &mut meter)
            else {
                continue;
            };
            let morpher = hc::morpher(grammar, &generated.morpher);
            let generated_set = hc::generated_words(&morpher, grammar, &generated, 40);
            let randoms = hc::random_strings(&generated, &forms(&generated), &generated_set, 20);
            let trace = !layers.phonology.is_empty();
            let mut words = Vec::new();
            for word in generated_set.iter().chain(randoms.iter()) {
                let surface = grammar.strata.last().unwrap();
                let table = &grammar.char_tables[surface.table.0 as usize];
                if pg_grammar::segment::segment(table, word).is_err() {
                    continue;
                }
                let tokens: Option<Vec<Token>> = pg_grammar::nfd::nfd(word)
                    .chars()
                    .map(|c| layers.char_ids.get(&c).copied())
                    .collect();
                let (Some(tokens), Some(truth)) =
                    (tokens, hc_truth(grammar, &morpher, word, trace))
                else {
                    continue;
                };
                words.push((word.clone(), tokens, truth));
            }
            let queries = queries_for(grammar, &layers, &words);
            println!(
                "corpus seed {seed}: {} words {} queries {:?} states {}",
                words.len(),
                queries.len(),
                started.elapsed(),
                layers.layers.iter().map(|l| l.state_count()).sum::<usize>()
            );
            out.push(Corpus {
                seed,
                grammar,
                layers,
                words,
                queries,
            });
        }
        out
    })
}

#[derive(Clone, Copy)]
enum CountMode {
    SpecTags,
    ChangedOnly,
}

/// Copy `layer` with all tags cleared, reading only through the public `Layer` interface.
fn strip_tags(layer: &NfaLayer) -> NfaLayer {
    let mut meter = BuildMeter::default_limits();
    let mut b = NfaBuilder::new("reference-stripped", layer.universe(), &mut meter);
    let mut sc = LayerScratch::default();
    let n = layer.state_count() as u32;
    for s in 0..n {
        b.add_state(layer.is_final(&sc, s)).unwrap();
    }
    b.set_start(layer.start(&mut sc));
    for s in 0..n {
        for inp in std::iter::once(None).chain((0..layer.universe()).map(Some)) {
            let mut arcs = Vec::new();
            layer.arcs_from(&mut sc, s, inp, &mut |a| {
                arcs.push((a.output, a.to, a.weight, a.edits))
            });
            for (out, to, weight, edits) in arcs {
                b.add_arc(
                    s,
                    inp.map_or(Input::Eps, Input::Tok),
                    out.map_or(Output::Eps, Output::Tok),
                    to,
                    &[],
                    weight,
                    edits,
                )
                .unwrap();
            }
        }
    }
    b.finish()
}

/// Build an independent firing/skip two-track NFA that marks firing arcs with [`CHANGED`].
fn firing_or_skip_tagged(layer: &NfaLayer, counts_tag: &impl Fn(Tag) -> bool) -> Option<NfaLayer> {
    let mut meter = BuildMeter::default_limits();
    let mut b = NfaBuilder::new("reference-skip-track", layer.universe(), &mut meter);
    let mut sc = LayerScratch::default();
    let n = layer.state_count() as u32;
    let orig_start = layer.start(&mut sc);
    // States 0..n hold the firing track; n..2n hold the identity skip track.
    for _track in 0..2 {
        for s in 0..n {
            b.add_state(layer.is_final(&sc, s)).unwrap();
        }
    }
    let start = b.add_state(false).unwrap();
    b.set_start(start);
    b.add_arc(start, Input::Eps, Output::Eps, orig_start, &[], 0, 0)
        .unwrap();
    b.add_arc(start, Input::Eps, Output::Eps, n + orig_start, &[], 0, 0)
        .unwrap();
    let mut saw_changed = false;
    for s in 0..n {
        for inp in std::iter::once(None).chain((0..layer.universe()).map(Some)) {
            let mut arcs = Vec::new();
            layer.arcs_from(&mut sc, s, inp, &mut |a| {
                arcs.push((a.output, a.to, a.tags.to_vec(), a.weight, a.edits))
            });
            let in_tok = inp.map_or(Input::Eps, Input::Tok);
            let skip_out = inp.map_or(Output::Eps, Output::Tok);
            for (out, to, tags, weight, edits) in arcs {
                let fires = out != inp || tags.iter().any(|&t| counts_tag(t));
                let mark: &[Tag] = if fires {
                    saw_changed = true;
                    &[CHANGED]
                } else {
                    &[]
                };
                b.add_arc(
                    s,
                    in_tok,
                    out.map_or(Output::Eps, Output::Tok),
                    to,
                    mark,
                    weight,
                    edits,
                )
                .unwrap();
                b.add_arc(n + s, in_tok, skip_out, n + to, mark, weight, edits)
                    .unwrap();
            }
        }
    }
    saw_changed.then(|| b.finish())
}

/// The reference answer: some accepting path in one of the projection's stacks carries a counted tag.
struct Projection {
    stacks: Vec<(Vec<NfaLayer>, CountMode)>,
    spec: MarkSpec,
}

impl Projection {
    fn new(c: &Corpus, spec: &MarkSpec) -> Self {
        let mut changed_layers = spec.changed_layers.clone();
        changed_layers.sort_unstable();
        changed_layers.dedup();
        let counts_tag = |tag: Tag| {
            spec.tags.contains(&tag)
                || (spec.any_nonhead && matches!(tag.kind(), Ok(TagKind::NonHead(_))))
        };
        let mut stacks = Vec::new();
        if !spec.tags.is_empty() || spec.any_nonhead {
            let base: Vec<NfaLayer> = c
                .layers
                .layers
                .iter()
                .enumerate()
                .map(|(i, l)| {
                    if changed_layers.binary_search(&i).is_ok() {
                        strip_tags(l)
                    } else {
                        l.clone()
                    }
                })
                .collect();
            stacks.push((base, CountMode::SpecTags));
        }
        for &target in &changed_layers {
            if let Some(carrier) = firing_or_skip_tagged(&c.layers.layers[target], &counts_tag) {
                let mut stack = Vec::new();
                for (i, l) in c.layers.layers.iter().enumerate() {
                    if i == target {
                        stack.extend(l.sites().cloned());
                        stack.push(carrier.clone());
                    } else {
                        stack.push(l.clone());
                    }
                }
                stacks.push((stack, CountMode::ChangedOnly));
            }
        }
        Projection {
            stacks,
            spec: spec.clone(),
        }
    }

    fn counts(&self, mode: CountMode, tag: Tag) -> bool {
        match mode {
            CountMode::ChangedOnly => tag == CHANGED,
            CountMode::SpecTags => {
                self.spec.tags.contains(&tag)
                    || (self.spec.any_nonhead && matches!(tag.kind(), Ok(TagKind::NonHead(_))))
            }
        }
    }

    fn answer(
        &self,
        products: &mut [(Product, ProductScratch, CountMode)],
        word: &[Token],
    ) -> Option<bool> {
        let mut request = Request::new(word, 0);
        request.budget = WordBudget {
            states: 50_000,
            arcs: 400_000,
            steps: 2_000_000,
            bytes: 64 << 20,
        };
        let mut saw_incomplete = false;
        for (product, scratch, mode) in products {
            match product.run(scratch, &request) {
                Outcome::Incomplete { .. } => saw_incomplete = true,
                Outcome::Complete { graph, .. } => {
                    if graph
                        .arcs
                        .iter()
                        .any(|a| graph.arc_tags(a).iter().any(|&t| self.counts(*mode, t)))
                    {
                        return Some(true);
                    }
                }
            }
        }
        if saw_incomplete {
            None
        } else {
            Some(false)
        }
    }
}

#[derive(Default, Debug)]
struct Tally {
    queries: u64,
    checks: u64,
    positives: u64,
    nonhead_positives: u64,
    phon_positives: u64,
    phon_checks: u64,
    phon_nos: u64,
    undecided: u64,
    undecided_queries: u64,
    ref_queries: u64,
    ref_positives: u64,
    feature_queries: u64,
    feature_positives: u64,
    phon_feature_positives: u64,
    projection_skipped: u64,
    misses: Vec<String>,
    disagreements: Vec<String>,
}

type Mutate = dyn Fn(&GateSpec, &mut MarkSpec);

/// How long one corpus waits on the unreduced projection in all: a few grammars take 0.4 s on each word of each query.
const REFEREE_ALLOWANCE: std::time::Duration = std::time::Duration::from_secs(6);

/// Runs the projection on its own thread: the unreduced product of a few grammars does not finish, so a word that takes too long switches the reference off for that query.
struct Referee {
    ask: Option<std::sync::mpsc::Sender<Vec<Token>>>,
    reply: std::sync::mpsc::Receiver<Option<bool>>,
}

impl Referee {
    fn start(projection: Projection) -> Self {
        let (ask, asked) = std::sync::mpsc::channel::<Vec<Token>>();
        let (answer, reply) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let ref_vecs: Vec<(Vec<&dyn Layer>, CountMode)> = projection
                .stacks
                .iter()
                .map(|(layers, mode)| (layers.iter().map(|l| l as &dyn Layer).collect(), *mode))
                .collect();
            let mut products: Vec<(Product, ProductScratch, CountMode)> = ref_vecs
                .iter()
                .map(|(refs, mode)| {
                    let product = Product::new(refs).unwrap();
                    let scratch = ProductScratch::new(refs.len());
                    (product, scratch, *mode)
                })
                .collect();
            while let Ok(word) = asked.recv() {
                if answer
                    .send(projection.answer(&mut products, &word))
                    .is_err()
                {
                    break;
                }
            }
        });
        Referee {
            ask: Some(ask),
            reply,
        }
    }

    /// The projection's answer, or `None` once `spent`, the time this corpus has waited on the reference, passes [`REFEREE_ALLOWANCE`].
    fn ask(
        &mut self,
        word: &[Token],
        spent: &mut std::time::Duration,
        strict: bool,
    ) -> Option<bool> {
        if !strict && *spent > REFEREE_ALLOWANCE {
            self.ask = None;
        }
        let sender = self.ask.as_ref()?;
        sender.send(word.to_vec()).ok()?;
        let asked = std::time::Instant::now();
        let wait = if strict { 120 } else { 2 };
        let reply = self
            .reply
            .recv_timeout(std::time::Duration::from_secs(wait));
        *spent += asked.elapsed();
        match reply {
            Ok(answer) => answer,
            Err(_) => {
                self.ask = None;
                None
            }
        }
    }
}

/// The gate with the reference waited on as long as it takes, over the base seeds alone: what a fault test needs to go red whatever the load.
fn strict_gate(fault: MarkFault, mutate: &Mutate) -> Tally {
    run_gate(fault, mutate, true)
}

fn gate(fault: MarkFault, mutate: &Mutate) -> Tally {
    run_gate(fault, mutate, false)
}

fn run_gate(fault: MarkFault, mutate: &Mutate, strict: bool) -> Tally {
    let mut t = Tally::default();
    for c in corpora() {
        if strict && c.seed >= base_seeds() {
            continue;
        }
        let mut gave_up = false;
        let mut spent = std::time::Duration::ZERO;
        for spec in &c.queries {
            let resolved = resolve_gate(c.grammar, &c.layers.phonology, spec);
            if !spec.refs.is_empty() && resolved.undecided.is_some() {
                // the screen answers every word undecided for a mark it cannot place
                t.undecided_queries += 1;
                continue;
            }
            let mut mark = resolved.mark;
            mutate(spec, &mut mark);
            t.ref_queries += u64::from(!spec.refs.is_empty());
            t.feature_queries += u64::from(spec.name.starts_with("feature "));
            let mut referee = Referee::start(Projection::new(c, &mark));
            if gave_up && !strict {
                referee.ask = None;
            }
            t.queries += 1;
            with_query_screen_fault(
                &c.layers.layers,
                &mark,
                QueryCaps::default(),
                fault,
                |screen| {
                    for (word, tokens, truth) in &c.words {
                        let answer = screen.answer(tokens);
                        let said = match answer {
                            QueryAnswer::Maybe => true,
                            QueryAnswer::No => false,
                            QueryAnswer::Undecided(_) => {
                                t.undecided += 1;
                                continue;
                            }
                        };
                        t.checks += 1;
                        t.phon_checks += u64::from(!spec.phon_rules.is_empty());
                        t.phon_nos += u64::from(!said && !spec.phon_rules.is_empty());
                        let hc = truth_of(c.grammar, spec, truth);
                        if hc {
                            t.positives += 1;
                            t.nonhead_positives += u64::from(truth.compound);
                            t.phon_positives += u64::from(!spec.phon_rules.is_empty());
                            t.ref_positives += u64::from(!spec.refs.is_empty());
                            t.feature_positives += u64::from(spec.name.starts_with("feature "));
                            t.phon_feature_positives +=
                                u64::from(spec.name.starts_with("feature phon "));
                            if !said {
                                t.misses.push(format!(
                                    "seed {} query {:?} word {word:?}",
                                    c.seed, spec.name
                                ));
                            }
                        }
                        let projected = referee.ask(tokens, &mut spent, strict);
                        t.projection_skipped += u64::from(projected.is_none());
                        if let Some(projected) = projected {
                            if projected != said {
                                t.disagreements.push(format!(
                                    "seed {} query {:?} word {word:?}: marked {said}, projection {projected}",
                                    c.seed, spec.name
                                ));
                            }
                        }
                    }
                },
            );
            gave_up |= referee.ask.is_none();
        }
    }
    t
}

fn keep(_: &GateSpec, _: &mut MarkSpec) {}

#[test]
fn the_marked_screen_misses_nothing_plain_hc_uses_and_equals_the_projection() {
    let t = gate(MarkFault::None, &keep);
    println!("{t:?}");
    assert!(
        t.misses.is_empty(),
        "{:?}",
        &t.misses[..t.misses.len().min(10)]
    );
    assert!(
        t.disagreements.is_empty(),
        "{:?}",
        &t.disagreements[..t.disagreements.len().min(10)]
    );
    assert_eq!(t.undecided, 0, "default caps decide every fuzz word");
    assert!(
        t.projection_skipped * 4 <= t.checks,
        "referee starved: the projection answered {} of {} checked words, so the differential is not running: {t:?}",
        t.checks - t.projection_skipped.min(t.checks),
        t.checks
    );
    assert!(t.checks > 2000, "{t:?}");
    assert!(t.positives > 200, "too few HC positives: {t:?}");
    assert!(t.nonhead_positives > 0, "no compound positives: {t:?}");
    assert!(t.phon_positives > 0, "no phonological positives: {t:?}");
    assert!(t.ref_queries > 0, "no reference queries: {t:?}");
    assert!(t.ref_positives > 0, "no reference positives: {t:?}");
    assert!(t.feature_queries >= 2, "too few feature queries: {t:?}");
    assert!(t.feature_positives > 0, "no feature positives: {t:?}");
    assert!(
        t.phon_feature_positives > 0,
        "no phonological-holder feature positives: {t:?}"
    );
}

fn red(t: &Tally) -> bool {
    !t.misses.is_empty() || !t.disagreements.is_empty()
}

#[test]
fn copy_zero_final_goes_red() {
    assert!(red(&strict_gate(MarkFault::FinalCopy0, &keep)));
}

#[test]
fn a_dropped_marked_arc_goes_red() {
    assert!(red(&strict_gate(MarkFault::DroppedMarkedArc, &keep)));
}

#[test]
fn a_mark_on_the_wrong_copy_goes_red() {
    assert!(red(&strict_gate(MarkFault::MarkedOnWrongCopy, &keep)));
}

#[test]
fn a_root_query_without_its_non_head_tags_goes_red() {
    let t = strict_gate(MarkFault::None, &|spec, mark| {
        if !spec.roots.is_empty() && !spec.compound {
            mark.tags
                .retain(|t| !matches!(t.kind(), Ok(TagKind::NonHead(_))));
        }
    });
    assert!(!t.misses.is_empty(), "{:?}", t.checks);
}

#[test]
fn a_reference_query_that_marks_no_referrer_goes_red() {
    let t = gate(MarkFault::None, &|spec, mark| {
        if !spec.refs.is_empty() {
            mark.tags.clear();
        }
    });
    assert!(!t.misses.is_empty(), "{:?}", t.checks);
}

/// A feature index that skips the entry holders marks the affix rules that require the feature and not the stems that hold it. (Skipping the allomorph holders instead is invisible to words: every word through a requiring suffix has a holding stem, so the entry marks cover it; the mutation case `an_exception_feature_an_affix_requires_marks_the_words_that_use_the_affix` asserts the rule holder by its expansion.)
#[test]
fn a_feature_index_that_skips_the_entry_holders_goes_red() {
    let t = gate(MarkFault::None, &|spec, mark| {
        if spec.name.starts_with("feature ") {
            mark.tags
                .retain(|t| matches!(t.kind(), Ok(TagKind::Rule(_))));
        }
    });
    assert!(
        t.misses.iter().any(|m| m.contains("\"feature ")),
        "{:?}",
        t.misses
    );
}

/// A feature only a phonological subrule holds is answered through the phon layer's changed pairs: a query that drops them marks nothing, so every word the subrule changed is missed.
#[test]
fn a_feature_index_that_skips_the_phonological_holders_goes_red() {
    let t = strict_gate(MarkFault::None, &|spec, mark| {
        if spec.name.starts_with("feature phon ") {
            mark.changed_layers.clear();
        }
    });
    assert!(
        t.misses.iter().any(|m| m.contains("\"feature phon ")),
        "{:?}",
        t.misses
    );
}

/// A phonological mark is not everything the screen accepts: a rule's layer leaves a real share of the corpus `no`, so marking every word (a mark with no precision) goes red.
#[test]
fn a_phonological_query_leaves_words_its_rule_could_not_fire_on_unmarked() {
    let t = gate(MarkFault::None, &keep);
    println!("phon checks {} no {}", t.phon_checks, t.phon_nos);
    assert!(
        t.phon_nos * 4 >= t.phon_checks,
        "phonological queries mark nearly every word: {} no of {}",
        t.phon_nos,
        t.phon_checks
    );
}

fn deleted_rule_xml(xml: &str, id: &str) -> String {
    let open = format!("<PhonologicalRule id=\"{id}\"");
    let start = xml.find(&open).expect("the rule is in the grammar");
    let end =
        start + xml[start..].find("</PhonologicalRule>").unwrap() + "</PhonologicalRule>".len();
    let mut out = format!("{}{}", &xml[..start], &xml[end..]);
    // the stratum lists the rule by id
    let lists = out
        .match_indices("phonologicalRules=\"")
        .map(|(i, m)| i + m.len())
        .collect::<Vec<_>>();
    for at in lists.into_iter().rev() {
        let close = at + out[at..].find('"').unwrap();
        let kept: Vec<&str> = out[at..close].split(' ').filter(|r| *r != id).collect();
        out.replace_range(at..close, &kept.join(" "));
    }
    out
}

/// What a deletion run saw: the words it could compare, and every thing it skipped, so a green run states how much evidence it carried.
#[derive(Default, Debug)]
struct DeletionTally {
    changed: u64,
    misses: Vec<String>,
    /// Words whose HermitCrab run did not finish in one of the two grammars.
    hc_incomplete: u64,
    /// Rules whose grammar without the rule did not load.
    load_skipped: u64,
    /// Rules whose query is `undecided` (the deletion-with-partial-rules guard).
    guard_skipped: u64,
}

/// Deleting a rewrite rule changes the HermitCrab parses of some words, those it fired on and those it would have changed once gone; every one is `maybe` for the rule in the Baseline run.
fn deletion_tally(fault: MarkFault) -> DeletionTally {
    let mut tally = DeletionTally::default();
    for c in corpora() {
        if c.layers.phonology.is_empty() {
            continue;
        }
        let generated = generate(&Plan::for_seed(c.seed));
        let morpher = hc::morpher(c.grammar, &generated.morpher);
        for p in &c.layers.phonology {
            let PhonRuleDef::Rewrite(r) = &c.grammar.prules[p.rule.0 as usize] else {
                continue;
            };
            let after_xml = deleted_rule_xml(&generated.xml, &r.xml_id);
            let after_gen = Generated {
                xml: after_xml,
                ..generated.clone()
            };
            let Ok(after) = hc::load(&after_gen) else {
                tally.load_skipped += 1;
                continue;
            };
            let after = std::sync::Arc::new(after);
            let after_morpher = hc::morpher(&after, &generated.morpher);
            let mut words: BTreeSet<String> = c.words.iter().map(|w| w.0.clone()).collect();
            words.extend(hc::generated_words(&after_morpher, &after, &after_gen, 40));
            let spec = GateSpec {
                name: r.xml_id.clone(),
                phon_rules: vec![r.xml_id.clone()],
                ..GateSpec::default()
            };
            let resolved = resolve_gate(c.grammar, &c.layers.phonology, &spec);
            if resolved.undecided.is_some() {
                tally.guard_skipped += 1;
                continue;
            }
            let mut changed_words: Vec<(String, Vec<Token>)> = Vec::new();
            for w in &words {
                let (a, b) = (
                    hc::parse(&morpher, c.grammar, w),
                    hc::parse(&after_morpher, &after, w),
                );
                if a.status != hc::Status::Complete || b.status != hc::Status::Complete {
                    tally.hc_incomplete += 1;
                    continue;
                }
                if a.multiset == b.multiset {
                    continue;
                }
                let tokens: Option<Vec<Token>> = pg_grammar::nfd::nfd(w)
                    .chars()
                    .map(|ch| c.layers.char_ids.get(&ch).copied())
                    .collect();
                if let Some(tokens) = tokens {
                    changed_words.push((w.clone(), tokens));
                }
            }
            with_query_screen_fault(
                &c.layers.layers,
                &resolved.mark,
                QueryCaps::default(),
                fault,
                |screen| {
                    for (w, tokens) in &changed_words {
                        tally.changed += 1;
                        if screen.answer(tokens) == QueryAnswer::No {
                            tally
                                .misses
                                .push(format!("seed {} rule {} word {w:?}", c.seed, r.xml_id));
                        }
                    }
                },
            );
        }
    }
    tally
}

#[test]
fn deleting_a_phonological_rule_changes_only_words_marked_for_it() {
    let t = deletion_tally(MarkFault::None);
    println!("rule deletion tally {t:?}");
    assert!(
        t.misses.is_empty(),
        "{:?}",
        &t.misses[..t.misses.len().min(10)]
    );
    assert!(t.changed > 5, "the gate saw too few changed words: {t:?}");
}

#[test]
fn a_phonological_query_without_its_skip_track_misses_a_deleted_rules_words() {
    let t = deletion_tally(MarkFault::NoSkipTrack);
    assert!(!t.misses.is_empty(), "{t:?}: none missed");
}

/// What one conformance pass saw: HC-changed words, how many passed through a rule whose layer carries a sites layer, and the misses.
#[derive(Debug, Default)]
struct ConformanceTally {
    changed_words: u64,
    through_sites_pairs: u64,
    misses: Vec<String>,
}

fn conformance_phon_tally(fault: MarkFault, only: Option<&str>) -> ConformanceTally {
    let mut undecided_queries = 0u64;
    let (mut grammars, mut layered, mut checks, mut changed_words, mut skipped) =
        (0u64, 0u64, 0u64, 0u64, 0u64);
    let mut misses: Vec<String> = Vec::new();
    let mut through_sites_pairs = 0u64;
    let cases: Vec<(String, CaseRef)> = if only == Some(EMPTY_PLANT_FIXTURE) {
        vec![(
            EMPTY_PLANT_FIXTURE.to_string(),
            CaseRef::Cell(EMPTY_PLANT_CELL),
        )]
    } else {
        pg_conformance_fixtures::discover()
            .into_iter()
            .map(|f| (f.label(), CaseRef::Whole(f)))
            .collect()
    };
    for (label, fixture) in cases {
        if fault != MarkFault::None && !misses.is_empty() {
            break;
        }
        if only.is_some_and(|o| !label.contains(o)) {
            continue;
        }
        if std::env::var("CASCADE_QUERY_FIXTURE").is_ok_and(|f| !label.contains(&f)) {
            continue;
        }
        let listed = fixture.load_words_yaml();
        if listed.expect_crash {
            continue;
        }
        let Ok(mut loaded) = pg_grammar::load(&fixture.load_grammar_xml()) else {
            continue;
        };
        listed.morpher.apply_to(&mut loaded);
        if listed.morpher.guess_roots == Some(true) {
            continue;
        }
        let grammar: &'static std::sync::Arc<Grammar> =
            Box::leak(Box::new(std::sync::Arc::new(loaded)));
        if !check_all(grammar, false).is_empty() {
            continue;
        }
        let mut meter = BuildMeter::default_limits();
        let Ok((layers, _)) = build_cascade(grammar, false, &mut meter) else {
            continue;
        };
        grammars += 1;
        if layers.phonology.is_empty() {
            continue;
        }
        layered += 1;
        let morpher = pg_parse::EngineConfig::cli()
            .with_work_cap(2_000_000)
            .with_word_timeout(Some(std::time::Duration::from_secs(2)))
            .build(grammar.clone());
        let words: Vec<(String, Vec<Token>, Truth)> = listed
            .words
            .iter()
            .filter(|e| !e.expect_skip)
            .filter_map(|e| {
                let tokens: Option<Vec<Token>> = pg_grammar::nfd::nfd(&e.word)
                    .chars()
                    .map(|c| layers.char_ids.get(&c).copied())
                    .collect();
                let truth = hc_truth(grammar, &morpher, &e.word, true);
                skipped += u64::from(truth.is_none());
                Some((e.word.clone(), tokens?, truth?))
            })
            .collect();
        for p in &layers.phonology {
            let PhonRuleDef::Rewrite(r) = &grammar.prules[p.rule.0 as usize] else {
                continue;
            };
            let spec = GateSpec {
                name: r.xml_id.clone(),
                phon_rules: vec![r.xml_id.clone()],
                ..GateSpec::default()
            };
            let resolved = resolve_gate(grammar, &layers.phonology, &spec);
            if resolved.undecided.is_some() {
                undecided_queries += 1;
                continue;
            }
            let mark = resolved.mark;
            with_query_screen_fault(
                &layers.layers,
                &mark,
                QueryCaps::default(),
                fault,
                |screen| {
                    for (word, tokens, truth) in &words {
                        if truth.changed.contains(&p.rule.0) {
                            changed_words += 1;
                            through_sites_pairs +=
                                u64::from(layers.layers[p.layer].sites().is_some());
                            checks += 1;
                            if screen.answer(tokens) == QueryAnswer::No {
                                misses.push(format!("{} {} {word:?}", label, r.xml_id));
                            }
                        }
                    }
                },
            );
        }
    }
    println!("grammars {grammars} with phonology {layered} changed-word checks {checks} through sites {through_sites_pairs} hc-skipped {skipped} undecided queries {undecided_queries}");
    ConformanceTally {
        changed_words,
        through_sites_pairs,
        misses,
    }
}

/// Every phonological-rule query over the conformance grammars: a word whose HermitCrab derivation changed under the rule is `maybe`.
#[test]
fn phonological_rule_queries_miss_no_conformance_derivation() {
    let t = conformance_phon_tally(MarkFault::None, None);
    assert!(t.misses.is_empty(), "{:?}", t.misses);
    assert!(
        t.changed_words > 20,
        "the gate saw too few changed words: {t:?}"
    );
    assert!(
        t.through_sites_pairs >= SITES_PAIRS_FLOOR,
        "too few HC-changed words passed through a rule with a sites layer: {t:?}"
    );
}

#[test]
fn a_phonological_query_with_empty_or_narrowed_sites_misses_hc_changed_words() {
    for (fault, fixture) in [
        (MarkFault::EmptySites, EMPTY_PLANT_FIXTURE),
        (MarkFault::OneSiteLess, NARROW_PLANT_FIXTURE),
    ] {
        let t = conformance_phon_tally(fault, Some(fixture));
        assert!(
            t.through_sites_pairs > 0,
            "{fixture}: no HC-changed word passes through a sites layer, so the plant is vacuous: {t:?}"
        );
        assert!(!t.misses.is_empty(), "{fault:?} {t:?}: none missed");
    }
}

/// `hc_truth` excludes rules that fired only on dead unordered-rule synthesis branches yielding a different surface word.
#[test]
fn hc_truth_excludes_dead_unordered_synthesis_branches() {
    let Some(fixture) = pg_conformance_fixtures::discover().into_iter().find(|f| {
        f.label()
            .contains("convergent-deletion-optional-reduplication")
    }) else {
        return;
    };
    let listed = fixture.load_words_yaml();
    let mut loaded = pg_grammar::load(&fixture.load_grammar_xml()).expect("load fixture");
    listed.morpher.apply_to(&mut loaded);
    let grammar = std::sync::Arc::new(loaded);
    let morpher = pg_parse::EngineConfig::cli()
        .with_work_cap(2_000_000)
        .with_word_timeout(Some(std::time::Duration::from_secs(2)))
        .build(grammar.clone());
    let pr_id = |name: &str| {
        grammar
            .prules
            .iter()
            .position(|p| matches!(p, PhonRuleDef::Rewrite(r) if r.xml_id == name))
            .map(|i| i as u32)
            .unwrap_or_else(|| panic!("missing rule {name}"))
    };
    let truth = hc_truth(&grammar, &morpher, "jdlgfogj", true).expect("complete trace");
    assert!(
        truth.changed.contains(&pr_id("prTrig_sites")),
        "expected prTrig_sites in live derivation, got {:?}",
        truth.changed
    );
    assert!(
        !truth.changed.contains(&pr_id("prDelB_sites")),
        "prDelB_sites fired only on dead branch yielding jdlogjg, got {:?}",
        truth.changed
    );
}

/// A fixture whose epenthesis and deletion rules have sites layers, where the empty plant must show.
const EMPTY_PLANT_FIXTURE: &str = "null-prefix-root-initial-deletion-later-suffix";

/// The merged case's `chain` cell (a segment change ahead of the epenthesis and the deletion): the other cells make the whole case a named query refusal.
const EMPTY_PLANT_CELL: SuiteCell = SuiteCell {
    case: EMPTY_PLANT_FIXTURE,
    suffix: "chain",
    letters: &[],
};

/// A fixture where dropping one arc into a final state of the sites layer hides a word HC changes.
const NARROW_PLANT_FIXTURE: &str = "class-deletion-reinsertion-strrep";

/// (word, rule) pairs of HC-changed conformance words through a rule with a sites layer: calibrated at 39, re-measure when the corpus or word generation changes.
const SITES_PAIRS_FLOOR: u64 = 30;

/// A deleting rule beside partial rules breaks the per-layer tape premise for every later layer too (#728), so every phonological query of such a grammar is undecided.
#[test]
fn every_phonological_query_is_undecided_where_a_deleting_rule_meets_partial_rules() {
    let (mut guarded, mut queries) = (0u64, 0u64);
    for fixture in pg_conformance_fixtures::discover() {
        let Ok(loaded) = pg_grammar::load(&fixture.load_grammar_xml()) else {
            continue;
        };
        if !deletes_with_partial_rules(&loaded) {
            continue;
        }
        let mut meter = BuildMeter::default_limits();
        let Ok((layers, _)) = build_cascade(&loaded, false, &mut meter) else {
            continue;
        };
        guarded += 1;
        for r in &loaded.prules {
            let id = match r {
                PhonRuleDef::Rewrite(r) => r.xml_id.clone(),
                PhonRuleDef::Metathesis(m) => m.xml_id.clone(),
            };
            let spec = GateSpec {
                name: id.clone(),
                phon_rules: vec![id],
                ..GateSpec::default()
            };
            let resolved = resolve_gate(&loaded, &layers.phonology, &spec);
            assert!(
                resolved.undecided.is_some(),
                "{} {}",
                fixture.label(),
                spec.name
            );
            queries += 1;
        }
    }
    println!(
        "grammars with a deleting rule and partial rules {guarded}, phonological queries {queries}"
    );
    assert!(
        guarded > 0,
        "no conformance grammar pairs a deleting rule with partial rules"
    );
}

/// Lane measurement, run by hand: `CASCADE_QUERY_GRAMMAR`, `CASCADE_QUERY_WORDS` and `CASCADE_QUERY_SPIKE` (a list of `{kind, query}` objects naming grammar indices) select one grammar, its word list and the queries.
#[test]
#[ignore = "lane measurement; needs a grammar, a word list and a query list; runner: CASCADE_QUERY_GRAMMAR=<hc.xml> CASCADE_QUERY_WORDS=<words.txt> CASCADE_QUERY_SPIKE=<queries.json> cargo test -p pg-cascade-gates --release --test cascade -- --ignored lane_measurement"]
fn lane_measurement() {
    let (Ok(grammar_path), Ok(words_path), Ok(spike_path)) = (
        std::env::var("CASCADE_QUERY_GRAMMAR"),
        std::env::var("CASCADE_QUERY_WORDS"),
        std::env::var("CASCADE_QUERY_SPIKE"),
    ) else {
        return;
    };
    let xml = std::fs::read_to_string(grammar_path).unwrap();
    let grammar: &'static std::sync::Arc<Grammar> = Box::leak(Box::new(std::sync::Arc::new(
        pg_grammar::load(&xml).unwrap(),
    )));
    let mut meter = BuildMeter::default_limits();
    let (layers, _) = build_cascade(grammar, false, &mut meter).unwrap();
    let words: Vec<String> = std::fs::read_to_string(words_path)
        .unwrap()
        .lines()
        .filter_map(|l| l.split('\t').next())
        .map(str::trim)
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let profile = if cfg!(debug_assertions) {
        "dev"
    } else {
        "release"
    };
    let morpher = pg_parse::EngineConfig::cli()
        .with_work_cap(20_000_000)
        .with_word_timeout(Some(std::time::Duration::from_secs(120)))
        .build(grammar.clone());
    let started = std::time::Instant::now();
    let mut corpus: Vec<(String, Vec<Token>, Option<Truth>)> = Vec::new();
    for w in &words {
        let tokens: Option<Vec<Token>> = pg_grammar::nfd::nfd(w)
            .chars()
            .map(|c| layers.char_ids.get(&c).copied())
            .collect();
        if let Some(tokens) = tokens {
            corpus.push((w.clone(), tokens, hc_truth(grammar, &morpher, w, true)));
        }
    }
    println!(
        "words {} hc parsed {} incomplete {} in {:?} ({profile} build)",
        corpus.len(),
        corpus
            .iter()
            .filter(|c| c
                .2
                .as_ref()
                .is_some_and(|t| !t.roots.is_empty() || !t.rules.is_empty()))
            .count(),
        corpus.iter().filter(|c| c.2.is_none()).count(),
        started.elapsed()
    );
    let listed: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(spike_path).unwrap()).unwrap();
    let (mut total_queries, mut total_misses, mut total_checks) = (0, 0, 0);
    for q in listed["queries"].as_array().unwrap() {
        let name = q["query"].as_str().unwrap();
        let num = |prefix: &str| -> Option<u32> {
            name.strip_prefix(prefix)?
                .split(|c: char| !c.is_ascii_digit())
                .next()?
                .parse()
                .ok()
        };
        let mut spec = GateSpec {
            name: name.to_string(),
            ..GateSpec::default()
        };
        if let Some(e) = num("root e") {
            spec.roots
                .push(grammar.entries[e as usize].authored_id.clone());
        } else if let Some(r) = num("rule r") {
            spec.rules
                .push(rule_key(grammar, &grammar.mrules[r as usize]).unwrap());
        } else if let Some(p) = num("phon rule p") {
            spec.phon_rules.push(match &grammar.prules[p as usize] {
                PhonRuleDef::Rewrite(r) => r.xml_id.clone(),
                PhonRuleDef::Metathesis(m) => m.xml_id.clone(),
            });
        } else if name == "compound" {
            spec.compound = true;
        } else if let Some(fs) = num("root class fs") {
            spec.roots = grammar
                .entries
                .iter()
                .filter(|e| e.syn_fs.0 == fs)
                .map(|e| e.authored_id.clone())
                .collect();
        } else {
            continue;
        }
        let resolved = resolve_gate(grammar, &layers.phonology, &spec);
        let before = std::time::Instant::now();
        let (mut maybe, mut positives, mut misses, mut undecided) = (0u64, 0u64, 0u64, 0u64);
        let (mut build, mut cold, mut carriers) =
            (std::time::Duration::ZERO, std::time::Duration::ZERO, 0);
        with_query_screen_fault(
            &layers.layers,
            &resolved.mark,
            QueryCaps::default(),
            MarkFault::None,
            |screen| {
                build = before.elapsed();
                carriers = screen.carriers();
                let run = std::time::Instant::now();
                let answers: Vec<QueryAnswer> =
                    corpus.iter().map(|c| screen.answer(&c.1)).collect();
                cold = run.elapsed();
                for (c, a) in corpus.iter().zip(&answers) {
                    let said = match a {
                        QueryAnswer::Maybe => true,
                        QueryAnswer::No => false,
                        QueryAnswer::Undecided(_) => {
                            undecided += 1;
                            continue;
                        }
                    };
                    maybe += u64::from(said);
                    if let Some(t) = &c.2 {
                        if truth_of(grammar, &spec, t) {
                            positives += 1;
                            misses += u64::from(!said);
                        }
                    }
                }
            },
        );
        total_queries += 1;
        total_misses += misses;
        total_checks += positives;
        println!(
            "query {name:?}: maybe {maybe} hc {positives} misses {misses} undecided {undecided} carriers {carriers} build {:.1} ms cold {:.2} us/word ({profile} build)",
            build.as_secs_f64() * 1e3,
            cold.as_secs_f64() * 1e6 / corpus.len() as f64
        );
    }
    println!("queries {total_queries} hc-positive words {total_checks} misses {total_misses}");
    assert_eq!(total_misses, 0);
}

#[path = "cascade_query_gate/every_object.rs"]
mod every_object;

#[path = "cascade_query_gate/iterative_pair.rs"]
mod iterative_pair;
