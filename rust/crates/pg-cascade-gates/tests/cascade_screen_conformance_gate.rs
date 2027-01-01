//! ADR 0017's completeness gate: the screen answers no to no conformance word with an expected analysis (#655).

use std::collections::BTreeMap;
use std::path::PathBuf;

use pg_cascade::layer::{Layer, ReduceCaps, Reduction};
use pg_cascade::screen::{Screen, ScreenCaps, Screened};
use pg_cascade::{BuildMeter, ExtraTop};
use pg_foma::cascade_analyzer::CascadeAnalyzer;
use pg_foma::cascade_intersect::{
    build_cascade_capped, build_cascade_staged, check_all, template_stage_need, BuildError, OpCaps,
    StageNeed, TemplateStage, FOMA_BUILD_UNITS,
};
use pg_grammar::model::Grammar;
use serde_json::{json, Value};

/// The `--morphemes sets` completeness check. It does not exist yet, so the summary says it did not run.
const SET_CHECK: &str = "not run: --morphemes sets does not exist yet (ADR 0017); until it does a row is judged on its outcome alone";

/// A word the analyzer alphabet cannot tokenize. Screen-level, not a construct: it must not hit an expected word.
const UNKNOWN_CHARACTER: &str = "unknown-character";

/// Ratchet floors, measured 134 grammars and 1263 yes after W6: raise them as admission grows.
const MIN_ADMITTED_GRAMMARS: u64 = 125;
const MIN_EXPECTED_YES: u64 = 1200;

fn construct_reason(construct: &str) -> String {
    format!("construct.{}", construct.replace(' ', "-").to_lowercase())
}

#[derive(Default)]
struct Counts {
    expected_words: u64,
    yes: u64,
    no: u64,
    undecided: u64,
    rejected_words: u64,
    rejected_undecided: u64,
    over_report: u64,
    reasons: BTreeMap<String, u64>,
    /// Undecided expected words whose reason is not a `construct.*` refusal (budget, unknown character, ...).
    screen_level_on_expected: BTreeMap<String, u64>,
}

impl Counts {
    fn undecided(&mut self, expected: bool, reason: String) {
        self.undecided += 1;
        self.rejected_undecided += u64::from(!expected);
        if expected && !reason.starts_with("construct.") {
            *self
                .screen_level_on_expected
                .entry(reason.clone())
                .or_default() += 1;
        }
        *self.reasons.entry(reason).or_default() += 1;
    }

    fn words(&self) -> u64 {
        self.expected_words + self.rejected_words + self.undecided
    }

    fn add(&mut self, other: &Counts) {
        self.expected_words += other.expected_words;
        self.yes += other.yes;
        self.no += other.no;
        self.undecided += other.undecided;
        self.rejected_words += other.rejected_words;
        self.rejected_undecided += other.rejected_undecided;
        self.over_report += other.over_report;
        for (reason, n) in &other.reasons {
            *self.reasons.entry(reason.clone()).or_default() += n;
        }
        for (reason, n) in &other.screen_level_on_expected {
            *self
                .screen_level_on_expected
                .entry(reason.clone())
                .or_default() += n;
        }
    }

    fn json(&self) -> Value {
        json!({
            "expectedWords": self.expected_words,
            "yes": self.yes,
            "no": self.no,
            "undecided": self.undecided,
            "undecidedOnExpectedWords": self.undecided - self.rejected_undecided,
            "undecidedReasons": self.reasons,
            "screenLevelUndecidedOnExpected": self.screen_level_on_expected,
            "wordsHcRejects": self.rejected_words + self.rejected_undecided,
            "rejectedDecided": self.rejected_words,
            "overReport": self.over_report,
        })
    }
}

fn tokens_of(analyzer: &CascadeAnalyzer, word: &str) -> Option<Vec<u32>> {
    let ids = &analyzer.layers().char_ids;
    pg_grammar::nfd::nfd(word)
        .chars()
        .map(|c| ids.get(&c).copied())
        .collect()
}

/// How one run's grammar answers: a build refusal for every word, or a screen.
enum Engine {
    Refused(String),
    /// Analyzer, reduced screen, raw screen (the differential), reduced screen with the template stage, and optional required-slots stage.
    Screen(
        &'static CascadeAnalyzer,
        Box<Screen>,
        Box<Screen>,
        Box<Screen>,
        Option<Box<Screen>>,
    ),
}

#[derive(Default)]
struct BuildStats {
    refused: BTreeMap<String, u64>,
    kinds: [u64; 3],
    stages: u64,
    binds: u64,
    coreach_attached: u64,
    coreach_refused: u64,
}

fn engine(
    label: &str,
    grammar: &'static std::sync::Arc<Grammar>,
    stats: &mut BuildStats,
) -> Engine {
    let refusals = check_all(grammar, false);
    for r in &refusals {
        *stats.refused.entry(r.construct.to_string()).or_default() += 1;
    }
    if let Some(first) = refusals.first() {
        return Engine::Refused(construct_reason(first.construct));
    }
    let mut meter = BuildMeter::default_limits();
    let caps = OpCaps::SCREEN;
    match build_cascade_capped(grammar, false, &mut meter, FOMA_BUILD_UNITS, caps) {
        Ok((layers, _)) => {
            // leaked: the screen borrows the layers for the run, and a test process is short
            let analyzer: &'static CascadeAnalyzer =
                Box::leak(Box::new(CascadeAnalyzer::new(layers)));
            let refs: &'static [&'static dyn Layer] =
                Box::leak(analyzer.layers().layer_refs().into_boxed_slice());
            let reduced: &'static _ = Box::leak(Box::new(
                analyzer.layers().screen_layers(ReduceCaps::default()),
            ));
            for layer in reduced.layers() {
                stats.kinds[layer.reduction() as usize] += 1;
            }
            let reduced_refs: &'static [&'static dyn Layer] =
                Box::leak(reduced.refs().into_boxed_slice());
            let mut staged_refs = reduced_refs;
            let mut req_staged = None;
            let guessing = grammar.guess_roots
                && grammar
                    .entries
                    .iter()
                    .any(|e| e.allomorphs.iter().any(|a| a.is_pattern));
            let need = template_stage_need(grammar);
            if need >= StageNeed::Short {
                stats.stages += 1;
                stats.binds += u64::from(need == StageNeed::Binds);
                let (stage_layers, _) = build_cascade_staged(
                    grammar,
                    false,
                    &mut BuildMeter::default_limits(),
                    FOMA_BUILD_UNITS,
                    caps,
                    Some(TemplateStage {
                        required_slots: false,
                    }),
                )
                .unwrap_or_else(|e| panic!("{label}: the template stage does not build: {e:?}"));
                let stage_layers: &'static _ = Box::leak(Box::new(stage_layers));
                let stage_reduced: &'static _ =
                    Box::leak(Box::new(stage_layers.screen_layers(ReduceCaps::default())));
                let stage_refs: &'static [&'static dyn Layer] =
                    Box::leak(stage_reduced.refs().into_boxed_slice());
                staged_refs = stage_refs;
                if need == StageNeed::Binds && !guessing {
                    let (req_layers, _) = build_cascade_staged(
                        grammar,
                        false,
                        &mut BuildMeter::default_limits(),
                        FOMA_BUILD_UNITS,
                        caps,
                        Some(TemplateStage {
                            required_slots: true,
                        }),
                    )
                    .unwrap_or_else(|e| {
                        panic!("{label}: the required-slots stage does not build: {e:?}")
                    });
                    let req_layers: &'static _ = Box::leak(Box::new(req_layers));
                    let req_reduced: &'static _ =
                        Box::leak(Box::new(req_layers.screen_layers(ReduceCaps::default())));
                    let req_refs: &'static [&'static dyn Layer] =
                        Box::leak(req_reduced.refs().into_boxed_slice());
                    let mut req_screen = Screen::new(req_refs, ScreenCaps::default());
                    if let Some(reason) = req_screen.refusal() {
                        panic!("{label}: the required-slots stage screen is refused: {reason:?}");
                    }
                    match req_screen.add_coreach(&mut BuildMeter::default_limits()) {
                        Ok(()) => stats.coreach_attached += u64::from(req_screen.has_coreach()),
                        Err(e) => {
                            stats.coreach_refused += 1;
                            println!("{label}: req_screen.add_coreach refused: {e:?}");
                        }
                    }
                    req_staged = Some(Box::new(req_screen));
                }
            }
            let mut staged = Screen::new(staged_refs, ScreenCaps::default());
            if let Some(reason) = staged.refusal() {
                panic!("{label}: the template stage's screen is refused: {reason:?}");
            }
            if guessing {
                let top = ExtraTop::sigma_star(staged.universe())
                    .unwrap_or_else(|| panic!("{label}: the guess overlay does not fit"));
                staged.set_guess_top(top).unwrap();
            }
            match staged.add_coreach(&mut BuildMeter::default_limits()) {
                Ok(()) => stats.coreach_attached += u64::from(staged.has_coreach()),
                Err(e) => {
                    stats.coreach_refused += 1;
                    println!("{label}: staged.add_coreach refused: {e:?}");
                }
            }
            let mut reduced_screen = Screen::new(reduced_refs, ScreenCaps::default());
            match reduced_screen.add_coreach(&mut BuildMeter::default_limits()) {
                Ok(()) => stats.coreach_attached += u64::from(reduced_screen.has_coreach()),
                Err(e) => {
                    stats.coreach_refused += 1;
                    println!("{label}: reduced_screen.add_coreach refused: {e:?}");
                }
            }
            let mut raw_screen = Screen::new(refs, ScreenCaps::default());
            if guessing {
                // the service keeps this Σ* head-root overlay for a guessing grammar with a lexical pattern
                let top = ExtraTop::sigma_star(reduced_screen.universe())
                    .unwrap_or_else(|| panic!("{label}: the guess overlay does not fit"));
                reduced_screen.set_guess_top(top.clone()).unwrap();
                raw_screen.set_guess_top(top).unwrap();
            }
            // Keep `raw` without `add_coreach` so any wrong prune on `reduced_screen` shows up as a differential mismatch.
            Engine::Screen(
                analyzer,
                Box::new(reduced_screen),
                Box::new(raw_screen),
                Box::new(staged),
                req_staged,
            )
        }
        Err(BuildError::Refused(r)) => Engine::Refused(construct_reason(r.construct)),
        Err(BuildError::Budget(_)) => Engine::Refused("budget.construction".into()),
        Err(BuildError::Accounting(_)) => Engine::Refused("construct.unaccounted".into()),
    }
}

#[test]
fn the_screen_loses_no_conformance_reading() {
    let fixtures = pg_conformance_fixtures::discover();
    let mut total = Counts::default();
    let mut per_grammar = BTreeMap::new();
    let mut stats = BuildStats::default();
    let mut losses: Vec<Value> = Vec::new();
    let (mut runs, mut admitted_runs, mut refused_runs) = (0u64, 0u64, 0u64);
    let (mut grammars, mut admitted_grammars) = (0u64, 0u64);
    let (mut compared, mut differences) = (0u64, 0u64);
    let mut stage_no = 0u64;
    // Words where only the raw screen is undecided (its product budget), by grammar; any other difference is a failure.
    let mut raw_budget_only: BTreeMap<String, u64> = BTreeMap::new();

    for fixture in &fixtures {
        let listed = fixture.load_words_yaml();
        if listed.expect_crash {
            continue;
        }
        let more = listed.variants.iter().map(|v| (&v.morpher, &v.words));
        let mut counts = Counts::default();
        let mut any_admitted = false;
        let mut any_run = false;
        for (settings, entries) in std::iter::once((&listed.morpher, &listed.words)).chain(more) {
            let Ok(mut loaded) = pg_grammar::load(&fixture.load_grammar_xml()) else {
                continue;
            };
            settings.apply_to(&mut loaded);
            let grammar: &'static std::sync::Arc<Grammar> =
                Box::leak(Box::new(std::sync::Arc::new(loaded)));
            let explicit_guess = settings.guess_roots.is_some();
            let mut engine = engine(&fixture.label(), grammar, &mut stats);
            runs += 1;
            any_run = true;
            match &engine {
                Engine::Screen(..) => {
                    admitted_runs += 1;
                    any_admitted = true;
                }
                Engine::Refused(_) => refused_runs += 1,
            }
            for entry in entries {
                if entry.expect_skip || !entry.adapter_visible_for_guess_roots(explicit_guess) {
                    continue;
                }
                let expected = !entry.expect_fail && !entry.parses.is_empty();
                let outcome: Result<Screened, String> = match &mut engine {
                    Engine::Refused(reason) => Err(reason.clone()),
                    Engine::Screen(analyzer, screen, raw, staged, req_staged) => {
                        match tokens_of(analyzer, &entry.word) {
                            Some(tokens) => {
                                let answer = screen.screen(&tokens);
                                compared += 1;
                                let raw_answer = raw.screen(&tokens);
                                if answer != raw_answer {
                                    if matches!(&raw_answer, Screened::Undecided(r) if r.code().starts_with("budget."))
                                        && !matches!(answer, Screened::Undecided(_))
                                    {
                                        *raw_budget_only.entry(fixture.label()).or_default() += 1;
                                    } else {
                                        differences += 1;
                                    }
                                }
                                let narrowed = staged.screen(&tokens);
                                if answer == Screened::Yes && narrowed == Screened::No {
                                    stage_no += 1;
                                }
                                assert!(
                                    narrowed != Screened::Yes || answer == Screened::Yes,
                                    "{}: the stage says yes where the plain screen does not",
                                    fixture.label()
                                );
                                if let Some(req) = req_staged.as_mut() {
                                    let req_answer = req.screen(&tokens);
                                    assert!(
                                        req_answer != Screened::Yes || narrowed == Screened::Yes,
                                        "{}: required_slots says yes where staged does not",
                                        fixture.label()
                                    );
                                    if expected {
                                        assert_ne!(
                                            req_answer,
                                            Screened::No,
                                            "{} {}: required_slots lost an expected conformance reading",
                                            fixture.label(),
                                            entry.word
                                        );
                                    }
                                }
                                Ok(narrowed)
                            }
                            None => Err(UNKNOWN_CHARACTER.to_string()),
                        }
                    }
                };
                let (is_yes, is_no) = match outcome {
                    Ok(Screened::Yes) => (true, false),
                    Ok(Screened::No) => (false, true),
                    Ok(Screened::Undecided(r)) => {
                        counts.undecided(expected, r.code().to_string());
                        continue;
                    }
                    Err(reason) => {
                        counts.undecided(expected, reason);
                        continue;
                    }
                };
                if expected {
                    counts.expected_words += 1;
                    counts.yes += u64::from(is_yes);
                    counts.no += u64::from(is_no);
                    if is_no {
                        losses.push(json!({
                            "grammar": fixture.label(),
                            "wordform": entry.word,
                            "expected": entry.expected_signature(),
                        }));
                    }
                } else {
                    counts.rejected_words += 1;
                    counts.over_report += u64::from(is_yes);
                }
            }
        }
        if any_run {
            grammars += 1;
            admitted_grammars += u64::from(any_admitted);
        }
        total.add(&counts);
        per_grammar.insert(fixture.label(), counts.json());
    }

    let rate = |n: u64, d: u64| if d == 0 { 0.0 } else { n as f64 / d as f64 };
    let summary = json!({
        "gate": "ADR 0017 screen completeness, --morphemes none",
        "conformanceCommit": std::fs::read_to_string(
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../conformance.commit"))
            .unwrap_or_default().trim(),
        "scope": std::env::var(pg_conformance_fixtures::SCOPE_ENV).unwrap_or_default(),
        "setCheck": SET_CHECK,
        "losses": losses,
        "lossCount": losses.len(),
        "grammars": grammars,
        "admittedGrammars": admitted_grammars,
        "runs": runs,
        "admittedRuns": admitted_runs,
        "refusedRuns": refused_runs,
        "refusalsByConstruct": stats.refused,
        "reducedLayers": {
            "minimal": stats.kinds[Reduction::Minimal as usize],
            "quotient": stats.kinds[Reduction::Quotient as usize],
            "raw": stats.kinds[Reduction::Raw as usize],
        },
        "templateStageRuns": stats.stages,
        "templateStageBindsRuns": stats.binds,
        "templateStageNo": stage_no,
        "coreachAttached": stats.coreach_attached,
        "coreachRefused": stats.coreach_refused,
        "rawDifferential": { "compared": compared, "differences": differences, "rawBudgetOnly": raw_budget_only },
        "totals": total.json(),
        "overReportRate": rate(total.over_report, total.rejected_words),
        "undecidedRate": rate(total.undecided, total.words()),
        "perGrammar": per_grammar,
    });
    let out = std::env::var_os("PANGLOSS_SCREEN_GATE_SUMMARY")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("cascade-screen-conformance-gate.json")
        });
    std::fs::write(&out, serde_json::to_string_pretty(&summary).unwrap())
        .unwrap_or_else(|e| panic!("write {}: {e}", out.display()));

    assert!(
        !fixtures.is_empty() && total.words() > 300,
        "the gate saw too little: {}",
        summary["totals"]
    );
    assert!(
        stats.binds >= 3,
        "fewer than three conformance runs build a binding template stage ({}), so the gate exercises it less than it did",
        stats.binds
    );
    assert!(
        stats.stages > 0,
        "no conformance grammar builds a template stage, so the gate does not exercise it"
    );
    assert_eq!(
        stats.coreach_refused, 0,
        "add_coreach refused {} screen(s) under default limits",
        stats.coreach_refused
    );
    assert!(
        stats.coreach_attached >= MIN_ADMITTED_GRAMMARS,
        "too few screens attached a co-reachability table: {} (floor {MIN_ADMITTED_GRAMMARS})",
        stats.coreach_attached
    );
    assert!(
        admitted_grammars >= MIN_ADMITTED_GRAMMARS && total.yes >= MIN_EXPECTED_YES,
        "admission regressed: {admitted_grammars} admitted grammars (floor {MIN_ADMITTED_GRAMMARS}), {} yes (floor {MIN_EXPECTED_YES}): {}",
        total.yes,
        summary["totals"]
    );
    assert!(
        total.screen_level_on_expected.is_empty(),
        "expected words went undecided for a screen-level reason: {:?}",
        total.screen_level_on_expected
    );
    assert!(
        raw_budget_only.is_empty(),
        "the reduced screen decides words the raw screen cannot: {raw_budget_only:?}"
    );
    assert_eq!(
        differences, 0,
        "the screen over reduced layers differs from the screen over raw layers on {differences} of {compared} words"
    );
    assert!(
        losses.is_empty(),
        "the screen lost {} HermitCrab readings; summary at {}: {}",
        losses.len(),
        out.display(),
        serde_json::to_string(&losses).unwrap()
    );
}

/// The `--query` path refuses a deleting rule beside partial rules (`construct.phonology-deletion-with-partial-rules`) because its premise is a per-layer surface tape. Plain `screen` has no such premise: it runs the composed cascade, where an iterative deletion layer is widened and every layer contains the identity. This pins that on every conformance grammar with that shape: an expected word is never `no` (the screen may be refused or `yes`), and the named upstream fixture is admitted and answers `yes` for its deleted-material words (`lipkt`, `lipktr`).
#[test]
fn a_deleting_rule_beside_partial_rules_never_loses_a_reading_on_the_screen_with_and_without_the_stage(
) {
    let (mut shaped, mut expected_checked, mut named_yes) = (0u64, 0u64, 0u64);
    for fixture in pg_conformance_fixtures::discover() {
        let listed = fixture.load_words_yaml();
        if listed.expect_crash {
            continue;
        }
        let Ok(mut loaded) = pg_grammar::load(&fixture.load_grammar_xml()) else {
            continue;
        };
        if !pg_foma::cascade_intersect::query::deletes_with_partial_rules(&loaded) {
            continue;
        }
        listed.morpher.apply_to(&mut loaded);
        if listed.morpher.guess_roots == Some(true) {
            continue;
        }
        shaped += 1;
        let grammar: &'static std::sync::Arc<Grammar> =
            Box::leak(Box::new(std::sync::Arc::new(loaded)));
        let named = fixture.label() == "machine:edge-cases/partial-rule-deleted-material";
        let mut ignored = BuildStats::default();
        let Engine::Screen(analyzer, _, _, mut screen, _) =
            engine(&fixture.label(), grammar, &mut ignored)
        else {
            assert!(!named, "the deleted-material fixture must be admitted");
            continue;
        };
        for entry in &listed.words {
            if entry.expect_skip || entry.expect_fail || entry.parses.is_empty() {
                continue;
            }
            let Some(tokens) = tokens_of(analyzer, &entry.word) else {
                continue;
            };
            let answer = screen.screen(&tokens);
            assert!(
                !matches!(answer, Screened::No),
                "{} {}: HermitCrab parses it and the screen said no",
                fixture.label(),
                entry.word
            );
            expected_checked += 1;
            named_yes += u64::from(named && matches!(answer, Screened::Yes));
        }
    }
    println!("deleting-with-partial grammars {shaped}, expected words checked {expected_checked}, named fixture yes {named_yes}");
    assert!(
        shaped > 0 && expected_checked > 0,
        "no conformance grammar pairs a deleting rule with partial rules"
    );
    assert!(
        named_yes >= 2,
        "lipkt and lipktr must both be yes, got {named_yes}"
    );
}
