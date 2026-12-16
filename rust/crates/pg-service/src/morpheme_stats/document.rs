//! The `pangloss.morpheme-stats` document and the sum of two of them.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The `schema` of the document.
pub const SCHEMA: &str = "pangloss.morpheme-stats";
/// The `schemaVersion` of the document.
pub const SCHEMA_VERSION: u32 = 1;
/// Units of a split count: a reading of an `n`-reading word gets `SPLIT_SCALE / n`. Exact up to 16 readings.
pub const SPLIT_SCALE: u64 = 720_720;

/// What one morpheme or group was counted as. Split counts are in units of `1 / splitScale`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Counts {
    /// Occurrences, each word's tokens split equally over its distinct readings.
    pub tokens_split: u64,
    /// Occurrences in words with exactly one reading.
    pub tokens_unambiguous: u64,
    /// Distinct words per text, split equally over their distinct readings.
    pub types_split: u64,
    /// Distinct words per text, for words with exactly one reading.
    pub types_unambiguous: u64,
}

impl Counts {
    pub(super) fn add(&mut self, other: &Counts) {
        self.tokens_split += other.tokens_split;
        self.tokens_unambiguous += other.tokens_unambiguous;
        self.types_split += other.types_split;
        self.types_unambiguous += other.types_unambiguous;
    }
}

/// One morpheme of the grammar and its counts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MorphemeRow {
    /// The morpheme's authored key: the MSA GUID of a FieldWorks project, the `id` of a HermitCrab XML grammar.
    pub key: String,
    /// `root` for a lexical entry, `affix` for a morphological rule.
    pub kind: String,
    /// A name to show: the root's first form, else the gloss, else the morpheme id.
    pub label: String,
    #[serde(flatten)]
    pub counts: Counts,
}

/// One group the grammar defines and its counts. A group is counted once per reading that has it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GroupRow {
    /// `pos`, `stemClass`, `inflectionClass`, `exceptionFeature` or `affixSlot`.
    pub kind: String,
    /// The authored id of the part of speech, class signature, feature or slot.
    pub key: String,
    /// A name to show.
    pub label: String,
    #[serde(flatten)]
    pub counts: Counts,
}

/// How many words there were and what became of them. A type is a distinct word of one text.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Totals {
    pub tokens: u64,
    pub types: u64,
    /// Words with at least one reading; only these add to the rows.
    pub parsed_tokens: u64,
    pub parsed_types: u64,
    /// Words with two or more distinct readings.
    pub ambiguous_tokens: u64,
    pub ambiguous_types: u64,
    /// Words the grammar does not analyse, or only by guessing a root.
    pub unparsed_tokens: u64,
    pub unparsed_types: u64,
    /// Words a work or memory bound stopped; they add nothing, so they are not read as unparsed.
    pub incomplete_tokens: u64,
    pub incomplete_types: u64,
}

impl Totals {
    pub(super) fn add(&mut self, other: &Totals) {
        self.tokens += other.tokens;
        self.types += other.types;
        self.parsed_tokens += other.parsed_tokens;
        self.parsed_types += other.parsed_types;
        self.ambiguous_tokens += other.ambiguous_tokens;
        self.ambiguous_types += other.ambiguous_types;
        self.unparsed_tokens += other.unparsed_tokens;
        self.unparsed_types += other.unparsed_types;
        self.incomplete_tokens += other.incomplete_tokens;
        self.incomplete_types += other.incomplete_types;
    }
}

/// The counts of one or more texts, bound to the morpheme and class inventory they refer to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MorphemeStats {
    pub schema: String,
    pub schema_version: u32,
    /// `sha256:` and the digest of the grammar's morpheme keys and group keys, not of the whole grammar.
    pub inventory_digest: String,
    pub split_scale: u64,
    /// How many texts were counted; a word is one type in each text it occurs in.
    pub texts: u64,
    pub totals: Totals,
    /// Morphemes with a count above zero, by key.
    pub morphemes: Vec<MorphemeRow>,
    /// Groups with a count above zero, by kind then key.
    pub groups: Vec<GroupRow>,
}

impl MorphemeStats {
    pub(super) fn empty(inventory_digest: String) -> Self {
        Self {
            schema: SCHEMA.to_string(),
            schema_version: SCHEMA_VERSION,
            inventory_digest,
            split_scale: SPLIT_SCALE,
            texts: 0,
            totals: Totals::default(),
            morphemes: Vec::new(),
            groups: Vec::new(),
        }
    }

    /// The counts of both: what counting the two texts' sets together gives. Refuses counts of another inventory.
    pub fn add(&mut self, other: &MorphemeStats) -> Result<(), String> {
        if self.inventory_digest != other.inventory_digest {
            return Err(format!(
                "the counts are for different inventories: {} and {}",
                self.inventory_digest, other.inventory_digest
            ));
        }
        self.texts += other.texts;
        self.totals.add(&other.totals);
        let mut morphemes: BTreeMap<String, MorphemeRow> = std::mem::take(&mut self.morphemes)
            .into_iter()
            .map(|row| (row.key.clone(), row))
            .collect();
        for row in &other.morphemes {
            match morphemes.get_mut(&row.key) {
                Some(mine) => mine.counts.add(&row.counts),
                None => {
                    morphemes.insert(row.key.clone(), row.clone());
                }
            }
        }
        self.morphemes = morphemes.into_values().collect();
        let mut groups: BTreeMap<(String, String), GroupRow> = std::mem::take(&mut self.groups)
            .into_iter()
            .map(|row| ((row.kind.clone(), row.key.clone()), row))
            .collect();
        for row in &other.groups {
            match groups.get_mut(&(row.kind.clone(), row.key.clone())) {
                Some(mine) => mine.counts.add(&row.counts),
                None => {
                    groups.insert((row.kind.clone(), row.key.clone()), row.clone());
                }
            }
        }
        self.groups = groups.into_values().collect();
        Ok(())
    }
}
