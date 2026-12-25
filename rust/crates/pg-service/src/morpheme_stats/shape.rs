//! Count tables over (stem class, root, affix sequence) and the Witten-Bell score built on them.

use std::collections::{BTreeMap, HashMap};

use super::document::SPLIT_SCALE;

/// The constant added to every affix and to the end symbol in the base prior.
const ALPHA: f64 = 0.5;

fn real(units: u64) -> f64 {
    units as f64 / SPLIT_SCALE as f64
}

/// Why a table could not be changed or built.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShapeError {
    /// A subtraction would take a count below zero.
    Underflow(String),
    /// An id is outside the lexicon.
    Range(String),
}

impl std::fmt::Display for ShapeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Underflow(m) | Self::Range(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for ShapeError {}

fn overflow() -> ShapeError {
    ShapeError::Range("the counts are too large to add up (a total passes 2^64)".to_string())
}

fn plus(a: u64, b: u64) -> Result<u64, ShapeError> {
    a.checked_add(b).ok_or_else(overflow)
}

fn total_of(counts: impl IntoIterator<Item = u64>) -> Result<u64, ShapeError> {
    counts.into_iter().try_fold(0u64, plus)
}

/// What the grammar says about its classes, roots and affixes, by dense id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShapeLexicon {
    class_size: Vec<u32>,
    root_class: Vec<u32>,
    affix_slot: Vec<u32>,
    slot_size: Vec<u32>,
}

impl ShapeLexicon {
    /// Roots per class (Added stems included), class of each root, slot symbol of each affix.
    pub fn new(
        class_size: Vec<u32>,
        root_class: Vec<u32>,
        affix_slot: Vec<u32>,
    ) -> Result<Self, ShapeError> {
        if let Some(c) = root_class.iter().find(|&&c| c as usize >= class_size.len()) {
            return Err(ShapeError::Range(format!(
                "a root names class {c}, but the grammar has {} classes",
                class_size.len()
            )));
        }
        let symbols = affix_slot.iter().max().map_or(0, |&m| m as usize + 1);
        let mut slot_size = vec![0u32; symbols];
        for &s in &affix_slot {
            slot_size[s as usize] += 1;
        }
        Ok(Self {
            class_size,
            root_class,
            affix_slot,
            slot_size,
        })
    }

    /// How many roots the grammar has in `class`.
    pub fn class_size(&self, class: u32) -> u32 {
        self.class_size[class as usize]
    }

    pub fn classes(&self) -> usize {
        self.class_size.len()
    }

    pub fn roots(&self) -> usize {
        self.root_class.len()
    }

    pub fn affixes(&self) -> usize {
        self.affix_slot.len()
    }

    pub fn root_class(&self, root: u32) -> u32 {
        self.root_class[root as usize]
    }
}

/// The stored tables: integer counts, one row per (class, affix sequence) and per (root, affix sequence), and one total per root.
#[derive(Debug, Clone, Default)]
pub struct ShapeCounts {
    seqs: Vec<Box<[u32]>>,
    seq_ids: HashMap<Box<[u32]>, u32>,
    seq_data_bytes: usize,
    class_rows: BTreeMap<(u32, u32), u64>,
    root_rows: BTreeMap<(u32, u32), u64>,
    root_totals: BTreeMap<u32, u64>,
    compound_readings: u64,
    single_readings: u64,
}

impl PartialEq for ShapeCounts {
    fn eq(&self, other: &Self) -> bool {
        fn resolved<'a>(
            counts: &'a ShapeCounts,
            rows: &BTreeMap<(u32, u32), u64>,
        ) -> BTreeMap<(u32, &'a [u32]), u64> {
            rows.iter()
                .map(|(&(key, seq), &n)| ((key, &*counts.seqs[seq as usize]), n))
                .collect()
        }
        self.compound_readings == other.compound_readings
            && self.single_readings == other.single_readings
            && self.root_totals == other.root_totals
            && resolved(self, &self.class_rows) == resolved(other, &other.class_rows)
            && resolved(self, &self.root_rows) == resolved(other, &other.root_rows)
    }
}

impl Eq for ShapeCounts {}

impl ShapeCounts {
    pub fn new() -> Self {
        Self::default()
    }

    fn seq_id(&mut self, seq: &[u32]) -> u32 {
        if let Some(&id) = self.seq_ids.get(seq) {
            return id;
        }
        let id = self.seqs.len() as u32;
        let boxed: Box<[u32]> = seq.into();
        self.seq_data_bytes += boxed.len() * std::mem::size_of::<u32>() + 16;
        self.seqs.push(boxed.clone());
        self.seq_ids.insert(boxed, id);
        id
    }

    fn clear_seqs_if_empty(&mut self) {
        if self.is_empty() {
            self.seqs = Vec::new();
            self.seq_ids = HashMap::new();
            self.seq_data_bytes = 0;
        }
    }

    /// Tracked upper-bound heap bytes held by these tables; 0 when empty.
    pub(super) fn tracked_bytes(&self) -> usize {
        if self.is_empty() {
            return 0;
        }
        self.seqs.capacity() * std::mem::size_of::<Box<[u32]>>()
            + self.seq_ids.capacity() * (std::mem::size_of::<(Box<[u32]>, u32)>() + 1)
            + self.seq_data_bytes
            + (self.class_rows.len() + self.root_rows.len() + self.root_totals.len()) * 24
    }

    /// Upper-bound byte increase on [`Self::tracked_bytes`] if these single readings are added.
    pub(super) fn additional_bytes<'a>(
        &self,
        singles: impl IntoIterator<Item = (u32, Option<u32>, &'a [u32])>,
    ) -> usize {
        let mut new_seqs = 0usize;
        let mut new_seq_data = 0usize;
        let mut new_rows = 0usize;
        let mut seen_seqs: Vec<&'a [u32]> = Vec::new();
        for (class, root, affixes) in singles {
            let seq = self.seq_ids.get(affixes).copied();
            if seq.is_none() && !seen_seqs.contains(&affixes) {
                seen_seqs.push(affixes);
                new_seqs += 1;
                new_seq_data += std::mem::size_of_val(affixes) + 16;
            }
            let known_class = seq.is_some_and(|s| self.class_rows.contains_key(&(class, s)));
            if !known_class {
                new_rows += 1;
            }
            if let Some(root) = root {
                let known_root = seq.is_some_and(|s| self.root_rows.contains_key(&(root, s)));
                if !known_root {
                    new_rows += 1;
                }
                if !self.root_totals.contains_key(&root) {
                    new_rows += 1;
                }
            }
        }
        let seq_vec_delta = if self.seqs.len() + new_seqs > self.seqs.capacity() {
            let next_cap = (self.seqs.capacity() * 2)
                .max((self.seqs.len() + new_seqs).next_power_of_two())
                .max(4);
            (next_cap - self.seqs.capacity()) * std::mem::size_of::<Box<[u32]>>()
        } else {
            0
        };
        let seq_map_delta =
            if new_seqs > 0 && self.seq_ids.len() + new_seqs > self.seq_ids.capacity() {
                let next_cap = (self.seq_ids.capacity() * 2)
                    .max((self.seq_ids.len() + new_seqs) * 2)
                    .max(8);
                next_cap.saturating_sub(self.seq_ids.capacity())
                    * (std::mem::size_of::<(Box<[u32]>, u32)>() + 1)
            } else {
                0
            };
        seq_vec_delta + seq_map_delta + new_seq_data + new_rows * 24
    }

    /// Counts `units` of one single-root reading. A root of `None` is an Added stem: it has a class row and no root row or total.
    pub fn add_single(&mut self, class: u32, root: Option<u32>, affixes: &[u32], units: u64) {
        if units == 0 {
            return;
        }
        let seq = self.seq_id(affixes);
        *self.class_rows.entry((class, seq)).or_default() += units;
        if let Some(root) = root {
            *self.root_rows.entry((root, seq)).or_default() += units;
            *self.root_totals.entry(root).or_default() += units;
        }
        self.single_readings += units;
    }

    /// Counts `units` of one reading with two or more roots.
    pub fn add_compound(&mut self, units: u64) {
        self.compound_readings += units;
    }

    /// The counts of both, which is what counting the two texts together gives; refused, with nothing changed, when a count would pass 2^64.
    pub fn add(&mut self, other: &ShapeCounts) -> Result<(), ShapeError> {
        let mut sum = self.clone();
        for (&(class, seq), &n) in &other.class_rows {
            let id = sum.seq_id(&other.seqs[seq as usize]);
            let at = sum.class_rows.entry((class, id)).or_default();
            *at = plus(*at, n)?;
        }
        for (&(root, seq), &n) in &other.root_rows {
            let id = sum.seq_id(&other.seqs[seq as usize]);
            let at = sum.root_rows.entry((root, id)).or_default();
            *at = plus(*at, n)?;
        }
        for (&root, &n) in &other.root_totals {
            let at = sum.root_totals.entry(root).or_default();
            *at = plus(*at, n)?;
        }
        sum.compound_readings = plus(sum.compound_readings, other.compound_readings)?;
        sum.single_readings = plus(sum.single_readings, other.single_readings)?;
        *self = sum;
        Ok(())
    }

    /// Removes `other`, which must be contained in `self`: nothing changes when any count would go below zero. A row that reaches zero is deleted.
    pub fn sub(&mut self, other: &ShapeCounts) -> Result<(), ShapeError> {
        let underflow = |what: &str| ShapeError::Underflow(format!("{what} would go below zero"));
        let own = |this: &ShapeCounts, seq: &[u32]| this.seq_ids.get(seq).copied();
        let mut class_plan = Vec::with_capacity(other.class_rows.len());
        for (&(class, seq), &n) in &other.class_rows {
            let id =
                own(self, &other.seqs[seq as usize]).ok_or_else(|| underflow("a class row"))?;
            match self.class_rows.get(&(class, id)) {
                Some(&have) if have >= n => class_plan.push(((class, id), n)),
                _ => return Err(underflow("a class row")),
            }
        }
        let mut root_plan = Vec::with_capacity(other.root_rows.len());
        for (&(root, seq), &n) in &other.root_rows {
            let id = own(self, &other.seqs[seq as usize]).ok_or_else(|| underflow("a root row"))?;
            match self.root_rows.get(&(root, id)) {
                Some(&have) if have >= n => root_plan.push(((root, id), n)),
                _ => return Err(underflow("a root row")),
            }
        }
        for (root, &n) in &other.root_totals {
            if self.root_totals.get(root).is_none_or(|&have| have < n) {
                return Err(underflow("a root total"));
            }
        }
        if self.single_readings < other.single_readings
            || self.compound_readings < other.compound_readings
        {
            return Err(underflow("a reading count"));
        }
        for (key, n) in class_plan {
            take(&mut self.class_rows, key, n);
        }
        for (key, n) in root_plan {
            take(&mut self.root_rows, key, n);
        }
        for (&root, &n) in &other.root_totals {
            take(&mut self.root_totals, root, n);
        }
        self.single_readings -= other.single_readings;
        self.compound_readings -= other.compound_readings;
        self.clear_seqs_if_empty();
        Ok(())
    }

    /// Removes a batch of single-root readings and `compound_units` atomically; nothing changes on underflow.
    pub(super) fn sub_readings<'a>(
        &mut self,
        singles: impl IntoIterator<Item = (u32, Option<u32>, &'a [u32], u64)>,
        compound_units: u64,
    ) -> Result<(), ShapeError> {
        let underflow = |what: &str| ShapeError::Underflow(format!("{what} would go below zero"));
        if self.compound_readings < compound_units {
            return Err(underflow("a reading count"));
        }
        let mut class_need: BTreeMap<(u32, u32), u64> = BTreeMap::new();
        let mut root_need: BTreeMap<(u32, u32), u64> = BTreeMap::new();
        let mut total_need: BTreeMap<u32, u64> = BTreeMap::new();
        let mut single_need: u64 = 0;
        for (class, root, affixes, units) in singles {
            if units == 0 {
                continue;
            }
            let seq = self
                .seq_ids
                .get(affixes)
                .copied()
                .ok_or_else(|| underflow("an affix sequence"))?;
            *class_need.entry((class, seq)).or_default() += units;
            if let Some(root) = root {
                *root_need.entry((root, seq)).or_default() += units;
                *total_need.entry(root).or_default() += units;
            }
            single_need += units;
        }
        if self.single_readings < single_need {
            return Err(underflow("a reading count"));
        }
        for (&key, &need) in &class_need {
            if self.class_rows.get(&key).is_none_or(|&have| have < need) {
                return Err(underflow("a class row"));
            }
        }
        for (&key, &need) in &root_need {
            if self.root_rows.get(&key).is_none_or(|&have| have < need) {
                return Err(underflow("a root row"));
            }
        }
        for (&root, &need) in &total_need {
            if self.root_totals.get(&root).is_none_or(|&have| have < need) {
                return Err(underflow("a root total"));
            }
        }
        for (key, need) in class_need {
            take(&mut self.class_rows, key, need);
        }
        for (key, need) in root_need {
            take(&mut self.root_rows, key, need);
        }
        for (root, need) in total_need {
            take(&mut self.root_totals, root, need);
        }
        self.single_readings -= single_need;
        self.compound_readings -= compound_units;
        self.clear_seqs_if_empty();
        Ok(())
    }

    /// True when nothing is counted.
    pub fn is_empty(&self) -> bool {
        self.class_rows.is_empty()
            && self.root_rows.is_empty()
            && self.root_totals.is_empty()
            && self.compound_readings == 0
            && self.single_readings == 0
    }

    /// Class rows as `(class, affix sequence, units)`, in class then first-seen sequence order.
    pub fn class_rows(&self) -> impl Iterator<Item = (u32, &[u32], u64)> + '_ {
        self.class_rows
            .iter()
            .map(|(&(c, s), &n)| (c, &*self.seqs[s as usize], n))
    }

    /// Root rows as `(root, affix sequence, units)`.
    pub fn root_rows(&self) -> impl Iterator<Item = (u32, &[u32], u64)> + '_ {
        self.root_rows
            .iter()
            .map(|(&(r, s), &n)| (r, &*self.seqs[s as usize], n))
    }

    /// Root totals as `(root, units)`, by root.
    pub fn root_totals(&self) -> impl Iterator<Item = (u32, u64)> + '_ {
        self.root_totals.iter().map(|(&r, &n)| (r, n))
    }

    pub fn compound_readings(&self) -> u64 {
        self.compound_readings
    }

    pub fn single_readings(&self) -> u64 {
        self.single_readings
    }

    /// Sets the two reading counts; used when a document is read.
    pub fn set_readings(&mut self, compound: u64, single: u64) {
        self.compound_readings = compound;
        self.single_readings = single;
    }

    /// Sets a root's total; used when a document is read.
    pub fn set_root_total(&mut self, root: u32, units: u64) {
        if units > 0 {
            self.root_totals.insert(root, units);
        }
    }

    /// Sets one class row; used when a document is read.
    pub fn set_class_row(&mut self, class: u32, affixes: &[u32], units: u64) {
        if units > 0 {
            let seq = self.seq_id(affixes);
            self.class_rows.insert((class, seq), units);
        }
    }

    /// Sets one root row; used when a document is read.
    pub fn set_root_row(&mut self, root: u32, affixes: &[u32], units: u64) {
        if units > 0 {
            let seq = self.seq_id(affixes);
            self.root_rows.insert((root, seq), units);
        }
    }
}

fn take<K: Ord + Copy>(rows: &mut BTreeMap<K, u64>, key: K, n: u64) {
    if let Some(have) = rows.get_mut(&key) {
        *have -= n;
        if *have == 0 {
            rows.remove(&key);
        }
    }
}

/// One root of a reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShapeRoot {
    /// A root of the lexicon, by id.
    Lexical(u32),
    /// An Added stem: it has a class and no history of its own.
    Added { class: u32 },
}

/// One reading of a word: its roots in morpheme order and its affixes in order.
#[derive(Debug, Clone, Copy)]
pub struct ShapeReading<'a> {
    pub roots: &'a [ShapeRoot],
    pub affixes: &'a [u32],
}

#[derive(Debug, Clone, Copy)]
struct ClassNode {
    total: u64,
    patterns: u32,
    off: u32,
    len: u32,
    root_total: u64,
    roots: u32,
}

#[derive(Debug, Clone, Copy)]
struct PatternNode {
    total: u64,
    outcomes: u32,
}

#[derive(Debug, Clone, Copy)]
struct RootNode {
    id: u32,
    total: u64,
    rows_total: u64,
    off: u32,
    len: u32,
}

/// The loaded form of [`ShapeCounts`]: each level is `(n + u * parent) / (N + u)`, derived once from the rows.
#[derive(Debug, Clone)]
pub struct Shape {
    lexicon: ShapeLexicon,
    seq_flat: Vec<u32>,
    seq_off: Vec<u32>,
    seq_pattern: Vec<u32>,
    patterns: HashMap<Box<[u32]>, u32>,
    classes: Vec<ClassNode>,
    class_seq: Vec<u32>,
    class_cnt: Vec<u64>,
    pattern_nodes: HashMap<(u32, u32), PatternNode>,
    roots: Vec<RootNode>,
    root_seq: Vec<u32>,
    root_cnt: Vec<u64>,
    classes_seen: u32,
    readings_total: u64,
    affix_mass: Vec<f64>,
    slot_mass: Vec<f64>,
    end_mass: f64,
    compound: u64,
    single: u64,
}

impl Shape {
    /// Derives the tables of `counts` against `lexicon`; an id outside the lexicon is refused.
    pub fn new(counts: &ShapeCounts, lexicon: ShapeLexicon) -> Result<Self, ShapeError> {
        let k = lexicon.classes();
        for &(class, seq) in counts.class_rows.keys() {
            if class as usize >= k {
                return Err(ShapeError::Range(format!(
                    "a class row names class {class}, but the grammar has {k} classes"
                )));
            }
            check_affixes(&lexicon, &counts.seqs[seq as usize])?;
        }
        for &(root, seq) in counts.root_rows.keys() {
            check_root(&lexicon, root)?;
            check_affixes(&lexicon, &counts.seqs[seq as usize])?;
        }
        for &root in counts.root_totals.keys() {
            check_root(&lexicon, root)?;
        }
        let used: Vec<u32> = {
            let mut ids: Vec<u32> = counts
                .class_rows
                .keys()
                .chain(counts.root_rows.keys())
                .map(|&(_, s)| s)
                .collect();
            ids.sort_unstable();
            ids.dedup();
            ids.sort_by(|&a, &b| counts.seqs[a as usize].cmp(&counts.seqs[b as usize]));
            ids
        };
        let mut renumber = vec![u32::MAX; counts.seqs.len()];
        let mut seq_flat = Vec::new();
        let mut seq_off = vec![0u32];
        let mut seq_pattern = Vec::with_capacity(used.len());
        let mut patterns: HashMap<Box<[u32]>, u32> = HashMap::new();
        for (new, &old) in used.iter().enumerate() {
            renumber[old as usize] = new as u32;
            let seq = &counts.seqs[old as usize];
            seq_flat.extend_from_slice(seq);
            seq_off.push(seq_flat.len() as u32);
            let pattern: Box<[u32]> = seq
                .iter()
                .map(|&x| lexicon.affix_slot[x as usize])
                .collect();
            let next = patterns.len() as u32;
            seq_pattern.push(*patterns.entry(pattern).or_insert(next));
        }

        let mut by_class: Vec<Vec<(u32, u64)>> = vec![Vec::new(); k];
        for (&(class, seq), &n) in &counts.class_rows {
            by_class[class as usize].push((renumber[seq as usize], n));
        }
        let mut classes = Vec::with_capacity(k);
        let mut class_seq = Vec::with_capacity(counts.class_rows.len());
        let mut class_cnt = Vec::with_capacity(counts.class_rows.len());
        let mut pattern_nodes: HashMap<(u32, u32), PatternNode> = HashMap::new();
        let mut affix_units = vec![0u64; lexicon.affixes()];
        for (class, rows) in by_class.iter_mut().enumerate() {
            rows.sort_unstable();
            let off = class_seq.len() as u32;
            let mut total = 0;
            let mut patterns_here = 0;
            for &(seq, n) in rows.iter() {
                class_seq.push(seq);
                class_cnt.push(n);
                total = plus(total, n)?;
                let pattern = seq_pattern[seq as usize];
                let node = pattern_nodes
                    .entry((class as u32, pattern))
                    .or_insert(PatternNode {
                        total: 0,
                        outcomes: 0,
                    });
                if node.outcomes == 0 {
                    patterns_here += 1;
                }
                node.total = plus(node.total, n)?;
                node.outcomes += 1;
                let (a, b) = (seq_off[seq as usize], seq_off[seq as usize + 1]);
                for &x in &seq_flat[a as usize..b as usize] {
                    affix_units[x as usize] = plus(affix_units[x as usize], n)?;
                }
            }
            classes.push(ClassNode {
                total,
                patterns: patterns_here,
                off,
                len: rows.len() as u32,
                root_total: 0,
                roots: 0,
            });
        }
        let readings_total = total_of(classes.iter().map(|c| c.total))?;
        let classes_seen = classes.iter().filter(|c| c.total > 0).count() as u32;

        let mut rows_by_root: BTreeMap<u32, Vec<(u32, u64)>> = BTreeMap::new();
        for (&(root, seq), &n) in &counts.root_rows {
            rows_by_root
                .entry(root)
                .or_default()
                .push((renumber[seq as usize], n));
        }
        let mut roots = Vec::with_capacity(counts.root_totals.len());
        let mut root_seq = Vec::with_capacity(counts.root_rows.len());
        let mut root_cnt = Vec::with_capacity(counts.root_rows.len());
        for (&root, &total) in &counts.root_totals {
            let mut rows = rows_by_root.remove(&root).unwrap_or_default();
            rows.sort_unstable();
            let off = root_seq.len() as u32;
            for &(seq, n) in &rows {
                root_seq.push(seq);
                root_cnt.push(n);
            }
            roots.push(RootNode {
                id: root,
                total,
                rows_total: total_of(rows.iter().map(|r| r.1))?,
                off,
                len: rows.len() as u32,
            });
            let node = &mut classes[lexicon.root_class[root as usize] as usize];
            node.root_total = plus(node.root_total, total)?;
            node.roots += 1;
        }
        classes.push(ClassNode {
            total: 0,
            patterns: 0,
            off: class_seq.len() as u32,
            len: 0,
            root_total: 0,
            roots: 0,
        });
        if let Some((&root, _)) = rows_by_root.iter().next() {
            return Err(ShapeError::Range(format!(
                "root {root} has rows but no total"
            )));
        }

        let end_units = readings_total;
        let mass = total_of(affix_units.iter().copied())?;
        let v = lexicon.affixes() as f64;
        let base_total = real(mass) + real(end_units) + ALPHA * (v + 1.0);
        let affix_mass: Vec<f64> = affix_units
            .iter()
            .map(|&m| (real(m) + ALPHA) / base_total)
            .collect();
        let mut slot_units = vec![0u64; lexicon.slot_size.len()];
        for (x, &m) in affix_units.iter().enumerate() {
            let slot = &mut slot_units[lexicon.affix_slot[x] as usize];
            *slot = plus(*slot, m)?;
        }
        let slot_mass: Vec<f64> = slot_units
            .iter()
            .zip(&lexicon.slot_size)
            .map(|(&m, &size)| (real(m) + ALPHA * f64::from(size)) / base_total)
            .collect();
        Ok(Self {
            lexicon,
            seq_flat,
            seq_off,
            seq_pattern,
            patterns,
            classes,
            class_seq,
            class_cnt,
            pattern_nodes,
            roots,
            root_seq,
            root_cnt,
            classes_seen,
            readings_total,
            affix_mass,
            slot_mass,
            end_mass: (real(end_units) + ALPHA) / base_total,
            compound: counts.compound_readings,
            single: counts.single_readings,
        })
    }

    /// The base-prior probability of the end of an affix sequence.
    pub fn end_probability(&self) -> f64 {
        self.end_mass
    }

    pub fn lexicon(&self) -> &ShapeLexicon {
        &self.lexicon
    }

    /// Heap bytes the loaded tables hold.
    pub fn heap_bytes(&self) -> usize {
        use std::mem::size_of;
        let lex = &self.lexicon;
        let patterns: usize = self
            .patterns
            .keys()
            .map(|k| k.len() * 4 + size_of::<(Box<[u32]>, u32)>() + 8)
            .sum();
        (lex.class_size.capacity()
            + lex.root_class.capacity()
            + lex.affix_slot.capacity()
            + lex.slot_size.capacity())
            * 4
            + self.seq_flat.capacity() * 4
            + self.seq_off.capacity() * 4
            + self.seq_pattern.capacity() * 4
            + patterns
            + self.classes.capacity() * size_of::<ClassNode>()
            + self.class_seq.capacity() * 4
            + self.class_cnt.capacity() * 8
            + self.pattern_nodes.capacity() * (size_of::<((u32, u32), PatternNode)>() + 1)
            + self.roots.capacity() * size_of::<RootNode>()
            + self.root_seq.capacity() * 4
            + self.root_cnt.capacity() * 8
            + (self.affix_mass.capacity() + self.slot_mass.capacity()) * 8
    }

    fn seq_slice(&self, id: u32) -> &[u32] {
        &self.seq_flat[self.seq_off[id as usize] as usize..self.seq_off[id as usize + 1] as usize]
    }

    fn find_seq(&self, affixes: &[u32]) -> Option<u32> {
        let (mut lo, mut hi) = (0usize, self.seq_pattern.len());
        while lo < hi {
            let mid = (lo + hi) / 2;
            match self.seq_slice(mid as u32).cmp(affixes) {
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
                std::cmp::Ordering::Equal => return Some(mid as u32),
            }
        }
        None
    }

    fn row(seqs: &[u32], counts: &[u64], seq: u32) -> u64 {
        seqs.binary_search(&seq).map_or(0, |at| counts[at])
    }

    /// Mass of the affix sequence under independent affixes with an end symbol.
    fn base_sequence(&self, affixes: &[u32]) -> f64 {
        affixes
            .iter()
            .fold(self.end_mass, |p, &x| p * self.affix_mass[x as usize])
    }

    /// Mass of the slot pattern: the sum of [`Self::base_sequence`] over the sequences with it.
    fn base_pattern(&self, pattern: &[u32]) -> f64 {
        pattern
            .iter()
            .fold(self.end_mass, |p, &s| p * self.slot_mass[s as usize])
    }

    /// The class of an Added stem whose class cannot be named: one past the grammar's classes, with no counts.
    pub fn unseen_class(&self) -> u32 {
        self.lexicon.classes() as u32
    }

    /// `P(class)`: Witten-Bell over the classes, backing off to uniform.
    pub fn p_class(&self, class: u32) -> f64 {
        let k = self.lexicon.classes() as f64;
        let u = f64::from(self.classes_seen);
        let n = real(self.readings_total);
        if n + u == 0.0 {
            return 1.0 / k;
        }
        (real(self.classes[class as usize].total) + u / k) / (n + u)
    }

    /// Total roots `|C|` in `class`: the grammar's roots plus `added` stems in that class.
    pub fn class_size(&self, class: u32, added: &[u32]) -> u32 {
        let named = self
            .lexicon
            .class_size
            .get(class as usize)
            .copied()
            .unwrap_or(0);
        let extra = added.get(class as usize).copied().unwrap_or(0);
        named.saturating_add(extra)
    }

    /// `P(root | class)`: Witten-Bell over the class's roots, backing off to uniform over its `|C|` roots (grammar plus `added`).
    pub fn p_root(&self, class: u32, root: ShapeRoot, added: &[u32]) -> f64 {
        let node = &self.classes[class as usize];
        let named = self
            .lexicon
            .class_size
            .get(class as usize)
            .copied()
            .unwrap_or(0);
        let extra = added.get(class as usize).copied().unwrap_or(0);
        let extra = if matches!(root, ShapeRoot::Added { .. }) {
            extra.max(1)
        } else {
            extra
        };
        let size = f64::from(named.saturating_add(extra))
            .max(f64::from(node.roots))
            .max(1.0);
        let n = real(node.root_total);
        let u = f64::from(node.roots);
        if n + u == 0.0 {
            return 1.0 / size;
        }
        let own = match root {
            ShapeRoot::Lexical(r) => self.root_node(r).map_or(0, |at| at.total),
            ShapeRoot::Added { .. } => 0,
        };
        (real(own) + u / size) / (n + u)
    }

    /// Total count recorded for lexical `root`, or `0` if unseen.
    pub fn root_total(&self, root: u32) -> u64 {
        self.root_node(root).map_or(0, |n| n.total)
    }

    /// Top `limit` `(affix_seq, count)` entries observed for lexical `root`, sorted by descending count then sequence.
    pub fn top_root_seqs(&self, root: u32, limit: usize) -> Vec<(&[u32], u64)> {
        if limit == 0 {
            return Vec::new();
        }
        let Some(node) = self.root_node(root) else {
            return Vec::new();
        };
        let rows = node.off as usize..(node.off + node.len) as usize;
        let mut out: Vec<(&[u32], u64)> = self.root_seq[rows.clone()]
            .iter()
            .zip(&self.root_cnt[rows])
            .map(|(&seq_id, &cnt)| (self.seq_slice(seq_id), cnt))
            .collect();
        out.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
        out.truncate(limit);
        out
    }

    /// Top `limit` `(affix_seq, count)` entries observed for stem `class`, sorted by descending count then sequence.
    pub fn top_class_seqs(&self, class: u32, limit: usize) -> Vec<(&[u32], u64)> {
        if limit == 0 {
            return Vec::new();
        }
        let Some(node) = self.classes.get(class as usize) else {
            return Vec::new();
        };
        let rows = node.off as usize..(node.off + node.len) as usize;
        let mut out: Vec<(&[u32], u64)> = self.class_seq[rows.clone()]
            .iter()
            .zip(&self.class_cnt[rows])
            .map(|(&seq_id, &cnt)| (self.seq_slice(seq_id), cnt))
            .collect();
        out.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
        out.truncate(limit);
        out
    }

    fn root_node(&self, root: u32) -> Option<&RootNode> {
        self.roots
            .binary_search_by_key(&root, |r| r.id)
            .ok()
            .map(|at| &self.roots[at])
    }

    /// `P(slot pattern | class)` and `P(affix sequence | class, pattern)`, multiplied: the class-level chain.
    fn p_affixes_in_class(&self, class: u32, affixes: &[u32]) -> f64 {
        let pattern: Vec<u32> = affixes
            .iter()
            .map(|&x| self.lexicon.affix_slot[x as usize])
            .collect();
        let seq = self.find_seq(affixes);
        let pattern_id = match seq {
            Some(s) => Some(self.seq_pattern[s as usize]),
            None => self.patterns.get(pattern.as_slice()).copied(),
        };
        let node = &self.classes[class as usize];
        let class_total = real(node.total);
        let base_pattern = self.base_pattern(&pattern);
        let here = pattern_id.and_then(|p| self.pattern_nodes.get(&(class, p)));
        let in_pattern = here.map_or(0, |h| h.total);
        let p_pattern = if node.total == 0 {
            base_pattern
        } else {
            let u = f64::from(node.patterns);
            (real(in_pattern) + u * base_pattern) / (class_total + u)
        };
        let base = self.base_sequence(affixes) / base_pattern;
        let p_sequence = match here {
            None => base,
            Some(h) => {
                let own = seq.map_or(0, |s| {
                    let rows = node.off as usize..(node.off + node.len) as usize;
                    Self::row(&self.class_seq[rows.clone()], &self.class_cnt[rows], s)
                });
                let u = f64::from(h.outcomes);
                (real(own) + u * base) / (real(h.total) + u)
            }
        };
        p_pattern * p_sequence
    }

    /// `P(affixes | class, root)`: the root's own history over the class-level chain.
    pub fn p_affixes(&self, class: u32, root: ShapeRoot, affixes: &[u32]) -> f64 {
        let parent = self.p_affixes_in_class(class, affixes);
        let ShapeRoot::Lexical(r) = root else {
            return parent;
        };
        let Some(node) = self.root_node(r).filter(|n| n.rows_total > 0) else {
            return parent;
        };
        let rows = node.off as usize..(node.off + node.len) as usize;
        let own = self.find_seq(affixes).map_or(0, |s| {
            Self::row(
                &self.root_seq[rows.clone()],
                &self.root_cnt[rows.clone()],
                s,
            )
        });
        let u = f64::from(node.len);
        (real(own) + u * parent) / (real(node.rows_total) + u)
    }

    fn class_of(&self, root: ShapeRoot) -> u32 {
        match root {
            ShapeRoot::Lexical(r) => self.lexicon.root_class[r as usize],
            ShapeRoot::Added { class } => class,
        }
    }

    /// `P(class) P(root | class) P(affixes | class, root)` of the reading's last root, times the same two factors of every other root; no factor for the number of roots.
    pub fn chain_probability(&self, reading: ShapeReading<'_>, added: &[u32]) -> f64 {
        let Some(&head) = reading.roots.last() else {
            return 0.0;
        };
        let roots: f64 = reading
            .roots
            .iter()
            .map(|&r| {
                let class = self.class_of(r);
                self.p_class(class) * self.p_root(class, r, added)
            })
            .product();
        roots * self.p_affixes(self.class_of(head), head, reading.affixes)
    }

    /// `P(k)` for a reading with `k` roots: geometric, with the ratio from the compound and single reading counts.
    pub fn p_root_count(&self, k: usize) -> f64 {
        let (g, s) = (real(self.compound), real(self.single));
        let q = (g + ALPHA) / (g + s + 1.0);
        (1.0 - q) * q.powi(k as i32 - 1)
    }

    /// The probability of one reading, single or compound; single and compound readings share one distribution.
    pub fn reading_probability(&self, reading: ShapeReading<'_>, added: &[u32]) -> f64 {
        self.p_root_count(reading.roots.len()) * self.chain_probability(reading, added)
    }

    /// Summed probability of the readings; `None` when there are none.
    pub fn word_probability<'a>(
        &self,
        readings: impl IntoIterator<Item = ShapeReading<'a>>,
        added: &[u32],
    ) -> Option<f64> {
        let mut sum = 0.0;
        let mut any = false;
        for reading in readings {
            sum += self.reading_probability(reading, added);
            any = true;
        }
        any.then_some(sum)
    }

    /// `-ln` of the summed probability of the readings; `None` when there are none.
    pub fn word_surprise<'a>(
        &self,
        readings: impl IntoIterator<Item = ShapeReading<'a>>,
        added: &[u32],
    ) -> Option<f64> {
        self.word_probability(readings, added).map(|sum| -sum.ln())
    }
}

fn check_root(lexicon: &ShapeLexicon, root: u32) -> Result<(), ShapeError> {
    if root as usize >= lexicon.roots() {
        return Err(ShapeError::Range(format!(
            "a row names root {root}, but the grammar has {} roots",
            lexicon.roots()
        )));
    }
    Ok(())
}

fn check_affixes(lexicon: &ShapeLexicon, affixes: &[u32]) -> Result<(), ShapeError> {
    match affixes.iter().find(|&&x| x as usize >= lexicon.affixes()) {
        Some(x) => Err(ShapeError::Range(format!(
            "a row names affix {x}, but the grammar has {} affixes",
            lexicon.affixes()
        ))),
        None => Ok(()),
    }
}
