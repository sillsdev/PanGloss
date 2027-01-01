//! Training counts a session holds to rank `suggest`: the loaded word-shape tables of one document.

use std::collections::HashMap;
use std::sync::Arc;

use super::document::{KeyIds, MorphemeStats, SCHEMA, SCHEMA_VERSION, SPLIT_SCALE};
use super::inventory::{Inventory, Role, ShapeIds};
use super::shape::{Shape, ShapeReading, ShapeRoot};
use crate::ranking::SurfaceWordCounts;
use crate::suggest_weights::Frequency;
use crate::Session;
use pg_grammar::model::Grammar;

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

/// Shared mapping from grammar morpheme/class ids to dense shape ids and back.
#[derive(Debug, Clone)]
pub struct ShapeMapper {
    class_ids: HashMap<String, u32>,
    added_class: u32,
    roles: Vec<Role>,
    classes: usize,
    root_by_morpheme: Vec<Option<u32>>,
    affix_keys: Vec<Box<str>>,
    affix_morpheme: Vec<Option<u32>>,
    affix_ids: HashMap<Box<str>, u32>,
    root_ids: HashMap<Box<str>, u32>,
}

impl ShapeMapper {
    pub(super) fn from_shape_ids(ids: &ShapeIds) -> Self {
        let added_class = ids
            .classes
            .iter()
            .position(|k| k == super::inventory::NO_CLASS_KEY)
            .map_or(ids.lexicon.classes() as u32, |i| i as u32);
        let mut root_by_morpheme = vec![None; ids.roles.len()];
        let mut affix_morpheme = vec![None; ids.affixes.len()];
        for (morph_ord, role) in ids.roles.iter().enumerate() {
            match *role {
                Role::Root { id, .. } => {
                    root_by_morpheme[morph_ord] = Some(id);
                }
                Role::Affix(affix_id) => {
                    if let Some(slot) = affix_morpheme.get_mut(affix_id as usize) {
                        if slot.is_none() {
                            *slot = Some(morph_ord as u32);
                        }
                    }
                }
            }
        }
        let affix_keys: Vec<Box<str>> = ids.affixes.iter().map(|s| s.as_str().into()).collect();
        let affix_ids: HashMap<Box<str>, u32> = affix_keys
            .iter()
            .enumerate()
            .map(|(i, k)| (k.clone(), i as u32))
            .collect();
        let root_ids: HashMap<Box<str>, u32> = ids
            .roots
            .iter()
            .enumerate()
            .map(|(i, k)| (k.as_str().into(), i as u32))
            .collect();
        Self {
            class_ids: ids.class_ids.clone(),
            added_class,
            roles: ids.roles.clone(),
            classes: ids.lexicon.classes(),
            root_by_morpheme,
            affix_keys,
            affix_morpheme,
            affix_ids,
            root_ids,
        }
    }

    /// Dense class id for a stem class signature key, if the grammar has it.
    pub fn class_id(&self, key: &str) -> Option<u32> {
        self.class_ids.get(key).copied()
    }

    /// Dense shape root id for a grammar morpheme ordinal, if it is a root.
    pub fn root_id_for_morpheme(&self, morpheme_ordinal: usize) -> Option<u32> {
        self.root_by_morpheme
            .get(morpheme_ordinal)
            .copied()
            .flatten()
    }

    /// Dense shape root id for a root's authored `xml_key`.
    pub fn root_id_for_key(&self, key: &str) -> Option<u32> {
        self.root_ids.get(key).copied()
    }

    /// Dense shape affix id for an affix's authored `xml_key`.
    pub fn affix_id_for_key(&self, key: &str) -> Option<u32> {
        self.affix_ids.get(key).copied()
    }

    /// Authored `xml_key` for a dense shape affix id.
    pub fn affix_key(&self, dense_affix_id: u32) -> Option<&str> {
        self.affix_keys
            .get(dense_affix_id as usize)
            .map(Box::as_ref)
    }

    /// Representative grammar morpheme ordinal for a dense shape affix id.
    pub fn morpheme_for_affix(&self, dense_affix_id: u32) -> Option<u32> {
        self.affix_morpheme
            .get(dense_affix_id as usize)
            .copied()
            .flatten()
    }

    /// Active added stems per class in `session`'s supplied lexicon for slot `0`; empty when no stems are added.
    pub fn added_roots(&self, session: &Session) -> Vec<u32> {
        self.added_roots_of(session, 0)
    }

    /// Active added stems per class in `session`'s supplied lexicon for `slot_idx`; empty when no stems are added.
    pub(crate) fn added_roots_of(&self, session: &Session, slot_idx: usize) -> Vec<u32> {
        let Some(snapshot) = session.lexicon_snapshot_of(slot_idx) else {
            return Vec::new();
        };
        let mut counts = vec![0u32; self.classes];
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

    fn added_class_of(&self, root: Option<&pg_parse::SuppliedRoot>) -> u32 {
        root.and_then(|supplied| supplied.realization_id.rsplit_once(':'))
            .and_then(|(_, signature)| self.class_ids.get(signature).copied())
            .unwrap_or(self.added_class)
    }

    /// The dense affix ids among `morpheme_ids`, in order; roots and ids this grammar lacks are left out.
    pub(crate) fn affixes_of(&self, morpheme_ids: &[u32]) -> Vec<u32> {
        morpheme_ids
            .iter()
            .filter_map(|&id| match self.roles.get(id as usize) {
                Some(Role::Affix(affix)) => Some(*affix),
                _ => None,
            })
            .collect()
    }

    /// The dense class of a stem in the class signature `key`, or the class of a stem with none.
    pub(crate) fn added_class_id(&self, key: &str) -> u32 {
        self.class_id(key).unwrap_or(self.added_class)
    }

    pub(crate) fn reading_of(
        &self,
        analysis: &pg_parse::WordAnalysis,
    ) -> Option<(Vec<ShapeRoot>, Vec<u32>)> {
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

/// Live word-shape model built from an open document's counted tokens.
#[derive(Debug)]
pub struct LiveShape {
    mapper: ShapeMapper,
    shape: Shape,
}

impl LiveShape {
    pub(super) fn new(ids: &ShapeIds, shape: Shape) -> Self {
        Self {
            mapper: ShapeMapper::from_shape_ids(ids),
            shape,
        }
    }

    pub fn shape(&self) -> &Shape {
        &self.shape
    }

    pub fn mapper(&self) -> &ShapeMapper {
        &self.mapper
    }

    /// Rounded whole-unit count of parsed readings for dense lexical `root` in this live document.
    pub fn doc_root_count(&self, root: u32) -> u32 {
        let units = self.shape.root_total(root);
        if units == 0 {
            return 0;
        }
        let scale = SPLIT_SCALE;
        ((units + scale / 2) / scale).min(u64::from(u32::MAX)) as u32
    }
}

/// Blended surprise penalty in cost units for `readings` under optional static `train` and live `doc` shape models.
pub fn blended_penalty<'a>(
    mapper: &ShapeMapper,
    train: Option<&Shape>,
    doc: Option<&Shape>,
    readings: impl IntoIterator<Item = &'a pg_parse::WordAnalysis>,
    added: &[u32],
    weights: &Frequency,
) -> u64 {
    if train.is_none() && doc.is_none() {
        return 0;
    }
    let owned: Vec<(Vec<ShapeRoot>, Vec<u32>)> = readings
        .into_iter()
        .filter_map(|analysis| mapper.reading_of(analysis))
        .collect();
    if owned.is_empty() {
        return 0;
    }
    let shape_readings = || {
        owned
            .iter()
            .map(|(roots, affixes)| ShapeReading { roots, affixes })
    };
    let p_train = train.and_then(|s| s.word_probability(shape_readings(), added));
    let p_doc = doc.and_then(|s| s.word_probability(shape_readings(), added));
    let w = weights.document_weight;
    let p = match (p_train, p_doc) {
        (Some(pt), Some(pd)) => Some((1.0 - w) * pt + w * pd),
        (Some(pt), None) => Some(pt),
        (None, Some(pd)) => Some(pd),
        (None, None) => None,
    };
    p.map_or(0, |prob| {
        ((-prob.ln()).max(0.0) * weights.units_per_nat)
            .round()
            .min(f64::from(u32::MAX)) as u64
    })
}

/// A session's training counts: the shape tables of one document and the grammar's morpheme roles.
#[derive(Debug)]
pub struct Training {
    /// Names this document in the answer cache: a new load is a new id.
    id: u64,
    /// A hash of the document's content: two loads of the same document are equal.
    content: u64,
    mapper: ShapeMapper,
    shape: Shape,
    loaded: Loaded,
    word_counts: Option<Arc<SurfaceWordCounts>>,
}

impl PartialEq for Training {
    fn eq(&self, other: &Self) -> bool {
        self.content == other.content
    }
}

static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

impl Training {
    /// Reads `stats` against `session`'s primary grammar.
    pub fn load(session: &Session, stats: &MorphemeStats) -> Result<Self, LoadError> {
        Self::load_for_within(session, 0, stats, MAX_INVENTORY)
    }

    /// Reads `stats` against `session`'s grammar slot `slot_idx`.
    pub(crate) fn load_for(
        session: &Session,
        slot_idx: usize,
        stats: &MorphemeStats,
    ) -> Result<Self, LoadError> {
        Self::load_for_within(session, slot_idx, stats, MAX_INVENTORY)
    }

    /// [`Self::load`] for a grammar of at most `limit` morphemes.
    #[cfg(test)]
    pub(crate) fn load_within(
        session: &Session,
        stats: &MorphemeStats,
        limit: usize,
    ) -> Result<Self, LoadError> {
        Self::load_for_within(session, 0, stats, limit)
    }

    pub(crate) fn load_for_within(
        session: &Session,
        slot_idx: usize,
        stats: &MorphemeStats,
        limit: usize,
    ) -> Result<Self, LoadError> {
        Self::load_against(session.grammar_of(slot_idx), stats, limit)
    }

    /// Reads `stats` against `grammar` alone, for a caller with no [`Session`] (a command ranking readings).
    pub fn load_for_grammar(grammar: &Grammar, stats: &MorphemeStats) -> Result<Self, LoadError> {
        Self::load_against(grammar, stats, MAX_INVENTORY)
    }

    fn load_against(
        grammar: &Grammar,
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
        let inventory = Inventory::of(grammar).map_err(LoadError::Format)?;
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
        let mapper = ShapeMapper::from_shape_ids(ids);
        Ok(Self {
            content,
            id: NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            mapper,
            shape,
            loaded: Loaded {
                class_rows: counts.class_rows().count(),
                root_rows: counts.root_rows().count(),
                parsed_types: stats.totals.parsed_types,
            },
            word_counts: None,
        })
    }

    /// Attaches corpus surface-word counts loaded from a `TRNG` v2 envelope.
    pub(crate) fn with_word_counts(mut self, word_counts: Arc<SurfaceWordCounts>) -> Self {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::hash::DefaultHasher::new();
        self.content.hash(&mut hasher);
        word_counts.content_hash().hash(&mut hasher);
        self.content = hasher.finish();
        self.word_counts = Some(word_counts);
        self
    }

    /// Optional corpus surface-word counts carried in a `TRNG` v2 envelope.
    pub fn word_counts(&self) -> Option<&SurfaceWordCounts> {
        self.word_counts.as_deref()
    }

    /// How many morphemes a role is held for: the grammar's, whatever the document held.
    pub fn held(&self) -> usize {
        self.mapper.roles.len()
    }

    /// What the document said about itself.
    pub fn loaded(&self) -> Loaded {
        self.loaded
    }

    /// The loaded tables.
    pub fn shape(&self) -> &Shape {
        &self.shape
    }

    /// The shared role/class mapper for this grammar.
    pub fn mapper(&self) -> &ShapeMapper {
        &self.mapper
    }

    /// The id of this document, never 0.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Dense class id for a stem class signature key, if the grammar has it.
    pub fn class_id(&self, key: &str) -> Option<u32> {
        self.mapper.class_id(key)
    }

    /// Active added stems per class in `session`'s supplied lexicon; empty when no stems are added.
    pub fn added_roots(&self, session: &Session) -> Vec<u32> {
        self.mapper.added_roots(session)
    }

    /// `-ln` of the summed probability of a word's readings with `added` active stems per class; `None` when none can be scored.
    pub fn penalty_surprise<'a>(
        &self,
        readings: impl IntoIterator<Item = &'a pg_parse::WordAnalysis>,
        added: &[u32],
    ) -> Option<f64> {
        let owned: Vec<(Vec<ShapeRoot>, Vec<u32>)> = readings
            .into_iter()
            .filter_map(|analysis| self.mapper.reading_of(analysis))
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
        blended_penalty(
            &self.mapper,
            Some(&self.shape),
            None,
            readings,
            added,
            weights,
        )
    }
}
