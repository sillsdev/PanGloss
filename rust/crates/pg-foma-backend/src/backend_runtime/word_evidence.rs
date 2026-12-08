//! Oracle limits, per-word evidence and the proposal-containment check.

use super::*;

/// Default oracle (ground-truth `pg_parse::Morpher`) work cap, used whenever
/// `RuntimeBudget::oracle_work_cap` is left `None`.
///
/// Justified by measurement: on the
/// deep-truncation-chain stress grammar, the pathological corpus word that the fully-unbounded
/// `Morpher::new(g, usize::MAX)` call never returns for (>20s, previously observed >10 minutes)
/// completes in 91.6ms at an attempt cap of 20_000 (a work cap of 2_000_000 here), reporting `capped: true` and 2 analyses. That is also
/// Large enough that no reference/staged grammar's real analyses come close to
/// it (the work cap stays a no-op for every well-formed word); small enough that a pathological word
/// is stopped in well under a second instead of hanging the whole evaluator call.
pub const DEFAULT_ORACLE_WORK_CAP: usize = 2_000_000;

/// Default wall-clock LIVENESS NET, used whenever `RuntimeBudget::oracle_liveness_net` is `None`.
///
/// # This is not a classifier, and it used to be one
/// It exists for exactly one purpose: a word whose single step is pathologically expensive must not
/// hang the run forever. Tripping it is an `OraclePreparationFault` that aborts preparation; it
/// can never exclude a word. See `OracleOutcome` for the measured incidents behind that.
///
/// # Why 300 seconds and not 2
/// The old 2-second value was small enough to trip BEFORE a word reached its work cap, which both
/// made exclusions load-sensitive and masked the deterministic axis. A net's only job is to be
/// unreachable by anything except a genuine hang, so it is set far above any legitimate per-word
/// cost: the pathological deep-truncation-chain word that motivated these bounds completes in
/// 91.6ms at an attempt cap of 20_000 (a work cap of 2_000_000 here). Raising it costs
/// nothing on a healthy corpus and makes an abort mean what it says.
pub const DEFAULT_ORACLE_LIVENESS_NET: Duration = Duration::from_secs(300);

/// Default declared resident-memory ceiling for oracle preparation, used whenever
/// `RuntimeBudget::oracle_memory_ceiling` is `None`.
///
/// # Why memory is a declared axis at all
/// Measured: Aweti at a 200k attempt cap OOMed against a 16GB job-object ceiling, and a job-object
/// kill produces NO row — the run simply vanishes, and "I could not look" reads as an outcome.
/// Declaring a ceiling below the job object's turns that into a typed, word-naming abort that a
/// reader can act on.
///
/// # Why a fixed constant and not a fraction of installed RAM
/// This number is recorded in `CorpusCompletenessEvidence`, so a machine-derived value would make
/// two identical eligibility sets produce different evidence on different machines. A ceiling can
/// only ever ABORT, never classify, so the cost of it being wrong for a given machine is a loud
/// refusal rather than a wrong answer — which is the direction a reproducible artifact should fail
/// in. 12 GiB sits below the 16GB job ceiling that killed the Aweti run. Override with
/// `RuntimeBudget::oracle_memory_ceiling`; `Some(u64::MAX)` opts out entirely.
pub const DEFAULT_ORACLE_MEMORY_CEILING_BYTES: u64 = 12 * 1024 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WordEvidence {
    pub word: String,
    pub expected: Vec<WordAnalysis>,
    pub actual: Vec<WordAnalysis>,
    /// The final deduplicated candidate vector sent to confirmation for this word. This is
    /// populated only by the opt-in observed evaluator; ordinary optimizer runs do not retain it.
    pub proposals: Vec<Candidate>,
    /// The oracle's deduplicated identity set for THIS occurrence, carrying the duplicate-path
    /// count and the guessed/supplied annotations that deduplication erased.
    ///
    /// This is the evidence half of the parity relation: `certify_word` compares only the
    /// identities, so without this the report could not say that a candidate found one analysis by
    /// five paths where the oracle found it by one — a real and useful property of the compilation
    /// that the verdict is deliberately blind to.
    ///
    /// `None` means the projection FAILED for this occurrence, which is exactly the case in which
    /// the certification is a `crate::parity::ParityFault`-derived truncation. It never means
    /// "no analyses"; that is `Some` of an empty set.
    pub expected_identities: Option<OccurrenceIdentities>,
    /// The candidate's deduplicated identity set for this occurrence. Same contract as
    /// `Self::expected_identities`.
    pub actual_identities: Option<OccurrenceIdentities>,
}

/// One oracle-required analysis identity that `WordEvidence::proposals` did not offer at all for
/// `WordEvidence::word`.
///
/// The identity is the `(morpheme id sequence, root index)` pair a candidate and an analysis are
/// compared by; this type is what that comparison returns instead of asserting directly, so a
/// fixture-wide faithfulness sweep can classify the gap rather than panic on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainmentGap {
    pub word: String,
    pub morpheme_ids: Vec<u32>,
    pub root_morpheme_index: i32,
    pub required: usize,
    pub offered: usize,
}

impl std::fmt::Display for ContainmentGap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "word {:?}: oracle identity (morphemes={:?}, root_index={}) required multiplicity {}, \
             proposal set offered {}",
            self.word, self.morpheme_ids, self.root_morpheme_index, self.required, self.offered
        )
    }
}

impl std::error::Error for ContainmentGap {}

/// Does `evidence.proposals` (the final, deduplicated candidate vector confirmation received)
/// CONTAIN every DISTINCT oracle identity `evidence.expected` names, at least once?
///
/// This is presence, not multiplicity: a pre-confirm identity offered once and an oracle identity
/// required twice (the same `(morphemes, root_index)` key reached by two derivation orders under an
/// unordered stratum, e.g. `mpr-gated-exception`'s "mentanukam") both read HELD here.
/// `crate::confirm::confirm_all`'s own doc names this "D4 multiplicity recovery": it re-parses each
/// proposed candidate against the UNRESTRICTED oracle engine and collects every matching analysis
/// the engine's own outcome contains, so a single deduplicated pre-confirm candidate can and does
/// expand back to the oracle's own multiplicity at confirm time -- measured for "mentanukam" (`TunedSurfaceProbed`: `evidence.proposals.len() == 1`,
/// `evidence.actual.len() == 2`, matching `evidence.expected.len() == 2` exactly, certified
/// `Certification::FullHcConfirmed`). Requiring pre-confirm multiplicity to already equal the
/// oracle's own would fail a pipeline that is, end to end, exact -- see
/// `tests/mentanukam_multiplicity_recovered_by_confirm.rs`.
///
/// This is still containment, not equality, along the other axis: a proposal set may offer MORE
/// than the oracle found (over-generation) and still pass here -- `check_proposal_ratio` is the
/// separate, existing guard against that. It is also the honest recall question for a
/// propose+confirm pipeline: confirmation can only ever select from what was proposed, so an
/// emitter that silently drops a construct's material entirely (offers ZERO candidates for an
/// identity the oracle requires) makes the proposal set under-generate, and this is where that
/// failure first becomes visible -- before confirmation, which would otherwise just report a
/// smaller `actual` with no way to tell "the oracle found less" apart from "the proposer never
/// offered it at all".
pub fn word_proposal_containment(evidence: &WordEvidence) -> Result<(), ContainmentGap> {
    let proposed: std::collections::BTreeSet<(Vec<u32>, i32)> = evidence
        .proposals
        .iter()
        .map(|candidate| {
            (
                candidate.morphemes.iter().map(|m| m.0).collect(),
                candidate.root_index,
            )
        })
        .collect();
    let oracle: std::collections::BTreeSet<(Vec<u32>, i32)> = evidence
        .expected
        .iter()
        .map(|analysis| (analysis.morpheme_ids.clone(), analysis.root_morpheme_index))
        .collect();
    for (morpheme_ids, root_morpheme_index) in oracle {
        if !proposed.contains(&(morpheme_ids.clone(), root_morpheme_index)) {
            return Err(ContainmentGap {
                word: evidence.word.clone(),
                morpheme_ids,
                root_morpheme_index,
                required: 1,
                offered: 0,
            });
        }
    }
    Ok(())
}
