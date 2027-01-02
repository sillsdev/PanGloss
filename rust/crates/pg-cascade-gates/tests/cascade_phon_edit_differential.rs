//! Editing, narrowing, reordering or deleting a rewrite rule changes the HermitCrab parses of only words the `phon-rule` query marks in the grammar before or the grammar after (#773).

mod cascade_fuzz;

use std::collections::{BTreeMap, BTreeSet, HashMap};

use cascade_fuzz::alphabet::Alphabet;
use cascade_fuzz::features::Feature;
use cascade_fuzz::gen::{generate, AlphabetKind, Generated, Plan};
use cascade_fuzz::hc;
use pg_cascade::layer::MarkFault;
use pg_cascade::query::with_query_screen_fault;
use pg_cascade::CascadeLayers;
use pg_cascade::{BuildMeter, QueryAnswer, QueryCaps, Token};
use pg_foma::cascade_intersect::query::{resolve, QueryObject, QuerySpec};
use pg_foma::cascade_intersect::{build_cascade, check_all};
use pg_grammar::model::{Grammar, PhonRuleDef, RewriteMode, RewriteRuleDef};

/// What builds a grammar from its XML.
enum Flavor {
    Fuzz(Box<Generated>),
    Conformance {
        settings: pg_conformance_fixtures::MorpherSettings,
    },
}

/// One grammar, its cascade and its plain HermitCrab.
struct Side {
    grammar: &'static std::sync::Arc<Grammar>,
    layers: CascadeLayers,
    morpher: pg_parse::Morpher,
}

fn build_morpher(
    flavor: &Flavor,
    grammar: &std::sync::Arc<Grammar>,
    deletion_tails: bool,
) -> pg_parse::Morpher {
    let switches = pg_parse::engine_config::EngineSwitches {
        search: pg_parse::engine_config::SearchSwitches {
            deletion_tails,
            ..pg_parse::engine_config::SearchSwitches::default()
        },
        ..Default::default()
    };
    match flavor {
        Flavor::Fuzz(g) => pg_parse::EngineConfig::cli()
            .with_work_cap(hc::WORK_CAP)
            .with_word_timeout(Some(std::time::Duration::from_secs(5)))
            .with_generation_cap(20_000)
            .with_always_enforce_final_templates(Some(g.morpher.always_enforce_final_templates))
            .with_switches(switches)
            .build(grammar.clone()),
        Flavor::Conformance { .. } => pg_parse::EngineConfig::cli()
            .with_work_cap(2_000_000)
            .with_word_timeout(Some(std::time::Duration::from_millis(500)))
            .with_switches(switches)
            .build(grammar.clone()),
    }
}

fn build_side(flavor: &Flavor, xml: &str) -> Option<Side> {
    let (grammar, supplied) = match flavor {
        Flavor::Fuzz(g) => {
            let generated = Generated {
                xml: xml.to_owned(),
                ..(**g).clone()
            };
            (hc::load(&generated).ok()?, g.supplied_roots)
        }
        Flavor::Conformance { settings } => {
            if settings.guess_roots == Some(true) {
                return None;
            }
            let mut loaded = pg_grammar::load(xml).ok()?;
            settings.apply_to(&mut loaded);
            (loaded, false)
        }
    };
    let grammar: &'static std::sync::Arc<Grammar> =
        Box::leak(Box::new(std::sync::Arc::new(grammar)));
    if !check_all(grammar, supplied).is_empty() {
        return None;
    }
    let mut meter = BuildMeter::default_limits();
    let (layers, _) = build_cascade(grammar, supplied, &mut meter).ok()?;
    let morpher = build_morpher(flavor, grammar, true);
    Some(Side {
        grammar,
        layers,
        morpher,
    })
}

/// How a rule was edited, before to after.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EditKind {
    Delete,
    DropLeft,
    DropRight,
    DropBoth,
    AddLeft,
    AddRight,
    RhsEmpty,
    RhsOther,
    Reorder,
}

impl EditKind {
    /// The name of the edit read before to after, and read after to before.
    fn labels(self) -> (&'static str, &'static str) {
        match self {
            EditKind::Delete => ("delete", "insert"),
            EditKind::DropLeft | EditKind::DropRight | EditKind::DropBoth => ("widen", "narrow"),
            EditKind::AddLeft | EditKind::AddRight => ("add-env", "widen"),
            EditKind::RhsEmpty | EditKind::RhsOther => ("rhs", "rhs"),
            EditKind::Reorder => ("reorder", "reorder"),
        }
    }
}

fn rule_span(xml: &str, id: &str) -> Option<(usize, usize)> {
    let start = xml.find(&format!("<PhonologicalRule id=\"{id}\""))?;
    let end = start + xml[start..].find("</PhonologicalRule>")? + "</PhonologicalRule>".len();
    Some((start, end))
}

/// `block` without every `<tag>...</tag>` element, or `None` when it has none.
fn without_element(block: &str, tag: &str) -> Option<String> {
    let (open, close) = (format!("<{tag}>"), format!("</{tag}>"));
    let mut out = block.to_owned();
    let mut any = false;
    while let Some(s) = out.find(&open) {
        let e = s + out[s..].find(&close)? + close.len();
        out.replace_range(s..e, "");
        any = true;
    }
    any.then_some(out)
}

const OUTPUT_CLOSE: &str = "</PhoneticOutput>";
const EMPTY_OUTPUT: &str = "<PhoneticOutput><PhoneticSequence></PhoneticSequence></PhoneticOutput>";

/// The span of the first `<PhonologicalSubrule>` element of `block`.
fn first_subrule(block: &str) -> Option<(usize, usize)> {
    let mut from = 0;
    let s = loop {
        let i = from + block[from..].find("<PhonologicalSubrule")?;
        let next = block.as_bytes().get(i + "<PhonologicalSubrule".len())?;
        if matches!(next, b'>' | b' ' | b'\t' | b'\r' | b'\n') {
            break i;
        }
        from = i + "<PhonologicalSubrule".len();
    };
    let close = "</PhonologicalSubrule>";
    Some((s, s + block[s..].find(close)? + close.len()))
}

/// First non-`Any` natural class id declared in `xml`, falling back to any declared class.
fn first_natural_class(xml: &str) -> Option<&str> {
    let scope = match xml.find("<NaturalClasses>") {
        Some(s) => {
            let e = s + xml[s..].find("</NaturalClasses>")?;
            &xml[s..e]
        }
        None => xml,
    };
    let mut hits: Vec<(usize, &str)> = Vec::new();
    for (tag, close) in [
        ("<FeatureNaturalClass ", "</FeatureNaturalClass>"),
        ("<SegmentNaturalClass ", "</SegmentNaturalClass>"),
    ] {
        for (i, _) in scope.match_indices(tag) {
            hits.push((i, close));
        }
    }
    hits.sort_by_key(|&(i, _)| i);
    let mut fallback = None;
    for (i, close) in hits {
        let end = i + scope[i..].find('>')?;
        let Some(id) = attr_value(&scope[i..end], "id") else {
            continue;
        };
        if fallback.is_none() {
            fallback = Some(id);
        }
        let body_end = if scope[i..end].ends_with('/') {
            end + 1
        } else {
            scope[i..]
                .find(close)
                .map_or(scope.len(), |off| i + off + close.len())
        };
        let is_any = id == "ncAny" || scope[i..body_end].contains("<Name>Any</Name>");
        if !is_any {
            return Some(id);
        }
    }
    fallback
}

/// The span of the first `<PhoneticOutput>` element of `block`.
fn first_output(block: &str) -> Option<(usize, usize)> {
    let s = block.find("<PhoneticOutput>")?;
    Some((s, s + block[s..].find(OUTPUT_CLOSE)? + OUTPUT_CLOSE.len()))
}

/// The spans of the stratum lists of phonological rule ids.
fn stratum_lists(xml: &str) -> Vec<(usize, usize)> {
    xml.match_indices("phonologicalRules=\"")
        .map(|(i, m)| {
            let a = i + m.len();
            (a, a + xml[a..].find('"').unwrap_or(0))
        })
        .collect()
}

/// The value of `attr="..."` within one XML slice, starting from its first occurrence.
fn attr_value<'a>(xml: &'a str, attr: &str) -> Option<&'a str> {
    let needle = format!("{attr}=\"");
    let start = xml.find(&needle)? + needle.len();
    let end = start + xml[start..].find('"')?;
    Some(&xml[start..end])
}

/// The variable-feature ids declared on the rule in `block`.
fn declared_vars(block: &str) -> BTreeSet<&str> {
    block
        .match_indices("<VariableFeature")
        .filter_map(|(i, _)| {
            let after = i + "<VariableFeature".len();
            let next = block.as_bytes().get(after)?;
            if !matches!(next, b' ' | b'\t' | b'\r' | b'\n') {
                return None;
            }
            let end = after + block[after..].find('>')?;
            attr_value(&block[after..end], "id")
        })
        .collect()
}

/// Whether every `variableFeature` referenced by `output` is declared in `declared`.
fn output_vars_in_scope(output: &str, declared: &BTreeSet<&str>) -> bool {
    output.match_indices("variableFeature=\"").all(|(i, m)| {
        let start = i + m.len();
        output[start..]
            .find('"')
            .is_some_and(|len| declared.contains(&output[start..start + len]))
    })
}

/// Every edit of the rule that this grammar document can take.
fn edits(xml: &str, id: &str) -> Vec<(EditKind, String)> {
    let mut out = Vec::new();
    let Some((s, e)) = rule_span(xml, id) else {
        return out;
    };
    let block = &xml[s..e];
    let splice = |edited: &str| format!("{}{}{}", &xml[..s], edited, &xml[e..]);
    // Delete: the rule and its stratum entries.
    let mut doc = format!("{}{}", &xml[..s], &xml[e..]);
    for (a, b) in stratum_lists(&doc).into_iter().rev() {
        let kept = doc[a..b]
            .split(' ')
            .filter(|r| *r != id)
            .collect::<Vec<_>>()
            .join(" ");
        doc.replace_range(a..b, &kept);
    }
    out.push((EditKind::Delete, doc));
    for (tag, kind) in [
        ("LeftEnvironment", EditKind::DropLeft),
        ("RightEnvironment", EditKind::DropRight),
        ("Environment", EditKind::DropBoth),
    ] {
        if let Some(b) = without_element(block, tag) {
            out.push((kind, splice(&b)));
        }
    }
    if let (Some(nc), Some((sr_s, sr_e))) = (first_natural_class(xml), first_subrule(block)) {
        let sub = &block[sr_s..sr_e];
        for (tag, is_left, kind) in [
            ("LeftEnvironment", true, EditKind::AddLeft),
            ("RightEnvironment", false, EditKind::AddRight),
        ] {
            if sub.contains(&format!("<{tag}>")) {
                continue;
            }
            let frag = format!(
                "<{tag}><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass=\"{nc}\" /></PhoneticSequence></PhoneticTemplate></{tag}>"
            );
            let mut edited = block.to_owned();
            if let Some(env_pos) = sub.find("<Environment>") {
                let insert_at = if is_left {
                    sr_s + env_pos + "<Environment>".len()
                } else {
                    let Some(rel_end) = sub[env_pos..].find("</Environment>") else {
                        continue;
                    };
                    sr_s + env_pos + rel_end
                };
                edited.insert_str(insert_at, &frag);
            } else {
                let close_len = "</PhonologicalSubrule>".len();
                edited.insert_str(
                    sr_e - close_len,
                    &format!("<Environment>{frag}</Environment>"),
                );
            }
            out.push((kind, splice(&edited)));
        }
    }
    // RHS: emptied, and swapped for the output of another rule.
    let own = first_output(block);
    if let Some((a, b)) = own {
        if &block[a..b] != EMPTY_OUTPUT {
            let mut edited = block.to_owned();
            edited.replace_range(a..b, EMPTY_OUTPUT);
            out.push((EditKind::RhsEmpty, splice(&edited)));
        }
    }
    let own_text = own.map(|(a, b)| &block[a..b]);
    let declared = declared_vars(block);
    let other = xml.match_indices("<PhoneticOutput>").find_map(|(i, _)| {
        let j = i + xml[i..].find(OUTPUT_CLOSE)? + OUTPUT_CLOSE.len();
        let text = &xml[i..j];
        (!(s..e).contains(&i)
            && Some(text) != own_text
            && text != EMPTY_OUTPUT
            && output_vars_in_scope(text, &declared))
        .then_some(text)
    });
    if let Some(other) = other {
        let mut edited = block.to_owned();
        let placed = match own {
            Some((a, b)) => {
                edited.replace_range(a..b, other);
                true
            }
            None => match edited.find("<PhonologicalSubrule>") {
                Some(at) => {
                    edited.insert_str(at + "<PhonologicalSubrule>".len(), other);
                    true
                }
                None => false,
            },
        };
        if placed {
            out.push((EditKind::RhsOther, splice(&edited)));
        }
    }
    // Reorder: the rule trades places with its neighbour in its stratum.
    for (a, b) in stratum_lists(xml) {
        let ids: Vec<&str> = xml[a..b].split(' ').collect();
        let Some(at) = ids.iter().position(|r| *r == id) else {
            continue;
        };
        if ids.len() < 2 {
            continue;
        }
        let mut swapped = ids.clone();
        swapped.swap(at, if at + 1 < ids.len() { at + 1 } else { at - 1 });
        let mut doc = xml.to_owned();
        doc.replace_range(a..b, &swapped.join(" "));
        out.push((EditKind::Reorder, doc));
        break;
    }
    out
}

/// The shape of a rewrite rule: the axes the floors are stated over.
fn shape_of(side: &Side, layer: usize, r: &RewriteRuleDef) -> String {
    let mode = match r.mode {
        RewriteMode::Iterative => "iterative",
        RewriteMode::Simultaneous => "simultaneous",
    };
    let kind = if r.lhs.nodes.is_empty() {
        "epenthesis"
    } else if r.subrules.first().is_some_and(|s| s.rhs.nodes.is_empty()) {
        "deletion"
    } else {
        "feature-change"
    };
    let sites = if side.layers.layers[layer].sites().is_some() {
        "sites"
    } else {
        "no-sites"
    };
    format!("{mode}/{kind}/{sites}")
}

#[derive(Default, Debug)]
struct Count {
    /// Words whose HermitCrab analyses differ between the two grammars.
    changed: u64,
    /// Of those, words neither grammar's query marks.
    misses: Vec<Miss>,
}

/// A word whose parses an edit changed, and that neither grammar's query marks.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Miss {
    fixture: String,
    rule: String,
    edit: String,
    /// The edit read in one direction (`narrow`, `widen`, `reorder`, ...).
    read_as: &'static str,
    word: String,
}

impl std::fmt::Display for Miss {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} rule {} edit {} read as {}: word {:?}",
            self.fixture, self.rule, self.edit, self.read_as, self.word
        )
    }
}

#[derive(Default, Debug)]
struct Tally {
    /// Changed words per `(shape, edit read in one direction)`.
    by: BTreeMap<(String, &'static str), Count>,
    /// Changed words per shape, over every edit read before to after.
    shapes: BTreeMap<String, u64>,
    /// Rules edited per shape.
    rules: BTreeMap<String, u64>,
    units_built: u64,
    edits_run: u64,
    words_compared: u64,
    words_timed_out: u64,
    edits_unloadable: u64,
    queries_undecided: u64,
    words_hc_incomplete: u64,
    words_unrepresentable: u64,
    star_set_flips: u64,
}

impl Tally {
    fn misses(&self) -> Vec<&Miss> {
        self.by.values().flat_map(|c| c.misses.iter()).collect()
    }
}

/// The faults planted on the grammar before and the grammar after.
#[derive(Clone, Copy, Debug)]
struct Faults {
    before: MarkFault,
    after: MarkFault,
}

const NO_FAULTS: Faults = Faults {
    before: MarkFault::None,
    after: MarkFault::None,
};

fn tokens_of(layers: &CascadeLayers, word: &str) -> Option<Vec<Token>> {
    pg_grammar::nfd::nfd(word)
        .chars()
        .map(|c| layers.char_ids.get(&c).copied())
        .collect()
}

/// For each word, whether the rule's query is not `no`; `false` for all when the grammar has no such rule.
fn marked_words(
    side: &Side,
    rule_id: &str,
    fault: MarkFault,
    words: &[(String, Vec<Token>)],
    undecided: &mut u64,
) -> Vec<bool> {
    let has = side.layers.phonology.iter().any(|p| {
        matches!(&side.grammar.prules[p.rule.0 as usize], PhonRuleDef::Rewrite(r) if r.xml_id == rule_id)
    });
    if !has {
        return vec![false; words.len()];
    }
    let query = QuerySpec {
        name: rule_id.to_owned(),
        objects: vec![QueryObject {
            kind: "phon-rule".to_owned(),
            id: Some(rule_id.to_owned()),
            may_be_absent: false,
        }],
    };
    let resolved = resolve(side.grammar, &side.layers.phonology, &query);
    assert!(
        resolved.code.is_none(),
        "{rule_id}: refused {:?}",
        resolved.code
    );
    if resolved.undecided.is_some() {
        *undecided += 1;
        return vec![true; words.len()];
    }
    with_query_screen_fault(
        &side.layers.layers,
        &resolved.mark,
        QueryCaps::default(),
        fault,
        |screen| {
            words
                .iter()
                .map(|(_, tokens)| !matches!(screen.answer(tokens), QueryAnswer::No))
                .collect()
        },
    )
}

/// One grammar document and the words it is asked about.
struct Unit {
    label: String,
    flavor: Flavor,
    xml: String,
    words: Vec<String>,
}

fn run_unit(unit: &Unit, faults: Faults, stop_on_miss: bool, tally: &mut Tally) {
    let Some(before) = build_side(&unit.flavor, &unit.xml) else {
        return;
    };
    tally.units_built += 1;
    let mut parsed: HashMap<String, hc::Outcome> = HashMap::new();
    for p in &before.layers.phonology {
        let PhonRuleDef::Rewrite(r) = &before.grammar.prules[p.rule.0 as usize] else {
            continue;
        };
        let shape = shape_of(&before, p.layer, r);
        *tally.rules.entry(shape.clone()).or_default() += 1;
        for (kind, new_xml) in edits(&unit.xml, &r.xml_id) {
            let Some(after) = build_side(&unit.flavor, &new_xml) else {
                tally.edits_unloadable += 1;
                continue;
            };
            tally.edits_run += 1;
            let mut words: BTreeSet<String> = unit.words.iter().cloned().collect();
            if let Flavor::Fuzz(g) = &unit.flavor {
                let after_gen = Generated {
                    xml: new_xml.clone(),
                    ..(**g).clone()
                };
                words.extend(hc::generated_words(
                    &after.morpher,
                    after.grammar,
                    &after_gen,
                    40,
                ));
            }
            let mut changed: Vec<(String, Vec<Token>)> = Vec::new();
            // Compare without deletion tails when the edit toggles `StarSets` globally (docs/divergences/gh-1556-deletion-filter-finds-more.md).
            let tails_flipped = before.morpher.deletion_tail_report().acts()
                != after.morpher.deletion_tail_report().acts();
            let pair_no_tails = tails_flipped.then(|| {
                tally.star_set_flips += 1;
                (
                    build_morpher(&unit.flavor, before.grammar, false),
                    build_morpher(&unit.flavor, after.grammar, false),
                )
            });
            for w in &words {
                let (a, b) = match &pair_no_tails {
                    Some((bm, am)) => (
                        hc::parse(bm, before.grammar, w),
                        hc::parse(am, after.grammar, w),
                    ),
                    None => (
                        parsed
                            .entry(w.clone())
                            .or_insert_with(|| hc::parse(&before.morpher, before.grammar, w))
                            .clone(),
                        hc::parse(&after.morpher, after.grammar, w),
                    ),
                };
                tally.words_compared += 1;
                if a.status != hc::Status::Complete || b.status != hc::Status::Complete {
                    tally.words_hc_incomplete += 1;
                    let timed = |o: &hc::Outcome| matches!(&o.status, hc::Status::Incomplete(r) if r.contains("timeout"));
                    tally.words_timed_out += u64::from(timed(&a) || timed(&b));
                    continue;
                }
                if a.multiset == b.multiset {
                    continue;
                }
                match (tokens_of(&before.layers, w), tokens_of(&after.layers, w)) {
                    (Some(t), Some(_)) => changed.push((w.clone(), t)),
                    _ => tally.words_unrepresentable += 1,
                }
            }
            if changed.is_empty() {
                continue;
            }
            // The edit read both ways: `before` as the grammar before, and `after` as it.
            let (fwd, back) = kind.labels();
            let mut undecided = 0u64;
            for (label, first, second, fault_first, fault_second) in [
                (fwd, &before, &after, faults.before, faults.after),
                (back, &after, &before, faults.after, faults.before),
            ] {
                let retoken = |side: &Side| -> Vec<(String, Vec<Token>)> {
                    changed
                        .iter()
                        .filter_map(|(w, _)| Some((w.clone(), tokens_of(&side.layers, w)?)))
                        .collect()
                };
                let m1 = marked_words(
                    first,
                    &r.xml_id,
                    fault_first,
                    &retoken(first),
                    &mut undecided,
                );
                let m2 = marked_words(
                    second,
                    &r.xml_id,
                    fault_second,
                    &retoken(second),
                    &mut undecided,
                );
                let count = tally.by.entry((shape.clone(), label)).or_default();
                for (i, (w, _)) in changed.iter().enumerate() {
                    count.changed += 1;
                    if !m1[i] && !m2[i] {
                        count.misses.push(Miss {
                            fixture: unit.label.clone(),
                            rule: r.xml_id.clone(),
                            edit: format!("{kind:?}"),
                            read_as: label,
                            word: w.clone(),
                        });
                    }
                }
                if label == fwd {
                    *tally.shapes.entry(shape.clone()).or_default() += changed.len() as u64;
                }
            }
            tally.queries_undecided += undecided;
            if stop_on_miss && !tally.misses().is_empty() {
                return;
            }
        }
    }
}

fn forms(generated: &Generated) -> Vec<String> {
    let alpha = match generated.plan.alphabet {
        AlphabetKind::Small => Alphabet::small(),
        AlphabetKind::Large => Alphabet::large(),
        AlphabetKind::SpellerKinds => Alphabet::speller_kinds(),
    };
    alpha.segs.iter().flat_map(|s| s.reps.clone()).collect()
}

fn seeds() -> u64 {
    std::env::var("CASCADE_PHON_EDIT_SEEDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(48)
}

fn fuzz_units() -> Vec<Unit> {
    let base = seeds();
    let compounding = (base..600)
        .filter(|&n| {
            let f = Plan::for_seed(n).features;
            f.contains(&Feature::BlockCompounding) || f.contains(&Feature::CompoundTwoAllomorphs)
        })
        .take(12);
    let mut out = Vec::new();
    for seed in (0..base).chain(compounding) {
        let generated = generate(&Plan::for_seed(seed));
        let Ok(grammar) = hc::load(&generated) else {
            continue;
        };
        let grammar = std::sync::Arc::new(grammar);
        if !check_all(&grammar, generated.supplied_roots).is_empty() {
            continue;
        }
        let morpher = hc::morpher(&grammar, &generated.morpher);
        let mut words = hc::generated_words(&morpher, &grammar, &generated, 40);
        let randoms = hc::random_strings(&generated, &forms(&generated), &words, 20);
        words.extend(randoms);
        out.push(Unit {
            label: format!("fuzz seed {seed}"),
            xml: generated.xml.clone(),
            words: words.into_iter().collect(),
            flavor: Flavor::Fuzz(Box::new(generated)),
        });
    }
    out
}

/// Fixtures whose cascade build does not finish in test time, as the W6 whole-rule gate skips them (its `SPREAD` list in `cascade_fuzz/whole_rule.rs`).
const HEAVY: &[&str] = &["machine:edge-cases/nullable-disagree-bounded-ltr-left"];

/// The first words of a fixture's list that its edits are asked about, so one long list cannot set the run's cost.
const CONFORMANCE_WORDS: usize = 60;

fn conformance_units() -> Vec<Unit> {
    let mut out = Vec::new();
    let mut skipped_unsupported = Vec::new();
    for fixture in
        pg_conformance_fixtures::discover_scoped(pg_conformance_fixtures::ConformanceScope::All)
    {
        if HEAVY.contains(&fixture.label().as_str()) {
            continue;
        }
        let xml = fixture.load_grammar_xml();
        if !xml.contains("<PhonologicalRule ") {
            continue;
        }
        let listed = fixture.load_words_yaml();
        if listed.expect_crash {
            continue;
        }
        // Skip grammars with won't-fix unsupported rules, where parser decline/omission creates false edit differentials (e.g. insert-many prTwo vs prDrop on kss).
        if pg_grammar::load(&xml)
            .is_ok_and(|g| !pg_grammar::unsupported_rules::unsupported_rule_findings(&g).is_empty())
        {
            skipped_unsupported.push(fixture.label());
            continue;
        }
        out.push(Unit {
            label: fixture.label(),
            xml,
            words: listed
                .words
                .iter()
                .filter(|e| !e.expect_skip)
                .take(CONFORMANCE_WORDS)
                .map(|e| e.word.clone())
                .collect(),
            flavor: Flavor::Conformance {
                settings: listed.morpher.clone(),
            },
        });
    }
    if !skipped_unsupported.is_empty() {
        println!(
            "skipped {} conformance grammar(s) with unsupported rules: {:?}",
            skipped_unsupported.len(),
            skipped_unsupported
        );
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    Fuzz,
    Conformance,
}

fn run_all(source: Source, faults: Faults, stop_on_miss: bool) -> Tally {
    let mut tally = Tally::default();
    let units = match source {
        Source::Fuzz => fuzz_units(),
        Source::Conformance => conformance_units(),
    };
    for unit in units {
        run_unit(&unit, faults, stop_on_miss, &mut tally);
        if stop_on_miss && !tally.misses().is_empty() {
            break;
        }
    }
    tally
}

/// What a source must have shown, per shape: rules edited and changed words over every edit. The corpora hold no iterative feature change with a sites layer, and no simultaneous rule with one, because the sites layer exists only for the iterative rules the cascade widens. Simultaneous deletion and epenthesis come from two or three rules, so a pass there is thin evidence.
struct Floor {
    shape: &'static str,
    rules: u64,
    words: u64,
}

const FUZZ_FLOORS: &[Floor] = &[
    Floor {
        shape: "iterative/epenthesis/sites",
        rules: 1,
        words: 30,
    },
    Floor {
        shape: "iterative/feature-change/no-sites",
        rules: 30,
        words: 600,
    },
    Floor {
        shape: "simultaneous/deletion/no-sites",
        rules: 1,
        words: 15,
    },
    Floor {
        shape: "simultaneous/feature-change/no-sites",
        rules: 1,
        words: 100,
    },
];
const CONFORMANCE_FLOORS: &[Floor] = &[
    // PR #2212 (#694) kept environments on single-token iterative deletions via `//`, moving them from `iterative/deletion/sites` (now 0/0) into `iterative/deletion/no-sites` (measured 57 rules, 716 words).
    Floor {
        shape: "iterative/deletion/no-sites",
        rules: 30,
        words: 300,
    },
    Floor {
        shape: "iterative/epenthesis/sites",
        rules: 9,
        // Reduced from 150 after skipping won't-fix `insert-many` grammars (measured 148 changed words across 11 rules).
        words: 120,
    },
    Floor {
        shape: "iterative/feature-change/no-sites",
        rules: 50,
        words: 500,
    },
    Floor {
        shape: "simultaneous/deletion/no-sites",
        rules: 1,
        words: 13,
    },
    Floor {
        shape: "simultaneous/epenthesis/no-sites",
        rules: 2,
        words: 60,
    },
    Floor {
        shape: "simultaneous/feature-change/no-sites",
        rules: 3,
        words: 25,
    },
];

/// What the run may skip, as a fraction of what it could have compared (in thousandths), so a run that skips everything goes red.
const MAX_UNLOADABLE_PER_MILLE: u64 = 20;
const MAX_INCOMPLETE_PER_MILLE: u64 = 20;
const MAX_UNDECIDED_PER_MILLE: u64 = 40;

/// Changed words every listed edit must have shown over every shape. Narrow and insert read the same pairs backwards, so they carry no floor of their own, and the fuzz corpora hold no reorder that changes a word.
const EDIT_FLOOR: u64 = 10;

fn report(t: &Tally) {
    println!("changed words per shape {:?}", t.shapes);
    println!(
        "units {} rules per shape {:?} edits run {} unloadable {} star-set flips {} undecided queries {} words compared {} hc-incomplete {} (timed out {}) unrepresentable {}",
        t.units_built, t.rules, t.edits_run, t.edits_unloadable, t.star_set_flips, t.queries_undecided, t.words_compared, t.words_hc_incomplete, t.words_timed_out, t.words_unrepresentable
    );
    for ((shape, edit), c) in &t.by {
        println!("  {shape:<40} {edit:<8} changed {}", c.changed);
    }
}

fn check(source: Source, floors: &[Floor], edits: &[&str], min_units: u64) {
    let start = std::time::Instant::now();
    let t = run_all(source, NO_FAULTS, false);
    report(&t);
    println!("wall {:?}", start.elapsed());
    let misses = t.misses();
    assert!(
        misses.is_empty(),
        "{} misses: {:?}",
        misses.len(),
        misses
            .iter()
            .take(10)
            .map(|m| m.to_string())
            .collect::<Vec<_>>()
    );
    assert!(
        t.units_built >= min_units,
        "only {} units built",
        t.units_built
    );
    let attempted = t.edits_run + t.edits_unloadable;
    assert!(
        t.edits_unloadable * 1000 <= attempted * MAX_UNLOADABLE_PER_MILLE,
        "{} of {attempted} edits did not load",
        t.edits_unloadable
    );
    assert!(
        t.words_hc_incomplete * 1000 <= t.words_compared * MAX_INCOMPLETE_PER_MILLE,
        "{} of {} words were incomplete in HC ({} timed out)",
        t.words_hc_incomplete,
        t.words_compared,
        t.words_timed_out
    );
    assert!(
        t.queries_undecided * 1000 <= t.edits_run * MAX_UNDECIDED_PER_MILLE,
        "{} undecided queries over {} edits",
        t.queries_undecided,
        t.edits_run
    );
    for f in floors {
        let rules = t.rules.get(f.shape).copied().unwrap_or(0);
        let words = t.shapes.get(f.shape).copied().unwrap_or(0);
        assert!(
            rules >= f.rules && words >= f.words,
            "shape {}: {rules} rules (floor {}), {words} changed words (floor {})",
            f.shape,
            f.rules,
            f.words
        );
    }
    for edit in edits {
        let got: u64 =
            t.by.iter()
                .filter(|((_, e), _)| e == edit)
                .map(|(_, c)| c.changed)
                .sum();
        assert!(got >= EDIT_FLOOR, "edit {edit}: {got} changed words");
    }
}

#[test]
fn editing_a_fuzz_grammars_rule_changes_only_words_marked_before_or_after() {
    check(
        Source::Fuzz,
        FUZZ_FLOORS,
        &["delete", "widen", "add-env", "rhs"],
        20,
    );
}

/// The conformance sweep costs about a minute, so it runs in the nightly workflow (`--run-ignored only`), not in the merge queue.
#[test]
#[ignore = "nightly: the conformance sweep; runner: cargo nextest run -p pg-cascade-gates --test cascade --run-ignored only editing_a_conformance_grammars_rule_changes_only_words_marked_before_or_after"]
fn editing_a_conformance_grammars_rule_changes_only_words_marked_before_or_after() {
    check(
        Source::Conformance,
        CONFORMANCE_FLOORS,
        &["delete", "widen", "add-env", "rhs", "reorder"],
        60,
    );
}

/// Planted: the skip track dropped from the grammar after only.
#[test]
fn a_skip_track_missing_from_the_after_run_is_caught() {
    let t = run_all(
        Source::Fuzz,
        Faults {
            before: MarkFault::None,
            after: MarkFault::NoSkipTrack,
        },
        true,
    );
    assert!(!t.misses().is_empty(), "no miss: {t:?}");
}

/// Planted: the skip track dropped from both runs (the old firing-pairs-only mark).
#[test]
fn a_skip_track_missing_from_both_runs_is_caught() {
    let t = run_all(
        Source::Fuzz,
        Faults {
            before: MarkFault::NoSkipTrack,
            after: MarkFault::NoSkipTrack,
        },
        true,
    );
    assert!(!t.misses().is_empty(), "no miss: {t:?}");
}

/// Planted: the skip track reads the output side (`id(range N)`) instead of the input side (`id(dom N)`).
#[test]
fn an_output_side_skip_is_caught() {
    let t = run_all(
        Source::Fuzz,
        Faults {
            before: MarkFault::OutputSideSkip,
            after: MarkFault::OutputSideSkip,
        },
        true,
    );
    assert!(!t.misses().is_empty(), "no miss: {t:?}");
}

/// Planted: the wrapped start omits the epsilon arc into the skip track.
#[test]
fn a_skip_dropped_from_the_wrapped_start_is_caught() {
    let t = run_all(
        Source::Fuzz,
        Faults {
            before: MarkFault::SkipNotFromStart,
            after: MarkFault::SkipNotFromStart,
        },
        true,
    );
    assert!(!t.misses().is_empty(), "no miss: {t:?}");
}

#[test]
fn add_env_inserts_left_and_right_using_non_any_class() {
    let xml = r#"<HermitCrabInput><Language><NaturalClasses>
<FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass>
<SegmentNaturalClass id="ncVowel"><Name>Vowel</Name></SegmentNaturalClass>
</NaturalClasses><PhonologicalRuleDefinitions>
<PhonologicalRule id="rBare"><PhoneticInput><PhoneticSequence><Segment segment="a"/></PhoneticSequence></PhoneticInput><PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence><Segment segment="b"/></PhoneticSequence></PhoneticOutput></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>
<PhonologicalRule id="rLeft"><PhoneticInput><PhoneticSequence><Segment segment="a"/></PhoneticSequence></PhoneticInput><PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence><Segment segment="b"/></PhoneticSequence></PhoneticOutput><Environment><LeftEnvironment><PhoneticTemplate><PhoneticSequence><Segment segment="c"/></PhoneticSequence></PhoneticTemplate></LeftEnvironment></Environment></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>
<PhonologicalRule id="rBoth"><PhoneticInput><PhoneticSequence><Segment segment="a"/></PhoneticSequence></PhoneticInput><PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence><Segment segment="b"/></PhoneticSequence></PhoneticOutput><Environment><LeftEnvironment><PhoneticTemplate><PhoneticSequence><Segment segment="c"/></PhoneticSequence></PhoneticTemplate></LeftEnvironment><RightEnvironment><PhoneticTemplate><PhoneticSequence><Segment segment="d"/></PhoneticSequence></PhoneticTemplate></RightEnvironment></Environment></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>
</PhonologicalRuleDefinitions><Strata><Stratum phonologicalRules="rBare rLeft rBoth"/></Strata></Language></HermitCrabInput>"#;
    let bare = edits(xml, "rBare");
    let left_doc = bare
        .iter()
        .find_map(|(k, d)| (*k == EditKind::AddLeft).then_some(d))
        .expect("AddLeft on rBare");
    let right_doc = bare
        .iter()
        .find_map(|(k, d)| (*k == EditKind::AddRight).then_some(d))
        .expect("AddRight on rBare");
    assert!(left_doc.contains("<Environment><LeftEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass=\"ncVowel\" /></PhoneticSequence></PhoneticTemplate></LeftEnvironment></Environment></PhonologicalSubrule>"));
    assert!(right_doc.contains("<Environment><RightEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass=\"ncVowel\" /></PhoneticSequence></PhoneticTemplate></RightEnvironment></Environment></PhonologicalSubrule>"));

    let partial = edits(xml, "rLeft");
    assert!(partial.iter().all(|(k, _)| *k != EditKind::AddLeft));
    let added_r = partial
        .iter()
        .find_map(|(k, d)| (*k == EditKind::AddRight).then_some(d))
        .expect("AddRight on rLeft");
    assert!(added_r.contains("<LeftEnvironment><PhoneticTemplate><PhoneticSequence><Segment segment=\"c\"/></PhoneticSequence></PhoneticTemplate></LeftEnvironment><RightEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass=\"ncVowel\" /></PhoneticSequence></PhoneticTemplate></RightEnvironment></Environment>"));

    let both = edits(xml, "rBoth");
    assert!(both
        .iter()
        .all(|(k, _)| !matches!(k, EditKind::AddLeft | EditKind::AddRight)));
}

#[test]
fn rhs_other_skips_outputs_with_out_of_scope_alpha_variables() {
    let xml = r#"<HermitCrabInput><Language><PhonologicalRuleDefinitions>
<PhonologicalRule id="rAlpha"><VariableFeatures><VariableFeature id="varPlace" name="α" phonologicalFeature="fPlace"/></VariableFeatures><PhoneticInput><PhoneticSequence><Segment segment="a"/></PhoneticSequence></PhoneticInput><PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence><SimpleContext naturalClass="nc"><AlphaVariables><AlphaVariable variableFeature="varPlace" polarity="plus"/></AlphaVariables></SimpleContext></PhoneticSequence></PhoneticOutput></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>
<PhonologicalRule id="rPlain"><PhoneticInput><PhoneticSequence><Segment segment="b"/></PhoneticSequence></PhoneticInput><PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence><Segment segment="c"/></PhoneticSequence></PhoneticOutput></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>
<PhonologicalRule id="rTarget"><PhoneticInput><PhoneticSequence><Segment segment="d"/></PhoneticSequence></PhoneticInput><PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence><Segment segment="e"/></PhoneticSequence></PhoneticOutput></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>
</PhonologicalRuleDefinitions><Strata><Stratum phonologicalRules="rAlpha rPlain rTarget"/></Strata></Language></HermitCrabInput>"#;
    let rhs_other = edits(xml, "rTarget")
        .into_iter()
        .find_map(|(k, doc)| (k == EditKind::RhsOther).then_some(doc))
        .expect("expected RhsOther edit from rPlain");
    assert!(rhs_other.contains(
        "<PhonologicalRule id=\"rTarget\"><PhoneticInput><PhoneticSequence><Segment segment=\"d\"/></PhoneticSequence></PhoneticInput><PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence><Segment segment=\"c\"/></PhoneticSequence></PhoneticOutput>"
    ));
    let only_alpha = xml.replace(
        "<PhonologicalRule id=\"rPlain\"><PhoneticInput><PhoneticSequence><Segment segment=\"b\"/></PhoneticSequence></PhoneticInput><PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence><Segment segment=\"c\"/></PhoneticSequence></PhoneticOutput></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>\n",
        "",
    );
    assert!(edits(&only_alpha, "rTarget")
        .into_iter()
        .all(|(k, _)| k != EditKind::RhsOther));
}
