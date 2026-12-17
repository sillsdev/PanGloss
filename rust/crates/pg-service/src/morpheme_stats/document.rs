//! The `pangloss.morpheme-stats` document and the sum of two of them.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde::{Deserialize, Serialize};

use super::shape::ShapeCounts;

/// The `schema` of the document.
pub const SCHEMA: &str = "pangloss.morpheme-stats";
/// The `schemaVersion` of the document.
pub const SCHEMA_VERSION: u32 = 2;
/// Units of a split count: a reading of an `n`-reading word gets `SPLIT_SCALE / n`. Exact up to 16 readings.
pub const SPLIT_SCALE: u64 = 720_720;

/// How many words there were and what became of them. A type is a distinct word of one text.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Totals {
    pub tokens: u64,
    pub types: u64,
    /// Words with at least one reading; only these add to the rows.
    pub parsed_types: u64,
    /// Words the grammar does not analyse, or only by guessing a root.
    pub unparsed_types: u64,
    /// Words a work or memory bound stopped; they add nothing, so they are not read as unparsed.
    pub incomplete_types: u64,
}

impl Totals {
    pub(super) fn add(&mut self, other: &Totals) {
        self.tokens += other.tokens;
        self.types += other.types;
        self.parsed_types += other.parsed_types;
        self.unparsed_types += other.unparsed_types;
        self.incomplete_types += other.incomplete_types;
    }
}

/// `[index, count]` rows of one class or one root: the affix sequence's index in `seqs` and its count in split units.
type Rows = Vec<(u32, u64)>;

/// The counts of one or more texts, bound to the inventory they refer to; key tables are sorted and other tables index them.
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
    /// Readings with two or more roots, in split units.
    pub compound_readings: u64,
    /// Readings with one root, in split units.
    pub single_readings: u64,
    /// Stem class signature ids.
    pub classes: Vec<String>,
    /// Authored keys of affix morphemes.
    pub affixes: Vec<String>,
    /// Authored keys of root morphemes.
    pub roots: Vec<String>,
    /// Affix sequences as indexes into `affixes`, sorted.
    pub seqs: Vec<Vec<u32>>,
    /// `[class, [[seq, count], ...]]`, by class.
    pub class_rows: Vec<(u32, Rows)>,
    /// `[root, count]`: the readings of each root.
    pub root_totals: Vec<(u32, u64)>,
    /// `[root, [[seq, count], ...]]`, by root.
    pub root_rows: Vec<(u32, Rows)>,
}

/// Keys to ids, for reading a document against a key space.
pub(super) struct KeyIds<'a> {
    pub classes: HashMap<&'a str, u32>,
    pub affixes: HashMap<&'a str, u32>,
    pub roots: HashMap<&'a str, u32>,
}

impl<'a> KeyIds<'a> {
    pub(super) fn of(classes: &'a [String], affixes: &'a [String], roots: &'a [String]) -> Self {
        let index = |keys: &'a [String]| {
            keys.iter()
                .enumerate()
                .map(|(i, k)| (k.as_str(), i as u32))
                .collect()
        };
        Self {
            classes: index(classes),
            affixes: index(affixes),
            roots: index(roots),
        }
    }
}

impl MorphemeStats {
    /// The document of `counts`, whose ids index the three key lists. Only keys in use are written, sorted, so equal counts are equal bytes.
    pub(super) fn from_counts(
        digest: String,
        texts: u64,
        totals: Totals,
        counts: &ShapeCounts,
        keys: (&[String], &[String], &[String]),
    ) -> Self {
        let (class_keys, affix_keys, root_keys) = keys;
        let (mut used_classes, mut used_affixes, mut used_roots) =
            (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
        for (c, seq, _) in counts.class_rows() {
            used_classes.insert(c);
            used_affixes.extend(seq.iter().copied());
        }
        for (r, seq, _) in counts.root_rows() {
            used_roots.insert(r);
            used_affixes.extend(seq.iter().copied());
        }
        used_roots.extend(counts.root_totals().map(|(r, _)| r));
        let sorted = |used: BTreeSet<u32>, keys: &[String]| {
            let mut ids: Vec<u32> = used.into_iter().collect();
            ids.sort_by(|&a, &b| keys[a as usize].cmp(&keys[b as usize]));
            let renumber: HashMap<u32, u32> = ids
                .iter()
                .enumerate()
                .map(|(i, &id)| (id, i as u32))
                .collect();
            let names = ids.iter().map(|&id| keys[id as usize].clone()).collect();
            (names, renumber)
        };
        let (classes, class_at) = sorted(used_classes, class_keys);
        let (affixes, affix_at) = sorted(used_affixes, affix_keys);
        let (roots, root_at) = sorted(used_roots, root_keys);
        let seq_of = |seq: &[u32]| -> Vec<u32> { seq.iter().map(|x| affix_at[x]).collect() };

        let mut by_class: BTreeMap<u32, BTreeMap<Vec<u32>, u64>> = BTreeMap::new();
        let mut by_root: BTreeMap<u32, BTreeMap<Vec<u32>, u64>> = BTreeMap::new();
        let mut seqs: BTreeSet<Vec<u32>> = BTreeSet::new();
        for (c, seq, n) in counts.class_rows() {
            let seq = seq_of(seq);
            seqs.insert(seq.clone());
            by_class.entry(class_at[&c]).or_default().insert(seq, n);
        }
        for (r, seq, n) in counts.root_rows() {
            let seq = seq_of(seq);
            seqs.insert(seq.clone());
            by_root.entry(root_at[&r]).or_default().insert(seq, n);
        }
        let seq_at: HashMap<&Vec<u32>, u32> = seqs
            .iter()
            .enumerate()
            .map(|(i, s)| (s, i as u32))
            .collect();
        let rows = |by: BTreeMap<u32, BTreeMap<Vec<u32>, u64>>| -> Vec<(u32, Rows)> {
            by.into_iter()
                .map(|(key, rows)| {
                    let mut rows: Rows = rows.into_iter().map(|(s, n)| (seq_at[&s], n)).collect();
                    rows.sort_unstable();
                    (key, rows)
                })
                .collect()
        };
        let class_rows = rows(by_class);
        let root_rows = rows(by_root);
        let mut root_totals: Vec<(u32, u64)> = counts
            .root_totals()
            .map(|(r, n)| (root_at[&r], n))
            .collect();
        root_totals.sort_unstable();
        let seqs = seqs.iter().cloned().collect();
        Self {
            schema: SCHEMA.to_string(),
            schema_version: SCHEMA_VERSION,
            inventory_digest: digest,
            split_scale: SPLIT_SCALE,
            texts,
            totals,
            compound_readings: counts.compound_readings(),
            single_readings: counts.single_readings(),
            classes,
            affixes,
            roots,
            seqs,
            class_rows,
            root_totals,
            root_rows,
        }
    }

    /// The counts of this document, with ids from `ids`; a key `ids` does not have, a repeated key, a bad index or a zero count is refused.
    pub(super) fn to_counts(&self, ids: &KeyIds<'_>) -> Result<ShapeCounts, String> {
        let resolve =
            |keys: &[String], ids: &HashMap<&str, u32>, what: &str| -> Result<Vec<u32>, String> {
                let mut seen = HashSet::new();
                keys.iter()
                    .map(|key| {
                        if !seen.insert(key.as_str()) {
                            return Err(format!("{what} {key:?} is listed twice"));
                        }
                        ids.get(key.as_str())
                            .copied()
                            .ok_or_else(|| format!("{what} {key:?} is not in the grammar"))
                    })
                    .collect()
            };
        let classes = resolve(&self.classes, &ids.classes, "stem class")?;
        let affixes = resolve(&self.affixes, &ids.affixes, "affix")?;
        let roots = resolve(&self.roots, &ids.roots, "root")?;
        let seqs: Vec<Vec<u32>> = self
            .seqs
            .iter()
            .map(|seq| {
                seq.iter()
                    .map(|&x| {
                        affixes.get(x as usize).copied().ok_or_else(|| {
                            format!(
                                "an affix sequence names affix index {x}, past the {} listed",
                                affixes.len()
                            )
                        })
                    })
                    .collect()
            })
            .collect::<Result<_, String>>()?;
        let mut listed = HashSet::new();
        for seq in &seqs {
            if !listed.insert(seq) {
                return Err("an affix sequence is listed twice".to_string());
            }
        }
        let mut counts = ShapeCounts::new();
        counts.set_readings(self.compound_readings, self.single_readings);
        let mut seen = HashSet::new();
        for (class, rows) in &self.class_rows {
            let class = *classes
                .get(*class as usize)
                .ok_or_else(|| format!("a class row names class index {class}"))?;
            if !seen.insert(class) {
                return Err(format!("class rows of class {class} are listed twice"));
            }
            let mut once = HashSet::new();
            for &(seq, n) in rows {
                if !once.insert(seq) {
                    return Err(format!("class {class} lists sequence index {seq} twice"));
                }
                let seq = seqs
                    .get(seq as usize)
                    .ok_or_else(|| format!("a class row names sequence index {seq}"))?;
                if n == 0 {
                    return Err("a class row has a zero count".to_string());
                }
                counts.set_class_row(class, seq, n);
            }
        }
        let mut totalled = HashSet::new();
        for &(root, n) in &self.root_totals {
            let root = *roots
                .get(root as usize)
                .ok_or_else(|| format!("a root total names root index {root}"))?;
            if !totalled.insert(root) {
                return Err(format!("root {root} has two totals"));
            }
            if n == 0 {
                return Err("a root total is zero".to_string());
            }
            counts.set_root_total(root, n);
        }
        let mut seen = HashSet::new();
        for (root, rows) in &self.root_rows {
            let root = *roots
                .get(*root as usize)
                .ok_or_else(|| format!("a root row names root index {root}"))?;
            if !seen.insert(root) {
                return Err(format!("root rows of root {root} are listed twice"));
            }
            let mut once = HashSet::new();
            for &(seq, n) in rows {
                if !once.insert(seq) {
                    return Err(format!("root {root} lists sequence index {seq} twice"));
                }
                let seq = seqs
                    .get(seq as usize)
                    .ok_or_else(|| format!("a root row names sequence index {seq}"))?;
                if n == 0 {
                    return Err("a root row has a zero count".to_string());
                }
                counts.set_root_row(root, seq, n);
            }
        }
        Ok(counts)
    }

    /// The counts of both: what counting the two texts' sets together gives. Refuses counts of another inventory.
    pub fn add(&mut self, other: &MorphemeStats) -> Result<(), String> {
        if self.inventory_digest != other.inventory_digest {
            return Err(format!(
                "the counts are for different inventories: {} and {}",
                self.inventory_digest, other.inventory_digest
            ));
        }
        let union = |a: &[String], b: &[String]| -> Vec<String> {
            let mut all: BTreeSet<&String> = a.iter().collect();
            all.extend(b);
            all.into_iter().cloned().collect()
        };
        let classes = union(&self.classes, &other.classes);
        let affixes = union(&self.affixes, &other.affixes);
        let roots = union(&self.roots, &other.roots);
        let ids = KeyIds::of(&classes, &affixes, &roots);
        let mut counts = self.to_counts(&ids)?;
        counts
            .add(&other.to_counts(&ids)?)
            .map_err(|e| e.to_string())?;
        let mut totals = self.totals;
        totals.add(&other.totals);
        *self = Self::from_counts(
            self.inventory_digest.clone(),
            self.texts + other.texts,
            totals,
            &counts,
            (&classes, &affixes, &roots),
        );
        Ok(())
    }
}
