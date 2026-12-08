//! Per-word and corpus certification against the oracle.

use super::*;

/// How many identities a mismatch detail names before it stops listing them — a pathological word can disagree about thousands, and the exact counts (not the list) are what a reader acts on.
pub(super) const MISMATCH_DETAIL_SAMPLE: usize = 4;

/// Compare one word occurrence's analyses as **deduplicated
/// `pg_parse::identity::AnalysisIdentity` sets**.
///
/// This is `crate::parity`'s relation applied; read that module for why it is the relation. The
/// two things it is NOT are worth restating at the call site, because both were previously what
/// this function did:
///
/// - It is not full `WordAnalysis` structural equality. Two analyses differing only in fields
///   `AnalysisIdentity` does not capture (`syn_fs`, `mpr`, the per-morpheme supplied-root slots) are
///   the SAME analysis, and this function now says so.
/// - It is not multiset equality. Multiplicity is not part of the relation, so a candidate that
///   reached one identity by three derivational paths agrees with an oracle that reached it by one.
///   The collapsed-path count survives as evidence on `WordEvidence`, not as a verdict.
///
/// Deduplication is strictly WITHIN this one occurrence. Corpus rows are separate observations;
/// `certify_corpus` never compares one row against another.
///
/// A projection failure or a v1-scope refusal comes back as a non-selectable
/// `Certification::Truncated` naming the fault and the side it was found on — never as a
/// mismatch, which would report an internal fault as a grammar disagreement.
pub fn certify_word(
    grammar: &Grammar,
    word: impl Into<String>,
    expected: &[WordAnalysis],
    actual: &[WordAnalysis],
) -> Certification {
    certify_word_measured(grammar, word, expected, actual).0
}

/// `certify_word` plus the counted `IdentityDivergence` of the same comparison.
///
/// The two are one function rather than two because the divergence must be measured on the SAME
/// projection the verdict came from. A second, independent pass would both double the projection
/// cost of every ordinary run and — worse — leave open the possibility of the counter and the
/// verdict disagreeing about what they looked at, which is exactly the property a soundness counter
/// cannot afford to lose.
///
/// The divergence is `IdentityDivergence::not_compared` whenever the verdict is a
/// `crate::parity::ParityFault`-derived truncation: a fault means no comparison happened, and
/// silently reporting a clean divergence for it would let "I could not look" read as "nothing was
/// wrong".
pub fn certify_word_measured(
    grammar: &Grammar,
    word: impl Into<String>,
    expected: &[WordAnalysis],
    actual: &[WordAnalysis],
) -> (Certification, IdentityDivergence) {
    let word = word.into();
    let expected_identities = match certified_occurrence(expected, grammar, ParitySide::Oracle) {
        Ok(identities) => identities,
        Err(fault) => {
            return (
                Certification::Truncated {
                    stage: fault.stage(),
                    corpus: None,
                },
                IdentityDivergence::not_compared(1),
            )
        }
    };
    let actual_identities = match certified_occurrence(actual, grammar, ParitySide::Candidate) {
        Ok(identities) => identities,
        Err(fault) => {
            return (
                Certification::Truncated {
                    stage: fault.stage(),
                    corpus: None,
                },
                IdentityDivergence::not_compared(1),
            )
        }
    };
    let divergence = IdentityDivergence::compare(&expected_identities, &actual_identities);
    if expected_identities.same_identities(&actual_identities) {
        return (
            Certification::FullHcConfirmed {
                words: 1,
                corpus_hash: "runtime".into(),
            },
            divergence,
        );
    }
    (
        Certification::IdentityMismatch {
            word,
            detail: describe_set_difference(&expected_identities, &actual_identities),
            direction: IdentityMismatchDirection::from_mismatch_divergence(&divergence),
        },
        divergence,
    )
}

pub(super) fn describe_set_difference(
    expected: &OccurrenceIdentities,
    actual: &OccurrenceIdentities,
) -> String {
    let oracle_only = expected.identities_absent_from(actual);
    let candidate_only = actual.identities_absent_from(expected);
    format!(
        "deduplicated identity sets differ: oracle has {} distinct identities, candidate has {}; \
         {} oracle-only, {} candidate-only. oracle-only sample: {:?}; candidate-only sample: {:?}",
        expected.len(),
        actual.len(),
        oracle_only.len(),
        candidate_only.len(),
        &oracle_only[..oracle_only.len().min(MISMATCH_DETAIL_SAMPLE)],
        &candidate_only[..candidate_only.len().min(MISMATCH_DETAIL_SAMPLE)],
    )
}

pub(super) fn corpus_completeness_evidence(
    requested: &[String],
    included: &[String],
    exclusions: &[CorpusExclusion],
    oracle: OracleEligibilityConfig,
) -> CorpusCompletenessEvidence {
    CorpusCompletenessEvidence::from_selection(requested, included, exclusions.to_vec(), oracle)
}

/// Certify a whole corpus, one OCCURRENCE at a time.
///
/// The row-by-row zip is load-bearing and is NOT what changed here: repeated corpus rows are
/// separate observations of the same word, never deduplicated against each other, so the row count
/// and the row order both remain part of the relation. Only the WITHIN-row comparison moved to
/// deduplicated identity-set equality.
pub fn certify_corpus(
    grammar: &Grammar,
    expected: &[(String, Vec<WordAnalysis>)],
    actual: &[(String, Vec<WordAnalysis>)],
) -> Certification {
    certify_corpus_measured(grammar, expected, actual).0
}

/// `certify_corpus` plus the counted `IdentityDivergence` summed over every row.
///
/// The divergence is accumulated over ALL rows even though the verdict is decided by the first
/// failure: the verdict only needs one witness, whereas the soundness counter is a claim about the
/// whole corpus and would be worthless if it stopped at the first disagreement. See
/// `certify_word_measured` for why the count and the verdict share one projection pass.
///
/// Callers with no evidence that a real backend produced `actual` (every caller but
/// `measure_and_certify_inner`) get the conservative reading of the vacuous-pass guard below: see
/// `certify_corpus_with_execution_evidence`.
pub fn certify_corpus_measured(
    grammar: &Grammar,
    expected: &[(String, Vec<WordAnalysis>)],
    actual: &[(String, Vec<WordAnalysis>)],
) -> (Certification, IdentityDivergence) {
    certify_corpus_with_execution_evidence(grammar, expected, actual, false)
}

/// `certify_corpus_measured` plus `backend_ran_for_real`: whether `actual` came from a real
/// backend evaluating real words, as opposed to hand-constructed comparison data.
///
/// The vacuous-pass guard below cannot be answered from per-word proposal counts: a fixture may be
/// an honest all-negative regression pin (every word `expect_fail`) where the correct proposer
/// output is legitimately zero raw candidates for every word, exactly what a vacuous network would
/// also produce. `Score::proposals` cannot tell the two apart -- only "did a real evaluation
/// pipeline run at all" can, and only the caller running that pipeline knows it.
pub fn certify_corpus_with_execution_evidence(
    grammar: &Grammar,
    expected: &[(String, Vec<WordAnalysis>)],
    actual: &[(String, Vec<WordAnalysis>)],
    backend_ran_for_real: bool,
) -> (Certification, IdentityDivergence) {
    if expected.len() != actual.len() {
        return (
            Certification::Truncated {
                stage: "full-hc".into(),
                corpus: None,
            },
            IdentityDivergence::not_compared(expected.len().max(actual.len()) as u64),
        );
    }
    let mut divergence = IdentityDivergence::default();
    let mut failures = Vec::new();
    for ((expected_word, expected_analyses), (actual_word, actual_analyses)) in
        expected.iter().zip(actual)
    {
        if expected_word != actual_word {
            divergence.absorb(IdentityDivergence::not_compared(1));
            failures.push(Certification::Truncated {
                stage: "full-hc-word-order".into(),
                corpus: None,
            });
            continue;
        }
        let (verdict, row) =
            certify_word_measured(grammar, expected_word, expected_analyses, actual_analyses);
        divergence.absorb(row);
        if !verdict.selectable() {
            failures.push(verdict);
        }
    }
    failures.sort_by_key(|verdict| {
        verdict
            .shortest_disagreement()
            .map(|word| (word.chars().count(), word.to_owned()))
    });
    if let Some(failure) = failures.into_iter().next() {
        return (failure, divergence);
    }
    // Agreeing about nothing is not agreement: if the HC oracle produced no analysis for any word, every per-word comparison is empty-set against empty-set, which certify_word calls equal, so an all-empty corpus would "confirm" any candidate, including one whose network is empty. `backend_ran_for_real` is what tells a vacuous network apart from a real backend correctly finding nothing on an honest all-negative fixture (every word `expect_fail`), which must certify, not truncate.
    let analyses: usize = expected.iter().map(|(_, a)| a.len()).sum();
    if analyses == 0 && !backend_ran_for_real {
        return (
            Certification::Truncated {
                stage: "no-analyzable-words".into(),
                corpus: None,
            },
            divergence,
        );
    }
    (
        Certification::FullHcConfirmed {
            words: expected.len() as u64,
            corpus_hash: "runtime".into(),
        },
        divergence,
    )
}
