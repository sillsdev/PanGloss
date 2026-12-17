//! Training counts a session holds to rank `suggest`: the loaded word-shape tables of one document.

use std::collections::HashMap;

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
    /// Dense class id for each stem class key in the grammar's inventory.
    class_ids: HashMap<String, u32>,
    /// Fallback class for an Added stem whose analysis carries no known class: the shared "no class" class, or the unseen class.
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
        let class_ids: HashMap<String, u32> = ids
            .classes
            .iter()
            .enumerate()
            .map(|(index, key)| (key.clone(), index as u32))
            .collect();
        let added_class = class_ids
            .get(super::inventory::NO_CLASS_KEY)
            .copied()
            .unwrap_or_else(|| shape.unseen_class());
        Ok(Self {
            content,
            class_ids,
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

    /// Dense class id for a stem class signature key, if the grammar has it.
    pub fn class_id(&self, key: &str) -> Option<u32> {
        self.class_ids.get(key).copied()
    }

    /// Active added stems per class in `session`'s supplied lexicon; empty when no stems are added.
    pub fn added_roots(&self, session: &Session) -> Vec<u32> {
        let Some(snapshot) = session.lexicon_snapshot() else {
            return Vec::new();
        };
        let mut counts = vec![0u32; self.shape.lexicon().classes()];
        let mut any = false;
        for entry in snapshot.entries() {
            if !matches!(entry.state, pg_lexicon::ValidationState::Active) {
                continue;
            }
            for signature in &entry.signatures {
                if let Some(&class) = self.class_ids.get(signature.as_str()) {
                    counts[class as usize] = counts[class as usize].saturating_add(1);
                    any = true;
                }
            }
        }
        if any {
            counts
        } else {
            Vec::new()
        }
    }

    /// `-ln` of the summed probability of a word's readings with `added` active stems per class; `None` when none can be scored.
    pub fn penalty_surprise<'a>(
        &self,
        readings: impl IntoIterator<Item = &'a pg_parse::WordAnalysis>,
        added: &[u32],
    ) -> Option<f64> {
        let owned: Vec<(Vec<ShapeRoot>, Vec<u32>)> = readings
            .into_iter()
            .filter_map(|analysis| self.reading_of(analysis))
            .collect();
        self.shape.word_surprise(
            owned
                .iter()
                .map(|(roots, affixes)| ShapeReading { roots, affixes }),
            added,
        )
    }

    /// What a word's counts add to its score, in cost units: its surprise at `weights.units_per_nat`, or 0 when no reading can be scored. A supplied root scores with root count 0 in its stem class, and every active added stem counts in its class's size; a guessed root is never passed.
    pub fn penalty<'a>(
        &self,
        readings: impl IntoIterator<Item = &'a pg_parse::WordAnalysis>,
        added: &[u32],
        weights: &Frequency,
    ) -> u64 {
        self.penalty_surprise(readings, added).map_or(0, |nats| {
            (nats.max(0.0) * weights.units_per_nat)
                .round()
                .min(f64::from(u32::MAX)) as u64
        })
    }

    fn added_class_of(&self, root: Option<&pg_parse::SuppliedRoot>) -> u32 {
        root.and_then(|supplied| supplied.realization_id.rsplit_once(':'))
            .and_then(|(_, signature)| self.class_ids.get(signature).copied())
            .unwrap_or(self.added_class)
    }

    fn reading_of(&self, analysis: &pg_parse::WordAnalysis) -> Option<(Vec<ShapeRoot>, Vec<u32>)> {
        let mut roots = Vec::new();
        let mut affixes = Vec::new();
        for (index, &id) in analysis.morpheme_ids.iter().enumerate() {
            if id == u32::MAX {
                let supplied = analysis
                    .morpheme_roots
                    .get(index)
                    .and_then(Option::as_ref)
                    .or(analysis.supplied_root.as_ref());
                roots.push(ShapeRoot::Added {
                    class: self.added_class_of(supplied),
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
