//! `pangloss-suggest-weights/v1`: every number that orders a `suggest` answer, in one TOML file. Format and meaning: `docs/formats/suggest-weights.md`. The built-in default is `weights/default.toml`, compiled in; a shipped per-language file is chosen by the language tag, and a host may send its own file. Scores are whole numbers of `UNIT`s, so sums and ties are exact.

use std::sync::{Arc, OnceLock};

use sha2::{Digest, Sha256};

use crate::cost_table::{MAX_COST, UNIT};
use crate::envelope::{ErrorBody, ErrorCode};
use crate::ops::suggest::SuggestionKind;
use crate::toml_doc::Doc;

/// The `format` of a weights file; a reader accepts no other value.
pub const FORMAT: &str = "pangloss-suggest-weights/v1";
/// The `language` of the built-in default.
pub const DEFAULT_LANGUAGE: &str = "default";

const DEFAULT_TEXT: &str = include_str!("../weights/default.toml");

/// The shipped per-language files, by the BCP 47 tag each one's `language` names. Only the default ships so far; tuned files come from #1384.
const SHIPPED: &[&str] = &[];

const TABLES: [&str; 6] = [
    "edit",
    "variant",
    "tier",
    "wordlist",
    "frequency",
    "keyboard",
];
const ALL_TABLES: [&str; 7] = [
    "edit",
    "variant",
    "tier",
    "wordlist",
    "frequency",
    "keyboard",
    "morphlm",
];

/// Largest offset or scale a file may name.
const MAX_OFFSET: f64 = 10_000.0;
const MAX_SCALE: f64 = 100.0;
/// Largest `frequency.units_per_nat`: 10 edits a nat is already two edits of swing for a word of a few nats.
const MAX_NATS: f64 = 10.0;
/// Largest `morphlm.lm_units_per_nat`.
pub(crate) const MAX_LM_UNITS: f64 = 1000.0;

/// The `[frequency]` section: what the word-shape counts add to a score.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frequency {
    /// The cost of one nat of a word's surprise, in `UNIT`s.
    pub units_per_nat: f64,
    /// Blend weight in `0.0..=1.0` for live `documentStats` counts vs static training (`0.0` ignores documents).
    pub document_weight: f64,
    /// Optional edit-unit bonus per `ln(1 + ln(1 + count))` for static attested surface-word counts (`0.0` when omitted from a custom file; shipped default `0.662`).
    pub attested_word_weight: f64,
    /// Optional edit-unit bonus per `ln(1 + count)` for raw open-document surface-word counts (`0.0` when omitted from a custom file; shipped default `0.032`).
    pub doc_word_weight: f64,
    /// Optional edit-unit bonus per IDF-gated document recency score in `[0.0, 1.0]` (`0.0` when omitted or in the shipped default).
    pub doc_recency_weight: f64,
}

/// Optional `[morphlm]` section: `PGMLM1` reranking weight and scoring knobs carried in a weights file (`SWGT`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MorphLmWeights {
    /// Penalty weight in edit units per nat (`0.0..=1000.0`, default `0.0`).
    pub lm_units_per_nat: f64,
    /// Affix-head NLL multiplier (finite `>= 0.0`, default `0.0`).
    pub affix_weight: f64,
    /// Bayes context-lift coefficient (`0.0..=1.0`, default `0.0`).
    pub bayes_lift_alpha: f64,
    /// Predictive entropy gate strength (`0.0..=1.0`, default `0.0`).
    pub entropy_gate_strength: f64,
    /// Logit temperature (finite `> 0.0` with finite reciprocal, default `1.0`).
    pub temperature: f64,
}

impl Default for MorphLmWeights {
    fn default() -> Self {
        Self {
            lm_units_per_nat: 0.0,
            affix_weight: 0.0,
            bayes_lift_alpha: 0.0,
            entropy_gate_strength: 0.0,
            temperature: 1.0,
        }
    }
}

/// One validated weights file.
#[derive(Debug, Clone, PartialEq)]
pub struct SuggestWeights {
    language: String,
    /// Substitution, extra letter, missing letter and swap, in `UNIT`s, for a request with no costTable.
    pub(crate) edit: [u64; 4],
    case: u64,
    diacritic: u64,
    script: u64,
    offset: [u64; 3],
    vouched_scale: f64,
    pub(crate) frequency: Frequency,
    pub(crate) morphlm: MorphLmWeights,
    scale: f64,
    id: String,
    /// Lowercase hex SHA-256 of the raw TOML bytes used to load this file.
    sha: String,
}

fn refuse(message: impl Into<String>) -> ErrorBody {
    ErrorBody::new(ErrorCode::BadRequest, message)
}

/// A number as JSON writes it: the float formatter the wasm build already carries, not core's.
fn shown(value: f64) -> String {
    serde_json::to_string(&value).unwrap_or_default()
}

fn units(value: f64) -> u64 {
    (value * UNIT as f64).round() as u64
}

/// A number of `at_most` or less, at least 0, named `name`; `-0.0` is `0.0`.
fn number(doc: &mut Doc, name: &str, at_most: f64) -> Result<f64, ErrorBody> {
    let (value, at) = doc.number(name)?;
    if !value.is_finite() || !(0.0..=at_most).contains(&value) {
        return Err(doc.fail(
            at,
            format!(
                "\"{name}\" must be a number from 0 to {}, not {}",
                shown(at_most),
                shown(value)
            ),
        ));
    }
    Ok(value + 0.0)
}

/// A finite non-negative number named `name`; `-0.0` is `0.0`.
fn non_negative_finite(doc: &mut Doc, name: &str) -> Result<f64, ErrorBody> {
    let (value, at) = doc.number(name)?;
    if !value.is_finite() || value < 0.0 {
        return Err(doc.fail(
            at,
            format!(
                "\"{name}\" must be a finite number >= 0, not {}",
                shown(value)
            ),
        ));
    }
    Ok(value + 0.0)
}

/// A finite positive temperature with a finite reciprocal, named `name`.
fn positive_temperature(doc: &mut Doc, name: &str) -> Result<f64, ErrorBody> {
    let (value, at) = doc.number(name)?;
    if !value.is_finite() || value <= 0.0 || !(1.0 / value).is_finite() {
        return Err(doc.fail(
            at,
            format!(
                "\"{name}\" must be a finite positive number with a finite reciprocal, not {}",
                shown(value)
            ),
        ));
    }
    Ok(value)
}

impl SuggestWeights {
    /// The one reader of weights text: TOML, comments allowed, strict. An unknown key or `format`, a missing key or table, a wrong type or a value out of range is a `bad_request` naming it.
    pub fn from_text(text: &str) -> Result<Self, ErrorBody> {
        let sha = format!("{:x}", Sha256::digest(text.as_bytes()));
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let mut doc = Doc::read("suggest weights", text)?;
        let format = doc.text("format")?;
        if format != FORMAT {
            return Err(refuse(format!(
                "suggest weights: unknown format {format:?}; expected {FORMAT:?}"
            )));
        }
        let language = doc.text("language")?;
        if language.trim().is_empty() {
            return Err(refuse("suggest weights: empty key \"language\""));
        }
        for name in TABLES {
            doc.need_table(name)?;
        }
        doc.only_tables(&ALL_TABLES)?;
        let d = &mut doc;
        let cost = |doc: &mut Doc, name| number(doc, name, MAX_COST).map(units);
        let weights = Self {
            language,
            edit: [
                cost(d, "edit.sub")?,
                cost(d, "edit.ins")?,
                cost(d, "edit.del")?,
                cost(d, "edit.trans")?,
            ],
            case: cost(d, "variant.case")?,
            diacritic: cost(d, "variant.diacritic")?,
            script: cost(d, "variant.script")?,
            offset: [
                0,
                units(number(d, "tier.edit1_offset", MAX_OFFSET)?),
                units(number(d, "tier.edit2_offset", MAX_OFFSET)?),
            ],
            vouched_scale: number(d, "wordlist.vouched_cost_scale", MAX_SCALE)?,
            frequency: Frequency {
                units_per_nat: number(d, "frequency.units_per_nat", MAX_NATS)? * UNIT as f64,
                document_weight: if d.has("frequency.document_weight") {
                    number(d, "frequency.document_weight", 1.0)?
                } else {
                    0.0
                },
                attested_word_weight: if d.has("frequency.attested_word_weight") {
                    number(d, "frequency.attested_word_weight", MAX_SCALE)?
                } else {
                    0.0
                },
                doc_word_weight: if d.has("frequency.doc_word_weight") {
                    number(d, "frequency.doc_word_weight", MAX_SCALE)?
                } else {
                    0.0
                },
                doc_recency_weight: if d.has("frequency.doc_recency_weight") {
                    number(d, "frequency.doc_recency_weight", MAX_SCALE)?
                } else {
                    0.0
                },
            },
            morphlm: MorphLmWeights {
                lm_units_per_nat: if d.has("morphlm.lm_units_per_nat") {
                    number(d, "morphlm.lm_units_per_nat", MAX_LM_UNITS)?
                } else {
                    0.0
                },
                affix_weight: if d.has("morphlm.affix_weight") {
                    non_negative_finite(d, "morphlm.affix_weight")?
                } else {
                    0.0
                },
                bayes_lift_alpha: if d.has("morphlm.bayes_lift_alpha") {
                    number(d, "morphlm.bayes_lift_alpha", 1.0)?
                } else {
                    0.0
                },
                entropy_gate_strength: if d.has("morphlm.entropy_gate_strength") {
                    number(d, "morphlm.entropy_gate_strength", 1.0)?
                } else {
                    0.0
                },
                temperature: if d.has("morphlm.temperature") {
                    positive_temperature(d, "morphlm.temperature")?
                } else {
                    1.0
                },
            },
            scale: number(d, "keyboard.scale", MAX_SCALE)?,
            id: String::new(),
            sha,
        };
        doc.finish()?;
        Ok(weights.identified())
    }

    /// Fills `id`: the SHA-256 of the values, so the same weights are one identity whatever the file's comments, order or layout.
    fn identified(mut self) -> Self {
        let canonical = format!(
            "{FORMAT}\n{:?}\n{:?}\n{:?}\n{:?}\n{:?}\n{:?}\n{:?}\n{:?}\n{:?}\n{:?}\n{:?}\n{:?}\n{:?}\n{:?}\n{:?}\n",
            self.edit,
            [self.case, self.diacritic, self.script],
            self.offset,
            self.vouched_scale.to_bits(),
            self.frequency.units_per_nat.to_bits(),
            self.frequency.document_weight.to_bits(),
            self.frequency.attested_word_weight.to_bits(),
            self.frequency.doc_word_weight.to_bits(),
            self.frequency.doc_recency_weight.to_bits(),
            self.morphlm.lm_units_per_nat.to_bits(),
            self.morphlm.affix_weight.to_bits(),
            self.morphlm.bayes_lift_alpha.to_bits(),
            self.morphlm.entropy_gate_strength.to_bits(),
            self.morphlm.temperature.to_bits(),
            self.scale.to_bits(),
        );
        self.id = format!("{:x}", Sha256::digest(canonical.as_bytes()));
        self
    }

    /// The built-in default.
    pub fn default_weights() -> &'static Arc<Self> {
        static DEFAULT: OnceLock<Arc<SuggestWeights>> = OnceLock::new();
        DEFAULT.get_or_init(|| {
            Arc::new(Self::from_text(DEFAULT_TEXT).expect("the built-in weights file is valid"))
        })
    }

    /// The tag the file is for.
    pub fn language(&self) -> &str {
        &self.language
    }

    /// The identity of the values, 64 hex digits of SHA-256: the part of a cache key that changes when the weights do.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Lowercase hex SHA-256 of the raw TOML bytes this weights file was loaded from.
    pub fn sha(&self) -> &str {
        &self.sha
    }

    /// The `weights: {language, sha}` summary reported on each `suggest` group reply.
    pub(crate) fn used(&self) -> crate::ops::suggest::SuggestWeightsUsed {
        crate::ops::suggest::SuggestWeightsUsed {
            language: self.language.clone(),
            sha: self.sha.clone(),
        }
    }

    /// Configured `PGMLM1` penalty weight in edit units per nat (`0.0` when omitted).
    pub fn lm_units_per_nat(&self) -> f64 {
        self.morphlm.lm_units_per_nat
    }

    /// Configured `PGMLM1` scoring knobs (sanitized; S0 defaults when `[morphlm]` is omitted).
    #[cfg(feature = "morphlm")]
    pub fn morphlm_scoring_config(&self) -> crate::ranking::MorphLmScoringConfig {
        crate::ranking::MorphLmScoringConfig {
            affix_weight: self.morphlm.affix_weight,
            bayes_lift_alpha: self.morphlm.bayes_lift_alpha,
            entropy_gate_strength: self.morphlm.entropy_gate_strength,
            temperature: self.morphlm.temperature,
        }
        .sanitized()
    }

    /// Returns a copy with validated Layer-1 `[frequency]` overrides applied (`units_per_nat` in edit-unit nats, before `* UNIT`).
    pub(crate) fn with_frequency_override(
        &self,
        units_per_nat: Option<f64>,
        document_weight: Option<f64>,
        attested_word_weight: Option<f64>,
        doc_word_weight: Option<f64>,
    ) -> Result<Self, String> {
        let mut out = self.clone();
        if let Some(v) = units_per_nat {
            if !v.is_finite() || !(0.0..=MAX_NATS).contains(&v) {
                return Err(format!(
                    "\"suggestWeights.unitsPerNat\" must be a number from 0 to {}",
                    shown(MAX_NATS)
                ));
            }
            out.frequency.units_per_nat = (v + 0.0) * UNIT as f64;
        }
        if let Some(v) = document_weight {
            if !v.is_finite() || !(0.0..=1.0).contains(&v) {
                return Err(
                    "\"suggestWeights.documentWeight\" must be a number from 0 to 1".to_string(),
                );
            }
            out.frequency.document_weight = v + 0.0;
        }
        if let Some(v) = attested_word_weight {
            if !v.is_finite() || !(0.0..=MAX_SCALE).contains(&v) {
                return Err(format!(
                    "\"suggestWeights.attestedWordWeight\" must be a number from 0 to {}",
                    shown(MAX_SCALE)
                ));
            }
            out.frequency.attested_word_weight = v + 0.0;
        }
        if let Some(v) = doc_word_weight {
            if !v.is_finite() || !(0.0..=MAX_SCALE).contains(&v) {
                return Err(format!(
                    "\"suggestWeights.docWordWeight\" must be a number from 0 to {}",
                    shown(MAX_SCALE)
                ));
            }
            out.frequency.doc_word_weight = v + 0.0;
        }
        Ok(out.identified())
    }

    /// The cheapest `[edit]` price.
    pub(crate) fn cheapest_flat_edit(&self) -> u64 {
        self.edit.iter().copied().min().unwrap_or(UNIT)
    }

    /// Whether every `[edit]` price is 1.0, so a request without a costTable needs none.
    pub(crate) fn edits_are_flat(&self) -> bool {
        self.edit.iter().all(|&e| e == UNIT)
    }

    /// The score of a suggestion: its edit count's offset, its kind's cost, the scaled sum of its edits' costs (`raw`, in `UNIT`s), and the script cost when it was made from a script-swapped word. Counts are added later.
    pub(crate) fn score(&self, kind: SuggestionKind, edits: u8, raw: u64, swapped: bool) -> u64 {
        let own = match kind {
            SuggestionKind::Script => 0,
            SuggestionKind::Case => self.case,
            SuggestionKind::Diacritic => self.diacritic,
            SuggestionKind::Edit => 0,
        } + self.offset[usize::from(edits).min(2)]
            + self.scaled(raw);
        own + if swapped { self.script } else { 0 }
    }

    /// The scaled edit-cost portion of a vouched word's score (excluding tier offsets and variant costs).
    pub(crate) fn vouched_edit_portion(&self, kind: SuggestionKind, edits: u8) -> u64 {
        if kind == SuggestionKind::Edit {
            (u64::from(edits) as f64 * UNIT as f64 * self.vouched_scale).round() as u64
        } else {
            0
        }
    }

    /// The score of a vouched word: the offset of its edits, its kind's cost, and its edit cost times `vouched_cost_scale`.
    pub(crate) fn vouched(&self, kind: SuggestionKind, edits: u8) -> u64 {
        self.score(kind, edits, 0, false) + self.vouched_edit_portion(kind, edits)
    }

    fn scaled(&self, raw: u64) -> u64 {
        if self.scale == 1.0 {
            raw
        } else {
            (raw as f64 * self.scale).round() as u64
        }
    }

    /// `score` with the largest `maxCost` as the raw cost: the most a suggestion of this kind and edit count may be lifted to.
    pub(crate) fn ceiling(
        &self,
        kind: SuggestionKind,
        edits: u8,
        max_cost: u64,
        swapped: bool,
    ) -> u64 {
        self.score(kind, edits, max_cost, swapped)
    }

    /// Adds `penalty` to `base`, clamped to `max_cost`'s ceiling; script swaps are never lifted.
    pub(crate) fn clamp_penalty(
        &self,
        base: u64,
        kind: SuggestionKind,
        edits: u8,
        max_cost: Option<u64>,
        swapped: bool,
        penalty: u64,
    ) -> u64 {
        if penalty == 0 || kind == SuggestionKind::Script {
            return base;
        }
        let ceiling = max_cost.map_or(u64::MAX, |max| self.ceiling(kind, edits, max, swapped));
        base.saturating_add(penalty).min(ceiling.max(base))
    }

    /// Whether the search's stages (swap, variants, edit-1, edit-2) rank strictly in that order, so a search that has `max` suggestions of an earlier stage may stop: the score of anything it has not seen is at least `offset + variant cost` of its stage, and the score of what it has is at most that of its own stage. `min_edit` is the cheapest single edit, in `UNIT`s, of the table or prices the search uses. A search that holds counts uses [`Self::stage_floors`] instead.
    pub(crate) fn stages_are_ordered(&self, min_edit: u64) -> bool {
        #[cfg(test)]
        if tests::NO_EARLY_STOP.with(std::cell::Cell::get) {
            return false;
        }
        let variants_up = self.case.max(self.diacritic) + self.script;
        let edit1_low = self.offset[1] + self.scaled(min_edit);
        let edit1_up = self.offset[1] + self.scaled(units(MAX_COST)) + self.script;
        variants_up <= edit1_low && edit1_up < self.offset[2]
    }

    /// The lowest score a candidate of each stage (variants, edit-1, edit-2) can have before counts add to it, which is the most an unseen candidate can hope for since a word's surprise is never below 0.
    pub(crate) fn stage_floors(&self, min_edit: u64) -> [u64; 3] {
        [
            self.case.min(self.diacritic),
            self.offset[1] + self.scaled(min_edit),
            self.offset[2] + self.scaled(2u64.saturating_mul(min_edit)),
        ]
    }

    /// Whether counts are held and weigh anything.
    pub(crate) fn counts_weigh(&self) -> bool {
        self.frequency.units_per_nat > 0.0
    }

    /// Whether an open document's live word-shape counts participate in ranking.
    pub(crate) fn uses_word_shape_document(&self) -> bool {
        self.frequency.units_per_nat > 0.0 && self.frequency.document_weight > 0.0
    }

    /// Whether an open document's raw surface-word counts participate in ranking.
    pub(crate) fn uses_doc_word_counts(&self) -> bool {
        self.frequency.doc_word_weight.is_finite() && self.frequency.doc_word_weight > 0.0
    }

    /// Whether an open document's bounded IDF-gated recency participates in ranking.
    pub(crate) fn uses_doc_recency(&self) -> bool {
        self.frequency.doc_recency_weight.is_finite() && self.frequency.doc_recency_weight > 0.0
    }

    /// Whether MorphLM Bayes context lift is enabled in `[morphlm]`.
    pub(crate) fn uses_morphlm_bayes_lift(&self) -> bool {
        self.morphlm.lm_units_per_nat.is_finite()
            && self.morphlm.lm_units_per_nat > 0.0
            && self.morphlm.bayes_lift_alpha.is_finite()
            && self.morphlm.bayes_lift_alpha > 0.0
    }

    /// Whether an open document's live counts (word-shape, surface-word, or recency) participate in ranking.
    pub(crate) fn uses_document(&self) -> bool {
        self.uses_word_shape_document() || self.uses_doc_word_counts() || self.uses_doc_recency()
    }
}

/// Which weights file ranks a request.
#[derive(Debug, Clone)]
pub(crate) enum Weights {
    /// The shipped files: one per language tag, the default for any other.
    Shipped,
    /// The host's own file, for every language of the request.
    Host(Arc<SuggestWeights>),
}

fn shipped() -> &'static [Arc<SuggestWeights>] {
    static ALL: OnceLock<Vec<Arc<SuggestWeights>>> = OnceLock::new();
    ALL.get_or_init(|| {
        SHIPPED
            .iter()
            .map(|text| {
                Arc::new(SuggestWeights::from_text(text).expect("a shipped weights file is valid"))
            })
            .collect()
    })
}

/// The file in `files` for `tag`: the one naming it whole (ASCII case-insensitively), else the one naming the tag with its last subtag dropped, and so on; the default when none does.
fn choose<'a>(
    files: &'a [Arc<SuggestWeights>],
    tag: Option<&str>,
    default: &'a Arc<SuggestWeights>,
) -> &'a Arc<SuggestWeights> {
    let mut tag = tag.unwrap_or("");
    while !tag.is_empty() {
        if let Some(file) = files.iter().find(|f| f.language.eq_ignore_ascii_case(tag)) {
            return file;
        }
        tag = tag.rsplit_once('-').map_or("", |(rest, _)| rest);
    }
    default
}

impl Weights {
    /// The weights that rank the group for `language`.
    pub(crate) fn for_language(&self, language: Option<&str>) -> &Arc<SuggestWeights> {
        match self {
            Self::Shipped => choose(shipped(), language, SuggestWeights::default_weights()),
            Self::Host(own) => own,
        }
    }

    /// Whether any file this `Weights` can pick uses open-document word-shape counts.
    pub(crate) fn any_uses_word_shape_document(&self) -> bool {
        match self {
            Self::Host(own) => own.uses_word_shape_document(),
            Self::Shipped => {
                SuggestWeights::default_weights().uses_word_shape_document()
                    || shipped().iter().any(|w| w.uses_word_shape_document())
            }
        }
    }

    /// Whether any file this `Weights` can pick uses open-document raw surface-word counts.
    pub(crate) fn any_uses_doc_word_counts(&self) -> bool {
        match self {
            Self::Host(own) => own.uses_doc_word_counts(),
            Self::Shipped => {
                SuggestWeights::default_weights().uses_doc_word_counts()
                    || shipped().iter().any(|w| w.uses_doc_word_counts())
            }
        }
    }

    /// Whether any file this `Weights` can pick uses open-document bounded recency.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn any_uses_doc_recency(&self) -> bool {
        match self {
            Self::Host(own) => own.uses_doc_recency(),
            Self::Shipped => {
                SuggestWeights::default_weights().uses_doc_recency()
                    || shipped().iter().any(|w| w.uses_doc_recency())
            }
        }
    }

    /// Whether any file this `Weights` can pick enables MorphLM Bayes context lift.
    pub(crate) fn any_uses_morphlm_bayes_lift(&self) -> bool {
        match self {
            Self::Host(own) => own.uses_morphlm_bayes_lift(),
            Self::Shipped => {
                SuggestWeights::default_weights().uses_morphlm_bayes_lift()
                    || shipped().iter().any(|w| w.uses_morphlm_bayes_lift())
            }
        }
    }

    /// Whether any file this `Weights` can pick uses open-document counts.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn any_uses_document(&self) -> bool {
        self.any_uses_word_shape_document()
            || self.any_uses_doc_word_counts()
            || self.any_uses_doc_recency()
    }

    /// What the cache key holds: a host's file by its identity, the shipped set by the identity of every file in it, so a build that ships other numbers does not answer from an older one's cache.
    pub(crate) fn identity(&self) -> String {
        match self {
            Self::Host(own) => format!("host:{}", own.id),
            Self::Shipped => {
                let ids: Vec<&str> = std::iter::once(SuggestWeights::default_weights())
                    .chain(shipped())
                    .map(|f| f.id.as_str())
                    .collect();
                format!("shipped:{}", ids.join(","))
            }
        }
    }
}

#[cfg(test)]
#[path = "suggest_weights_tests.rs"]
pub(crate) mod tests;
