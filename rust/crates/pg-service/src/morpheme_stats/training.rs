//! Training counts a session holds to rank `suggest` (#1341), as one cost per morpheme of the grammar.

use std::collections::BTreeMap;

use super::document::{Counts, MorphemeStats, SCHEMA, SCHEMA_VERSION, SPLIT_SCALE};
use super::inventory::Inventory;
use crate::cost_table::UNIT;
use crate::Session;

/// The most morphemes and groups a grammar may have and still take counts; past it the document is refused.
pub const MAX_INVENTORY: usize = 2_000_000;
/// The cost of one nat of surprise, in [`UNIT`]s.
const UNITS_PER_NAT: f64 = 0.05 * UNIT as f64;
/// What a reading can add at most, so counts reorder candidates but never cost a client more than one edit.
pub const MAX_PENALTY: u64 = UNIT - 1;
/// Tokens an unseen morpheme counts as when no group of it was seen either.
const FLOOR_TOKENS: f64 = 0.5;
/// The share of its group's mean count an unseen morpheme counts as.
const GROUP_SHARE: f64 = 0.25;

/// Why a document was not taken.
#[derive(Debug, PartialEq, Eq)]
pub enum LoadError {
    /// Not a `pangloss.morpheme-stats` document of a version this build reads, or not the shape.
    Format(String),
    /// The document counts another grammar inventory.
    Inventory { document: String, grammar: String },
    /// A row names a morpheme or group the grammar does not have, or names one twice.
    Row(String),
    /// The grammar's inventory is over [`MAX_INVENTORY`].
    TooLarge { size: usize },
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Format(message) | Self::Row(message) => f.write_str(message),
            Self::Inventory { document, grammar } => write!(
                f,
                "the counts are for another grammar inventory: the document says {document}, this grammar's is {grammar}"
            ),
            Self::TooLarge { size } => write!(
                f,
                "this grammar has {size} morphemes and groups, over the {MAX_INVENTORY} counts can be held for"
            ),
        }
    }
}

/// What a loaded document says about itself, for the answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Loaded {
    pub morphemes: usize,
    pub groups: usize,
    pub parsed_tokens: u64,
}

/// A session's training counts as one cost per morpheme.
#[derive(Debug)]
pub struct Training {
    /// Names this document in the answer cache: a new load is a new id.
    id: u64,
    /// Cost of each morpheme by its ordinal in the grammar, in [`UNIT`]s.
    costs: Vec<u32>,
    /// Cost of a morpheme the grammar does not name; never used with a document of this grammar.
    unseen: u32,
    loaded: Loaded,
}

impl PartialEq for Training {
    fn eq(&self, other: &Self) -> bool {
        (&self.costs, self.unseen, self.loaded) == (&other.costs, other.unseen, other.loaded)
    }
}

static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn tokens(counts: &Counts) -> f64 {
    counts.tokens_split as f64 / SPLIT_SCALE as f64
}

impl Training {
    /// Reads `stats` against `session`'s grammar.
    pub fn load(session: &Session, stats: &MorphemeStats) -> Result<Self, LoadError> {
        Self::load_within(session, stats, MAX_INVENTORY)
    }

    /// [`Self::load`] for a grammar of at most `limit` morphemes and groups.
    pub(crate) fn load_within(
        session: &Session,
        stats: &MorphemeStats,
        limit: usize,
    ) -> Result<Self, LoadError> {
        if stats.schema != SCHEMA || stats.schema_version != SCHEMA_VERSION {
            return Err(LoadError::Format(format!(
                "the document is not {SCHEMA} version {SCHEMA_VERSION}"
            )));
        }
        if stats.split_scale != SPLIT_SCALE {
            return Err(LoadError::Format(format!(
                "splitScale must be {SPLIT_SCALE}, not {}",
                stats.split_scale
            )));
        }
        let inventory = Inventory::of(session.grammar()).map_err(LoadError::Format)?;
        let size = inventory.morphemes.len() + inventory.groups.len();
        if size > limit {
            return Err(LoadError::TooLarge { size });
        }
        if stats.inventory_digest != inventory.digest {
            return Err(LoadError::Inventory {
                document: stats.inventory_digest.clone(),
                grammar: inventory.digest,
            });
        }
        let mut seen: BTreeMap<&str, &Counts> = BTreeMap::new();
        for row in &stats.morphemes {
            if seen.insert(&row.key, &row.counts).is_some() {
                return Err(LoadError::Row(format!(
                    "morpheme {:?} is listed twice",
                    row.key
                )));
            }
        }
        let mut group_seen: BTreeMap<(&str, &str), &Counts> = BTreeMap::new();
        for row in &stats.groups {
            if group_seen
                .insert((&row.kind, &row.key), &row.counts)
                .is_some()
            {
                return Err(LoadError::Row(format!(
                    "group {}/{:?} is listed twice",
                    row.kind, row.key
                )));
            }
        }
        // A key the digest binds is in the inventory, so any other is a row of nothing.
        let known: std::collections::BTreeSet<&str> =
            inventory.morphemes.iter().map(|m| m.key.as_str()).collect();
        if let Some(key) = seen.keys().find(|key| !known.contains(**key)) {
            return Err(LoadError::Row(format!(
                "morpheme {key:?} is not in the grammar"
            )));
        }
        let known_groups: std::collections::BTreeSet<(&str, &str)> = inventory
            .groups
            .iter()
            .map(|g| (g.kind, g.key.as_str()))
            .collect();
        if let Some((kind, key)) = group_seen.keys().find(|k| !known_groups.contains(*k)) {
            return Err(LoadError::Row(format!(
                "group {kind}/{key:?} is not in the grammar"
            )));
        }
        // Mean count of a group's members: the backoff of a member never seen.
        let mut members = vec![0u64; inventory.groups.len()];
        for def in &inventory.morphemes {
            for &g in &def.groups {
                members[g] += 1;
            }
        }
        let mean: Vec<f64> = inventory
            .groups
            .iter()
            .zip(&members)
            .map(
                |(def, &n)| match group_seen.get(&(def.kind, def.key.as_str())) {
                    Some(counts) if n > 0 => tokens(counts) / n as f64,
                    _ => 0.0,
                },
            )
            .collect();
        let total = (stats.totals.parsed_tokens as f64).max(1.0);
        let cost = |count: f64| {
            let nats = (total / count.max(FLOOR_TOKENS)).ln().max(0.0);
            (nats * UNITS_PER_NAT).round().min(f64::from(u32::MAX)) as u32
        };
        let costs: Vec<u32> = inventory
            .morphemes
            .iter()
            .map(|def| {
                let own = seen.get(def.key.as_str()).map_or(0.0, |c| tokens(c));
                if own > 0.0 {
                    return cost(own);
                }
                let group = def.groups.iter().map(|&g| mean[g]).fold(0.0, f64::max);
                cost(group * GROUP_SHARE)
            })
            .collect();
        let unseen = cost(0.0);
        Ok(Self {
            id: NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            costs,
            unseen,
            loaded: Loaded {
                morphemes: stats.morphemes.len(),
                groups: stats.groups.len(),
                parsed_tokens: stats.totals.parsed_tokens,
            },
        })
    }

    /// How many morphemes a cost is held for: the grammar's, whatever the document held.
    pub fn held(&self) -> usize {
        self.costs.len()
    }

    /// What the document said about itself.
    pub fn loaded(&self) -> Loaded {
        self.loaded
    }

    /// The id of this document, never 0.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// The summed cost of one reading's morphemes, in cost units, unclamped: how much less usual a reading is than another, as `stems` breaks ties between readings with as many morphemes (#1342).
    pub fn reading_cost(&self, reading: impl IntoIterator<Item = u32>) -> u64 {
        reading
            .into_iter()
            .map(|id| u64::from(self.costs.get(id as usize).copied().unwrap_or(self.unseen)))
            .sum()
    }

    /// What a candidate's counts add to its cost, in cost units: the cost of its commonest reading, at most [`MAX_PENALTY`]. A candidate with no reading, which no accepted word lacks, takes the most.
    pub fn penalty<'a>(&self, readings: impl IntoIterator<Item = &'a [u32]>) -> u64 {
        readings
            .into_iter()
            .map(|reading| self.reading_cost(reading.iter().copied()))
            .min()
            .map_or(MAX_PENALTY, |sum| sum.min(MAX_PENALTY))
    }
}
