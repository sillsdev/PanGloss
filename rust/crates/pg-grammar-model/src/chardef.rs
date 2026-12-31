//! Owns segment and boundary definitions, NFD representation lookup, and feature-unifiability closures.

use hashbrown::HashMap;

use crate::featsys::{FlatIndex, PhonFeatureSystem, TYPE_BOUNDARY_BITS, TYPE_SEGMENT_BITS};
use crate::nfd::nfd;
use crate::ModelError;
use pg_featstruct::flat_unifiable;
use pg_shape::CdBits;

/// Dense per-table identity of a character definition (segment or boundary).
#[derive(
    Copy, Clone, PartialEq, Eq, Hash, Debug, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct CharDefId(pub u32);

/// Whether a character definition is a phonetic segment or a morpheme-boundary marker.
///
/// Mirrors C#'s `HCFeatureSystem.Segment`/`Boundary` type symbols. Boundaries become optional
/// shape nodes at segmentation time (`pg_shape::ShapeBuilder::push_boundary`).
#[derive(Copy, Clone, PartialEq, Eq, Hash, Debug, serde::Serialize, serde::Deserialize)]
pub enum CharDefKind {
    Segment,
    Boundary,
}

/// One `FeatureValue feature="..." symbolValues="..."` inside a `SegmentDefinition`
/// (loader-internal, pre-resolution against the feature system).
#[doc(hidden)]
#[derive(Clone)]
pub struct RawFeatureValue {
    pub feature_xml_id: String,
    /// Space-separated symbol xml ids, already split.
    pub symbol_xml_ids: Vec<String>,
}

/// One `<SegmentDefinition>`/`<BoundaryDefinition>` as read off the XML (loader-internal).
#[doc(hidden)]
#[derive(Clone)]
pub struct RawCharDef {
    pub xml_id: String,
    /// The owning FieldWorks phoneme GUID, when compiled from a FieldWorks snapshot.
    pub source_guid: Option<String>,
    pub kind: CharDefKind,
    /// `<Representation>` text, in document order, unescaped but *not yet* NFD-normalized.
    pub representations: Vec<String>,
    /// Only populated for segments (`LoadCharacterDefinitionTable` never attaches a
    /// `FeatureStruct` to boundaries — `CharacterDefinitionTable.AddBoundary` always passes
    /// `fs: null`).
    pub feature_values: Vec<RawFeatureValue>,
}

/// A compiled character definition: its representations (original and NFD) and, for segments,
/// its feature lanes.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct CharDef {
    xml_id: String,
    source_guid: Option<String>,
    kind: CharDefKind,
    /// Original (as-authored) representations, document order.
    representations: Vec<String>,
    /// NFD-normalized representations, parallel to `representations`.
    representations_nfd: Vec<String>,
    /// Per-feature symbolic bits; absent values use full masks, with Type pinned to segment or boundary.
    feature_lanes: Vec<u64>,
    defaulted_feature_lanes: Vec<bool>,
    /// Features authored with every symbol, which a full-mask lane alone cannot tell from an absent feature; C# keeps them present, so `UseDefaults` must not replace them.
    explicit_full_features: Box<[u32]>,
    has_authored_features: bool,
    provisional: bool,
}

impl CharDef {
    pub fn has_authored_features(&self) -> bool {
        self.has_authored_features
    }

    pub fn is_provisional(&self) -> bool {
        self.provisional
    }

    pub fn is_featureless(&self) -> bool {
        self.kind == CharDefKind::Segment && !self.has_authored_features && !self.provisional
    }

    /// A segment whose phonological values were authored.
    pub fn is_defined(&self) -> bool {
        self.kind == CharDefKind::Segment && self.has_authored_features && !self.provisional
    }

    pub fn membership_bits(&self) -> u64 {
        if self.kind == CharDefKind::Boundary {
            crate::membership::BOUNDARY
        } else if self.provisional {
            crate::membership::PROVISIONAL
        } else if self.has_authored_features {
            crate::membership::DEFINED
        } else {
            crate::membership::FEATURELESS
        }
    }

    /// Phonological lanes followed by the independent natural-class eligibility lane.
    pub fn matching_lanes(&self) -> Vec<u64> {
        let mut lanes = self.feature_lanes.clone();
        lanes.push(self.membership_bits());
        lanes
    }

    /// A literal constraint pins phonological values without imposing natural-class eligibility.
    pub fn literal_constraint_lanes(&self) -> Vec<u64> {
        crate::membership::literal_lanes(&self.feature_lanes)
    }

    #[inline]
    pub fn source_guid(&self) -> Option<&str> {
        self.source_guid.as_deref()
    }

    #[inline]
    pub fn xml_id(&self) -> &str {
        &self.xml_id
    }

    #[inline]
    pub fn kind(&self) -> CharDefKind {
        self.kind
    }

    /// Original (as-authored) representations, document order.
    #[inline]
    pub fn representations(&self) -> &[String] {
        &self.representations
    }

    /// NFD-normalized representations, parallel to [`representations`](Self::representations).
    #[inline]
    pub fn representations_nfd(&self) -> &[String] {
        &self.representations_nfd
    }

    /// Per-`FlatIndex` symbolic-feature lanes (see the field doc for the default/override rule).
    #[inline]
    pub fn feature_lanes(&self) -> &[u64] {
        &self.feature_lanes
    }

    /// Features authored with their full symbol set, ascending.
    #[inline]
    pub fn explicit_full_features(&self) -> &[u32] {
        &self.explicit_full_features
    }

    /// Whether a lane retained its full-mask default during compilation. Explicit assignments and
    /// the compiler-pinned Type lane are not defaulted, even when their bits equal the full mask.
    pub fn feature_is_defaulted(&self, feature: FlatIndex) -> bool {
        self.defaulted_feature_lanes[feature.0 as usize]
    }
}

/// The segmentation lookup plus its longest key; `Debug` shows only the map so the Grammar dump is unchanged.
struct Lookup {
    map: HashMap<String, CharDefId>,
    max_rep_chars: usize,
}

impl serde::Serialize for Lookup {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut entries: Vec<(&str, CharDefId)> =
            self.map.iter().map(|(k, &v)| (k.as_str(), v)).collect();
        entries.sort_by_key(|(k, _)| *k);
        entries.serialize(serializer)
    }
}

impl<'de> serde::Deserialize<'de> for Lookup {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let entries = Vec::<(String, CharDefId)>::deserialize(deserializer)?;
        let mut map = HashMap::with_capacity(entries.len());
        let mut max_rep_chars = 0usize;
        for (rep, id) in entries {
            max_rep_chars = max_rep_chars.max(rep.chars().count());
            map.insert(rep, id);
        }
        Ok(Lookup { map, max_rep_chars })
    }
}

impl std::fmt::Debug for Lookup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.map.fmt(f)
    }
}

/// A later definition dropped whole because one of its representations was already claimed by an earlier one.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SkippedDuplicate {
    pub xml_id: String,
    pub kind: CharDefKind,
    /// The first NFD representation found already claimed.
    pub representation: String,
    /// `xml_id` of the earlier definition that keeps the representation.
    pub claimed_by: String,
}

/// A compiled `CharacterDefinitionTable`: the segment/boundary inventory plus the NFD
/// segmentation lookup (`nfd(representation) -> CharDefId`).
#[derive(Debug, serde::Serialize)]
pub struct CharDefTable {
    xml_id: String,
    name: Option<String>,
    type_feature: FlatIndex,
    /// ← the `PhPhonemeSet` this table was compiled from; `None` for a table loaded from HC XML.
    source_guid: Option<String>,
    defs: Vec<CharDef>,
    skipped_duplicates: Vec<SkippedDuplicate>,
    /// NFD-normalized representation -> owning char def, the exact lookup `CharacterDefinitionTable._charDefLookup` performs.
    lookup: Lookup,
    /// Static segment unifiability closure; absent for zero-feature grammars, with boundary rows empty.
    unif_closure: Option<Vec<CdBits>>,
}

impl<'de> serde::Deserialize<'de> for CharDefTable {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        struct Wire {
            xml_id: String,
            name: Option<String>,
            type_feature: FlatIndex,
            source_guid: Option<String>,
            defs: Vec<CharDef>,
            skipped_duplicates: Vec<SkippedDuplicate>,
            lookup: Lookup,
            unif_closure: Option<Vec<CdBits>>,
        }
        let wire = Wire::deserialize(deserializer)?;
        for (rep, id) in &wire.lookup.map {
            if id.0 as usize >= wire.defs.len() {
                return Err(serde::de::Error::custom(format!(
                    "CharDefTable '{}' lookup entry {rep:?} references CharDefId {} out of bounds for {} defs",
                    wire.xml_id,
                    id.0,
                    wire.defs.len()
                )));
            }
        }
        Ok(CharDefTable {
            xml_id: wire.xml_id,
            name: wire.name,
            type_feature: wire.type_feature,
            source_guid: wire.source_guid,
            defs: wire.defs,
            skipped_duplicates: wire.skipped_duplicates,
            lookup: wire.lookup,
            unif_closure: wire.unif_closure,
        })
    }
}

impl CharDefTable {
    /// Definitions skipped for a duplicate representation, in document order.
    pub fn skipped_duplicates(&self) -> &[SkippedDuplicate] {
        &self.skipped_duplicates
    }

    pub fn type_feature(&self) -> FlatIndex {
        self.type_feature
    }

    /// Marks a compiler-supplied definition without inferring provenance from its identifier.
    pub fn mark_provisional(&mut self, id: CharDefId) {
        let definition = &mut self.defs[id.0 as usize];
        assert!(
            definition.source_guid.is_none(),
            "an authored phoneme cannot become provisional"
        );
        definition.provisional = true;
    }

    #[doc(hidden)]
    pub fn from_raw(
        xml_id: String,
        name: Option<String>,
        raw_defs: Vec<RawCharDef>,
        feat_sys: &PhonFeatureSystem,
    ) -> Result<Self, ModelError> {
        let mut defs: Vec<CharDef> = Vec::with_capacity(raw_defs.len());
        let mut lookup: HashMap<String, CharDefId> = HashMap::with_capacity(raw_defs.len() * 2);
        let mut max_rep_chars = 0usize;
        let mut skipped_duplicates = Vec::new();

        for raw in raw_defs {
            let representations_nfd: Vec<String> =
                raw.representations.iter().map(|r| nfd(r)).collect();

            // A definition whose spelling is already claimed is skipped whole and recorded; the first definition wins.
            if let Some(norm) = representations_nfd.iter().find(|n| lookup.contains_key(*n)) {
                let claimed_by = defs[lookup[norm].0 as usize].xml_id.clone();
                skipped_duplicates.push(SkippedDuplicate {
                    xml_id: raw.xml_id,
                    kind: raw.kind,
                    representation: norm.clone(),
                    claimed_by,
                });
                continue;
            }

            // Every char def gets a full `feat_sys.len()`-wide lane row: segments resolve their authored `<FeatureValue>`s, boundaries author none so every lane defaults to full mask; the Type lane is then unconditionally pinned below, which never overwrites real author intent since it can never come from an authored `FeatureValue`.
            let (mut feature_lanes, mut defaulted_feature_lanes) =
                if matches!(raw.kind, CharDefKind::Segment) {
                    Self::build_feature_lanes(&raw.feature_values, feat_sys)?
                } else {
                    let lanes = (0..feat_sys.len())
                        .map(|i| feat_sys.mask(FlatIndex(i as u32)))
                        .collect();
                    (lanes, vec![true; feat_sys.len()])
                };
            let type_idx = feat_sys.type_flat().0 as usize;
            feature_lanes[type_idx] = match raw.kind {
                CharDefKind::Segment => TYPE_SEGMENT_BITS,
                CharDefKind::Boundary => TYPE_BOUNDARY_BITS,
            };
            defaulted_feature_lanes[type_idx] = false;

            let explicit_full_features: Box<[u32]> = (0..feat_sys.len())
                .filter(|&i| {
                    !defaulted_feature_lanes[i]
                        && i != type_idx
                        && feature_lanes[i] == feat_sys.mask(FlatIndex(i as u32))
                })
                .map(|i| i as u32)
                .collect();

            let id = CharDefId(defs.len() as u32);
            for norm in &representations_nfd {
                max_rep_chars = max_rep_chars.max(norm.chars().count());
                lookup.insert(norm.clone(), id);
            }
            defs.push(CharDef {
                has_authored_features: !raw.feature_values.is_empty(),
                provisional: false,
                xml_id: raw.xml_id,
                source_guid: raw.source_guid,
                kind: raw.kind,
                representations: raw.representations,
                representations_nfd,
                feature_lanes,
                defaulted_feature_lanes,
                explicit_full_features,
            });
        }

        // Precompute the static unifiability closure over segment char-defs, but only for a feature-bearing grammar: building it for a zero-authored-feature grammar would make char-def identity gating a no-op, since every segment's non-Type lanes are the same full mask and would spuriously cross-unify.
        let unif_closure = if !feat_sys.is_empty() {
            let n = defs.len();
            let mut closure: Vec<CdBits> = vec![CdBits::empty(); n];
            for i in 0..n {
                if !matches!(defs[i].kind, CharDefKind::Segment) {
                    continue;
                }
                for j in i..n {
                    if !matches!(defs[j].kind, CharDefKind::Segment) {
                        continue;
                    }
                    if flat_unifiable(&defs[i].feature_lanes, &defs[j].feature_lanes) {
                        closure[i].insert(j as u32);
                        closure[j].insert(i as u32);
                    }
                }
            }
            Some(closure)
        } else {
            None
        };

        Ok(CharDefTable {
            xml_id,
            name,
            type_feature: feat_sys.type_flat(),
            source_guid: None,
            defs,
            skipped_duplicates,
            lookup: Lookup {
                map: lookup,
                max_rep_chars,
            },
            unif_closure,
        })
    }

    fn build_feature_lanes(
        values: &[RawFeatureValue],
        feat_sys: &PhonFeatureSystem,
    ) -> Result<(Vec<u64>, Vec<bool>), ModelError> {
        // Default every lane to "uninstantiated" (all symbols allowed), matching C#'s `EnsureFlat` seeding of absent features.
        let mut lanes: Vec<u64> = (0..feat_sys.len())
            .map(|i| feat_sys.mask(FlatIndex(i as u32)))
            .collect();
        let mut defaulted = vec![true; feat_sys.len()];

        for fv in values {
            let flat = feat_sys.flat_index(&fv.feature_xml_id).ok_or_else(|| {
                ModelError::Semantic(format!(
                    "FeatureValue references unknown feature id '{}'",
                    fv.feature_xml_id
                ))
            })?;
            let mut bits: u64 = 0;
            for sym_id in &fv.symbol_xml_ids {
                let idx = feat_sys.symbol_index(flat, sym_id).ok_or_else(|| {
                    ModelError::Semantic(format!(
                        "FeatureValue references unknown symbol id '{sym_id}' on feature '{}'",
                        fv.feature_xml_id
                    ))
                })?;
                bits |= 1u64 << idx;
            }
            lanes[flat.0 as usize] = bits;
            defaulted[flat.0 as usize] = false;
        }

        Ok((lanes, defaulted))
    }

    #[inline]
    pub fn xml_id(&self) -> &str {
        &self.xml_id
    }

    #[inline]
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    pub fn with_source_guid(mut self, source_guid: Option<String>) -> Self {
        self.source_guid = source_guid;
        self
    }

    #[inline]
    pub fn source_guid(&self) -> Option<&str> {
        self.source_guid.as_deref()
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.defs.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.defs.is_empty()
    }

    #[inline]
    pub fn get(&self, id: CharDefId) -> &CharDef {
        &self.defs[id.0 as usize]
    }

    /// The segmentation lookup: NFD-normalized representation -> owning char def, exactly
    /// `CharacterDefinitionTable.TryGetValue` (representations are normalized before matching).
    pub fn lookup_nfd(&self, nfd_rep: &str) -> Option<CharDefId> {
        self.lookup.map.get(nfd_rep).copied()
    }

    /// The most `char`s any NFD representation in the segmentation lookup has; no longer candidate can match.
    #[inline]
    pub fn max_rep_chars(&self) -> usize {
        self.lookup.max_rep_chars
    }

    /// Iterates character definitions in table order.
    pub fn iter(&self) -> impl Iterator<Item = (CharDefId, &CharDef)> {
        self.defs
            .iter()
            .enumerate()
            .map(|(i, d)| (CharDefId(i as u32), d))
    }

    /// Unicode scalars that occur in this table's NFD segmentation representations.
    pub fn orthographic_characters(&self) -> impl Iterator<Item = char> + '_ {
        self.defs
            .iter()
            .flat_map(|definition| definition.representations_nfd.iter())
            .flat_map(|representation| representation.chars())
    }

    /// The static unifiability closure of `cd`.
    /// `O(1)`. `None` when the closure is disabled (zero-feature grammar) or `cd` names a
    /// boundary (boundaries stay identity-gated in every grammar, mirroring C#'s `StrRep`-always
    /// regime for `AddBoundary`).
    #[inline]
    pub fn unifiable_cds(&self, cd: CharDefId) -> Option<&CdBits> {
        let closure = self.unif_closure.as_ref()?;
        if !matches!(self.defs[cd.0 as usize].kind, CharDefKind::Segment) {
            return None;
        }
        Some(&closure[cd.0 as usize])
    }

    /// The full per-cd closure rows, indexed by `CharDefId`, `None` when disabled. Threaded
    /// through `pg_parse::root_trie::RootAllomorphTrie::search_segs_opt`, whose edges are
    /// already known to be `Segment`-kind (the trie's own `Segment`-only filter), so the direct
    /// row lookup there doesn't need `Self::unifiable_cds`'s per-call boundary re-check.
    #[inline]
    pub fn unif_closure_rows(&self) -> Option<&[CdBits]> {
        self.unif_closure.as_deref()
    }
}

#[cfg(test)]
mod tests;
