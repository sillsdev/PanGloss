//! Training counts a session holds to rank `suggest`: the loaded word-shape tables of one document.

use super::document::{KeyIds, MorphemeStats, SCHEMA, SCHEMA_VERSION, SPLIT_SCALE};
use super::inventory::{Inventory, Role};
use super::shape::{Shape, ShapeReading, ShapeRoot};
use crate::suggest_weights::Frequency;
use crate::Session;

/// The most morphemes and groups a grammar may have and still take counts; past it the document is refused.
pub const MAX_INVENTORY: usize = 2_000_000;

/// Why a document was not taken.
#[derive(Debug, PartialEq, Eq)]
pub enum LoadError {
    /// Not a `pangloss.morpheme-stats` document of a version this build reads, or not the shape.
    Format(String),
    /// The document counts another grammar inventory.
    Inventory { document: String, grammar: String },
    /// A key the grammar does not have, a key twice, or a row that cannot be read.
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
    pub class_rows: usize,
    pub root_rows: usize,
    pub parsed_types: u64,
}

/// A session's training counts: the shape tables of one document and the grammar's morpheme roles.
#[derive(Debug)]
pub struct Training {
    /// Names this document in the answer cache: a new load is a new id.
    id: u64,
    /// A hash of the document's content: two loads of the same document are equal.
    content: u64,
    /// The class an Added stem is counted in: the shared "no class" class, or the unseen class.
    added_class: u32,
    shape: Shape,
    roles: Vec<Role>,
    loaded: Loaded,
}

impl PartialEq for Training {
    fn eq(&self, other: &Self) -> bool {
        self.content == other.content
    }
}

static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

impl Training {
    /// Reads `stats` against `session`'s grammar.
    pub fn load(session: &Session, stats: &MorphemeStats) -> Result<Self, LoadError> {
        Self::load_within(session, stats, MAX_INVENTORY)
    }

    /// [`Self::load`] for a grammar of at most `limit` morphemes.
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
        let ids = &inventory.shape;
        let keys = KeyIds::of(&ids.classes, &ids.affixes, &ids.roots);
        let counts = stats.to_counts(&keys).map_err(LoadError::Row)?;
        let shape =
            Shape::new(&counts, ids.lexicon.clone()).map_err(|e| LoadError::Row(e.to_string()))?;
        let content = {
            use std::hash::{Hash, Hasher};
            let mut hasher = std::hash::DefaultHasher::new();
            serde_json::to_vec(stats)
                .map_err(|e| LoadError::Format(e.to_string()))?
                .hash(&mut hasher);
            hasher.finish()
        };
        let added_class = ids
            .classes
            .iter()
            .position(|key| key == super::inventory::NO_CLASS_KEY)
            .map_or_else(|| shape.unseen_class(), |at| at as u32);
        Ok(Self {
            content,
            added_class,
            id: NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            shape,
            roles: inventory.shape.roles,
            loaded: Loaded {
                class_rows: counts.class_rows().count(),
                root_rows: counts.root_rows().count(),
                parsed_types: stats.totals.parsed_types,
            },
        })
    }

    /// How many morphemes a role is held for: the grammar's, whatever the document held.
    pub fn held(&self) -> usize {
        self.roles.len()
    }

    /// What the document said about itself.
    pub fn loaded(&self) -> Loaded {
        self.loaded
    }

    /// The loaded tables.
    pub fn shape(&self) -> &Shape {
        &self.shape
    }

    /// The id of this document, never 0.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// `-ln` of the summed probability of a word's readings, as morpheme ordinals; `None` when none can be scored.
    pub fn penalty_surprise<'a>(
        &self,
        readings: impl IntoIterator<Item = &'a [u32]>,
    ) -> Option<f64> {
        let owned: Vec<(Vec<ShapeRoot>, Vec<u32>)> = readings
            .into_iter()
            .filter_map(|ids| self.reading_of(ids))
            .collect();
        self.shape.word_surprise(
            owned
                .iter()
                .map(|(roots, affixes)| ShapeReading { roots, affixes }),
        )
    }

    /// What a word's counts add to its score, in cost units: its surprise at `weights.units_per_nat`. 0 for a word none of whose readings can be scored. A supplied (Added) root is scored with a root count of 0 in the shared no-class class, or in an unseen class when the grammar has no roots outside a stem class; a guessed root is never passed.
    pub fn penalty<'a>(
        &self,
        readings: impl IntoIterator<Item = &'a [u32]>,
        weights: &Frequency,
    ) -> u64 {
        self.penalty_surprise(readings).map_or(0, |nats| {
            (nats.max(0.0) * weights.units_per_nat)
                .round()
                .min(f64::from(u32::MAX)) as u64
        })
    }

    fn reading_of(&self, ids: &[u32]) -> Option<(Vec<ShapeRoot>, Vec<u32>)> {
        let mut roots = Vec::new();
        let mut affixes = Vec::new();
        for &id in ids {
            if id == u32::MAX {
                roots.push(ShapeRoot::Added {
                    class: self.added_class,
                });
                continue;
            }
            match self.roles.get(id as usize)? {
                Role::Root { id, .. } => roots.push(ShapeRoot::Lexical(*id)),
                Role::Affix(id) => affixes.push(*id),
            }
        }
        (!roots.is_empty()).then_some((roots, affixes))
    }
}
