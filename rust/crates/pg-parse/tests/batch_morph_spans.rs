//! `ParseOptions::morph_spans` through `parse_word_run`: each parse reading's per-morph surface spans, on conformance fixtures and against `generate`'s.

use pg_grammar::compile::test_support::compile_grammar;

use std::collections::HashSet;

use pg_conformance_fixtures::require_fixture;
use pg_featstruct::FeatureStruct;
use pg_grammar_model::model::{
    AllomorphOwner, Grammar, LexEntryId, MRuleId, MorphRuleDef, OutputAction,
};
use pg_parse::morpher::{ParseSpans, TracedGenerateLimits};
use pg_parse::{project_parse_analysis_with_morphemes, GenMorpheme, Morpher, ParseOptions};
use unicode_normalization::UnicodeNormalization;

/// The fixture's grammar with synthetic source GUIDs, which an XML grammar lacks and the FieldWorks projection needs; circumfix allomorphs get two forms.
fn load(fixture: (&str, &str)) -> std::sync::Arc<Grammar> {
    guid_grammar(&require_fixture(fixture.0, fixture.1))
}

/// The circumfix allomorphs are the affix allomorphs whose output inserts a half on each side of what it copies and nothing inside it (one that also infixes is a single record); the form GUIDs the FieldWorks projection needs follow from that, never from how often an allomorph occurs in a reading (a root repeated in a compound and an affix applied twice both occur twice).
fn guid_grammar(fixture: &pg_conformance_fixtures::FixtureRef) -> std::sync::Arc<Grammar> {
    let one_form = with_guids(fixture.load_grammar(), &HashSet::new());
    let two_form = circumfix_allomorphs(&one_form);
    std::sync::Arc::new(with_guids(fixture.load_grammar(), &two_form))
}

fn circumfix_allomorphs(g: &Grammar) -> HashSet<usize> {
    let inserts = |a: &OutputAction| {
        matches!(
            a,
            OutputAction::InsertSegments { .. } | OutputAction::InsertContext(_)
        )
    };
    g.mrules
        .iter()
        .filter_map(MorphRuleDef::affix_allomorphs)
        .flatten()
        .filter(|a| {
            let copy = |x: &OutputAction| matches!(x, OutputAction::Copy(_));
            match (a.rhs.iter().position(copy), a.rhs.iter().rposition(copy)) {
                (Some(first), Some(last)) => {
                    first > 0
                        && last + 1 < a.rhs.len()
                        && a.rhs[..first].iter().all(inserts)
                        && a.rhs[last + 1..].iter().all(inserts)
                        && a.rhs[first..=last].iter().all(|x| !inserts(x))
                }
                _ => false,
            }
        })
        .map(|a| a.id.0 as usize)
        .collect()
}

fn with_guids(mut g: Grammar, two_form: &HashSet<usize>) -> Grammar {
    let guid = |a: usize, b: usize| format!("{:08x}-0000-4000-8000-{:012x}", a + 1, b + 1);
    for (i, source) in g.allomorph_sources.iter_mut().enumerate() {
        let slots = if two_form.contains(&i) { 2 } else { 1 };
        source.form_guids = (0..slots).map(|k| Some(guid(i, k))).collect();
    }
    for (i, morpheme) in g.morphemes.iter_mut().enumerate() {
        morpheme.source_msa_guid = Some(guid(i, 0));
    }
    g
}

/// A run's segment range and byte offsets.
type Run = ((usize, usize), Option<(usize, usize)>);

/// What one morph got: its runs with their text, or the typed null.
#[derive(Debug, PartialEq, Eq, Clone)]
enum Got {
    Runs(Vec<(usize, usize)>),
    Null(&'static str),
}

fn runs(list: &[(usize, usize)]) -> Got {
    Got::Runs(list.to_vec())
}

/// One reading: its morphs' ids in surface order and their spans.
struct Reading {
    morph_ids: Vec<String>,
    /// The grammar morpheme behind each of `morph_ids`.
    morphemes: Vec<u32>,
    /// The grammar morpheme of every occurrence in the analysis, one per record: the projection lists a morph once however often it occurs, so a root repeated in a compound shows here twice and in `morphemes` once.
    occurrence_morphemes: Vec<u32>,
    spans: ParseSpans,
}

impl Reading {
    fn got(&self, morph_id: &str) -> Got {
        let item = self.morph_ids.iter().position(|id| id == morph_id).unwrap();
        let m = &self.spans.spans.morphemes[item];
        match (&m.spans, &m.reason) {
            (Some(list), None) => Got::Runs(list.iter().map(|s| s.segments).collect()),
            (None, Some(reason)) => Got::Null(reason.code),
            other => panic!("spans and reason must exclude each other: {other:?}"),
        }
    }

    /// Each morph id once, in surface order.
    fn unique_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = Vec::new();
        for id in &self.morph_ids {
            if !ids.contains(id) {
                ids.push(id.clone());
            }
        }
        ids
    }

    /// All items of `morph_id` together: every run, in surface order, or the first typed null.
    fn merged(&self, morph_id: &str) -> Got {
        let mut all = Vec::new();
        for (item, id) in self.morph_ids.iter().enumerate() {
            if id != morph_id {
                continue;
            }
            let m = &self.spans.spans.morphemes[item];
            match (&m.spans, &m.reason) {
                (Some(list), None) => all.extend(list.iter().map(|s| s.segments)),
                (None, Some(reason)) => return Got::Null(reason.code),
                other => panic!("spans and reason must exclude each other: {other:?}"),
            }
        }
        all.sort();
        Got::Runs(all)
    }

    /// Runs, unattributed runs and text must account for the surface exactly once, whoever computed them.
    fn assert_invariants(&self, label: &str) {
        let spans = &self.spans.spans;
        assert_eq!(spans.morphemes.len(), self.morph_ids.len(), "{label}");
        let mut covered: Vec<Run> = Vec::new();
        for m in &spans.morphemes {
            assert_eq!(m.spans.is_none(), m.reason.is_some(), "{label}: {m:?}");
            covered.extend(m.spans.iter().flatten().map(|s| (s.segments, s.offsets)));
        }
        covered.extend(
            spans
                .unattributed
                .iter()
                .map(|u| (u.span.segments, u.span.offsets)),
        );
        covered.sort();
        let mut next = 0;
        let mut text = String::new();
        let mut all_offsets = true;
        for ((start, end), offsets) in &covered {
            assert_eq!(*start, next, "{label}: gap or overlap in {spans:?}");
            assert!(start < end, "{label}: empty run");
            next = *end;
            match offsets {
                Some((a, b)) => text.push_str(&self.spans.surface[*a..*b]),
                None => all_offsets = false,
            }
        }
        assert_eq!(next, spans.segment_count, "{label}: runs stop short");
        if all_offsets {
            assert_eq!(
                text, self.spans.surface,
                "{label}: text does not rebuild the surface"
            );
        }
    }

    fn text(&self, morph_id: &str) -> Vec<Option<String>> {
        let item = self.morph_ids.iter().position(|id| id == morph_id).unwrap();
        let nfd = &self.spans.surface;
        self.spans.spans.morphemes[item]
            .spans
            .iter()
            .flatten()
            .map(|s| s.offsets.map(|(a, b)| nfd[a..b].to_string()))
            .collect()
    }

    fn unattributed(&self) -> Vec<(usize, usize, &'static str)> {
        self.spans
            .spans
            .unattributed
            .iter()
            .map(|u| (u.span.segments.0, u.span.segments.1, u.reason.code))
            .collect()
    }
}

/// Every reading of `word` that projects, and a line for each that does not.
fn readings_counting_failures(
    g: &std::sync::Arc<Grammar>,
    word: &str,
) -> (Vec<Reading>, Vec<String>) {
    let mut failures = Vec::new();
    let found = readings_with(g, word, &mut failures);
    (found, failures)
}

/// Every reading of `word`; one that fails projection is a test failure.
fn readings(g: &std::sync::Arc<Grammar>, word: &str) -> Vec<Reading> {
    let (found, failures) = readings_counting_failures(g, word);
    assert!(failures.is_empty(), "{word}: {failures:?}");
    found
}

fn readings_with(
    g: &std::sync::Arc<Grammar>,
    word: &str,
    failures: &mut Vec<String>,
) -> Vec<Reading> {
    let morpher = Morpher::new(g.clone(), usize::MAX);
    let opts = ParseOptions::default().with_morph_spans(true);
    let (outcome, reports) = morpher.parse_word_run(word, &opts, &pg_parse::ParseRun::default());
    let spans = reports.spans;
    assert_eq!(
        spans.len(),
        outcome.structured.len(),
        "{word}: one answer per reading"
    );
    outcome
        .structured
        .iter()
        .zip(spans)
        .filter_map(|(analysis, spans)| {
            let ids = match project_parse_analysis_with_morphemes(analysis, g) {
                Ok(projected) => projected.morphemes,
                Err(e) => {
                    failures.push(format!("{word}: {e:?}"));
                    return None;
                }
            };
            Some(Reading {
                morphemes: ids.clone(),
                occurrence_morphemes: analysis
                    .morph_occurrences
                    .iter()
                    .map(|o| o.morpheme_id)
                    .collect(),
                morph_ids: ids
                    .iter()
                    .map(|&id| {
                        g.morphemes[id as usize]
                            .morph_id
                            .clone()
                            .unwrap_or_default()
                    })
                    .collect(),
                spans: spans.expect("a projected reading has a span answer"),
            })
        })
        .collect()
}

/// The one reading of `word` whose morphs are exactly `morphs`.
fn reading(fixture: (&str, &str), word: &str, morphs: &[&str]) -> Reading {
    let g = load(fixture);
    let mut found: Vec<Reading> = readings(&g, word)
        .into_iter()
        .filter(|r| {
            let mut have = r.morph_ids.clone();
            have.sort();
            let mut want: Vec<String> = morphs.iter().map(|m| m.to_string()).collect();
            want.sort();
            have == want
        })
        .collect();
    assert!(
        !found.is_empty(),
        "{word} must have a reading of {morphs:?}"
    );
    // Homophonous readings of one morph set must agree.
    for other in &found[1..] {
        assert_eq!(
            other.spans.spans, found[0].spans.spans,
            "{word}: readings of {morphs:?} disagree"
        );
    }
    found.swap_remove(0)
}

#[test]
fn prefix_root_and_suffix_each_get_their_own_run_and_text() {
    let r = reading(
        ("edge-cases", "mpr-gated-exception"),
        "mentanukam",
        &["NPFX", "TANUK", "DELEXCLSRC"],
    );
    assert_eq!(r.got("NPFX"), runs(&[(0, 3)]));
    assert_eq!(r.got("TANUK"), runs(&[(3, 8)]));
    assert_eq!(r.got("DELEXCLSRC"), runs(&[(8, 10)]));
    assert_eq!(r.text("NPFX"), [Some("men".to_string())]);
    assert_eq!(r.text("TANUK"), [Some("tanuk".to_string())]);
    assert_eq!(r.text("DELEXCLSRC"), [Some("am".to_string())]);
    assert_eq!(r.unattributed(), []);
}

#[test]
fn an_infix_splits_the_root_into_two_runs() {
    let r = reading(
        ("edge-cases", "infix-interdigitation"),
        "kpfotab",
        &["KTB", "PFV"],
    );
    assert_eq!(r.got("KTB"), runs(&[(0, 1), (3, 7)]));
    assert_eq!(r.got("PFV"), runs(&[(1, 3)]));
    assert_eq!(
        r.text("KTB"),
        [Some("k".to_string()), Some("otab".to_string())]
    );
    assert_eq!(r.text("PFV"), [Some("pf".to_string())]);
}

#[test]
fn a_truncation_is_a_typed_null_for_every_morph() {
    let fixture = ("edge-cases", "truncate-morphotactic-copy-u");
    let g = load(fixture);
    let all = readings(&g, "a");
    assert!(!all.is_empty(), "the fixture parses a");
    let mut nulls = 0;
    for r in &all {
        for id in &r.morph_ids {
            if r.got(id) == Got::Null("span_unknown_truncation") {
                nulls += 1;
            }
            assert!(
                matches!(r.got(id), Got::Null(_)),
                "{id}: a truncated word reports no span"
            );
        }
    }
    assert!(nulls > 0);
}

#[test]
fn reduplicated_material_belongs_to_the_reduplicating_affix() {
    let r = reading(
        ("edge-cases", "bracket-pattern-reduplication-affix"),
        "kukuma",
        &["PFX", "KUMA"],
    );
    assert_eq!(r.got("PFX"), runs(&[(0, 2)]));
    assert_eq!(r.got("KUMA"), runs(&[(2, 6)]));
    assert_eq!(r.text("PFX"), [Some("ku".to_string())]);
}

#[test]
fn an_epenthetic_segment_is_unattributed_to_its_rule() {
    let r = reading(
        ("edge-cases", "rtl-epenthesis-cursor-after-apply"),
        "uyu",
        &["SUBRULE"],
    );
    assert_eq!(r.got("SUBRULE"), runs(&[(0, 1), (2, 3)]));
    assert_eq!(r.unattributed(), [(1, 2, "inserted_by_rule")]);
}

#[test]
fn an_xml_circumfix_gives_each_half_its_own_run() {
    let fixture = require_fixture("edge-cases", "circumfix-conditioned-halves");
    let g = guid_grammar(&fixture);
    let all = readings(&g, "sfgfvjhfr");
    let r = all
        .iter()
        .find(|r| {
            r.morph_ids
                .iter()
                .filter(|id| *id == "CROSS_crossprod")
                .count()
                == 2
        })
        .expect("a reading with both halves as separate morphs");
    r.assert_invariants("sfgfvjhfr");
    assert_eq!(
        r.morph_ids,
        ["CROSS_crossprod", "ROOT_crossprod", "CROSS_crossprod"]
    );
    let texts: Vec<Vec<Option<String>>> = (0..3)
        .map(|item| {
            r.spans.spans.morphemes[item]
                .spans
                .iter()
                .flatten()
                .map(|s| s.offsets.map(|(a, b)| r.spans.surface[a..b].to_string()))
                .collect()
        })
        .collect();
    let some = |t: &str| vec![Some(t.to_string())];
    assert_eq!(texts, [some("sf"), some("gfvjh"), some("fr")]);
    assert_eq!(r.spans.spans.unattributed, []);
}

/// A FieldWorks project's circumfix halves are two morphs of one morpheme with their own forms.
#[test]
fn a_fieldworks_circumfix_gives_each_half_its_own_run() {
    let project = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data/adhoc-prohibition-circumfix-pairings/project.fwdata");
    let (snapshot, _report) = pg_fwdata::import_file(&project).unwrap();
    let (g, _warnings) = compile_grammar(&snapshot).unwrap();
    let g = std::sync::Arc::new(g);
    let morpher = Morpher::new(g.clone(), usize::MAX);
    let opts = ParseOptions::default().with_morph_spans(true);
    let mut halves = 0;
    for word in ["tagaka", "tagaki", "togaka", "togaki"] {
        let (outcome, reports) =
            morpher.parse_word_run(word, &opts, &pg_parse::ParseRun::default());
        let spans = reports.spans;
        assert!(!outcome.structured.is_empty(), "{word} parses");
        for (analysis, spans) in outcome.structured.iter().zip(spans) {
            let projected = project_parse_analysis_with_morphemes(analysis, &g).unwrap();
            let spans = spans.expect("a projected reading has spans");
            assert_eq!(projected.analysis.morphs.len(), 3, "{word}");
            let text = |item: usize| -> String {
                let runs = spans.spans.morphemes[item].spans.as_ref().expect("no null");
                runs.iter()
                    .map(|s| {
                        let (a, b) = s.offsets.unwrap();
                        &spans.surface[a..b]
                    })
                    .collect()
            };
            assert_eq!(
                [text(0), text(1), text(2)],
                [&word[..2], "ga", &word[4..]],
                "{word}"
            );
            halves += 2;
        }
    }
    assert!(
        halves >= 8,
        "all four pairings project, saw {halves} halves"
    );
}

#[test]
fn a_guessed_root_gets_the_surface_it_guessed() {
    let g = load(("edge-cases", "guesser-pattern-root-fallback"));
    let morpher = Morpher::new(g.clone(), usize::MAX);
    let opts = ParseOptions::default()
        .with_guess_root(true)
        .with_morph_spans(true);
    let (outcome, reports) = morpher.parse_word_run("gag", &opts, &pg_parse::ParseRun::default());
    let spans = reports.spans;
    assert!(outcome.guessed && !outcome.structured.is_empty());
    assert_eq!(spans.len(), outcome.structured.len());
    for spans in spans {
        let spans = spans.expect("a guessed reading has spans");
        let root = &spans.spans.morphemes[0];
        let run = root.spans.as_ref().expect("the guessed root is placed")[0];
        let (a, b) = run.offsets.unwrap();
        assert_eq!(&spans.surface[a..b], "gag");
    }
}

#[test]
fn spans_are_not_tracked_unless_asked() {
    let g = load(("edge-cases", "mpr-gated-exception"));
    let morpher = Morpher::new(g.clone(), usize::MAX);
    let (outcome, reports) = morpher.parse_word_run(
        "mentanukam",
        &ParseOptions::default(),
        &pg_parse::ParseRun::default(),
    );
    let spans = reports.spans;
    assert!(!outcome.structured.is_empty());
    assert!(spans.is_empty());
}

/// How a reading's seed order was found.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SeedOrder {
    /// The reading's own unapplied rules, outermost first.
    Derivation,
    /// No rule order matched the reading; prefixes left to right, then suffixes right to left.
    Position,
}

/// The most assignments of non-head roots to compounding steps one reading may try; a reading with more is unseedable and counted.
const MAX_ASSIGNMENTS: usize = 120;

/// The seeds `generate` may take for `r`: head root, then morphemes in the reading's unapplication order, one seed per non-head assignment.
/// docs/generation.md:37 says only that the order is not surface order; the positional fallback is a heuristic and is counted.
fn seeds_of(
    g: &std::sync::Arc<Grammar>,
    r: &Reading,
) -> Vec<(LexEntryId, Vec<GenMorpheme>, SeedOrder)> {
    let derived = derivation_seeds(g, r);
    if !derived.is_empty() {
        return derived
            .into_iter()
            .map(|(root, seed)| (root, seed, SeedOrder::Derivation))
            .collect();
    }
    seed_by_position(g, r).into_iter().collect()
}

fn seed_by_position(
    g: &std::sync::Arc<Grammar>,
    r: &Reading,
) -> Option<(LexEntryId, Vec<GenMorpheme>, SeedOrder)> {
    // The positional order knows no compounding step, so its seed would generate the uncompounded word and read as a missing surface.
    if compounding_steps(g, r) > 0 {
        return None;
    }
    let entry_of = |m: u32| g.entries.iter().position(|e| e.morpheme.0 == m);
    let roots: Vec<usize> = (0..r.morphemes.len())
        .filter(|&i| entry_of(r.morphemes[i]).is_some())
        .collect();
    let [root_at] = roots[..] else {
        return None;
    };
    let mut seed = Vec::new();
    for (i, &m) in r.morphemes.iter().enumerate() {
        if i != root_at {
            seed.push((i, GenMorpheme::Rule(rule_of_morpheme(g, m)?)));
        }
    }
    // Prefixes are outer the further left they stand, suffixes the further right.
    let (mut prefixes, suffixes): (Vec<_>, Vec<_>) =
        seed.into_iter().partition(|(i, _)| *i < root_at);
    prefixes.extend(suffixes.into_iter().rev());
    let seed = prefixes.into_iter().map(|(_, m)| m).collect();
    Some((
        LexEntryId(entry_of(r.morphemes[root_at])? as u32),
        seed,
        SeedOrder::Position,
    ))
}

fn rule_of_morpheme(g: &std::sync::Arc<Grammar>, morpheme: u32) -> Option<MRuleId> {
    g.mrules
        .iter()
        .position(|r| r.morpheme().is_some_and(|m| m.0 == morpheme))
        .map(|i| MRuleId(i as u32))
}

/// How many compounding rules the reading unapplied; a compounding rule is no morpheme.
fn compounding_steps(g: &std::sync::Arc<Grammar>, r: &Reading) -> usize {
    r.spans
        .unapplied
        .iter()
        .filter(|(rule, _)| rule.is_some_and(|rule| g.mrules[rule.0 as usize].morpheme().is_none()))
        .count()
}

/// The `steps` non-head roots, in no particular order; an infixed head is one root in two runs.
fn non_head_roots(
    g: &std::sync::Arc<Grammar>,
    r: &Reading,
    head: LexEntryId,
    steps: usize,
) -> Option<Vec<LexEntryId>> {
    let mut roots: Vec<LexEntryId> = r
        .occurrence_morphemes
        .iter()
        .filter_map(|&m| g.entries.iter().position(|e| e.morpheme.0 == m))
        .map(|e| LexEntryId(e as u32))
        .collect();
    roots.remove(roots.iter().position(|&e| e == head)?);
    while roots.len() > steps {
        roots.remove(roots.iter().position(|&e| e == head)?);
    }
    (roots.len() == steps).then_some(roots)
}

/// Every distinct order of `roots`, or none when there are more than `MAX_ASSIGNMENTS`.
fn assignments(mut roots: Vec<LexEntryId>) -> Vec<Vec<LexEntryId>> {
    roots.sort();
    let mut all = vec![roots.clone()];
    loop {
        let Some(i) = (1..roots.len()).rev().find(|&i| roots[i - 1] < roots[i]) else {
            return all;
        };
        let j = (i..roots.len())
            .rev()
            .find(|&j| roots[j] > roots[i - 1])
            .unwrap();
        roots.swap(i - 1, j);
        roots[i..].reverse();
        if all.len() == MAX_ASSIGNMENTS {
            return Vec::new();
        }
        all.push(roots.clone());
    }
}

/// The head root and, for each assignment of non-heads to compounding steps, the reading's own unapplied steps, when together they account for exactly the reading's morphemes.
fn derivation_seeds(
    g: &std::sync::Arc<Grammar>,
    r: &Reading,
) -> Vec<(LexEntryId, Vec<GenMorpheme>)> {
    let Some(head) = r.spans.head else {
        return Vec::new();
    };
    let AllomorphOwner::Root(root, _) = g.allomorph_owners[head.0 as usize] else {
        return Vec::new();
    };
    let Some(roots) = non_head_roots(g, r, root, compounding_steps(g, r)) else {
        return Vec::new();
    };
    assignments(roots)
        .into_iter()
        .filter_map(|non_heads| derivation_seed(g, r, root, non_heads))
        .collect()
}

fn derivation_seed(
    g: &std::sync::Arc<Grammar>,
    r: &Reading,
    root: LexEntryId,
    mut non_heads: Vec<LexEntryId>,
) -> Option<(LexEntryId, Vec<GenMorpheme>)> {
    let mut covered = vec![g.entries[root.0 as usize].morpheme.0];
    let mut seed = Vec::new();
    for &(rule, _) in &r.spans.unapplied {
        let affix = rule.and_then(|rule| Some((rule, g.mrules[rule.0 as usize].morpheme()?)));
        if let Some((rule, morpheme)) = affix {
            covered.push(morpheme.0);
            seed.push(GenMorpheme::Rule(rule));
            continue;
        }
        // A compounding rule is no morpheme and its trail slot does not name the non-head root; the reading's other roots do.
        let non_head = non_heads.pop()?;
        covered.push(g.entries[non_head.0 as usize].morpheme.0);
        seed.push(GenMorpheme::NonHead(non_head));
    }
    if !non_heads.is_empty() {
        return None;
    }
    // Only prepend a realizational rule when the trail did not already place it, or it would be queued twice and refused on its second application.
    let mut realizational = Vec::new();
    for &m in &r.morphemes {
        if let Some(rule) = rule_of_morpheme(g, m) {
            if matches!(g.mrules[rule.0 as usize], MorphRuleDef::Realizational(_)) {
                covered.push(m);
                let item = GenMorpheme::Rule(rule);
                if !seed.contains(&item) {
                    realizational.push(item);
                }
            }
        }
    }
    let mut have = r.morphemes.clone();
    have.sort();
    have.dedup();
    covered.sort();
    covered.dedup();
    realizational.extend(seed);
    (have == covered).then_some((root, realizational))
}

/// The realizational features carried by `others`' realizational rules, unified into one `FeatureStruct`.
fn realizational_features(g: &Grammar, others: &[GenMorpheme]) -> FeatureStruct {
    let mut real_fs = FeatureStruct::EMPTY;
    for other in others {
        if let GenMorpheme::Rule(rule) = other {
            if let MorphRuleDef::Realizational(def) = &g.mrules[rule.0 as usize] {
                if let Some(unified) =
                    pg_featstruct::unify(&real_fs, g.fs_interner.get(def.real_fs))
                {
                    real_fs = unified;
                }
            }
        }
    }
    real_fs
}

/// Every answer `generate` gives from `r`'s seed. It renders each segment's first spelling, so the word it makes is matched to the surface the reading's own spans index, not to the input spelling.
fn generate_answers(
    g: &std::sync::Arc<Grammar>,
    r: &Reading,
    (root, others, order): &(LexEntryId, Vec<GenMorpheme>, SeedOrder),
) -> GenerateAnswers {
    let (root, order) = (*root, *order);
    let morpher = Morpher::new(g.clone(), usize::MAX);
    let real_fs = realizational_features(g, others);
    let outcome = morpher.generate_words_traced(
        root,
        others,
        real_fs,
        &TracedGenerateLimits {
            work_limit: 200_000,
            timeout: None,
            max_seeds: 200,
            max_trace_nodes: Some(200_000),
        },
    );
    let mut found = GenerateAnswers {
        answers: Vec::new(),
        surface: false,
        order,
        generated: Vec::new(),
    };
    for seed in &outcome.seeds {
        found
            .generated
            .extend(seed.surfaces.iter().map(|s| s.surface.clone()));
        for surface in seed
            .surfaces
            .iter()
            .filter(|s| s.surface.nfd().collect::<String>() == r.spans.surface)
        {
            found.surface = true;
            for analysis in &surface.morph_spans {
                let mut answer: Vec<(String, Got)> = Vec::new();
                for (item, m) in seed.items.iter().zip(&analysis.spans.morphemes) {
                    let id = g.morphemes[item.morpheme.unwrap().0 as usize]
                        .morph_id
                        .clone()
                        .unwrap_or_default();
                    let got = match (&m.spans, &m.reason) {
                        (Some(list), _) => Got::Runs(list.iter().map(|s| s.segments).collect()),
                        (None, Some(r)) => Got::Null(r.code),
                        _ => unreachable!(),
                    };
                    // One entry per morph id, as `Reading::merged` gives: every run together, or the first typed null.
                    match answer.iter_mut().find(|(other, _)| *other == id) {
                        None => answer.push((id, got)),
                        Some((_, Got::Null(_))) => {}
                        Some((_, mine @ Got::Runs(_))) => match got {
                            Got::Runs(more) => {
                                let Got::Runs(all) = mine else { unreachable!() };
                                all.extend(more);
                                all.sort();
                            }
                            null => *mine = null,
                        },
                    }
                }
                found.answers.push(answer);
            }
        }
    }
    found
}

/// What `generate` gave for one reading's seed.
struct GenerateAnswers {
    /// One per derivation of the word with spans.
    answers: Vec<Vec<(String, Got)>>,
    /// Whether any seed produced the word at all.
    surface: bool,
    order: SeedOrder,
    /// Every surface the seed generated, for the report.
    generated: Vec<String>,
}

/// Why the gate cannot compare a reading, each pinned to an exact count for the suite at `conformance.commit`: rising above or falling below the bound fails the gate.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Exclusion {
    /// More than one assignment of non-head roots to compounding steps generates the reading's surface, and the assignments give the morphs different spans, so none is the reading's own.
    AmbiguousCompounds,
    /// A realizational reading that `generate` failed to reproduce even when seeded with its own realizational features.
    Realizational,
    /// A compound rule that lets its non-head carry affixes (#905, divergence 143): the reading's spans omit the non-head's own rules and `generate` takes only a bare non-head root, so no seed reproduces it.
    AffixedNonHead,
}

impl Exclusion {
    const ALL: [Exclusion; 3] = [
        Exclusion::AmbiguousCompounds,
        Exclusion::Realizational,
        Exclusion::AffixedNonHead,
    ];

    /// Exact expected exclusion count; `assert_eq!` fails on both increases and decreases.
    const fn bound(self) -> usize {
        match self {
            Exclusion::AmbiguousCompounds => 0,
            Exclusion::Realizational => 0,
            Exclusion::AffixedNonHead => 6,
        }
    }
}

/// The named predicate that explains a reading the gate did not compare, or `None` when nothing does.
fn exclusion(g: &std::sync::Arc<Grammar>, r: &Reading) -> Option<Exclusion> {
    let realizational = r.morphemes.iter().any(|&m| {
        rule_of_morpheme(g, m)
            .is_some_and(|rule| matches!(g.mrules[rule.0 as usize], MorphRuleDef::Realizational(_)))
    });
    if realizational {
        return Some(Exclusion::Realizational);
    }
    (compounding_steps(g, r) >= 1
        && g.mrules.iter().any(|m| {
            matches!(m, MorphRuleDef::Compounding(c) if c.inflect_before_compounding || c.derive_before_compounding)
        }))
    .then_some(Exclusion::AffixedNonHead)
}

/// What a sweep saw.
#[derive(Default)]
struct Sweep {
    compared: usize,
    nulls: usize,
    /// Compared with the positional seed because no rule order matched the reading.
    position_seeds: Vec<String>,
    /// No seed could be built; `exclusions` names those a predicate explains.
    unseedable: Vec<String>,
    /// A seed was built and `generate` never produced the word.
    no_surface: Vec<String>,
    /// `generate` produced the word but gave no spans for it.
    surface_without_spans: Vec<String>,
    excluded: std::collections::BTreeMap<Exclusion, usize>,
    /// A reading whose projection failed, so it was never compared.
    projection_failures: Vec<String>,
    /// A compound whose every assignment of non-heads to steps misses the reading: batch and `generate` disagree.
    no_assignment: Vec<String>,
    /// Compared by seeding each assignment of non-heads to steps, and exactly one matched.
    permuted: usize,
    /// Compared though several assignments matched, because every one gave the same spans.
    agreeing: usize,
    /// The most assignments tried for one reading.
    max_assignments: usize,
}

/// Compares every reading of `word` with `generate`'s answers; a reading it cannot reproduce is counted, not dropped.
fn compare_word(label: &str, g: &std::sync::Arc<Grammar>, word: &str, sweep: &mut Sweep) {
    let (found, failures) = readings_counting_failures(g, word);
    sweep
        .projection_failures
        .extend(failures.into_iter().map(|f| format!("{label}: {f}")));
    for r in found {
        r.assert_invariants(&format!("{label}: {word}"));
        let seeds = seeds_of(g, &r);
        sweep.max_assignments = sweep.max_assignments.max(seeds.len());
        let found: Vec<GenerateAnswers> = seeds
            .iter()
            .map(|seed| generate_answers(g, &r, seed))
            .collect();
        let line = format!(
            "{label}: {word}: {} generated {:?}",
            r.morph_ids.join("+"),
            found.iter().map(|f| &f.generated).collect::<Vec<_>>()
        );
        if let [only] = &found[..] {
            let bucket = if !only.surface {
                &mut sweep.no_surface
            } else if only.answers.is_empty() {
                &mut sweep.surface_without_spans
            } else {
                if only.order == SeedOrder::Position {
                    sweep.position_seeds.push(line);
                }
                check(
                    label,
                    word,
                    &r,
                    &only.answers,
                    &mut sweep.compared,
                    &mut sweep.nulls,
                );
                continue;
            };
            match exclusion(g, &r) {
                Some(reason) => *sweep.excluded.entry(reason).or_default() += 1,
                None => bucket.push(line),
            }
        } else if found.is_empty() {
            match exclusion(g, &r) {
                Some(reason) => *sweep.excluded.entry(reason).or_default() += 1,
                None => sweep.unseedable.push(line),
            }
        } else {
            let matching: Vec<&GenerateAnswers> = found
                .iter()
                .filter(|f| f.surface && answers_match(&r, &f.answers))
                .collect();
            // Every matching assignment's matching derivations, with morph identity per span; one distinct answer means all agree.
            let agreed = distinct_matches(
                &mine_of(&r),
                &matching.iter().map(|f| &f.answers[..]).collect::<Vec<_>>(),
            );
            match (matching.len(), agreed.len()) {
                (0, _) => sweep.no_assignment.push(line),
                (1, _) => {
                    sweep.permuted += 1;
                    check(
                        label,
                        word,
                        &r,
                        &matching[0].answers,
                        &mut sweep.compared,
                        &mut sweep.nulls,
                    );
                }
                (_, 1) => {
                    sweep.agreeing += 1;
                    check(
                        label,
                        word,
                        &r,
                        &matching[0].answers,
                        &mut sweep.compared,
                        &mut sweep.nulls,
                    );
                }
                _ => {
                    *sweep
                        .excluded
                        .entry(Exclusion::AmbiguousCompounds)
                        .or_default() += 1
                }
            }
        }
    }
}

/// For every fixture word with a parse, each reading's spans equal an answer `generate` gives for the same morphs.
#[test]
fn batch_spans_equal_generate_spans_on_every_fixture_parse() {
    let mut sweep = Sweep::default();
    for fixture in
        pg_conformance_fixtures::discover_scoped(pg_conformance_fixtures::ConformanceScope::All)
    {
        let yaml = fixture.load_words_yaml();
        if yaml.skip_in_generic_replay().is_some() {
            continue;
        }
        let g = guid_grammar(&fixture);
        for entry in &yaml.words {
            if entry.parses.iter().any(|p| !p.guess) {
                compare_word(&fixture.label(), &g, &entry.word, &mut sweep);
            }
        }
    }
    eprintln!(
        "compared {} ({} with a typed null, {} by assignment seeding, {} agreeing assignments, at most {} assignments, {} positional seeds); excluded {:?}; unexplained: {} unseedable, {} no assignment, {} no surface, {} surface without spans, {} projection failures",
        sweep.compared,
        sweep.nulls,
        sweep.permuted,
        sweep.agreeing,
        sweep.max_assignments,
        sweep.position_seeds.len(),
        sweep.excluded,
        sweep.unseedable.len(),
        sweep.no_assignment.len(),
        sweep.no_surface.len(),
        sweep.surface_without_spans.len(),
        sweep.projection_failures.len()
    );
    let unexplained = |name: &str, list: &[String]| {
        assert!(
            list.is_empty(),
            "{name}: {} readings the gate did not compare:\n{}",
            list.len(),
            list.join("\n")
        );
    };
    unexplained(
        "positional seeds (no rule order matched)",
        &sweep.position_seeds,
    );
    unexplained("unseedable", &sweep.unseedable);
    unexplained("no assignment of non-heads matched", &sweep.no_assignment);
    unexplained("generate made no such surface", &sweep.no_surface);
    unexplained("surface without spans", &sweep.surface_without_spans);
    unexplained("projection failures", &sweep.projection_failures);
    for exclusion in Exclusion::ALL {
        let count = sweep.excluded.get(&exclusion).copied().unwrap_or(0);
        assert_eq!(
            count,
            exclusion.bound(),
            "{exclusion:?}: {count} readings excluded, pinned bound {} (update the bound when the count moves)",
            exclusion.bound()
        );
    }
    assert!(
        sweep.compared > 100,
        "expected a large sweep, compared {}",
        sweep.compared
    );
}

/// An invented grammar over a root `bak` (posN); `rules` are suffix or prefix definitions and `order` their ids.
fn synthetic_grammar(rules: &[String], order: &str) -> std::sync::Arc<Grammar> {
    let xml = format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE HermitCrabInput SYSTEM "HermitCrabInput.dtd">
<HermitCrabInput><Language><Name>Synthetic</Name>
<PartsOfSpeech><PartOfSpeech id="posN"><Name>noun</Name></PartOfSpeech><PartOfSpeech id="posV"><Name>verb</Name></PartOfSpeech></PartsOfSpeech>
<CharacterDefinitionTable id="table1"><Name>Main</Name><SegmentDefinitions>
<SegmentDefinition id="cB"><Representations><Representation>b</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cK"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cP"><Representations><Representation>p</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cS"><Representations><Representation>s</Representation></Representations></SegmentDefinition>
</SegmentDefinitions></CharacterDefinitionTable>
<NaturalClasses><FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass></NaturalClasses>
<Strata><Stratum characterDefinitionTable="table1" morphologicalRuleOrder="unordered" morphologicalRules="{order}"><Name>Main</Name>
<MorphologicalRuleDefinitions>{}</MorphologicalRuleDefinitions>
<LexicalEntries><LexicalEntry id="ROOT" partOfSpeech="posN"><Allomorphs><Allomorph id="ROOT_bak"><PhoneticShape>bak</PhoneticShape></Allomorph></Allomorphs><MorphemeId>ROOT</MorphemeId><Gloss>ROOT</Gloss></LexicalEntry></LexicalEntries>
</Stratum></Strata></Language></HermitCrabInput>"#,
        rules.concat()
    );
    std::sync::Arc::new(with_guids(
        pg_grammar::load(&xml).unwrap_or_else(|e| panic!("test grammar failed to load: {e}")),
        &HashSet::new(),
    ))
}

/// One affix rule that inserts `shape` after (`prefix` false) or before the input, taking `from` to `to`.
fn affix(id: &str, from: &str, to: &str, shape: &str, prefix: bool) -> String {
    let copy = format!(r#"<CopyFromInput index="{id}_s" />"#);
    let insert =
        format!(r#"<InsertSegments><PhoneticShape>{shape}</PhoneticShape></InsertSegments>"#);
    let output = if prefix {
        format!("{insert}{copy}")
    } else {
        format!("{copy}{insert}")
    };
    format!(
        r#"<MorphologicalRule id="{id}" requiredPartsOfSpeech="{from}" outputPartOfSpeech="{to}"><Name>{id}</Name><MorphologicalSubrules><MorphologicalSubrule id="{id}_sub"><MorphologicalInput><PhoneticSequence id="{id}_s"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput><MorphologicalOutput>{output}</MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules><MorphemeId>{id}</MorphemeId></MorphologicalRule>"#
    )
}

/// Two suffixes spelled alike are accepted in either order; each reading's spans must match the derivation of its own order.
#[test]
fn homophonous_affixes_are_compared_against_their_own_order() {
    let g = synthetic_grammar(
        &[
            affix("SFX1", "posN", "posN", "a", false),
            affix("SFX2", "posN", "posN", "a", false),
        ],
        "SFX1 SFX2",
    );
    let mut sweep = Sweep::default();
    compare_word("synthetic", &g, "bakaa", &mut sweep);
    assert!(sweep.unseedable.is_empty() && sweep.no_surface.is_empty());
    assert!(
        sweep.position_seeds.is_empty(),
        "{:?}",
        sweep.position_seeds
    );
    assert_eq!(sweep.compared, 2, "both orders are readings of bakaa");
}

/// A derivational prefix applies before an inflectional suffix that needs its output, so the suffix is the outer morpheme although a prefix stands left of the root.
#[test]
fn a_prefix_applied_before_a_suffix_is_seeded_by_derivation_order() {
    let g = synthetic_grammar(
        &[
            affix("PFX", "posN", "posV", "p", true),
            affix("SFX", "posV", "posV", "s", false),
        ],
        "PFX SFX",
    );
    let mut sweep = Sweep::default();
    compare_word("synthetic", &g, "pbaks", &mut sweep);
    assert!(
        sweep.position_seeds.is_empty(),
        "{:?}",
        sweep.position_seeds
    );
    assert!(sweep.unseedable.is_empty() && sweep.no_surface.is_empty());
    assert_eq!(sweep.compared, 1);
}

/// A root repeated in a compound is one morph id in the projection; the reading is still compared, with the non-head seeded from the analysis's own occurrences.
#[test]
fn a_root_repeated_in_a_compound_is_compared_not_dropped() {
    let g = load(("edge-cases", "spelling-coverage-compound-affix-feeds"));
    let mut sweep = Sweep::default();
    compare_word("repeated-root", &g, "чч", &mut sweep);
    assert!(
        sweep.projection_failures.is_empty(),
        "{:?}",
        sweep.projection_failures
    );
    assert!(sweep.unseedable.is_empty() && sweep.no_surface.is_empty());
    assert!(sweep.position_seeds.is_empty());
    // X+SUF, and the root doubled by each of the two compounding rules.
    assert_eq!(sweep.compared, 3);
}

/// Head `y` with non-heads `x` and `y` reaches `x+y+y` by either order of the two non-heads, so the reading is compared once its assignments give the same spans.
#[test]
fn non_heads_that_commute_are_compared_when_their_spans_agree() {
    let g = load(("edge-cases", "spelling-coverage-compound-depth-limit"));
    let mut sweep = Sweep::default();
    compare_word("depth-limit", &g, "a-p-p", &mut sweep);
    assert!(sweep.unseedable.is_empty() && sweep.no_assignment.is_empty());
    assert!(sweep.no_surface.is_empty() && sweep.projection_failures.is_empty());
    assert_eq!(sweep.excluded.get(&Exclusion::AmbiguousCompounds), None);
    assert_eq!(sweep.agreeing, 2, "both assignments give the same spans");
    assert_eq!(
        sweep.compared, 3,
        "the one-step reading and the two agreeing"
    );
    assert_eq!(sweep.max_assignments, 2);
}

fn check(
    label: &str,
    word: &str,
    r: &Reading,
    answers: &[Vec<(String, Got)>],
    compared: &mut usize,
    nulls: &mut usize,
) {
    let mine = mine_of(r);
    assert!(
        answers_match(r, answers),
        "{label}: {word}: batch {mine:?} is not among generate's {answers:?}"
    );
    *compared += 1;
    if mine.iter().any(|(_, got)| matches!(got, Got::Null(_))) {
        *nulls += 1;
    }
}

/// One entry per morph id, as `generate` is compared.
fn mine_of(r: &Reading) -> Vec<(String, Got)> {
    r.unique_ids()
        .iter()
        .map(|id| (id.clone(), r.merged(id)))
        .collect()
}

/// Whether one of `generate`'s derivations gives every morph of `r` the same spans.
fn answers_match(r: &Reading, answers: &[Vec<(String, Got)>]) -> bool {
    !matching_answers(&mine_of(r), answers).is_empty()
}

/// The derivations among `answers` that give every morph of `r` the same spans.
fn matching_answers<'a>(
    mine: &[(String, Got)],
    answers: &'a [Vec<(String, Got)>],
) -> Vec<&'a Vec<(String, Got)>> {
    answers
        .iter()
        .filter(|answer| {
            mine.iter().all(|(id, got)| {
                answer
                    .iter()
                    .find(|(other, _)| other == id)
                    .is_some_and(|(_, theirs)| {
                        // `generate` does not attribute a morpheme applied twice, and says so; batch gives each application its run.
                        theirs == got || *theirs == Got::Null("repeated_morpheme")
                    })
            })
        })
        .collect()
}

/// The distinct derivations, over every assignment's `answers`, that give `mine`'s spans; the order a derivation lists its morphs in is no difference.
fn distinct_matches(
    mine: &[(String, Got)],
    assignments: &[&[Vec<(String, Got)>]],
) -> Vec<Vec<(String, Got)>> {
    let mut distinct: Vec<Vec<(String, Got)>> = Vec::new();
    for answers in assignments {
        for answer in matching_answers(mine, answers) {
            let mut by_id = answer.clone();
            by_id.sort_by(|a, b| a.0.cmp(&b.0));
            if !distinct.contains(&by_id) {
                distinct.push(by_id);
            }
        }
    }
    distinct
}

/// Assignments that match one reading with different spans for a morph are distinct answers, so the reading stays ambiguous; the same spans listed in another morph order are one.
#[test]
fn assignments_with_different_spans_are_distinct_answers() {
    let run = |a, b| vec![("X".to_string(), Got::Runs(vec![(a, b)]))];
    let mine = run(0, 1);
    let same = [run(0, 1)];
    assert_eq!(distinct_matches(&mine, &[&same[..], &same[..]]).len(), 1);
    // The null stands for any runs, so it matches beside the exact answer and the two disagree.
    let lenient = [vec![("X".to_string(), Got::Null("repeated_morpheme"))]];
    assert_eq!(distinct_matches(&mine, &[&same[..], &lenient[..]]).len(), 2);
    let elsewhere = [run(1, 2)];
    assert_eq!(distinct_matches(&mine, &[&elsewhere[..]]).len(), 0);
    let xy = vec![
        ("X".to_string(), Got::Null("n")),
        ("Y".to_string(), Got::Null("n")),
    ];
    let both = [xy.clone(), vec![xy[1].clone(), xy[0].clone()]];
    assert_eq!(distinct_matches(&xy, &[&both[..]]).len(), 1);
}
