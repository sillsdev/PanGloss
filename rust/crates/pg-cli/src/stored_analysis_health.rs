use std::collections::{BTreeMap, BTreeSet};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

use pg_grammar::grammar_health::code::GrammarHealthCode;
use pg_grammar::grammar_health::diagnostic::GrammarHealthDiagnostic;
use pg_grammar::model::{AllomorphOwner, Grammar, MorphRuleDef, PhonRuleDef};
use pg_parse::{AnalysisProvenance, Morpher, WordAnalysis};
use pg_rules::trace::{TraceSource, TraceType, TreeTraceSink};
use pg_snapshot::{FwClass, FwObjectRef};

pub(crate) const ANALYSIS_WORK_CAP: usize = 10_000_000;

/// Parse work units the default comparison spends across all wordforms before it stops.
pub(crate) const DEFAULT_WORK_BUDGET: usize = 32_000_000;

/// How much of the stored-analysis comparison `grammar-health` runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Coverage {
    /// Compare wordforms in order until this many parse work units are spent.
    Budget(usize),
    /// Compare every wordform; each is still bounded by the per-word analysis cap.
    All,
    /// Run only the checks that do not parse.
    Off,
}

/// The comparison's work limits; tests shrink them to reach each limit on a small fixture.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Limits {
    /// Per-word work cap.
    pub(crate) work_cap: usize,
    /// Total parse work units `bounded` spends.
    pub(crate) work_budget: usize,
}

impl Limits {
    pub(crate) const DEFAULT: Self = Self {
        work_cap: ANALYSIS_WORK_CAP,
        work_budget: DEFAULT_WORK_BUDGET,
    };
}

impl Coverage {
    pub(crate) fn parse(value: &str, limits: Limits) -> Result<Self, String> {
        match value {
            "bounded" => Ok(Self::Budget(limits.work_budget)),
            "all" => Ok(Self::All),
            "off" => Ok(Self::Off),
            _ => Err(crate::cli_error::usage(format!(
                "--stored-analyses must be bounded, all or off, not {value:?}"
            ))),
        }
    }

    fn work_budget(self) -> Option<usize> {
        match self {
            Self::Budget(budget) => Some(budget),
            Self::All | Self::Off => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct StoredKeyMorph {
    allomorph: String,
    msa: String,
    inflection_type: Option<String>,
}

type StoredKey = Vec<StoredKeyMorph>;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct RuleEffect {
    rule: u32,
    name: String,
    guid: String,
}

struct ResolvedMorph {
    allomorph: u32,
    morpheme: u32,
}

/// A compared wordform's approved Readings against the parsed ones (#399); the fourth outcome, same morphemes with different cuts, is not reported yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum WordOutcome {
    Same,
    Extra,
    Missing,
    MissingAndExtra,
    Incomplete,
}

/// One compared wordform: the `stored_analysis_words` row of the grammar-health report.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct WordRow {
    pub(crate) wordform: String,
    pub(crate) wordform_guid: String,
    pub(crate) outcome: WordOutcome,
    /// Approved analyses stored for the wordform.
    pub(crate) approved: usize,
    /// Approved analyses PanGloss also parses.
    pub(crate) matched: usize,
    /// Approved analyses PanGloss no longer parses.
    pub(crate) missing: usize,
    /// Parsed Readings no approved analysis matches; guessed roots are not counted.
    pub(crate) extra: usize,
}

/// The stored-analysis findings plus one row per compared wordform, in wordform order.
#[derive(Debug, Default)]
pub(crate) struct Comparison {
    pub(crate) diagnostics: Vec<GrammarHealthDiagnostic>,
    pub(crate) words: Vec<WordRow>,
}

/// Never fails: a comparison that cannot run is itself an incomplete finding beside the others.
pub(crate) fn check(
    grammar: &Arc<Grammar>,
    stored_analyses: &[pg_fwdata::StoredAnalysis],
    work_cap: usize,
    coverage: Coverage,
) -> Comparison {
    if coverage == Coverage::Off {
        return Comparison::default();
    }
    compare_with_options(
        grammar,
        stored_analyses,
        work_cap,
        work_cap,
        default_threads(),
        coverage.work_budget(),
    )
    .unwrap_or_else(|error| Comparison {
        diagnostics: vec![GrammarHealthDiagnostic::from_check(
            GrammarHealthCode::StoredAnalysisIncomplete,
            format!(
                "No stored analysis was compared ({} stored): {error}.",
                stored_analyses.len()
            ),
            project_subject(grammar),
        )],
        words: Vec::new(),
    })
}

/// Logical CPUs capped at 8, `batch`'s own default: per-word memory multiplies by thread count.
fn default_threads() -> usize {
    const DEFAULT_THREAD_CAP: usize = 8;
    std::thread::available_parallelism()
        .map(|n| n.get().min(DEFAULT_THREAD_CAP))
        .unwrap_or(1)
}

/// The findings of `compare_with_options`, without the per-wordform rows.
#[cfg(test)]
pub(crate) fn check_with_options(
    grammar: &Arc<Grammar>,
    stored_analyses: &[pg_fwdata::StoredAnalysis],
    work_cap: usize,
    synthesis_work_cap: usize,
    threads: usize,
    work_budget: Option<usize>,
) -> Result<Vec<GrammarHealthDiagnostic>, String> {
    compare_with_options(
        grammar,
        stored_analyses,
        work_cap,
        synthesis_work_cap,
        threads,
        work_budget,
    )
    .map(|comparison| comparison.diagnostics)
}

/// Parallel per wordform, folded in wordform order: caps and the budget count work, never a clock.
pub(crate) fn compare_with_options(
    grammar: &Arc<Grammar>,
    stored_analyses: &[pg_fwdata::StoredAnalysis],
    work_cap: usize,
    synthesis_work_cap: usize,
    threads: usize,
    work_budget: Option<usize>,
) -> Result<Comparison, String> {
    if stored_analyses.is_empty() {
        return Ok(Comparison::default());
    }

    let (parser, synthesizer) = std::thread::scope(|scope| {
        let synthesizer = scope.spawn(|| Morpher::new(Arc::clone(grammar), synthesis_work_cap));
        let parser = Morpher::new(Arc::clone(grammar), work_cap);
        let synthesizer = synthesizer
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        (parser, synthesizer)
    });
    let mut by_word = BTreeMap::<String, Vec<&pg_fwdata::StoredAnalysis>>::new();
    let mut diagnostics = Vec::new();
    for analysis in stored_analyses {
        let Some(wordform) = analysis.wordform.as_deref() else {
            diagnostics.push(unattributed_finding(
                analysis,
                "the FieldWorks wordform has no usable vernacular Form",
                grammar,
            ));
            continue;
        };
        by_word
            .entry(wordform.to_string())
            .or_default()
            .push(analysis);
    }
    let words: Vec<_> = by_word.into_iter().collect();

    let budget = work_budget.unwrap_or(usize::MAX);
    let compared = compare_words_in_order(&words, threads, budget, |wordform, analyses| {
        compare_word(grammar, &parser, &synthesizer, work_cap, wordform, analyses)
    })?;
    let cutoff = compared.cutoff;
    let mut rows = Vec::new();
    for (index, result) in compared.results.into_iter().take(cutoff).enumerate() {
        match result {
            Some(result) => {
                diagnostics.extend(result.diagnostics);
                rows.push(result.row);
            }
            None => panic!(
                "stored-analysis comparison never compared word {index} ({:?})",
                words[index].0
            ),
        }
    }
    if let Some((first, _)) = words.get(cutoff) {
        let skipped = &words[cutoff..];
        let analyses: usize = skipped.iter().map(|(_, analyses)| analyses.len()).sum();
        diagnostics.push(GrammarHealthDiagnostic::from_check(
            GrammarHealthCode::StoredAnalysisBudgetReached,
            format!(
                "The stored-analysis comparison stopped at its work budget of {budget} parse work units ({} spent): {} of {} wordforms, from {first:?} onward in wordform order, were not compared ({analyses} stored analyses). Run grammar-health with --stored-analyses=all to compare them.",
                compared.spent,
                skipped.len(),
                words.len(),
            ),
            project_subject(grammar),
        ));
    }
    Ok(Comparison {
        diagnostics,
        words: rows,
    })
}

/// Each word's findings, its report row and the parse work units it spent.
struct WordResult {
    diagnostics: Vec<GrammarHealthDiagnostic>,
    row: WordRow,
    work: usize,
}

struct Compared {
    /// `results[i]` is `Some` for every `i < cutoff`; later entries are discarded.
    results: Vec<Option<WordResult>>,
    /// The first word whose predecessors together spent the budget, or the word count.
    cutoff: usize,
    spent: usize,
}

/// Running sum of per-word work, advanced strictly in word order.
struct WorkFold {
    next: usize,
    spent: usize,
    pending: BTreeMap<usize, usize>,
}

/// Word `i` is compared iff words `0..i` spent less than `budget`, whatever finishes first.
fn compare_words_in_order<'a, F>(
    words: &'a [(String, Vec<&'a pg_fwdata::StoredAnalysis>)],
    threads: usize,
    budget: usize,
    compare: F,
) -> Result<Compared, String>
where
    F: Fn(&'a str, &'a [&'a pg_fwdata::StoredAnalysis]) -> WordResult + Sync,
{
    let next = AtomicUsize::new(0);
    let cutoff = AtomicUsize::new(words.len());
    let fold = std::sync::Mutex::new(WorkFold {
        next: 0,
        spent: 0,
        pending: BTreeMap::new(),
    });
    let worker = || {
        let mut done = Vec::new();
        loop {
            let index = next.fetch_add(1, Ordering::Relaxed);
            if index >= cutoff.load(Ordering::Relaxed) {
                return done;
            }
            let (wordform, analyses) = &words[index];
            let result = compare(wordform, analyses);
            let work = result.work;
            done.push((index, result));
            let mut fold = fold
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            fold.pending.insert(index, work);
            loop {
                if fold.spent >= budget {
                    cutoff.fetch_min(fold.next, Ordering::Relaxed);
                    break;
                }
                let position = fold.next;
                let Some(work) = fold.pending.remove(&position) else {
                    break;
                };
                fold.spent = fold.spent.saturating_add(work);
                fold.next += 1;
            }
        }
    };
    let mut results: Vec<Option<WordResult>> = (0..words.len()).map(|_| None).collect();
    std::thread::scope(|scope| {
        let handles = (0..threads.clamp(1, words.len().max(1)))
            .map(|_| {
                std::thread::Builder::new()
                    .stack_size(pg_service::WORKER_STACK_BYTES)
                    .spawn_scoped(scope, worker)
                    .map_err(|error| format!("spawn stored-analysis comparison worker: {error}"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        for handle in handles {
            let done = handle
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
            for (index, result) in done {
                results[index] = Some(result);
            }
        }
        Ok::<_, String>(())
    })?;
    let cutoff = cutoff.into_inner();
    // Work folded past the cutoff belongs to discarded words; only the in-budget prefix counts.
    let spent = results[..cutoff]
        .iter()
        .map(|result| result.as_ref().map_or(0, |result| result.work))
        .fold(0usize, usize::saturating_add);
    Ok(Compared {
        results,
        cutoff,
        spent,
    })
}

fn compare_word(
    grammar: &Grammar,
    parser: &Morpher,
    synthesizer: &Morpher,
    work_cap: usize,
    wordform: &str,
    analyses: &[&pg_fwdata::StoredAnalysis],
) -> WordResult {
    let outcome = parser.parse_word(wordform);
    let work = outcome.work_steps;
    let row = |outcome, matched, missing, extra| WordRow {
        wordform: wordform.to_string(),
        wordform_guid: analyses[0].wordform_guid.clone(),
        outcome,
        approved: analyses.len(),
        matched,
        missing,
        extra,
    };
    let incomplete = |reason: &str| WordResult {
        diagnostics: incomplete_findings(grammar, wordform, analyses, reason),
        row: row(WordOutcome::Incomplete, 0, 0, 0),
        work,
    };
    if outcome.capped || outcome.timed_out {
        let limit = if outcome.capped {
            format!(
                "PanGloss reached its per-word work cap ({work_cap} work steps) after {work} work steps",
            )
        } else {
            "PanGloss reached its per-word analysis time limit".to_string()
        };
        return incomplete(&limit);
    }
    let mut produced = BTreeMap::<StoredKey, usize>::new();
    let mut parsed_total = BTreeMap::<StoredKey, usize>::new();
    let mut guessed = BTreeMap::<StoredKey, usize>::new();
    for parsed in &outcome.structured {
        let projection = match pg_parse::project_parse_analysis(parsed, grammar) {
            Ok(projection) => projection,
            Err(error) => {
                return incomplete(&format!(
                    "PanGloss could not project a confirmed analysis: {error}"
                ));
            }
        };
        let key = projection
            .morphs
            .into_iter()
            .map(|morph| {
                Some(StoredKeyMorph {
                    allomorph: morph.form?,
                    msa: morph.msa?,
                    inflection_type: morph.infl_type,
                })
            })
            .collect::<Option<StoredKey>>();
        // A Reading with no complete key cannot be compared, so it is neither matched nor extra.
        if let Some(key) = key {
            *produced.entry(key.clone()).or_default() += 1;
            *parsed_total.entry(key.clone()).or_default() += 1;
            if parsed.guessed {
                *guessed.entry(key).or_default() += 1;
            }
        }
    }

    let mut diagnostics = Vec::new();
    let keys: Vec<_> = analyses
        .iter()
        .map(|analysis| stored_key(grammar, analysis))
        .collect();
    let approved_keys: BTreeSet<StoredKey> = keys.iter().flatten().cloned().collect();
    let (matched, missing_indexes) = match_approved(&keys, &mut produced);
    let missing = missing_indexes.len();
    for index in missing_indexes {
        diagnostics.push(finding_for_missing(
            grammar,
            synthesizer,
            analyses[index],
            wordform,
        ));
    }
    let extras = extra_keys(&parsed_total, &guessed, &approved_keys);
    let extra = extras.len();
    for key in extras {
        diagnostics.push(finding_for_extra(grammar, analyses, wordform, key));
    }
    let outcome = match (missing, extra) {
        (0, 0) => WordOutcome::Same,
        (0, _) => WordOutcome::Extra,
        (_, 0) => WordOutcome::Missing,
        _ => WordOutcome::MissingAndExtra,
    };
    WordResult {
        diagnostics,
        row: row(outcome, matched, missing, extra),
        work,
    }
}

/// Matches approved analyses against the produced Reading counts. Approved analyses that share a key are one Reading in FieldWorks, so once a key has matched, its duplicates match too. Returns the matched count and the indexes of the missing analyses.
fn match_approved(
    keys: &[Option<StoredKey>],
    produced: &mut BTreeMap<StoredKey, usize>,
) -> (usize, Vec<usize>) {
    let mut matched = 0;
    let mut missing = Vec::new();
    let mut matched_keys = BTreeSet::new();
    for (index, key) in keys.iter().enumerate() {
        if let Some(key) = key {
            if matched_keys.contains(key) {
                matched += 1;
                continue;
            }
            if let Some(count) = produced.get_mut(key) {
                if *count > 0 {
                    *count -= 1;
                    matched += 1;
                    matched_keys.insert(key.clone());
                    continue;
                }
            }
        }
        missing.push(index);
    }
    (matched, missing)
}

/// The parsed keys no approved analysis has, once each: FieldWorks merges equal bundles, so Readings that share a key are one Reading. A key only guessed roots produce is not extra.
fn extra_keys<'a>(
    parsed: &'a BTreeMap<StoredKey, usize>,
    guessed: &BTreeMap<StoredKey, usize>,
    approved: &BTreeSet<StoredKey>,
) -> Vec<&'a StoredKey> {
    parsed
        .iter()
        .filter(|(key, count)| {
            !approved.contains(*key) && **count > guessed.get(*key).copied().unwrap_or(0)
        })
        .map(|(key, _)| key)
        .collect()
}

/// A parsed Reading no approved analysis of the wordform matches, as a fact about the parser.
fn finding_for_extra(
    grammar: &Grammar,
    analyses: &[&pg_fwdata::StoredAnalysis],
    wordform: &str,
    key: &StoredKey,
) -> GrammarHealthDiagnostic {
    let wordform_guid = &analyses[0].wordform_guid;
    let morphs = key
        .iter()
        .map(|morph| {
            format!(
                "[MoForm GUID {}; MSA GUID {}; inflection-type GUID {}]",
                morph.allomorph,
                morph.msa,
                morph.inflection_type.as_deref().unwrap_or("none"),
            )
        })
        .collect::<Vec<_>>()
        .join("; ");
    let message = format!(
        "A Reading PanGloss parses for wordform {wordform:?} (WfiWordform GUID {wordform_guid}) matches none of its {} approved analyses. Morphs: {morphs}. This is a fact, not an error: the approved set may be incomplete, the grammar may overgenerate, or a recorded Rust-versus-C# parser divergence may allow a parse hc.dll does not.",
        analyses.len(),
    );
    let mut subjects = vec![FwObjectRef::new(FwClass::Unknown)
        .guid(wordform_guid)
        .name(
            analyses[0]
                .wordform
                .as_deref()
                .unwrap_or("Unnamed wordform"),
        )
        .source_class("WfiWordform")];
    for morph in key {
        subjects.push(
            FwObjectRef::new(FwClass::MoForm)
                .guid(&morph.allomorph)
                .name("Parsed morph")
                .source_class("MoForm"),
        );
        let class = grammar
            .morphemes
            .iter()
            .find(|info| info.source_msa_guid.as_deref() == Some(morph.msa.as_str()))
            .and_then(|info| info.source_msa_class)
            .unwrap_or(FwClass::Unknown);
        subjects.push(
            FwObjectRef::new(class)
                .guid(&morph.msa)
                .name("Parsed MSA")
                .source_class("MSA"),
        );
    }
    GrammarHealthDiagnostic::from_check(
        GrammarHealthCode::StoredAnalysisExtraReading,
        message,
        subjects,
    )
}

/// A project-wide finding's subject: the comparison as a whole, not one stored object.
fn project_subject(grammar: &Grammar) -> Vec<FwObjectRef> {
    let mut project = FwObjectRef::new(FwClass::Project).project_settings();
    if let Some(name) = grammar.name.as_deref() {
        project = project.name(name);
    }
    vec![project.field("Wordforms")]
}

/// One finding per stored analysis of a wordform the comparison could not finish.
fn incomplete_findings(
    grammar: &Grammar,
    wordform: &str,
    analyses: &[&pg_fwdata::StoredAnalysis],
    reason: &str,
) -> Vec<GrammarHealthDiagnostic> {
    analyses
        .iter()
        .map(|analysis| {
            let message = format!(
                "Stored analysis {} for wordform {:?} (WfiWordform GUID {}) was not compared: {reason}. Whether it still parses is unknown.",
                analysis.analysis_guid, wordform, analysis.wordform_guid,
            );
            GrammarHealthDiagnostic::from_check(
                GrammarHealthCode::StoredAnalysisIncomplete,
                message,
                source_subjects(grammar, analysis, std::iter::empty()),
            )
        })
        .collect()
}

/// The stored morph bundles as a parse key; each MSA is mapped to its representative, as FieldWorks' `ParseAnalysis.MatchesIWfiAnalysis` does.
fn stored_key(grammar: &Grammar, analysis: &pg_fwdata::StoredAnalysis) -> Option<StoredKey> {
    if analysis.issue.is_some() || analysis.morphs.is_empty() {
        return None;
    }
    analysis
        .morphs
        .iter()
        .map(|morph| {
            Some(StoredKeyMorph {
                allomorph: morph.allomorph_guid.clone()?,
                msa: grammar
                    .representative_msa(morph.msa_guid.as_deref()?)
                    .to_string(),
                inflection_type: morph.inflection_type_guid.clone(),
            })
        })
        .collect()
}

fn finding_for_missing(
    grammar: &Grammar,
    morpher: &Morpher,
    analysis: &pg_fwdata::StoredAnalysis,
    wordform: &str,
) -> GrammarHealthDiagnostic {
    let key = stored_key(grammar, analysis);
    let resolution = key
        .as_ref()
        .ok_or_else(|| {
            analysis
                .issue
                .clone()
                .unwrap_or_else(|| "the stored analysis has no morph bundles".to_string())
        })
        .and_then(|key| resolve_analysis(grammar, analysis, key));

    let mut generated = BTreeSet::new();
    let mut effects = BTreeSet::new();
    let mut renderer_notes = BTreeSet::new();
    let mut synthesis_incomplete = None;
    let reason = match resolution {
        Ok(candidates) => {
            for candidate in candidates {
                let trace = TreeTraceSink::new();
                match morpher.generate_words_from_analysis_traced(&candidate, &trace) {
                    Ok(outcome) => {
                        generated.extend(outcome.surfaces);
                        renderer_notes.extend(outcome.renderer_notes);
                        if let Some(reason) = outcome.incomplete_reason {
                            synthesis_incomplete = Some(reason.to_string());
                        } else {
                            collect_rule_effects(grammar, &trace, &mut effects);
                        }
                    }
                    Err(reason) => synthesis_incomplete = Some(reason),
                }
            }
            if let Some(reason) = synthesis_incomplete.take() {
                effects.clear();
                Some(reason)
            } else if generated.contains(wordform) {
                Some("forward synthesis includes the stored wordform, but parsing did not produce its stored key".to_string())
            } else if effects.is_empty() {
                Some(
                    "no authored phonological rule application changed the synthesized surface"
                        .to_string(),
                )
            } else {
                None
            }
        }
        Err(reason) => Some(reason),
    };

    let morph_display = analysis
        .morphs
        .iter()
        .map(|morph| {
            format!(
                "form {:?} [MoForm GUID {}; MSA GUID {}; inflection-type GUID {}]",
                morph.form.as_deref().unwrap_or("unavailable"),
                morph.allomorph_guid.as_deref().unwrap_or("unavailable"),
                morph.msa_guid.as_deref().unwrap_or("unavailable"),
                morph.inflection_type_guid.as_deref().unwrap_or("none"),
            )
        })
        .collect::<Vec<_>>()
        .join("; ");
    let mut generated_display = if generated.is_empty() {
        "no complete surface was produced".to_string()
    } else {
        format!(
            "forward-synthesized surfaces: {}",
            generated
                .iter()
                .map(|surface| format!("{surface:?}"))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    if !renderer_notes.is_empty() {
        generated_display.push_str(". Surface display note: ");
        generated_display.push_str(&renderer_notes.into_iter().collect::<Vec<_>>().join("; "));
    }
    let effect_display = effects
        .iter()
        .map(|effect| {
            format!(
                "authored phonological rule {:?} (GUID {}) changed the synthesized shape",
                effect.name, effect.guid
            )
        })
        .collect::<Vec<_>>();
    let attribution = if let Some(reason) = reason {
        format!("unattributed: {reason}")
    } else {
        effect_display.join("; ")
    };
    let message = format!(
        "Stored analysis {} for wordform {:?} (WfiWordform GUID {}) no longer parses. Stored morphs: {}. {}. {}.",
        analysis.analysis_guid,
        wordform,
        analysis.wordform_guid,
        if morph_display.is_empty() { "none" } else { &morph_display },
        attribution,
        generated_display,
    );
    GrammarHealthDiagnostic::from_check(
        GrammarHealthCode::StoredAnalysisNoLongerParses,
        message,
        source_subjects(grammar, analysis, effects.iter()),
    )
}

fn resolve_analysis(
    grammar: &Grammar,
    analysis: &pg_fwdata::StoredAnalysis,
    key: &StoredKey,
) -> Result<Vec<WordAnalysis>, String> {
    let mut resolved = Vec::with_capacity(key.len());
    for (index, (key_morph, source_morph)) in key.iter().zip(&analysis.morphs).enumerate() {
        let allomorph = grammar
            .allomorph_sources
            .iter()
            .enumerate()
            .find(|(_, source)| {
                source
                    .form_guids
                    .iter()
                    .flatten()
                    .any(|guid| guid == &key_morph.allomorph)
            })
            .map(|(index, _)| index as u32)
            .ok_or_else(|| {
                format!(
                    "stored morph {} MoForm GUID {} has no compiled allomorph",
                    index + 1,
                    key_morph.allomorph
                )
            })?;
        let morpheme = morpheme_for_allomorph(grammar, allomorph).ok_or_else(|| {
            format!(
                "stored morph {} MoForm GUID {} has no compiled morpheme",
                index + 1,
                key_morph.allomorph
            )
        })?;
        let info = grammar
            .morphemes
            .get(morpheme as usize)
            .ok_or_else(|| format!("compiled morpheme {morpheme} has no source metadata"))?;
        if info.source_msa_guid.as_deref() != Some(key_morph.msa.as_str())
            || info.source_infl_type_guid.as_deref() != key_morph.inflection_type.as_deref()
        {
            return Err(format!(
                "stored morph {} has no compiled allomorph/MSA/inflection-type tuple",
                index + 1
            ));
        }
        if source_morph.form.is_none() {
            return Err(format!("stored morph {} has no source form", index + 1));
        }
        resolved.push(ResolvedMorph {
            allomorph,
            morpheme,
        });
    }

    let roots: Vec<_> = resolved
        .iter()
        .enumerate()
        .filter_map(|(index, morph)| {
            matches!(
                grammar.allomorph_owners.get(morph.allomorph as usize),
                Some(AllomorphOwner::Root(_, _))
            )
            .then_some(index)
        })
        .collect();
    if roots.is_empty() {
        return Err("stored morph sequence has no lexical root to synthesize".to_string());
    }

    roots
        .into_iter()
        .map(|root_index| {
            Ok(WordAnalysis {
                morpheme_ids: resolved.iter().map(|morph| morph.morpheme).collect(),
                morph_occurrences: resolved
                    .iter()
                    .enumerate()
                    .map(|(order, morph)| pg_parse::MorphOccurrence {
                        allomorph_id: morph.allomorph,
                        morpheme_id: morph.morpheme,
                        order: order as u32,
                        application: None,
                        subsumed: None,
                    })
                    .collect(),
                root_morpheme_index: root_index as i32,
                pos_id: None,
                syn_fs: pg_featstruct::FeatureStruct::EMPTY,
                mpr: pg_grammar::model::MprSet::EMPTY,
                guessed: false,
                guessed_string: None,
                guessed_pattern: None,
                provenance: AnalysisProvenance::Grammar,
                supplied_root: None,
                morpheme_roots: vec![None; resolved.len()],
                compound_plan: None,
            })
        })
        .collect()
}

fn morpheme_for_allomorph(grammar: &Grammar, allomorph: u32) -> Option<u32> {
    match *grammar.allomorph_owners.get(allomorph as usize)? {
        AllomorphOwner::Root(entry, _) => Some(grammar.entries.get(entry.0 as usize)?.morpheme.0),
        AllomorphOwner::Affix(rule, _) => match grammar.mrules.get(rule.0 as usize)? {
            MorphRuleDef::AffixProcess(def) => Some(def.morpheme.0),
            MorphRuleDef::Realizational(def) => Some(def.morpheme.0),
            MorphRuleDef::Compounding(_) => None,
        },
    }
}

fn collect_rule_effects(
    grammar: &Grammar,
    trace: &TreeTraceSink,
    effects: &mut BTreeSet<RuleEffect>,
) {
    let Some(root) = trace.root() else {
        return;
    };
    let mut pending = vec![root];
    while let Some(handle) = pending.pop() {
        let node = trace.node(handle);
        pending.extend(node.children.iter().copied());
        if node.type_ != TraceType::PhonologicalRuleSynthesis {
            continue;
        }
        let TraceSource::PhonRule(rule_id) = node.source else {
            continue;
        };
        let (Some(input), Some(output)) = (node.input.as_ref(), node.output.as_ref()) else {
            continue;
        };
        if input.shape == output.shape {
            continue;
        }
        let Some(rule) = grammar.prules.get(rule_id.0 as usize) else {
            continue;
        };
        let (guid, name) = match rule {
            PhonRuleDef::Rewrite(rule) => (&rule.xml_id, rule.name.as_deref()),
            PhonRuleDef::Metathesis(rule) => (&rule.xml_id, rule.name.as_deref()),
        };
        effects.insert(RuleEffect {
            rule: rule_id.0,
            name: name.unwrap_or("(unnamed rule)").to_string(),
            guid: guid.clone(),
        });
    }
}

fn source_subjects<'a>(
    grammar: &Grammar,
    analysis: &pg_fwdata::StoredAnalysis,
    effects: impl Iterator<Item = &'a RuleEffect>,
) -> Vec<FwObjectRef> {
    let mut subjects = vec![
        FwObjectRef::new(FwClass::Unknown)
            .guid(&analysis.wordform_guid)
            .name(analysis.wordform.as_deref().unwrap_or("Unnamed wordform"))
            .source_class("WfiWordform"),
        FwObjectRef::new(FwClass::Unknown)
            .guid(&analysis.analysis_guid)
            .name("Stored analysis")
            .source_class("WfiAnalysis"),
    ];
    for morph in &analysis.morphs {
        if let Some(guid) = morph.allomorph_guid.as_deref() {
            subjects.push(
                FwObjectRef::new(FwClass::MoForm)
                    .guid(guid)
                    .name(morph.form.as_deref().unwrap_or("Stored morph"))
                    .source_class("MoForm"),
            );
        }
        if let Some(guid) = morph.msa_guid.as_deref() {
            let loaded = grammar.representative_msa(guid);
            let class = grammar
                .morphemes
                .iter()
                .find(|info| info.source_msa_guid.as_deref() == Some(loaded))
                .and_then(|info| info.source_msa_class)
                .unwrap_or(FwClass::Unknown);
            subjects.push(
                FwObjectRef::new(class)
                    .guid(guid)
                    .name("Stored MSA")
                    .source_class("MSA"),
            );
        }
    }
    for effect in effects {
        let class = grammar
            .prules
            .get(effect.rule as usize)
            .map(|rule| match rule {
                PhonRuleDef::Rewrite(_) => FwClass::PhRegularRule,
                PhonRuleDef::Metathesis(_) => FwClass::PhMetathesisRule,
            })
            .unwrap_or(FwClass::Unknown);
        subjects.push(
            FwObjectRef::new(class)
                .guid(&effect.guid)
                .name(&effect.name)
                .source_class("PhonologicalRule"),
        );
    }
    subjects
}

fn unattributed_finding(
    analysis: &pg_fwdata::StoredAnalysis,
    reason: &str,
    grammar: &Grammar,
) -> GrammarHealthDiagnostic {
    let message = format!(
        "Stored analysis {} for wordform {:?} (WfiWordform GUID {}) no longer parses. Unattributed: {reason}.",
        analysis.analysis_guid,
        analysis.wordform.as_deref().unwrap_or("unavailable"),
        analysis.wordform_guid,
    );
    GrammarHealthDiagnostic::from_check(
        GrammarHealthCode::StoredAnalysisNoLongerParses,
        message,
        source_subjects(grammar, analysis, std::iter::empty()),
    )
}

#[cfg(test)]
mod extra_key_tests {
    use super::*;

    fn key(allomorph: &str) -> StoredKey {
        vec![StoredKeyMorph {
            allomorph: allomorph.to_string(),
            msa: "msa".to_string(),
            inflection_type: None,
        }]
    }

    #[test]
    fn two_parses_sharing_one_approved_key_are_not_extra() {
        let parsed = BTreeMap::from([(key("a"), 2)]);
        let approved = BTreeSet::from([key("a")]);
        assert!(extra_keys(&parsed, &BTreeMap::new(), &approved).is_empty());
    }

    #[test]
    fn two_parses_sharing_one_unapproved_key_are_one_extra() {
        let parsed = BTreeMap::from([(key("a"), 2), (key("b"), 1)]);
        let approved = BTreeSet::from([key("b")]);
        assert_eq!(
            extra_keys(&parsed, &BTreeMap::new(), &approved),
            vec![&key("a")]
        );
    }

    #[test]
    fn approved_analyses_sharing_one_produced_key_all_match() {
        let mut produced = BTreeMap::from([(key("a"), 1)]);
        let keys = vec![Some(key("a")), Some(key("a")), Some(key("b")), None];
        let (matched, missing) = match_approved(&keys, &mut produced);
        assert_eq!((matched, missing), (2, vec![2, 3]));
    }

    #[test]
    fn duplicate_approved_keys_the_parser_does_not_produce_stay_missing() {
        let mut produced = BTreeMap::new();
        let keys = vec![Some(key("a")), Some(key("a"))];
        assert_eq!(match_approved(&keys, &mut produced), (0, vec![0, 1]));
    }

    #[test]
    fn a_key_only_guessed_roots_produce_is_not_extra() {
        let parsed = BTreeMap::from([(key("a"), 2)]);
        let guessed = BTreeMap::from([(key("a"), 2)]);
        assert!(extra_keys(&parsed, &guessed, &BTreeSet::new()).is_empty());
    }
}
