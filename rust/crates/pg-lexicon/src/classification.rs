//! Stateless grammatical classification and the guide that applies a user's answers to it.

use crate::{CanonicalFeature, CanonicalFeatureValue, ClassCatalog, SignatureId, StructuredError};
use pg_grammar::model::{Grammar, MRuleId, MorphRuleDef};
use pg_parse::{Morpher, SynthesisBudget};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct KnownFacts {
    pub pos_id: Option<String>,
    pub features: Vec<KnownFeature>,
    pub mpr_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct KnownFeature {
    pub feature_id: String,
    pub value_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClassificationRequest {
    pub stem: String,
    #[serde(default)]
    pub known: KnownFacts,
    #[serde(default)]
    pub budgets: ClassificationBudgets,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct ClassificationBudgets {
    pub max_forms: usize,
    pub max_derivations: usize,
    pub max_candidates: usize,
    pub max_steps: usize,
    pub max_time_ms: u64,
}

/// The most forms a matrix holds.
pub const MAX_FORMS: usize = 128;
/// Safety ceiling for `maxDerivations`.
pub const MAX_DERIVATIONS: usize = 1 << 18;
/// Safety ceiling for `maxCandidates`.
pub const MAX_CANDIDATES: usize = 1 << 18;
/// Safety ceiling for `maxSteps`.
pub const MAX_STEPS: usize = 1 << 22;
/// Safety ceiling for `maxTimeMs`.
pub const MAX_TIME_MS: u64 = 60_000;

impl ClassificationBudgets {
    /// These budgets with each count and the time under its hard ceiling, plus the camelCase names of any lowered fields.
    fn under_ceilings(mut self) -> (Self, Vec<String>) {
        let mut clamped = Vec::new();
        if self.max_derivations > MAX_DERIVATIONS {
            self.max_derivations = MAX_DERIVATIONS;
            clamped.push("maxDerivations".into());
        }
        if self.max_candidates > MAX_CANDIDATES {
            self.max_candidates = MAX_CANDIDATES;
            clamped.push("maxCandidates".into());
        }
        if self.max_steps > MAX_STEPS {
            self.max_steps = MAX_STEPS;
            clamped.push("maxSteps".into());
        }
        if self.max_time_ms > MAX_TIME_MS {
            self.max_time_ms = MAX_TIME_MS;
            clamped.push("maxTimeMs".into());
        }
        (self, clamped)
    }
}

impl Default for ClassificationBudgets {
    fn default() -> Self {
        Self {
            max_forms: 128,
            max_derivations: 16_384,
            max_candidates: 65_536,
            max_steps: 65_536,
            max_time_ms: 2_000,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub enum TruncationReason {
    FormLimit,
    DerivationLimit,
    CandidateLimit,
    StepLimit,
    TimeLimit,
    /// The caller cancelled the request.
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct RuleMetadata {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct FormPrediction {
    pub signature_id: SignatureId,
    pub derivations: Vec<Vec<RuleMetadata>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticForm {
    pub id: String,
    pub surface: String,
    pub predictions: Vec<FormPrediction>,
}

impl DiagnosticForm {
    fn predicts(&self, signature: &SignatureId) -> bool {
        self.predictions
            .iter()
            .any(|prediction| &prediction.signature_id == signature)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct ClassificationMatrix {
    pub stem: String,
    pub candidates: Vec<crate::ClassSignature>,
    pub forms: Vec<DiagnosticForm>,
    pub exhaustive: bool,
    pub truncation_reason: Option<TruncationReason>,
    /// CamelCase names of requested budget fields that exceeded their safety ceiling and were lowered.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clamped_budgets: Vec<String>,
}

#[derive(Debug, Clone)]
struct Work {
    signature: SignatureId,
    rules: Vec<MRuleId>,
}

pub fn classify(
    grammar: &Arc<Grammar>,
    catalog: &ClassCatalog,
    request: ClassificationRequest,
) -> Result<ClassificationMatrix, StructuredError> {
    classify_until(grammar, catalog, request, &|| None)
}

/// [`classify`] that asks `stop` between derivations and returns the matrix so far, truncated for the reason it gives.
pub fn classify_until(
    grammar: &Arc<Grammar>,
    catalog: &ClassCatalog,
    request: ClassificationRequest,
    stop: &dyn Fn() -> Option<TruncationReason>,
) -> Result<ClassificationMatrix, StructuredError> {
    classify_with_limits(grammar, catalog, request, None, None, stop)
}

/// [`classify_until`] that also forwards `cancel` and `deadline` into each derivation's [`SynthesisBudget`] so stops take effect mid-derivation.
pub fn classify_with_limits(
    grammar: &Arc<Grammar>,
    catalog: &ClassCatalog,
    request: ClassificationRequest,
    cancel: Option<pg_parse::CancelFlag>,
    deadline: Option<Duration>,
    stop: &dyn Fn() -> Option<TruncationReason>,
) -> Result<ClassificationMatrix, StructuredError> {
    crate::validate_shape(grammar, &request.stem).map_err(|message| StructuredError {
        code: "invalid_shape".into(),
        message,
        details: serde_json::Value::Null,
    })?;
    let mut candidates: Vec<_> = catalog
        .signatures()
        .iter()
        .filter(|signature| matches_known(signature, &request.known))
        .cloned()
        .collect();
    candidates.sort_by(|a, b| a.id.cmp(&b.id));
    let budgets = request.budgets;
    if budgets.max_forms > MAX_FORMS {
        return Err(budget_error(
            "maxForms cannot exceed the safety ceiling of 128",
        ));
    }
    if [
        budgets.max_forms,
        budgets.max_derivations,
        budgets.max_candidates,
        budgets.max_steps,
    ]
    .contains(&0)
    {
        return Err(budget_error("classification count budgets must be nonzero"));
    }

    let (budgets, clamped_budgets) = budgets.under_ceilings();

    let morpher = Morpher::new(Arc::clone(grammar), usize::MAX);
    let mut queue = VecDeque::new();
    for signature in &candidates {
        queue.push_back(Work {
            signature: signature.id.clone(),
            rules: Vec::new(),
        });
    }
    let candidate_ids: Vec<_> = candidates.iter().map(|s| s.id.clone()).collect();
    let mut surfaces: BTreeMap<String, BTreeMap<SignatureId, BTreeSet<Vec<u32>>>> = BTreeMap::new();
    let effective_timeout = match deadline {
        Some(limit) => limit.min(Duration::from_millis(budgets.max_time_ms)),
        None => Duration::from_millis(budgets.max_time_ms),
    };
    let engine_budget =
        SynthesisBudget::new(budgets.max_steps, budgets.max_candidates, effective_timeout)
            .with_cancel(cancel);
    let mut derivations = 0usize;
    let mut truncation = None;
    let mut completed_depth = 0usize;

    while let Some(work) = queue.pop_front() {
        if let Some(reason) = stop() {
            truncation = Some(reason);
            queue.push_front(work);
            break;
        }
        if work.rules.len() > completed_depth {
            if useful_surface_count(&surfaces, candidates.len()) > budgets.max_forms {
                truncation = Some(TruncationReason::FormLimit);
                break;
            }
            if all_pairs_separated(&candidate_ids, &surfaces) {
                break;
            }
            completed_depth = work.rules.len();
        }
        if derivations >= budgets.max_derivations {
            truncation = Some(TruncationReason::DerivationLimit);
            break;
        }
        let resolved = catalog
            .resolved(&work.signature)
            .expect("catalog is coherent");
        derivations += 1;
        let produced = morpher.synthesize_resolved_stem_bounded(
            &request.stem,
            resolved.syn_fs,
            &resolved.mpr,
            resolved.stratum,
            &work.rules,
            &engine_budget,
        );
        if let Some(reason) = engine_truncation(&engine_budget) {
            truncation = Some(reason);
            break;
        }
        let path: Vec<u32> = work.rules.iter().map(|id| id.0).collect();
        for surface in produced {
            surfaces
                .entry(surface)
                .or_default()
                .entry(work.signature.clone())
                .or_default()
                .insert(path.clone());
        }
        let stratum = &grammar.strata[resolved.stratum.0 as usize];
        for &rule in &stratum.mrules {
            let count = work.rules.iter().filter(|&&used| used == rule).count();
            let max = grammar.mrules[rule.0 as usize].max_apps() as usize;
            // Work past the derivations still allowed is never popped; one extra keeps the queue non-empty at the limit.
            if count < max && queue.len() <= budgets.max_derivations - derivations {
                let mut rules = work.rules.clone();
                rules.push(rule);
                queue.push_back(Work {
                    signature: work.signature.clone(),
                    rules,
                });
            }
        }
    }

    let separated = all_pairs_separated(&candidate_ids, &surfaces);
    if truncation.is_none() && useful_surface_count(&surfaces, candidates.len()) > budgets.max_forms
    {
        truncation = Some(TruncationReason::FormLimit);
    }
    let naturally_done = queue.is_empty();
    let exhaustive = truncation.is_none() && (separated || naturally_done);
    let mut useful: Vec<_> = surfaces
        .into_iter()
        .filter(|(_, predictions)| !predictions.is_empty() && predictions.len() < candidates.len())
        .collect();
    useful.sort_by(|a, b| {
        information_score(b.1.len(), candidates.len())
            .cmp(&information_score(a.1.len(), candidates.len()))
            .then_with(|| a.0.cmp(&b.0))
    });
    if useful.len() > budgets.max_forms {
        useful.truncate(budgets.max_forms);
        if truncation.is_none() {
            truncation = Some(TruncationReason::FormLimit);
        }
    }
    let useful = useful
        .into_iter()
        .map(|(surface, predictions)| build_form(grammar, surface, predictions))
        .collect();
    Ok(ClassificationMatrix {
        stem: request.stem,
        candidates,
        forms: useful,
        exhaustive: exhaustive && truncation.is_none(),
        truncation_reason: truncation,
        clamped_budgets,
    })
}

fn engine_truncation(budget: &SynthesisBudget) -> Option<TruncationReason> {
    if budget.cancelled() {
        Some(TruncationReason::Cancelled)
    } else if budget.timed_out() {
        Some(TruncationReason::TimeLimit)
    } else if budget.work_capped() {
        Some(TruncationReason::StepLimit)
    } else if budget.candidate_capped() {
        Some(TruncationReason::CandidateLimit)
    } else {
        None
    }
}

fn useful_surface_count(
    surfaces: &BTreeMap<String, BTreeMap<SignatureId, BTreeSet<Vec<u32>>>>,
    total: usize,
) -> usize {
    surfaces
        .values()
        .filter(|predictions| !predictions.is_empty() && predictions.len() < total)
        .count()
}

fn budget_error(message: &str) -> StructuredError {
    StructuredError {
        code: "invalid_classification_budget".into(),
        message: message.into(),
        details: serde_json::Value::Null,
    }
}

fn matches_known(signature: &crate::ClassSignature, known: &KnownFacts) -> bool {
    if known
        .pos_id
        .as_ref()
        .is_some_and(|id| signature.pos.as_ref().map(|p| &p.id) != Some(id))
    {
        return false;
    }
    let mpr: BTreeSet<_> = signature.mpr.iter().map(|item| item.id.as_str()).collect();
    if known.mpr_ids.iter().any(|id| !mpr.contains(id.as_str())) {
        return false;
    }
    known.features.iter().all(|fact| {
        find_feature(&signature.features, &fact.feature_id).is_some_and(|feature| {
            let values = symbolic_ids(&feature.value);
            fact.value_ids.iter().all(|id| values.contains(id.as_str()))
        })
    })
}

fn find_feature<'a>(features: &'a [CanonicalFeature], id: &str) -> Option<&'a CanonicalFeature> {
    features.iter().find_map(|feature| {
        if feature.feature.id == id {
            Some(feature)
        } else if let CanonicalFeatureValue::Complex(nested) = &feature.value {
            find_feature(nested, id)
        } else {
            None
        }
    })
}

fn symbolic_ids(value: &CanonicalFeatureValue) -> BTreeSet<&str> {
    match value {
        CanonicalFeatureValue::Symbolic(values) => values.iter().map(|v| v.id.as_str()).collect(),
        CanonicalFeatureValue::Complex(_) => BTreeSet::new(),
    }
}

fn all_pairs_separated(
    ids: &[SignatureId],
    surfaces: &BTreeMap<String, BTreeMap<SignatureId, BTreeSet<Vec<u32>>>>,
) -> bool {
    (0..ids.len()).all(|left| {
        (left + 1..ids.len()).all(|right| {
            surfaces.values().any(|predictions| {
                predictions.contains_key(&ids[left]) != predictions.contains_key(&ids[right])
            })
        })
    })
}

fn build_form(
    grammar: &Grammar,
    surface: String,
    predictions: BTreeMap<SignatureId, BTreeSet<Vec<u32>>>,
) -> DiagnosticForm {
    let predictions: Vec<_> = predictions
        .into_iter()
        .map(|(signature_id, paths)| FormPrediction {
            signature_id,
            derivations: paths
                .into_iter()
                .map(|path| {
                    path.into_iter()
                        .rev()
                        .map(|id| rule_metadata(grammar, MRuleId(id)))
                        .collect()
                })
                .collect(),
        })
        .collect();
    let mut hash = Sha256::new();
    hash.update(surface.as_bytes());
    for prediction in &predictions {
        hash.update(prediction.signature_id.as_str().as_bytes());
    }
    let digest = hash.finalize();
    let id = digest
        .iter()
        .fold(String::from("form_"), |mut value, byte| {
            use std::fmt::Write;
            write!(&mut value, "{byte:02x}").expect("writing to String cannot fail");
            value
        });
    DiagnosticForm {
        id,
        surface,
        predictions,
    }
}

fn rule_metadata(grammar: &Grammar, id: MRuleId) -> RuleMetadata {
    let (identity, label) = match &grammar.mrules[id.0 as usize] {
        MorphRuleDef::AffixProcess(rule) => {
            let m = &grammar.morphemes[rule.morpheme.0 as usize];
            (
                m.xml_key.clone(),
                rule.name.clone().or_else(|| m.morph_id.clone()),
            )
        }
        MorphRuleDef::Realizational(rule) => {
            let m = &grammar.morphemes[rule.morpheme.0 as usize];
            (
                m.xml_key.clone(),
                rule.name.clone().or_else(|| m.morph_id.clone()),
            )
        }
        MorphRuleDef::Compounding(rule) => (rule.xml_id.clone(), rule.name.clone()),
    };
    RuleMetadata {
        label: label.unwrap_or_else(|| identity.clone()),
        id: identity,
    }
}

fn information_score(yes: usize, total: usize) -> usize {
    yes.min(total.saturating_sub(yes))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub enum Judgment {
    Yes,
    No,
    Unknown,
}

#[derive(Debug, Clone)]
pub struct ClassificationGuide {
    matrix: ClassificationMatrix,
    answers: BTreeMap<String, Judgment>,
}

impl ClassificationGuide {
    pub fn new(matrix: ClassificationMatrix) -> Self {
        Self {
            matrix,
            answers: BTreeMap::new(),
        }
    }
    pub fn answer(&mut self, form_id: &str, judgment: Judgment) -> Result<(), StructuredError> {
        if !self.matrix.forms.iter().any(|form| form.id == form_id) {
            return Err(StructuredError {
                code: "unknown_form".into(),
                message: "unknown diagnostic form".into(),
                details: serde_json::json!({"formId":form_id}),
            });
        }
        self.answers.insert(form_id.to_string(), judgment);
        Ok(())
    }
    pub fn remaining_signatures(&self) -> Vec<SignatureId> {
        self.standing(&|| false).unwrap_or_default().remaining
    }
    pub fn all_useful_forms(&self) -> Vec<DiagnosticForm> {
        self.standing(&|| false).unwrap_or_default().useful
    }
    pub fn next_form(&self) -> Option<DiagnosticForm> {
        self.standing(&|| false).unwrap_or_default().next
    }
    /// What the answers leave; `None` once `stop` says the work is no longer wanted.
    pub fn standing(&self, stop: &dyn Fn() -> bool) -> Option<GuideStanding> {
        let answered: Vec<_> = self
            .matrix
            .forms
            .iter()
            .filter_map(|form| Some((form, *self.answers.get(&form.id)?)))
            .collect();
        let mut remaining = Vec::new();
        for candidate in &self.matrix.candidates {
            if stop() {
                return None;
            }
            let fits = answered.iter().all(|(form, judgment)| match judgment {
                Judgment::Yes => form.predicts(&candidate.id),
                Judgment::No => !form.predicts(&candidate.id),
                Judgment::Unknown => true,
            });
            if fits {
                remaining.push(candidate.id.clone());
            }
        }
        let mut useful: Vec<DiagnosticForm> = Vec::new();
        let mut best: Option<(usize, usize)> = None;
        for form in &self.matrix.forms {
            if self.answers.contains_key(&form.id) {
                continue;
            }
            let mut yes = 0;
            for id in &remaining {
                if stop() {
                    return None;
                }
                yes += usize::from(form.predicts(id));
            }
            if yes == 0 || yes >= remaining.len() {
                continue;
            }
            let score = information_score(form.predictions.len(), remaining.len());
            // The same order `Iterator::max_by` gave: the higher score, then the earlier surface, the later on a tie.
            let better = best.is_none_or(|(at, top): (usize, usize)| {
                score
                    .cmp(&top)
                    .then_with(|| useful[at].surface.cmp(&form.surface))
                    .is_ge()
            });
            if better {
                best = Some((useful.len(), score));
            }
            useful.push(form.clone());
        }
        Some(GuideStanding {
            next: best.map(|(at, _)| useful[at].clone()),
            remaining,
            useful,
        })
    }
}

/// The classes a guide's answers leave, the form to ask about next and every form still worth asking.
#[derive(Debug, Clone, Default)]
pub struct GuideStanding {
    pub remaining: Vec<SignatureId>,
    pub next: Option<DiagnosticForm>,
    pub useful: Vec<DiagnosticForm>,
}

#[cfg(test)]
mod tests;
