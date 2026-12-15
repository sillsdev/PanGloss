//! The per-word compound-split table: what one compounding rule's analysis gives on one input, kept for the length of one word.
//!
//! The analysis search reaches the same compounding input many times by different unapplication trails (an unordered
//! stratum with null or short affixes permutes the same affixes into the same shape), and the rule's split of that
//! input does not depend on the trail. `ana_compound_cached` reads from the word only its shape, its stratum and its
//! syntactic features (through the head-required/out adjustment, `new_syn`); everything else of the word rides along
//! unchanged into each output (`word.clone()`). So the table keeps, per (rule, stratum, shape, `new_syn`, non-head
//! lookup), the ordered `(head shape, non-head word)` pairs the rule's subrules produced, and a later arrival rebuilds
//! its output words from its own input: a clone of the input with the stored head shape, `new_syn` and the stored
//! non-head pushed, so its trail, morph records and every other field stay its own.
//!
//! Only the lexicon path (a non-head root filter) is covered, and a split whose non-head carries anything but a plain
//! grammar root (a supplied or guessed root, non-head history, alternatives) is never stored.
//!
//! A hit is charged one work unit plus one per output word built, never more than the miss cost the stored entry
//! carries, so `--work-cap` still bounds the word and a hit never costs more than the search it replaces. A recorded
//! or observed application (a stats collector, a trace, or a recorder asking for compound stops) pays that charge and
//! then runs the real search with its own reservations suspended and stores nothing, so every event is the real one and
//! the word is charged what an unobserved word is. An entry is stored only from a search the work cap did not stop.
//!
//! The table holds at most `MAX_BYTES` of real heap bytes (hash tables by capacity with the resize transient, shapes,
//! feature structures and non-head words by their chunks), charged to the word memory meter as optional state, at most
//! an eighth of `--word-mem-cap-mib` and at most what the search's own state leaves free, so it never changes whether a
//! word is memory-capped. When a charge or the cap refuses an entry the entry is not stored and the search runs unchanged.
//! The table is cleared when a parse starts and dropped with its word.

use std::cell::RefCell;
use std::rc::Rc;

use pg_featstruct::{FeatId, FeatureStruct, FeatureValue};
use pg_fst::work::{SuspendedWork, WorkBudget};
use pg_grammar_model::model::{MRuleId, StratumId};
use pg_shape::Shape;
use rustc_hash::FxHashMap;

use crate::shape_graph::{buckets_of, chunk, grown, table_bytes};
use crate::word::{MorphRecord, Word};

/// Hard cap on one word's table, in accounted real heap bytes.
pub const MAX_BYTES: usize = 1 << 20;

/// The table may take at most this fraction of its word's `--word-mem-cap-mib` allowance.
const ALLOWANCE_SHARE: usize = 8;

/// Everything the split reads: the rule, the stratum, the input shape, the head-adjusted syntactic features and the non-head lookup.
#[derive(Clone, PartialEq, Eq, Hash)]
struct Key {
    rule: u32,
    stratum: StratumId,
    lookup: usize,
    shape: Shape,
    syn: FeatureStruct,
}

/// One split: the head shape the rule left and the non-head word it split off.
pub(crate) struct Split {
    head: Shape,
    non_head: Word,
}

struct Entry {
    /// Work a hit charges: `1 + splits`, never above what the search cost.
    charge: u32,
    splits: Option<Rc<[Split]>>,
}

const SLOT: usize = std::mem::size_of::<(Key, Entry)>();

#[derive(Default)]
struct Inner {
    entries: FxHashMap<Key, Entry>,
    /// Heap bytes of the keys and entries' contents (the hash table itself is added on top).
    content_bytes: usize,
    charged: usize,
    peak: usize,
    hits: usize,
}

fn fs_bytes(fs: &FeatureStruct) -> usize {
    if fs.is_empty() {
        return 0;
    }
    chunk(16 + fs.len() * std::mem::size_of::<(FeatId, FeatureValue)>())
        + fs.entries()
            .iter()
            .map(|(_, value)| match value {
                FeatureValue::Symbolic(_) => 0,
                FeatureValue::Complex(inner) => fs_bytes(inner),
            })
            .sum::<usize>()
}

/// Heap bytes a stored non-head word holds past its inline struct.
fn word_heap_bytes(w: &Word) -> usize {
    w.shape.heap_bytes()
        + fs_bytes(&w.syn_fs)
        + fs_bytes(&w.real_fs)
        + w.mpr.heap_bytes()
        + chunk(w.morphs.capacity() * std::mem::size_of::<MorphRecord>())
        + chunk(w.obligatory.capacity() * std::mem::size_of::<FeatId>())
}

/// Whether a non-head word is a plain grammar root that rebuilds identically from a clone.
fn storable(w: &Word) -> bool {
    w.extras.is_plain()
        && w.alternatives.is_empty()
        && w.source.is_none()
        && w.trace.is_none()
        && w.trail.is_empty()
        && w.morphs
            .iter()
            .all(|m| m.runtime_root.is_none() && m.passed_over.is_none())
}

impl Inner {
    fn accounted(&self, extra_entries: usize, extra_bytes: usize) -> usize {
        if self.entries.is_empty() && extra_entries == 0 {
            return 0;
        }
        let mut buckets = buckets_of(self.entries.capacity());
        if self.entries.len() + extra_entries > self.entries.capacity() {
            buckets = grown(buckets);
        }
        let table = table_bytes(buckets, SLOT);
        self.content_bytes + extra_bytes + table + table / 2
    }
}

/// One word's compound-split table.
pub struct CompoundTable {
    inner: RefCell<Inner>,
    work: WorkBudget,
}

impl CompoundTable {
    pub fn new(work: WorkBudget) -> Self {
        Self {
            inner: RefCell::default(),
            work,
        }
    }

    /// Forget everything and give the bytes back: a new parse begins.
    pub fn clear(&self) {
        let mut inner = self.inner.borrow_mut();
        self.work.release_optional(inner.charged);
        *inner = Inner::default();
    }

    /// Lookups that found a stored entry so far.
    pub fn hits(&self) -> usize {
        self.inner.borrow().hits
    }

    /// Stored entries, empty ones included.
    pub fn entries(&self) -> usize {
        self.inner.borrow().entries.len()
    }

    /// Accounted real heap bytes held now, resize margin included.
    pub fn bytes(&self) -> usize {
        self.inner.borrow().accounted(0, 0)
    }

    /// The most accounted bytes held at once since the table was cleared.
    pub fn peak_bytes(&self) -> usize {
        self.inner.borrow().peak
    }

    fn room(&self) -> usize {
        match (self.work.word_cap(), self.work.word_headroom()) {
            (Some(allowance), Some(headroom)) => {
                MAX_BYTES.min(allowance / ALLOWANCE_SHARE).min(headroom)
            }
            _ => MAX_BYTES,
        }
    }

    /// Look up the split of `rule` on this input after the caller's per-path gates have passed.
    ///
    /// A found entry is charged here. When `observed` the caller still runs the real search, with its reservations suspended so the word is charged exactly the entry.
    pub(crate) fn consult(
        &self,
        rule: MRuleId,
        stratum: StratumId,
        lookup: usize,
        shape: &Shape,
        syn: &FeatureStruct,
        observed: bool,
    ) -> Consult<'_> {
        let key = Key {
            rule: rule.0,
            stratum,
            lookup,
            shape: shape.clone(),
            syn: syn.clone(),
        };
        let found = {
            let mut inner = self.inner.borrow_mut();
            let found = inner
                .entries
                .get(&key)
                .map(|entry| (entry.charge, entry.splits.clone()));
            if found.is_some() {
                inner.hits += 1;
            }
            found
        };
        let Some((charge, splits)) = found else {
            return Consult::Run(Run {
                probe: Some(Probe {
                    table: self,
                    key,
                    work_before: pg_fst::work::active_budget().map_or(0, |b| b.used()),
                }),
                _suspended: None,
            });
        };
        for _ in 0..charge {
            if !pg_fst::work::consume() {
                return Consult::Stopped;
            }
        }
        if observed {
            return Consult::Run(Run {
                probe: None,
                _suspended: pg_fst::work::active_budget().map(|budget| budget.suspend()),
            });
        }
        Consult::Replay(Replay { splits })
    }

    fn record(&self, key: Key, outputs: &[Word], miss_work: usize) {
        if miss_work == 0 {
            return;
        }
        let mut splits = Vec::with_capacity(outputs.len());
        let mut split_bytes = 0;
        for w in outputs {
            let Some(non_head) = w.non_heads().last() else {
                return;
            };
            if !storable(non_head) {
                return;
            }
            split_bytes += word_heap_bytes(non_head) + w.shape.heap_bytes();
            splits.push(Split {
                head: w.shape.clone(),
                non_head: non_head.clone(),
            });
        }
        let mut bytes = split_bytes;
        if !splits.is_empty() {
            bytes += chunk(16 + splits.len() * std::mem::size_of::<Split>());
        }
        bytes += key.shape.heap_bytes() + fs_bytes(&key.syn);
        let charge = (1 + splits.len()).min(miss_work) as u32;
        let mut inner = self.inner.borrow_mut();
        if inner.entries.contains_key(&key) {
            return;
        }
        let want = inner.accounted(1, bytes);
        if want > self.room() {
            return;
        }
        if want > inner.charged && !self.work.try_charge_optional(want - inner.charged) {
            return;
        }
        inner.content_bytes += bytes;
        inner.entries.insert(
            key,
            Entry {
                charge,
                splits: (!splits.is_empty()).then(|| Rc::from(splits)),
            },
        );
        inner.charged = inner.charged.max(want);
        inner.peak = inner.peak.max(want);
        let held = inner.accounted(0, 0);
        if held < inner.charged {
            self.work.release_optional(inner.charged - held);
            inner.charged = held;
        }
    }
}

impl Drop for CompoundTable {
    fn drop(&mut self) {
        let charged = self.inner.get_mut().charged;
        self.work.release_optional(charged);
    }
}

/// A stored entry to replay into the caller's word.
pub(crate) struct Replay {
    splits: Option<Rc<[Split]>>,
}

impl Replay {
    /// One output word per stored split, in the order the search produced them: a clone of `word` with the stored head shape and `new_syn`, and the stored non-head pushed.
    pub(crate) fn words(self, word: &Word, new_syn: &FeatureStruct) -> Vec<Word> {
        let Some(splits) = self.splits else {
            return Vec::new();
        };
        splits
            .iter()
            .map(|split| {
                let mut w = word.clone();
                w.shape = split.head.clone();
                w.syn_fs = new_syn.clone();
                w.non_head_unapplied(split.non_head.clone());
                w
            })
            .collect()
    }
}

/// A rule application that ran the search and may store its entry.
pub(crate) struct Run<'t> {
    probe: Option<Probe<'t>>,
    /// Observed application that found an entry: its search spends nothing, the entry's charge having been paid.
    _suspended: Option<SuspendedWork>,
}

struct Probe<'t> {
    table: &'t CompoundTable,
    key: Key,
    work_before: usize,
}

impl Run<'_> {
    /// The search is done and `output` is its result: store it, unless the search was stopped.
    pub(crate) fn finish(self, output: &[Word]) {
        let Some(probe) = self.probe else { return };
        if pg_fst::work::stopped() {
            return;
        }
        let used = pg_fst::work::active_budget().map_or(0, |b| b.used());
        probe
            .table
            .record(probe.key, output, used.saturating_sub(probe.work_before));
    }
}

/// What consulting the table before a rule's search found.
pub(crate) enum Consult<'t> {
    /// The entry, already charged: build the outputs from it.
    Replay(Replay),
    /// An entry exists but the work cap stopped its charge.
    Stopped,
    /// No usable entry (or no table): run the search, then `finish`.
    Run(Run<'t>),
}

/// No table to consult: run the search and store nothing.
pub(crate) fn run_without_table<'t>() -> Consult<'t> {
    Consult::Run(Run {
        probe: None,
        _suspended: None,
    })
}
