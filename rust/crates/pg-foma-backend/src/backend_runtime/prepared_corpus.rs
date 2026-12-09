//! The prepared oracle corpus and the run evaluation cache built on it.

use super::oracle_outcome::{OracleOutcome, PreparedWord};
use super::rss_sampler::RssSampler;
use super::*;

/// A run-scoped corpus prepared once from the oracle. The ground truth and the work-cap exclusion
/// latches are shared by the pilot and every candidate evaluation in that run — which is what makes
/// exclusions CANDIDATE-INDEPENDENT by construction: nothing a candidate does can reach this.
#[derive(Debug)]
pub struct PreparedCorpus {
    words: Vec<PreparedWord>,
    oracle_calls: usize,
    pub(super) oracle: OracleEligibilityConfig,
}

impl PreparedCorpus {
    /// Runs the ground-truth oracle over `words` and classifies each occurrence by WORK CAP alone.
    ///
    /// Returns `Err` — aborting the whole run — if the wall-clock liveness net or the declared
    /// memory ceiling trips. Neither can produce a row.
    pub fn prepare(
        grammar: &Arc<Grammar>,
        words: &[String],
        budget: RuntimeBudget,
    ) -> Result<Self, OraclePreparationFault> {
        let oracle = budget.oracle_eligibility_config();
        let cap = budget.resolved_oracle_work_cap();
        let net = budget.resolved_oracle_liveness_net();
        let ceiling = budget.resolved_oracle_memory_ceiling();
        let config = pg_parse::EngineConfig::cli().with_work_cap(cap);
        let morpher = config
            .with_word_timeout(Some(net))
            .build(Arc::clone(grammar));
        let mut sampler = RssSampler::new();
        let mut records = Vec::with_capacity(words.len());
        for (requested_ordinal, word) in words.iter().enumerate() {
            let outcome = morpher.parse_word(word);
            // Checked first and unconditionally: `capped` can be true alongside `timed_out`, and treating that as an exclusion would mask a genuine timeout as a work-cap exclusion.
            if outcome.timed_out {
                return Err(OraclePreparationFault::LivenessNetTripped {
                    word: word.clone(),
                    requested_ordinal: requested_ordinal as u64,
                    net,
                });
            }
            if ceiling != u64::MAX {
                match sampler.sample() {
                    None => {
                        return Err(OraclePreparationFault::MemoryCeilingUnobservable {
                            ceiling_bytes: ceiling,
                        })
                    }
                    Some(observed_bytes) if observed_bytes > ceiling => {
                        return Err(OraclePreparationFault::MemoryCeilingExceeded {
                            word: word.clone(),
                            requested_ordinal: requested_ordinal as u64,
                            ceiling_bytes: ceiling,
                            observed_bytes,
                        })
                    }
                    Some(_) => {}
                }
            }
            records.push(PreparedWord {
                word: word.clone(),
                outcome: if outcome.capped {
                    OracleOutcome::WorkCapped
                } else {
                    OracleOutcome::Complete(outcome.structured)
                },
            });
        }
        Ok(Self {
            words: records,
            oracle_calls: words.len(),
            oracle,
        })
    }

    pub fn oracle_calls(&self) -> usize {
        self.oracle_calls
    }

    pub(super) fn select(&self, requested: &[String]) -> PreparedSelection {
        let mut used = vec![false; self.words.len()];
        let mut comparable = Vec::new();
        let mut expected = Vec::new();
        let mut exclusions = Vec::new();
        let mut capped = false;
        for (requested_ordinal, word) in requested.iter().enumerate() {
            let Some((index, prepared)) = self
                .words
                .iter()
                .enumerate()
                .find(|(index, prepared)| !used[*index] && prepared.word == *word)
            else {
                exclusions.push(CorpusExclusion {
                    requested_ordinal: requested_ordinal as u64,
                    word: word.clone(),
                    reason: "corpus-row-not-prepared".into(),
                });
                continue;
            };
            used[index] = true;
            match &prepared.outcome {
                OracleOutcome::Complete(analyses) => {
                    comparable.push(word.clone());
                    expected.push((word.clone(), analyses.clone()));
                }
                OracleOutcome::WorkCapped => {
                    capped = true;
                    exclusions.push(CorpusExclusion {
                        requested_ordinal: requested_ordinal as u64,
                        word: word.clone(),
                        reason: "oracle-capped".into(),
                    });
                }
            }
        }
        PreparedSelection {
            comparable,
            expected,
            capped,
            exclusions,
        }
    }
}

#[derive(Debug)]
pub(super) struct PreparedSelection {
    pub(super) comparable: Vec<String>,
    pub(super) expected: Vec<(String, Vec<WordAnalysis>)>,
    pub(super) capped: bool,
    pub(super) exclusions: Vec<CorpusExclusion>,
}

/// All prepared, reusable evaluation inputs for one optimizer run.
#[derive(Debug)]
pub struct RunEvaluationCache {
    pub(super) corpus: PreparedCorpus,
    divergence: IdentityDivergence,
}

impl RunEvaluationCache {
    pub fn prepare(
        grammar: &Arc<Grammar>,
        words: &[String],
        budget: RuntimeBudget,
    ) -> Result<Self, OraclePreparationFault> {
        Ok(Self {
            corpus: PreparedCorpus::prepare(grammar, words, budget)?,
            divergence: IdentityDivergence::default(),
        })
    }

    pub fn oracle_calls(&self) -> usize {
        self.corpus.oracle_calls()
    }

    /// This run's accumulated parity-set divergence across every candidate evaluated against this
    /// cache.
    ///
    /// `IdentityDivergence::candidate_only_identities` is the number the
    /// confirmation-free accuracy path's soundness rests on; see that type's doc for why it is
    /// counted rather than argued. It accumulates across calls, so a caller measuring one run must
    /// use one cache for it — which is already the run cache's whole purpose.
    pub fn identity_divergence(&self) -> IdentityDivergence {
        self.divergence
    }

    pub(super) fn absorb_divergence(&mut self, divergence: IdentityDivergence) {
        self.divergence.absorb(divergence);
    }

    /// The prepared oracle analyses for the first COMPLETE occurrence of `word`, or `None` if this
    /// corpus has no such row.
    ///
    /// `None` deliberately covers two different facts — "not prepared" and "prepared but work-capped"
    /// — because neither is a set of analyses, and a caller must not be able to treat a work-capped
    /// row as an empty one. That distinction is what
    /// `CorpusCompletenessEvidence`/`Certification::Truncated` exist to carry; this accessor is
    /// for reading a ground truth that IS complete, not for classifying eligibility.
    ///
    /// Exposed so a gate can construct a negative control against real oracle analyses of a real
    /// grammar rather than against hand-built values — a fabricated ground truth proves only that the
    /// comparison compares.
    #[doc(hidden)]
    pub fn oracle_analyses(&self, word: &str) -> Option<&[WordAnalysis]> {
        self.corpus.words.iter().find_map(|prepared| {
            match (&prepared.outcome, prepared.word == word) {
                (OracleOutcome::Complete(analyses), true) => Some(analyses.as_slice()),
                _ => None,
            }
        })
    }

    /// The run-scoped eligibility ledger for `requested`, derived from THIS run's prepared oracle
    /// results.
    ///
    /// This is the in-band derivation requirement made available to the report writer: the ledger a
    /// report publishes has to come from the same preparation pass that decided eligibility, over
    /// the caller's RAW requested slice, so that "zero exclusions" is a positive claim about a named
    /// corpus rather than the absence of a claim. It is candidate-independent by construction —
    /// nothing here can observe a candidate.
    pub fn corpus_evidence(&self, requested: &[String]) -> CorpusCompletenessEvidence {
        let selection = self.corpus.select(requested);
        corpus_completeness_evidence(
            requested,
            &selection.comparable,
            &selection.exclusions,
            self.corpus.oracle,
        )
    }

    pub(super) fn select(&self, words: &[String]) -> PreparedSelection {
        self.corpus.select(words)
    }
}
