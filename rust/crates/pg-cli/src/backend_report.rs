//! Canonical, replayable optimization evidence.
use pg_foma_backend::backend_optimizer::{
    Budget, BudgetUsage, Certification, CorpusCompletenessEvidence, Score, SearchQuality, Strategy,
    Termination,
};

/// Bumped 3 -> 4 when the always-zero `build_failures` and `unvisited` pruning buckets were
/// removed from the artifact; bumped 4 -> 5 when `CandidateReport::production_blocks_publication`
/// was added so `validate` could recompute the same frontier/winner the optimizer selected under;
/// bumped 5 -> 6 when `Score::confirmation_steps` became `confirmation_work` and `oracle_step_cap` became
/// `oracle_work_cap`, so a report of attempts is not read as work. The score schema, 2 -> 3, covers the
/// same rename and the work-denominated ranking key.
/// Reports from a prior schema are not comparable and must not silently deserialize as if current.
pub const BACKEND_REPORT_SCHEMA_VERSION: u32 = 7;
/// The `schema` id every backend optimization report carries.
pub const BACKEND_REPORT_SCHEMA: &str = "pangloss.backend-report";
pub const DETERMINISTIC_SCORE_SCHEMA_VERSION: u32 = 3;
use pg_foma_backend::backend_space::FeasibleCount;
use pg_foma_backend::backend_space::PilotSummary;
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SpaceCounts {
    pub syntactic: u64,
    pub attested: u64,
    pub static_count: u64,
    pub feasible: FeasibleCount,
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CandidateReport {
    pub id: String,
    pub backend_id: String,
    pub certification: Certification,
    pub score: Option<Score>,
    /// Orthogonal to `certification`: true when this candidate's completed FST is not eligible for
    /// production publication (see `pg_foma_backend::backend_runtime::runtime_budget::RuntimeEvaluation::production_health`),
    /// independent of whether it also reproduced the oracle. Required because absence is not
    /// evidence that publication is unblocked.
    pub production_blocks_publication: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Default)]
pub struct PruningWaterfall {
    pub generated: u64,
    pub inapplicable: u64,
    pub duplicates: u64,
    #[serde(default)]
    pub declared_not_searched: u64,
    pub materialization_rejects: u64,
    pub capability_rejected: u64,
    pub evaluated: u64,
    pub confirmed: u64,
    pub budget_pruned: u64,
}

impl PruningWaterfall {
    /// Every field here is a disjoint bucket of `generated` and is checked by `Self::reconciles`.
    /// D1's `N_syntactic`/`N_attested`/`N_static` deliberately do NOT appear: they are upstream
    /// space sizes, not buckets of this funnel, they live in `SpaceCounts`, and when they were
    /// mirrored here nothing populated them — every real report rendered them as a false `0` that
    /// `reconciles()` could not catch, since the balance equation never referenced them.
    pub fn reconciliation_error(&self) -> Option<&'static str> {
        let buckets = [
            self.inapplicable,
            self.declared_not_searched,
            self.duplicates,
            self.materialization_rejects,
            self.capability_rejected,
            self.evaluated,
            self.budget_pruned,
        ];
        let Some(total) = buckets
            .into_iter()
            .try_fold(0u64, |sum, count| sum.checked_add(count))
        else {
            return Some("pruning waterfall bucket sum overflows u64");
        };
        if total != self.generated {
            return Some("pruning waterfall does not reconcile");
        }
        if self.confirmed > self.evaluated {
            return Some("pruning confirmed count exceeds evaluated count");
        }
        None
    }

    pub fn reconciles(&self) -> bool {
        self.reconciliation_error().is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Default)]
pub struct SearchAccounting {
    pub generated: u64,
    pub expanded: u64,
    pub explored: u64,
    pub unexplored: u64,
    pub unexplored_method: String,
    #[serde(default)]
    pub declared_not_searched: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BackendOptimizationReport {
    pub schema: String,
    #[serde(rename = "schemaVersion")]
    pub schema_version: u32,
    /// Version of the deterministic score evidence carried by every scored candidate.
    ///
    /// Every scored report records the deterministic score schema used to produce its work
    /// measurements. Reports from another schema are rejected by `validate`.
    pub score_schema_version: u32,
    pub input_hash: String,
    pub registry_version: String,
    pub registry_hash: String,
    pub tool_version: String,
    pub tool_hash: String,
    pub seed: u64,
    pub budgets: Budget,
    pub usage: BudgetUsage,
    pub replay_parameters: std::collections::BTreeMap<String, String>,
    pub strategy: Strategy,
    pub quality: SearchQuality,
    pub counts: SpaceCounts,
    /// The run-scoped eligibility ledger: which requested occurrences the oracle could adjudicate,
    /// which it could not and why, and the configuration all of that was derived under.
    ///
    /// # Why it lives on the RUN and not on each candidate
    /// Eligibility is decided by the ORACLE, before any candidate is built, and every candidate in
    /// a run is judged against the same included set. Storing one ledger per run makes
    /// candidate-independence a property of the schema instead of a property somebody has to keep
    /// re-verifying across N per-candidate copies.
    ///
    /// # Why it is required for a certifying report
    /// A report with a selectable candidate but no ledger is refused, pinned by
    /// `a_certifying_report_must_carry_its_corpus_eligibility_ledger`. A run that
    /// excluded nothing must still SAY so, over a named requested corpus, or a hand-filtered word
    /// list fed in from outside is indistinguishable from an honest full-corpus run — which is
    /// exactly how a certification came to be labelled provisional after a 653-row filtered list
    /// could not be derived from the raw 673.
    ///
    /// `Option` + `#[serde(default)]` only so a non-certifying partial artifact (a run that died
    /// before preparation finished) can still be written; it is not an escape hatch for a
    /// certifying one.
    #[serde(default)]
    pub corpus: Option<CorpusCompletenessEvidence>,
    pub pilot: PilotSummary,
    pub pruning: PruningWaterfall,
    pub search: SearchAccounting,
    pub termination: Termination,
    pub baseline: Option<String>,
    pub winner: Option<String>,
    /// The winning candidate's `EmissionStrategy` label, when there is a winner.
    ///
    /// Load-bearing for reading `winner.plan.json`/`winner.plan.mmd` correctly. Those artifacts render
    /// the winning candidate's `Plan`, and for a strategy that interprets the plan it IS what got compiled.
    /// For a whole-grammar strategy it is NOT: that compiler derives its own topology and never
    /// interprets the plan, which it carries only because a candidate must have one. Without this
    /// field a reader opening `winner.plan.mmd` would reasonably believe the diagram depicts what the
    /// winner compiled, and for such a winner it does not. `#[serde(default)]` so reports written
    /// before this field existed still parse.
    #[serde(default)]
    pub winner_strategy: Option<String>,
    pub frontier: Vec<String>,
    pub candidates: Vec<CandidateReport>,
    /// Only paths are carried here, never the FULL TEXT of these artifacts
    /// (`baseline_plan_json`, `baseline_mermaid`, `winner_plan_json`, `winner_mermaid` do not
    /// exist as fields): writing each artifact twice -- once as a file in the run directory, once
    /// verbatim inside `report.json` -- would let two copies of one artifact disagree with no way
    /// to say which is authoritative. These paths, relative to the run directory, name the single
    /// copy that is.
    pub baseline_plan_json_path: Option<String>,
    pub baseline_plan_mermaid_path: Option<String>,
    pub winner_plan_json_path: Option<String>,
    pub winner_plan_mermaid_path: Option<String>,
}
impl BackendOptimizationReport {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.schema != BACKEND_REPORT_SCHEMA
            || self.schema_version != BACKEND_REPORT_SCHEMA_VERSION
        {
            return Err("unsupported backend report schema version");
        }
        if let Some(error) = self.pruning.reconciliation_error() {
            return Err(error);
        }
        let has_scores = self
            .candidates
            .iter()
            .any(|candidate| candidate.score.is_some());
        if has_scores && self.score_schema_version != DETERMINISTIC_SCORE_SCHEMA_VERSION {
            return Err("unsupported deterministic score schema version");
        }
        if self
            .candidates
            .iter()
            .any(|candidate| candidate.certification.selectable() && candidate.score.is_none())
        {
            return Err("selectable candidate is missing a score");
        }
        // A confirmed candidate is a claim about a specific requested corpus under specific oracle bounds; without the ledger the artifact cannot say which corpus it saw or be compared against a run at a different cap.
        let certifies = self
            .candidates
            .iter()
            .any(|candidate| candidate.certification.selectable());
        match &self.corpus {
            None if certifies => {
                return Err("certifying report is missing its corpus eligibility ledger")
            }
            Some(corpus) if !corpus.reconciles() => {
                return Err(
                    "corpus eligibility ledger does not account for every requested occurrence",
                )
            }
            _ => {}
        }
        let candidate_ids: std::collections::BTreeSet<_> = self
            .candidates
            .iter()
            .map(|candidate| &candidate.id)
            .collect();
        if candidate_ids.len() != self.candidates.len() {
            return Err("candidate ids are not unique");
        }
        let frontier_ids: std::collections::BTreeSet<_> = self.frontier.iter().collect();
        if frontier_ids.len() != self.frontier.len() {
            return Err("frontier ids are not unique");
        }
        if let Some(winner) = &self.winner {
            let candidate = self
                .candidates
                .iter()
                .find(|candidate| &candidate.id == winner)
                .ok_or("winner is not an evaluated candidate")?;
            if !candidate.certification.selectable() || candidate.score.is_none() {
                return Err("winner is not fully confirmed and scored");
            }
            if candidate.production_blocks_publication {
                return Err("winner's production health blocks publication");
            }
        }
        if self.frontier.iter().any(|id| {
            !self.candidates.iter().any(|c| {
                &c.id == id
                    && c.certification.selectable()
                    && c.score.is_some()
                    && !c.production_blocks_publication
            })
        }) {
            return Err("frontier contains a candidate that is not fully confirmed and scored");
        }
        // Same filter `backend_optimizer::optimize_with_evaluator` applies before ranking, so this recomputation can never diverge from the live selection.
        let ranking: Vec<_> = self
            .candidates
            .iter()
            .filter(|candidate| !candidate.production_blocks_publication)
            .filter_map(|candidate| {
                candidate
                    .score
                    .map(|score| (candidate.id.clone(), candidate.certification.clone(), score))
            })
            .collect();
        let expected_frontier = pg_foma_backend::backend_optimizer::pareto_frontier(&ranking);
        if self.frontier != expected_frontier {
            return Err("serialized frontier does not match recomputed frontier");
        }
        let expected_winner = pg_foma_backend::backend_optimizer::select_confirmed(&ranking);
        if self.winner != expected_winner {
            return Err("serialized winner does not match recomputed winner");
        }
        if self.quality == SearchQuality::Approximate && self.search.unexplored == 0 {
            return Err("approximate search must quantify unexplored space");
        }
        Ok(())
    }

    pub fn canonical(&self) -> Self {
        let mut report = self.clone();
        report.candidates.sort_by(|a, b| a.id.cmp(&b.id));
        report.frontier.sort();
        report
    }

    pub fn canonical_json(&self) -> String {
        serde_json::to_string(&self.canonical()).expect("report is serializable")
    }
    pub fn markdown(&self) -> String {
        let r = self.canonical();
        let winner = r.winner.as_deref().unwrap_or("none");
        let winner_confirmed = r.winner.as_ref().is_some_and(|id| {
            r.candidates
                .iter()
                .any(|c| &c.id == id && c.certification.selectable())
        });
        let exactness = if r.quality == SearchQuality::Exact {
            "exact"
        } else {
            "approximate"
        };
        let corpus = match &r.corpus {
            Some(c) => format!(
                "- Requested: {}\n- Included: {}\n- Excluded: {}\n- Requested hash: {}\n- Included \
                 hash: {}\n- Exclusion ledger hash: {}\n- Oracle work cap: {}\n- Oracle memory \
                 ceiling (bytes): {}\n- Oracle liveness net (ns): {}\n- Exclusions: {:?}",
                c.requested,
                c.included,
                c.excluded,
                c.requested_hash,
                c.included_hash,
                c.excluded_hash,
                c.oracle_work_cap,
                c.oracle_memory_ceiling_bytes,
                c.oracle_liveness_net_ns,
                c.exclusions
            ),
            None => "- Not recorded (non-certifying artifact).".to_string(),
        };
        format!("# Backend optimization\n\n## Metadata\n\n- Schema version: {}\n- Input hash: {}\n- Registry version: {}\n- Registry hash: {}\n- Tool version: {}\n- Tool hash: {}\n- Seed: {}\n- Strategy: {:?}\n- Quality: {}\n- Non-optimality: {} search; unexplored space is quantified as {}.\n\n## Budgets and usage\n\n- Budgets: {:?}\n- Actual usage: {:?}\n- Replay parameters: {:?}\n\n## Feasible space\n\n- Serialized count: {:?}\n\n## Corpus eligibility\n\n{}\n\n## Pilot\n\n{:?}\n\n## Pruning waterfall\n\n{:?}\n\n## Search accounting\n\n{:?}\n\n## Artifacts\n\n- Baseline plan: {}\n- Winner plan: {}\n\n## Candidates\n\n| ID | Certification | Score |\n|---|---|---|\n{}\n\n## Result\n\n- Termination: {:?}\n- Baseline: {}\n- Winner: {}\n- Winner confirmed: {}\n- Pareto frontier: {}\n", r.schema_version,r.input_hash,r.registry_version,r.registry_hash,r.tool_version,r.tool_hash,r.seed,r.strategy,exactness,if r.quality == SearchQuality::Exact { "none" } else { "not proven optimal" },r.search.unexplored,r.budgets,r.usage,r.replay_parameters,r.counts.feasible,corpus,r.pilot,r.pruning,r.search,r.baseline_plan_json_path.as_deref().unwrap_or("none"),r.winner_plan_json_path.as_deref().unwrap_or("none"),r.candidates.iter().map(|c| format!("| {} | {:?} | {:?} |",c.id,c.certification,c.score)).collect::<Vec<_>>().join("\n"),r.termination,r.baseline.as_deref().unwrap_or("none"),winner,winner_confirmed,r.frontier.join(", "))
    }
}
#[cfg(test)]
mod tests;
