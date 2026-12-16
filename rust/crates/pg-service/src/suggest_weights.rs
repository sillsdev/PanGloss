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

/// Largest offset or scale a file may name.
const MAX_OFFSET: f64 = 10_000.0;
const MAX_SCALE: f64 = 100.0;

/// The `[frequency]` section: what morpheme counts add to a score.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frequency {
    /// The cost of one nat of surprise, in `UNIT`s.
    pub units_per_nat: f64,
    /// The most counts may add, in `UNIT`s.
    pub max_penalty: u64,
    /// Tokens an unseen morpheme counts as when its group gives no better.
    pub unseen_floor: f64,
    /// The share of its group's mean count an unseen morpheme counts as.
    pub unseen_group_share: f64,
    /// A penalty never lifts a word past the next higher distinct score of the answer.
    pub stays_inside_cost_step: bool,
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
    scale: f64,
    id: String,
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

fn positive(doc: &mut Doc, name: &str, at_most: f64) -> Result<f64, ErrorBody> {
    let at = doc.at(name);
    let value = number(doc, name, at_most)?;
    if value == 0.0 {
        return Err(doc.fail(at, format!("\"{name}\" must be above 0")));
    }
    Ok(value)
}

impl SuggestWeights {
    /// The one reader of weights text: TOML, comments allowed, strict. An unknown key or `format`, a missing key or table, a wrong type or a value out of range is a `bad_request` naming it.
    pub fn from_text(text: &str) -> Result<Self, ErrorBody> {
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
        doc.only_tables(&TABLES)?;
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
                units_per_nat: number(d, "frequency.units_per_nat", MAX_SCALE)? * UNIT as f64,
                max_penalty: units(number(d, "frequency.max_penalty", MAX_COST)?),
                unseen_floor: positive(d, "frequency.unseen_floor", f64::from(u32::MAX))?,
                unseen_group_share: number(d, "frequency.unseen_group_share", 1.0)?,
                stays_inside_cost_step: d.flag("frequency.stays_inside_cost_step")?,
            },
            scale: number(d, "keyboard.scale", MAX_SCALE)?,
            id: String::new(),
        };
        doc.finish()?;
        Ok(weights.identified())
    }

    /// Fills `id`: the SHA-256 of the values, so the same weights are one identity whatever the file's comments, order or layout.
    fn identified(mut self) -> Self {
        let canonical = format!(
            "{FORMAT}\n{:?}\n{:?}\n{:?}\n{:?}\n{:?}\n{:?}\n",
            self.edit,
            [self.case, self.diacritic, self.script],
            self.offset,
            self.vouched_scale.to_bits(),
            (
                self.frequency.units_per_nat.to_bits(),
                self.frequency.max_penalty,
                self.frequency.unseen_floor.to_bits(),
                self.frequency.unseen_group_share.to_bits(),
                self.frequency.stays_inside_cost_step
            ),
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

    /// The score of a vouched word: the offset of its edits, its kind's cost, and its edit cost times `vouched_cost_scale`.
    pub(crate) fn vouched(&self, kind: SuggestionKind, edits: u8) -> u64 {
        let raw = if kind == SuggestionKind::Edit {
            (u64::from(edits) as f64 * UNIT as f64 * self.vouched_scale).round() as u64
        } else {
            0
        };
        self.score(kind, edits, 0, false) + raw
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

    /// Whether the search's stages (swap, variants, edit-1, edit-2) rank strictly in that order, so a search that has `max` suggestions of an earlier stage may stop: the score of anything it has not seen is at least `offset + variant cost` of its stage, and the score of what it has is at most that of its own stage plus what counts add. `held` is whether morpheme counts are loaded; `min_edit` is the cheapest single edit, in `UNIT`s, of the table or prices the search uses.
    ///
    /// Counts add up to `max_penalty` and, with `stays_inside_cost_step` off, may carry a word past a dearer one of its own stage, so no stop is safe then. With it on they only reorder equal scores, and a tie with a later stage is no longer safe to stop on.
    pub(crate) fn stages_are_ordered(&self, held: bool, min_edit: u64) -> bool {
        #[cfg(test)]
        if tests::NO_EARLY_STOP.with(std::cell::Cell::get) {
            return false;
        }
        if held && !self.frequency.stays_inside_cost_step && self.frequency.max_penalty > 0 {
            return false;
        }
        // What counts may add to any word, however the step clamp falls: the clamp bounds a word by the next score *found*, not by one unseen.
        let penalty = if held { self.frequency.max_penalty } else { 0 };
        let variants_up = self.case.max(self.diacritic) + self.script + penalty;
        let edit1_low = self.offset[1] + self.scaled(min_edit);
        let edit1_up = self.offset[1] + self.scaled(units(MAX_COST)) + self.script + penalty;
        let variants_first = if held {
            variants_up < edit1_low
        } else {
            variants_up <= edit1_low
        };
        variants_first && edit1_up < self.offset[2]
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
