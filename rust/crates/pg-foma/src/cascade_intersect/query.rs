//! A named query over marked objects, resolved to what the marked screen counts.
//!
//! A query is a list of objects, each a `kind` and an `id` (docs/formats/screen.md, "Queries").
//! For a FieldWorks grammar the id is a FieldWorks GUID resolved through the source GUIDs the
//! compiler keeps (`LexEntryDef.source_guid`, `MorphemeInfo.source_msa_guid` and
//! `source_infl_type_guid`, `CompoundingRuleDef.source_guid`), never through the engine's own keys;
//! an object with no source GUID (HC XML) is addressed by its authored id. One GUID marks every
//! object it names. One function decides what an id means, so the command and the tests cannot drift.

pub mod env_gate;
#[cfg(test)]
pub(super) mod follow;
#[cfg(not(test))]
mod follow;
mod reach;

use pg_cascade::PhonologyLayer;
use pg_cascade::{MarkSpec, Tag};
use pg_grammar::model::{Grammar, MorphRuleDef, PhonRuleDef};
use pg_snapshot::FwClass;
use rustc_hash::{FxHashMap, FxHashSet};

use super::head_class::HeadClasses;

/// Why a rule that exists has no marked layer; the code every word of the query then carries.
pub const PHONOLOGY_NOT_MODELLED: &str = "construct.phonology-rule-not-modelled";

/// A deleting rule beside partial rules: HermitCrab keeps the deleted material for the partial rule to re-spell, so "the rule changed the word" is not a fact about the surface pairs.
pub const PHONOLOGY_DELETED_MATERIAL: &str = "construct.phonology-deletion-with-partial-rules";

fn deletes(rule: &PhonRuleDef) -> bool {
    match rule {
        PhonRuleDef::Rewrite(r) => r
            .subrules
            .iter()
            .any(|s| s.rhs.nodes.len() < r.lhs.nodes.len()),
        PhonRuleDef::Metathesis(_) => false,
    }
}

/// A deleting rule beside partial rules breaks the per-layer tape premise (#728) for every later layer too.
pub fn deletes_with_partial_rules(g: &Grammar) -> bool {
    g.prules.iter().any(deletes) && has_partial_rules(g)
}

fn has_partial_rules(g: &Grammar) -> bool {
    g.mrules
        .iter()
        .any(|r| matches!(r, MorphRuleDef::AffixProcess(a) if a.is_partial()))
        || g.entries.iter().any(|e| e.is_partial())
}

/// The kinds a query object may name; every other kind is `mark.unknown-kind`.
pub const KIND_ROOT: &str = "root";
pub const KIND_AFFIX: &str = "affix";
pub const KIND_COMPOUND_RULE: &str = "compound-rule";
pub const KIND_COMPOUND_DEFAULT: &str = "compound-default";
pub const KIND_PHON_RULE: &str = "phon-rule";
pub const KIND_NATURAL_CLASS: &str = "natural-class";
pub const KIND_ENVIRONMENT: &str = "environment";
pub const KIND_FEATURE: &str = "feature";
pub const KIND_TEMPLATE: &str = "template";
pub const KIND_SLOT: &str = "slot";
pub const KIND_CATEGORY: &str = "category";
pub const KIND_PART_OF_SPEECH: &str = "part-of-speech";

/// Names of the two synthesised default compounding rules (`compile/compounding.rs`).
const DEFAULT_COMPOUNDING: [&str; 2] = [
    "Default Left Head Compounding",
    "Default Right Head Compounding",
];

pub const UNKNOWN_ID: &str = "mark.unknown-id";
pub const UNKNOWN_KIND: &str = "mark.unknown-kind";
pub const KIND_MISMATCH: &str = "mark.kind-mismatch";
pub const UNEXPECTED_ID: &str = "mark.unexpected-id";
pub const REFERENCE_UNRESOLVED: &str = "mark.reference-unresolved";
const UNFOLLOWABLE_ALPHABET: &str = "mark.unfollowable.alphabet";
const UNFOLLOWABLE_CATEGORY: &str = "mark.unfollowable.category";
const UNFOLLOWABLE_NON_HEAD: &str = "mark.unfollowable.non-head-restriction";
const UNFOLLOWABLE_CATEGORY_TRACK: &str = "mark.unfollowable.category-track";
const UNFOLLOWABLE_TEMPLATE: &str = "mark.unfollowable.template-structure";

fn unfollowable_code(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "stratum" => "mark.unfollowable.stratum",
        "character-table" | "phoneme" => "mark.unfollowable.alphabet",
        _ => return None,
    })
}

/// Whether `kind` is a kind the file may name without being `mark.unknown-kind`.
pub fn kind_is_known(kind: &str) -> bool {
    matches!(
        kind,
        KIND_ROOT
            | KIND_AFFIX
            | KIND_COMPOUND_RULE
            | KIND_COMPOUND_DEFAULT
            | KIND_PHON_RULE
            | KIND_NATURAL_CLASS
            | KIND_ENVIRONMENT
            | KIND_FEATURE
            | KIND_TEMPLATE
            | KIND_SLOT
            | KIND_CATEGORY
            | KIND_PART_OF_SPEECH
    ) || unfollowable_code(kind).is_some()
}

/// Whether a known kind needs an `id`.
pub fn kind_needs_id(kind: &str) -> bool {
    matches!(
        kind,
        KIND_ROOT
            | KIND_AFFIX
            | KIND_COMPOUND_RULE
            | KIND_PHON_RULE
            | KIND_NATURAL_CLASS
            | KIND_ENVIRONMENT
            | KIND_FEATURE
            | KIND_TEMPLATE
            | KIND_SLOT
            | KIND_CATEGORY
            | KIND_PART_OF_SPEECH
    )
}

/// One object a query marks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QueryObject {
    pub kind: String,
    pub id: Option<String>,
    /// Set for an object the caller added or deleted: an id the grammar lacks then marks nothing.
    pub may_be_absent: bool,
}

/// One query as authored: the objects are ORed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QuerySpec {
    pub name: String,
    pub objects: Vec<QueryObject>,
}

/// What one object came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemberStatus {
    Followed,
    Absent,
    Refused,
}

impl MemberStatus {
    pub fn label(self) -> &'static str {
        match self {
            MemberStatus::Followed => "followed",
            MemberStatus::Absent => "absent",
            MemberStatus::Refused => "refused",
        }
    }
}

/// One object's outcome: `matched` counts the entries and rules its id resolved to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemberReport {
    pub kind: String,
    pub id: Option<String>,
    pub status: MemberStatus,
    pub code: Option<&'static str>,
    pub matched: usize,
}

/// What a followed query marks, for the summary.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Expands {
    pub roots: usize,
    pub rules: usize,
    pub phon_rules: usize,
}

/// One active supplied root realization's syntactic, MPR, and stratum metadata (#1582).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SuppliedRealization {
    pub stratum: u32,
    pub syn_fs: pg_featstruct::FeatureStruct,
    pub mpr: pg_grammar::model::MprSet,
}

/// How one supplied lexicon entry (`pgl_...`) maps into query resolution (#1582).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SuppliedQueryState {
    /// Active supplied root(s) tagged with `tag` in the overlay layer `S`.
    Active {
        tag: Tag,
        /// Official grammar entry key overridden by this entry, if any.
        overrides_official_id: Option<String>,
        realizations: Vec<SuppliedRealization>,
    },
    /// Superseded by an official grammar entry; delegates to that official entry's marks.
    Superseded { official_entry_id: String },
    /// Inactive supplied entry: recognized (not `mark.unknown-id`) with `MemberStatus::Absent`.
    Inactive,
}

/// Borrowed metadata for one supplied lexicon entry (`pgl_...`) passed to [`resolve_with_supplied`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SuppliedQueryEntry {
    pub id: String,
    pub state: SuppliedQueryState,
}

/// Planted defects for mutation tests of [`resolve_with_supplied_fault`].
#[doc(hidden)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ResolveFault {
    #[default]
    None,
    /// Re-enable `narrow_null_rules` even when active supplied entries exist.
    NarrowNullRulesWithSupplied,
    /// Drop active supplied-override tags when resolving an official root GUID.
    DropOverrideTag,
}

fn has_active_supplied(supplied: &[SuppliedQueryEntry]) -> bool {
    supplied
        .iter()
        .any(|e| matches!(e.state, SuppliedQueryState::Active { .. }))
}

fn supplied_override_tags(
    supplied: &[SuppliedQueryEntry],
    official_id: &str,
    fault: ResolveFault,
) -> Vec<Tag> {
    if fault == ResolveFault::DropOverrideTag {
        return Vec::new();
    }
    supplied
        .iter()
        .filter_map(|e| match &e.state {
            SuppliedQueryState::Active {
                tag,
                overrides_official_id: Some(off),
                ..
            } if off.eq_ignore_ascii_case(official_id) => Some(*tag),
            _ => None,
        })
        .collect()
}

/// A query ready for the marked screen. A query is `Refused` when any member is, `Absent` when
/// every member is, and `Followed` otherwise (then `mark` is the union of the followed members).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedQuery {
    pub mark: MarkSpec,
    pub status: MemberStatus,
    /// The first refused member's code.
    pub code: Option<&'static str>,
    pub members: Vec<MemberReport>,
    pub expands: Expands,
    /// Set when a member cannot be marked at run time: every word is then undecided with this code.
    pub undecided: Option<&'static str>,
    /// Set when a followed environment query may answer `no` for a word with no witness for any of its surface environments (#839).
    pub env_gate: Option<env_gate::EnvGate>,
    /// Why an environment query that was followed cannot use the gate.
    pub env_gate_wide: Option<&'static str>,
    /// Set when the query marks compounding rules and some roots cannot head any of them (#832).
    pub head: Option<HeadSplit>,
    /// Set when a followed mixed query (`E ∪ O`) splits narrowed environments (`E`) from its other members (`O`) (#839).
    pub env_split: Option<EnvSplit>,
}

/// A followed mixed query (`E ∪ O`) split into its surface-gated environments (`E`) and its non-environment members (`O`) (#839).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnvSplit {
    /// The environment members' marks, run on words passing `env_gate`.
    pub env: MarkSpec,
    /// The non-environment members' marks (the union of `head.compound` and `head.other` when `head` is `Some`), run on all words.
    pub other: MarkSpec,
}

/// A followed query split in two: its compounding rules, marked in a stack whose `Lex` holds only the
/// roots that can head one of them, and everything else, marked on the full stack. A word is `maybe`
/// if either says `maybe`, `no` only if both say `no`, and otherwise `undecided`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeadSplit {
    /// The compounding rules' tags, run on the restricted stack.
    pub compound: MarkSpec,
    /// The rest of the query, run on the full stack; `None` when the query marks only compounding rules.
    pub other: Option<MarkSpec>,
    /// The roots kept in `Lex`, by entry index.
    pub keep: Vec<bool>,
    pub excluded: usize,
    /// Starts whose closure passed the cap and admit every rule.
    pub cap_fallbacks: usize,
}

fn entry_key(e: &pg_grammar::model::LexEntryDef) -> &str {
    e.source_guid.as_deref().unwrap_or(&e.authored_id)
}

fn is_stem(g: &Grammar, m: u32) -> bool {
    g.morphemes[m as usize].source_msa_class == Some(FwClass::MoStemMsa)
}

/// A variant's own copy shares its main entry's MSA; marking the variant must not mark the main entry.
fn is_variant_copy(g: &Grammar, m: u32) -> bool {
    g.morphemes[m as usize]
        .owner
        .as_ref()
        .is_some_and(|o| o.keys_by_infl_type)
}

fn has_source_guid(g: &Grammar, m: u32) -> bool {
    let info = &g.morphemes[m as usize];
    info.source_msa_guid.is_some() || info.source_infl_type_guid.is_some() || info.owner.is_some()
}

fn is_default_compounding(c: &pg_grammar::model::CompoundingRuleDef) -> bool {
    c.source_guid.is_none() && DEFAULT_COMPOUNDING.contains(&c.xml_id.as_str())
}

fn compound_key_matches(c: &pg_grammar::model::CompoundingRuleDef, id: &str) -> bool {
    match &c.source_guid {
        Some(guid) => guid == id,
        None => !is_default_compounding(c) && c.xml_id == id,
    }
}

fn phon_key(rule: &PhonRuleDef) -> &str {
    match rule {
        PhonRuleDef::Rewrite(r) => &r.xml_id,
        PhonRuleDef::Metathesis(m) => &m.xml_id,
    }
}

/// The stem entries and every rule the entry owns (clitic and affix MSAs) a root id names, with variant copies sharing its stem MSAs.
fn root_marks(g: &Grammar, id: &str) -> (Vec<u32>, Vec<u32>) {
    let mut msas: Vec<&str> = Vec::new();
    let mut direct: Vec<u32> = Vec::new();
    for (i, e) in g.entries.iter().enumerate() {
        if entry_key(e) == id {
            direct.push(i as u32);
        }
    }
    for &i in &direct {
        let m = g.entries[i as usize].morpheme.0;
        if let Some(msa) = g.morphemes[m as usize].source_msa_guid.as_deref() {
            if is_stem(g, m) && !is_variant_copy(g, m) {
                msas.push(msa);
            }
        }
    }
    for (m, info) in g.morphemes.iter().enumerate() {
        if info.owner.as_ref().is_some_and(|o| o.entry_guid == id)
            && is_stem(g, m as u32)
            && !is_variant_copy(g, m as u32)
        {
            if let Some(msa) = info.source_msa_guid.as_deref() {
                msas.push(msa);
            }
        }
    }
    for (entry, msa) in g.sense_msas.values() {
        if entry == id {
            msas.push(msa);
            msas.push(g.representative_msa(msa));
        }
    }
    let mut out = direct;
    for (i, e) in g.entries.iter().enumerate() {
        let m = e.morpheme.0;
        let copy = is_stem(g, m)
            && g.morphemes[m as usize]
                .source_msa_guid
                .as_deref()
                .is_some_and(|msa| msas.contains(&msa));
        if copy && !out.contains(&(i as u32)) {
            out.push(i as u32);
        }
    }
    // Clitic entries and their variants are also loaded as affix-process rules built from the stem MSA.
    let mut rules = Vec::new();
    for (i, r) in g.mrules.iter().enumerate() {
        let Some(m) = r.morpheme() else { continue };
        let info = &g.morphemes[m.0 as usize];
        let owned = info.owner.as_ref().is_some_and(|o| o.entry_guid == id);
        let shared = is_stem(g, m.0)
            && info
                .source_msa_guid
                .as_deref()
                .is_some_and(|msa| msas.contains(&msa));
        if owned || shared {
            rules.push(i as u32);
        }
    }
    (out, rules)
}

/// Pre-indexed lookup tables for repeated `root` resolution within one query spec.
struct RootIndex<'a> {
    entries_by_key: FxHashMap<&'a str, Vec<u32>>,
    stem_msas_by_owner: FxHashMap<&'a str, Vec<&'a str>>,
    sense_msas_by_entry: FxHashMap<&'a str, Vec<&'a str>>,
    stem_entries_by_msa: FxHashMap<&'a str, Vec<u32>>,
    rules_by_owner: FxHashMap<&'a str, Vec<u32>>,
    stem_rules_by_msa: FxHashMap<&'a str, Vec<u32>>,
}

impl<'a> RootIndex<'a> {
    fn build(g: &'a Grammar) -> Self {
        let mut entries_by_key: FxHashMap<&'a str, Vec<u32>> = FxHashMap::default();
        let mut stem_entries_by_msa: FxHashMap<&'a str, Vec<u32>> = FxHashMap::default();
        for (i, e) in g.entries.iter().enumerate() {
            let ei = i as u32;
            entries_by_key.entry(entry_key(e)).or_default().push(ei);
            let m = e.morpheme.0;
            if is_stem(g, m) {
                if let Some(msa) = g.morphemes[m as usize].source_msa_guid.as_deref() {
                    stem_entries_by_msa.entry(msa).or_default().push(ei);
                }
            }
        }
        let mut stem_msas_by_owner: FxHashMap<&'a str, Vec<&'a str>> = FxHashMap::default();
        for (m, info) in g.morphemes.iter().enumerate() {
            let m = m as u32;
            if is_stem(g, m) && !is_variant_copy(g, m) {
                if let (Some(owner), Some(msa)) =
                    (info.owner.as_ref(), info.source_msa_guid.as_deref())
                {
                    stem_msas_by_owner
                        .entry(owner.entry_guid.as_str())
                        .or_default()
                        .push(msa);
                }
            }
        }
        let mut sense_msas_by_entry: FxHashMap<&'a str, Vec<&'a str>> = FxHashMap::default();
        for (entry, msa) in g.sense_msas.values() {
            let slot = sense_msas_by_entry.entry(entry.as_str()).or_default();
            slot.push(msa.as_str());
            slot.push(g.representative_msa(msa.as_str()));
        }
        let mut rules_by_owner: FxHashMap<&'a str, Vec<u32>> = FxHashMap::default();
        let mut stem_rules_by_msa: FxHashMap<&'a str, Vec<u32>> = FxHashMap::default();
        for (i, r) in g.mrules.iter().enumerate() {
            let Some(m) = r.morpheme() else { continue };
            let ri = i as u32;
            let info = &g.morphemes[m.0 as usize];
            if let Some(owner) = info.owner.as_ref() {
                rules_by_owner
                    .entry(owner.entry_guid.as_str())
                    .or_default()
                    .push(ri);
            }
            if is_stem(g, m.0) {
                if let Some(msa) = info.source_msa_guid.as_deref() {
                    stem_rules_by_msa.entry(msa).or_default().push(ri);
                }
            }
        }
        Self {
            entries_by_key,
            stem_msas_by_owner,
            sense_msas_by_entry,
            stem_entries_by_msa,
            rules_by_owner,
            stem_rules_by_msa,
        }
    }

    fn marks(&self, g: &'a Grammar, id: &str) -> (Vec<u32>, Vec<u32>) {
        let mut out: Vec<u32> = self.entries_by_key.get(id).cloned().unwrap_or_default();
        let direct_len = out.len();
        let mut msas: Vec<&'a str> = Vec::new();
        for &i in &out {
            let m = g.entries[i as usize].morpheme.0;
            if is_stem(g, m) && !is_variant_copy(g, m) {
                if let Some(msa) = g.morphemes[m as usize].source_msa_guid.as_deref() {
                    msas.push(msa);
                }
            }
        }
        if let Some(owned) = self.stem_msas_by_owner.get(id) {
            msas.extend(owned.iter().copied());
        }
        if let Some(senses) = self.sense_msas_by_entry.get(id) {
            msas.extend(senses.iter().copied());
        }
        msas.sort_unstable();
        msas.dedup();
        if !msas.is_empty() {
            let direct_set: Option<FxHashSet<u32>> =
                (direct_len > 8).then(|| out[..direct_len].iter().copied().collect());
            let mut copies: Vec<u32> = Vec::new();
            for &msa in &msas {
                if let Some(es) = self.stem_entries_by_msa.get(msa) {
                    for &ei in es {
                        let seen = match &direct_set {
                            Some(set) => set.contains(&ei),
                            None => out[..direct_len].contains(&ei),
                        };
                        if !seen {
                            copies.push(ei);
                        }
                    }
                }
            }
            copies.sort_unstable();
            copies.dedup();
            out.extend(copies);
        }
        let mut rules: Vec<u32> = self.rules_by_owner.get(id).cloned().unwrap_or_default();
        for &msa in &msas {
            if let Some(rs) = self.stem_rules_by_msa.get(msa) {
                rules.extend(rs.iter().copied());
            }
        }
        rules.sort_unstable();
        rules.dedup();
        (out, rules)
    }
}

/// Pre-indexed lookup tables for repeated `affix` resolution within one query spec.
struct AffixIndex<'a> {
    by_rep_msa: FxHashMap<&'a str, Vec<u32>>,
    by_infl_type: FxHashMap<&'a str, Vec<u32>>,
    by_xml_key: FxHashMap<&'a str, Vec<u32>>,
    entries_by_morpheme: FxHashMap<u32, Vec<u32>>,
    rules_by_morpheme: FxHashMap<u32, Vec<u32>>,
}

impl<'a> AffixIndex<'a> {
    fn build(g: &'a Grammar) -> Self {
        let mut rules_by_morpheme: FxHashMap<u32, Vec<u32>> = FxHashMap::default();
        for (i, r) in g.mrules.iter().enumerate() {
            if let Some(m) = r.morpheme() {
                rules_by_morpheme.entry(m.0).or_default().push(i as u32);
            }
        }
        let mut entries_by_morpheme: FxHashMap<u32, Vec<u32>> = FxHashMap::default();
        for (i, e) in g.entries.iter().enumerate() {
            entries_by_morpheme
                .entry(e.morpheme.0)
                .or_default()
                .push(i as u32);
        }
        let mut by_rep_msa: FxHashMap<&'a str, Vec<u32>> = FxHashMap::default();
        let mut by_infl_type: FxHashMap<&'a str, Vec<u32>> = FxHashMap::default();
        let mut by_xml_key: FxHashMap<&'a str, Vec<u32>> = FxHashMap::default();
        for (m, info) in g.morphemes.iter().enumerate() {
            let m = m as u32;
            if !is_stem(g, m) {
                if let Some(s) = info.source_msa_guid.as_deref() {
                    by_rep_msa
                        .entry(g.representative_msa(s))
                        .or_default()
                        .push(m);
                }
            }
            if let Some(t) = info.source_infl_type_guid.as_deref() {
                by_infl_type.entry(t).or_default().push(m);
            }
            if !has_source_guid(g, m) && rules_by_morpheme.contains_key(&m) {
                by_xml_key.entry(info.xml_key.as_str()).or_default().push(m);
            }
        }
        Self {
            by_rep_msa,
            by_infl_type,
            by_xml_key,
            entries_by_morpheme,
            rules_by_morpheme,
        }
    }

    fn marks(&self, g: &'a Grammar, id: &str) -> (Vec<u32>, Vec<u32>) {
        let rep = g.representative_msa(id);
        let mut ms: Vec<u32> = Vec::new();
        if let Some(v) = self.by_rep_msa.get(rep) {
            ms.extend(v.iter().copied());
        }
        if let Some(v) = self.by_infl_type.get(id) {
            ms.extend(v.iter().copied());
        }
        if let Some(v) = self.by_xml_key.get(id) {
            ms.extend(v.iter().copied());
        }
        ms.sort_unstable();
        ms.dedup();
        let mut entries: Vec<u32> = Vec::new();
        let mut rules: Vec<u32> = Vec::new();
        for m in ms {
            if let Some(rs) = self.rules_by_morpheme.get(&m) {
                rules.extend(rs.iter().copied());
            }
            if let Some(es) = self.entries_by_morpheme.get(&m) {
                entries.extend(es.iter().copied());
            }
        }
        rules.sort_unstable();
        rules.dedup();
        entries.sort_unstable();
        entries.dedup();
        (entries, rules)
    }
}

/// Pre-indexed lookup tables for repeated supplied-root checks within one query spec.
struct SuppliedIndex<'a> {
    by_id: FxHashMap<&'a str, &'a SuppliedQueryEntry>,
    overrides_by_official: FxHashMap<String, Vec<Tag>>,
}

impl<'a> SuppliedIndex<'a> {
    fn build(supplied: &'a [SuppliedQueryEntry]) -> Self {
        let mut by_id: FxHashMap<&'a str, &'a SuppliedQueryEntry> = FxHashMap::default();
        let mut overrides_by_official: FxHashMap<String, Vec<Tag>> = FxHashMap::default();
        for entry in supplied {
            by_id.entry(entry.id.as_str()).or_insert(entry);
            if let SuppliedQueryState::Active {
                tag,
                overrides_official_id: Some(off),
                ..
            } = &entry.state
            {
                overrides_by_official
                    .entry(off.to_ascii_lowercase())
                    .or_default()
                    .push(*tag);
            }
        }
        Self {
            by_id,
            overrides_by_official,
        }
    }

    fn override_tags(&self, official_id: &str, fault: ResolveFault) -> Vec<Tag> {
        if fault == ResolveFault::DropOverrideTag || self.overrides_by_official.is_empty() {
            return Vec::new();
        }
        self.overrides_by_official
            .get(&official_id.to_ascii_lowercase())
            .cloned()
            .unwrap_or_default()
    }
}

/// Morphemes an affix id names: by MSA GUID, by inflection-type GUID, or by authored key.
fn affix_morphemes(g: &Grammar, id: &str) -> Vec<u32> {
    let rep = g.representative_msa(id);
    let mut out = Vec::new();
    for (m, info) in g.morphemes.iter().enumerate() {
        let m = m as u32;
        let by_msa = info
            .source_msa_guid
            .as_deref()
            .is_some_and(|s| s == id || g.representative_msa(s) == rep)
            && !is_stem(g, m);
        let by_type = info.source_infl_type_guid.as_deref() == Some(id);
        let by_key = !has_source_guid(g, m)
            && info.xml_key == id
            && g.mrules
                .iter()
                .any(|r| r.morpheme().is_some_and(|x| x.0 == m));
        if by_msa || by_type || by_key {
            out.push(m);
        }
    }
    out
}

fn any_other_family(g: &Grammar, id: &str, skip: &str, supplied: &[SuppliedQueryEntry]) -> bool {
    let rep = g.representative_msa(id);
    // For a `root` object that matched nothing, an entry GUID that owns morphemes owns affixes: another family.
    let roots = (skip != KIND_ROOT
        && (g.entries.iter().any(|e| entry_key(e) == id)
            || g.sense_msas.values().any(|(entry, _)| entry == id)
            || supplied.iter().any(|e| e.id == id)))
        || g.morphemes
            .iter()
            .any(|m| m.owner.as_ref().is_some_and(|o| o.entry_guid == id));
    // For an `affix` object that matched nothing, a morpheme with this MSA GUID is a stem MSA: another family.
    let affix = !affix_morphemes(g, id).is_empty()
        || g.morphemes
            .iter()
            .any(|m| m.source_msa_guid.as_deref() == Some(rep));
    let compound = skip != KIND_COMPOUND_RULE
        && g.mrules
            .iter()
            .any(|r| matches!(r, MorphRuleDef::Compounding(c) if compound_key_matches(c, id)));
    let phon = skip != KIND_PHON_RULE && g.prules.iter().any(|r| phon_key(r) == id);
    let templates = skip != KIND_TEMPLATE
        && g.templates
            .iter()
            .any(|t| t.source_guid.as_deref() == Some(id));
    let slots = skip != KIND_SLOT
        && g.templates
            .iter()
            .any(|t| t.slots.iter().any(|s| s.source_guid.as_deref() == Some(id)));
    let categories =
        !matches!(skip, KIND_CATEGORY | KIND_PART_OF_SPEECH) && reach::pos_matches(g, id) > 0;
    roots
        || affix
        || compound
        || phon
        || templates
        || slots
        || categories
        || any_reference_kind(g, id, skip)
}

/// What a reference kind reaches (or why it cannot be followed), and how many source objects the id named.
fn follow_reference(
    g: &Grammar,
    kind: &str,
    id: &str,
    classes: &std::cell::OnceCell<HeadClasses>,
    supplied: &[SuppliedQueryEntry],
) -> Result<(follow::Referrers, Vec<Tag>, usize), &'static str> {
    use follow::FeatureKind;
    if follow::references_may_be_lost(g) {
        return Err(REFERENCE_UNRESOLVED);
    }
    let mut supplied_tags = Vec::new();
    let (referrers, matched) = match kind {
        KIND_NATURAL_CLASS => {
            // Environment tokens and affix patterns resolve a class by its name, the first of equal names winning: with a shared name an edit can move a reference to a class that was not queried.
            if follow::class_names_collide(g) {
                return Err(REFERENCE_UNRESOLVED);
            }
            let classes: Vec<u32> = g
                .natural_classes
                .iter()
                .enumerate()
                .filter(|(_, c)| c.xml_id == id)
                .map(|(i, _)| i as u32)
                .collect();
            if classes.is_empty() {
                return Ok((follow::Referrers::default(), supplied_tags, 0));
            }
            (follow::class_referrers(g, &classes), classes.len())
        }
        KIND_ENVIRONMENT => {
            if g.unplaced_environments.contains(id) {
                return Err(REFERENCE_UNRESOLVED);
            }
            follow::environment_referrers(g, id)
        }
        _ => match follow::feature_kind(g, id) {
            None => return Ok((follow::Referrers::default(), supplied_tags, 0)),
            Some(FeatureKind::Phonological) => return Err(UNFOLLOWABLE_ALPHABET),
            Some(FeatureKind::Category) => return Err(UNFOLLOWABLE_CATEGORY),
            Some(FeatureKind::Defaulted) => return Err(REFERENCE_UNRESOLVED),
            Some(FeatureKind::Mpr(bit)) => {
                for entry in supplied {
                    if let SuppliedQueryState::Active {
                        tag, realizations, ..
                    } = &entry.state
                    {
                        if realizations.iter().any(|r| r.mpr.contains(bit)) {
                            supplied_tags.push(*tag);
                        }
                    }
                }
                (follow::mpr_referrers(g, bit), 1)
            }
            Some(FeatureKind::Syntactic(feat)) => {
                if follow::non_head_names(g, feat) {
                    return Err(UNFOLLOWABLE_NON_HEAD);
                }
                // A feature a requirement checks decides which roots head a compound rule; where the head restriction drops roots, deleting it widens the head classes unseen by the Baseline.
                if follow::gate_names(g, feat)
                    && classes
                        .get_or_init(|| HeadClasses::build(g))
                        .excludes_roots()
                {
                    return Err(UNFOLLOWABLE_CATEGORY_TRACK);
                }
                for entry in supplied {
                    if let SuppliedQueryState::Active {
                        tag, realizations, ..
                    } = &entry.state
                    {
                        if realizations
                            .iter()
                            .any(|r| follow::mentions(&r.syn_fs, feat))
                        {
                            supplied_tags.push(*tag);
                        }
                    }
                }
                (follow::syntactic_referrers(g, feat), 1)
            }
        },
    };
    if referrers.template {
        return Err(UNFOLLOWABLE_TEMPLATE);
    }
    Ok((referrers, supplied_tags, matched))
}

fn any_reference_kind(g: &Grammar, id: &str, skip: &str) -> bool {
    (skip != KIND_NATURAL_CLASS && g.natural_classes.iter().any(|c| c.xml_id == id))
        || (skip != KIND_ENVIRONMENT
            && (g.unplaced_environments.contains(id) || follow::environment_referrers(g, id).1 > 0))
        || (skip != KIND_FEATURE && follow::feature_kind(g, id).is_some())
}

fn report(
    object: &QueryObject,
    status: MemberStatus,
    code: Option<&'static str>,
    matched: usize,
) -> MemberReport {
    MemberReport {
        kind: object.kind.clone(),
        id: object.id.clone(),
        status,
        code,
        matched,
    }
}

fn mark_is_empty(mark: &MarkSpec) -> bool {
    mark.tags.is_empty() && !mark.any_nonhead && mark.changed_layers.is_empty()
}

fn mark_is_subset(sub: &MarkSpec, sup: &MarkSpec) -> bool {
    (!sub.any_nonhead || sup.any_nonhead)
        && sub.tags.iter().all(|t| {
            sup.tags.contains(t)
                || (sup.any_nonhead && matches!(t.kind(), Ok(pg_cascade::TagKind::NonHead(_))))
        })
        && sub
            .changed_layers
            .iter()
            .all(|l| sup.changed_layers.contains(l))
}

fn union_marks(a: &MarkSpec, b: &MarkSpec) -> MarkSpec {
    let mut out = a.clone();
    out.tags.extend(b.tags.iter().copied());
    out.any_nonhead |= b.any_nonhead;
    out.changed_layers.extend(b.changed_layers.iter().copied());
    out.changed_layers.sort_unstable();
    out.changed_layers.dedup();
    out
}

/// Resolves `spec` against the grammar and the phonology layers its cascade placed.
pub fn resolve(g: &Grammar, phonology: &[PhonologyLayer], spec: &QuerySpec) -> ResolvedQuery {
    resolve_with_supplied(g, phonology, spec, &[])
}

/// Like [`resolve`], also resolving `pgl_...` supplied-root IDs and checking supplied roots directly (#1582).
pub fn resolve_with_supplied(
    g: &Grammar,
    phonology: &[PhonologyLayer],
    spec: &QuerySpec,
    supplied: &[SuppliedQueryEntry],
) -> ResolvedQuery {
    resolve_with_supplied_fault(g, phonology, spec, supplied, ResolveFault::None)
}

/// Like [`resolve_with_supplied`] with a planted defect for mutation tests.
#[doc(hidden)]
pub fn resolve_with_supplied_fault(
    g: &Grammar,
    phonology: &[PhonologyLayer],
    spec: &QuerySpec,
    supplied: &[SuppliedQueryEntry],
    fault: ResolveFault,
) -> ResolvedQuery {
    // Built at most once per resolve, by whichever of the feature refusal or the head split needs it first.
    let classes = std::cell::OnceCell::new();
    let has_env = spec.objects.iter().any(|o| o.kind == KIND_ENVIRONMENT);
    let has_other = spec.objects.iter().any(|o| o.kind != KIND_ENVIRONMENT);
    let combined = resolve_inner(g, phonology, spec, &classes, supplied, fault);
    if !(has_env && has_other)
        || combined.status != MemberStatus::Followed
        || combined.undecided.is_some()
    {
        return combined;
    }
    let spec_e = QuerySpec {
        name: spec.name.clone(),
        objects: spec
            .objects
            .iter()
            .filter(|o| o.kind == KIND_ENVIRONMENT)
            .cloned()
            .collect(),
    };
    let spec_o = QuerySpec {
        name: spec.name.clone(),
        objects: spec
            .objects
            .iter()
            .filter(|o| o.kind != KIND_ENVIRONMENT)
            .cloned()
            .collect(),
    };
    let res_e = resolve_inner(g, phonology, &spec_e, &classes, supplied, fault);
    let res_o = resolve_inner(g, phonology, &spec_o, &classes, supplied, fault);
    if res_o.status != MemberStatus::Followed || mark_is_empty(&res_o.mark) {
        return ResolvedQuery {
            mark: res_e.mark,
            status: combined.status,
            code: combined.code,
            members: combined.members,
            expands: combined.expands,
            undecided: combined.undecided,
            env_gate: res_e.env_gate,
            env_gate_wide: res_e.env_gate_wide,
            head: res_e.head,
            env_split: None,
        };
    }
    if let Some(gate) = res_e.env_gate {
        if !mark_is_subset(&res_e.mark, &res_o.mark) {
            let mark = union_marks(&res_e.mark, &res_o.mark);
            return ResolvedQuery {
                mark,
                status: combined.status,
                code: combined.code,
                members: combined.members,
                expands: combined.expands,
                undecided: combined.undecided,
                env_gate: Some(gate),
                env_gate_wide: None,
                head: res_o.head,
                env_split: Some(EnvSplit {
                    env: res_e.mark,
                    other: res_o.mark,
                }),
            };
        }
    }
    combined
}

fn supplied_template_tags(g: &Grammar, tis: &[usize], supplied: &[SuppliedQueryEntry]) -> Vec<Tag> {
    let mut tags = Vec::new();
    for &ti in tis {
        let Some(max_si) = g
            .strata
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                s.templates
                    .contains(&pg_grammar::model::TemplateId(ti as u32))
            })
            .map(|(si, _)| si)
            .max()
        else {
            continue;
        };
        let target = g.fs_interner.get(g.templates[ti].required_syn_fs);
        for entry in supplied {
            if let SuppliedQueryState::Active {
                tag, realizations, ..
            } = &entry.state
            {
                if realizations.iter().any(|r| {
                    (r.stratum as usize) <= max_si && pg_featstruct::is_unifiable(target, &r.syn_fs)
                }) {
                    tags.push(*tag);
                }
            }
        }
    }
    tags
}

fn supplied_category_tags(
    g: &Grammar,
    bits: pg_featstruct::SymbolBits,
    supplied: &[SuppliedQueryEntry],
) -> Vec<Tag> {
    let mut b = pg_featstruct::FeatureStructBuilder::new();
    b.add(
        g.syn_features.pos,
        pg_featstruct::FeatureValue::Symbolic(bits),
    );
    let target = b.build();
    let mut tags = Vec::new();
    for entry in supplied {
        if let SuppliedQueryState::Active {
            tag, realizations, ..
        } = &entry.state
        {
            if realizations
                .iter()
                .any(|r| pg_featstruct::is_unifiable(&target, &r.syn_fs))
            {
                tags.push(*tag);
            }
        }
    }
    tags
}

fn resolve_inner(
    g: &Grammar,
    phonology: &[PhonologyLayer],
    spec: &QuerySpec,
    classes: &std::cell::OnceCell<HeadClasses>,
    supplied: &[SuppliedQueryEntry],
    fault: ResolveFault,
) -> ResolvedQuery {
    let mut mark = MarkSpec::default();
    let mut undecided = None;
    let mut members = Vec::new();
    let mut expands = Expands::default();
    let mut roots_marked: Vec<u32> = Vec::new();
    let mut roots_seen: FxHashSet<u32> = FxHashSet::default();
    let mut supplied_roots_marked: Vec<Tag> = Vec::new();
    let mut supplied_roots_seen: FxHashSet<Tag> = FxHashSet::default();
    let mut rules_marked: Vec<u32> = Vec::new();
    let mut rules_seen: FxHashSet<u32> = FxHashSet::default();
    let mut phon_marked: Vec<u32> = Vec::new();
    let mut phon_seen: FxHashSet<u32> = FxHashSet::default();
    // set when an absent compound rule displaces or is displaced by the synthesised defaults
    let mut defaults_marked = false;
    let active_supplied = has_active_supplied(supplied);
    let bulk_roots = spec.objects.iter().filter(|o| o.kind == KIND_ROOT).count() > 1;
    let bulk_affixes = spec.objects.iter().filter(|o| o.kind == KIND_AFFIX).count() > 1;
    let root_index: std::cell::OnceCell<RootIndex<'_>> = std::cell::OnceCell::new();
    let affix_index: std::cell::OnceCell<AffixIndex<'_>> = std::cell::OnceCell::new();
    let supplied_index: std::cell::OnceCell<SuppliedIndex<'_>> = std::cell::OnceCell::new();
    for object in &spec.objects {
        let kind = object.kind.as_str();
        let id = object.id.as_deref();
        if !kind_is_known(kind) {
            members.push(report(object, MemberStatus::Refused, Some(UNKNOWN_KIND), 0));
            continue;
        }
        if let Some(code) = unfollowable_code(kind) {
            members.push(report(object, MemberStatus::Refused, Some(code), 0));
            continue;
        }
        if kind == KIND_COMPOUND_DEFAULT && id.is_some() {
            members.push(report(
                object,
                MemberStatus::Refused,
                Some(UNEXPECTED_ID),
                0,
            ));
            continue;
        }
        // (entries, rules, phon rules, supplied tags) this object marks
        let mut entries: Vec<u32> = Vec::new();
        let mut rules: Vec<u32> = Vec::new();
        let mut phons: Vec<u32> = Vec::new();
        let mut supplied_tags: Vec<Tag> = Vec::new();
        let mut found: Option<usize> = None;
        match (kind, id) {
            (KIND_NATURAL_CLASS | KIND_ENVIRONMENT | KIND_FEATURE, Some(id)) => {
                match follow_reference(g, kind, id, classes, supplied) {
                    Err(code) => {
                        members.push(report(object, MemberStatus::Refused, Some(code), 0));
                        continue;
                    }
                    Ok((referrers, stags, matched)) => {
                        entries = referrers.entries.into_iter().collect();
                        rules = referrers.rules.into_iter().collect();
                        phons = referrers.phons.into_iter().collect();
                        supplied_tags = stags;
                        found = Some(matched);
                    }
                }
            }
            (KIND_ROOT, Some(id)) => {
                let sup = if bulk_roots && !supplied.is_empty() {
                    supplied_index
                        .get_or_init(|| SuppliedIndex::build(supplied))
                        .by_id
                        .get(id)
                        .copied()
                } else {
                    supplied.iter().find(|e| e.id == id)
                };
                let marks_for = |target_id: &str| {
                    if bulk_roots {
                        root_index
                            .get_or_init(|| RootIndex::build(g))
                            .marks(g, target_id)
                    } else {
                        root_marks(g, target_id)
                    }
                };
                let overrides_for = |official_id: &str| {
                    if bulk_roots && !supplied.is_empty() {
                        supplied_index
                            .get_or_init(|| SuppliedIndex::build(supplied))
                            .override_tags(official_id, fault)
                    } else {
                        supplied_override_tags(supplied, official_id, fault)
                    }
                };
                if let Some(sup) = sup {
                    match &sup.state {
                        SuppliedQueryState::Active { tag, .. } => {
                            supplied_tags.push(*tag);
                        }
                        SuppliedQueryState::Superseded { official_entry_id } => {
                            (entries, rules) = marks_for(official_entry_id);
                            supplied_tags = overrides_for(official_entry_id);
                        }
                        SuppliedQueryState::Inactive => {
                            members.push(report(object, MemberStatus::Absent, None, 0));
                            continue;
                        }
                    }
                } else {
                    (entries, rules) = marks_for(id);
                    supplied_tags = overrides_for(id);
                }
            }
            (KIND_AFFIX, Some(id)) => {
                if bulk_affixes {
                    (entries, rules) = affix_index
                        .get_or_init(|| AffixIndex::build(g))
                        .marks(g, id);
                } else {
                    let ms = affix_morphemes(g, id);
                    for (i, r) in g.mrules.iter().enumerate() {
                        if r.morpheme().is_some_and(|m| ms.contains(&m.0)) {
                            rules.push(i as u32);
                        }
                    }
                    for (i, e) in g.entries.iter().enumerate() {
                        if ms.contains(&e.morpheme.0) {
                            entries.push(i as u32);
                        }
                    }
                }
            }
            (KIND_COMPOUND_RULE, Some(id)) => {
                for (i, r) in g.mrules.iter().enumerate() {
                    if matches!(r, MorphRuleDef::Compounding(c) if compound_key_matches(c, id)) {
                        rules.push(i as u32);
                    }
                }
            }
            (KIND_COMPOUND_DEFAULT, None) => {
                for (i, r) in g.mrules.iter().enumerate() {
                    if matches!(r, MorphRuleDef::Compounding(c) if is_default_compounding(c)) {
                        rules.push(i as u32);
                    }
                }
            }
            (KIND_PHON_RULE, Some(id)) => {
                for (i, r) in g.prules.iter().enumerate() {
                    if phon_key(r) == id {
                        phons.push(i as u32);
                    }
                }
            }
            (KIND_TEMPLATE, Some(id)) => {
                let tis = reach::template_matches(g, id);
                found = Some(tis.len());
                if !tis.is_empty() {
                    (entries, rules) = reach::resolve_templates(g, &tis);
                    if active_supplied {
                        supplied_tags = supplied_template_tags(g, &tis, supplied);
                    }
                }
            }
            (KIND_SLOT, Some(id)) => {
                let (tis, matched) = reach::slot_matches(g, id);
                found = Some(matched);
                if matched > 0 {
                    (entries, rules) = reach::resolve_templates(g, &tis);
                    if active_supplied {
                        supplied_tags = supplied_template_tags(g, &tis, supplied);
                    }
                }
            }
            (KIND_CATEGORY | KIND_PART_OF_SPEECH, Some(id)) => {
                if let Some((bits, matched)) = reach::pos_bits(g, id) {
                    found = Some(matched);
                    (entries, rules, phons) = reach::resolve_category(g, bits);
                    if active_supplied {
                        supplied_tags = supplied_category_tags(g, bits, supplied);
                    }
                } else {
                    found = Some(0);
                }
            }
            _ => {
                members.push(report(object, MemberStatus::Refused, Some(UNKNOWN_ID), 0));
                continue;
            }
        }
        let matched =
            found.unwrap_or(entries.len() + rules.len() + phons.len() + supplied_tags.len());
        if matched == 0 {
            let (status, code) = match id {
                // `compound-default` with no defaults in the grammar is absent with no flag
                None => (MemberStatus::Absent, None),
                Some(id) if any_other_family(g, id, kind, supplied) => {
                    (MemberStatus::Refused, Some(KIND_MISMATCH))
                }
                Some(_) if object.may_be_absent => {
                    // defaults exist only while no compounding rule does (compile/compounding.rs)
                    if kind == KIND_COMPOUND_RULE {
                        for (i, r) in g.mrules.iter().enumerate() {
                            if matches!(r, MorphRuleDef::Compounding(c) if is_default_compounding(c))
                            {
                                mark.tags.insert(Tag::rule(i as u32));
                                if rules_seen.insert(i as u32) {
                                    rules_marked.push(i as u32);
                                }
                                defaults_marked = true;
                            }
                        }
                    }
                    (MemberStatus::Absent, None)
                }
                Some(_) => (MemberStatus::Refused, Some(UNKNOWN_ID)),
            };
            members.push(report(object, status, code, 0));
            continue;
        }
        for &i in &entries {
            mark.tags.insert(Tag::root(i));
            mark.tags.insert(Tag::nonhead(i));
            if roots_seen.insert(i) {
                roots_marked.push(i);
            }
        }
        for &tag in &supplied_tags {
            mark.tags.insert(tag);
            if supplied_roots_seen.insert(tag) {
                supplied_roots_marked.push(tag);
            }
        }
        for &i in &rules {
            mark.tags.insert(Tag::rule(i));
            if rules_seen.insert(i) {
                rules_marked.push(i);
            }
        }
        for &i in &phons {
            let layers_of: Vec<usize> = phonology
                .iter()
                .filter(|p| p.rule.0 == i)
                .map(|p| p.layer)
                .collect();
            if layers_of.is_empty() {
                undecided = Some(PHONOLOGY_NOT_MODELLED);
            } else if deletes_with_partial_rules(g) {
                undecided = Some(PHONOLOGY_DELETED_MATERIAL);
            }
            mark.changed_layers.extend(layers_of);
            if phon_seen.insert(i) {
                phon_marked.push(i);
            }
        }
        members.push(report(object, MemberStatus::Followed, None, matched));
    }
    mark.changed_layers.sort_unstable();
    mark.changed_layers.dedup();
    expands.roots = roots_marked.len() + supplied_roots_marked.len();
    expands.rules = rules_marked.len();
    expands.phon_rules = phon_marked.len();
    let refused = members.iter().find(|m| m.status == MemberStatus::Refused);
    let (status, code) = if let Some(m) = refused {
        (MemberStatus::Refused, m.code)
    } else if !defaults_marked && members.iter().all(|m| m.status == MemberStatus::Absent) {
        (MemberStatus::Absent, None)
    } else {
        (MemberStatus::Followed, None)
    };
    if status != MemberStatus::Followed {
        mark = MarkSpec::default();
        undecided = None;
        expands = Expands::default();
    }
    let (env_gate, env_gate_wide) = if status == MemberStatus::Followed {
        environment_gate(g, spec, &members, &roots_marked, &rules_marked)
    } else {
        (None, None)
    };
    let head = if status == MemberStatus::Followed {
        let active_rules = if active_supplied && fault != ResolveFault::NarrowNullRulesWithSupplied
        {
            rules_marked.clone()
        } else {
            narrow_null_rules(g, &mut mark, &rules_marked)
        };
        head_split(g, classes, &mark, &active_rules)
    } else {
        None
    };
    ResolvedQuery {
        mark,
        status,
        code,
        members,
        expands,
        undecided,
        env_gate,
        env_gate_wide,
        head,
        env_split: None,
    }
}

/// Replaces each null-only rule tag in `mark` with `Direct(r) ∪ EnteringRules(r)` when narrower than `g.entries.len()`.
fn narrow_null_rules(g: &Grammar, mark: &mut MarkSpec, rules_marked: &[u32]) -> Vec<u32> {
    let mut active: std::collections::BTreeSet<u32> = rules_marked.iter().copied().collect();
    let replacements: Vec<(
        u32,
        std::collections::BTreeSet<u32>,
        std::collections::BTreeSet<u32>,
    )> = rules_marked
        .iter()
        .copied()
        .filter(|&r| reach::is_null_rule(g, &g.mrules[r as usize]))
        .filter_map(|r| reach::resolve_null_rule(g, r).map(|(e, rs)| (r, e, rs)))
        .collect();
    for (r, _, _) in &replacements {
        mark.tags.remove(&Tag::rule(*r));
        active.remove(r);
    }
    let has_before_compounding = g.mrules.iter().any(|r| {
        matches!(r, MorphRuleDef::Compounding(c)
            if c.inflect_before_compounding || c.derive_before_compounding)
    });
    #[cfg(test)]
    let omit_nonhead = super::zone::affixed_fault(super::zone::AffixedFault::NarrowNullNoNonHead);
    #[cfg(not(test))]
    let omit_nonhead = false;
    for (_, entries, rules) in replacements {
        for ei in entries {
            mark.tags.insert(Tag::root(ei));
            if has_before_compounding && !omit_nonhead {
                mark.tags.insert(Tag::nonhead(ei));
            }
        }
        for ri in rules {
            mark.tags.insert(Tag::rule(ri));
            active.insert(ri);
        }
    }
    active.into_iter().collect()
}

/// Splits `mark` into its compounding rules and the rest when some root cannot head them.
fn head_split(
    g: &Grammar,
    classes: &std::cell::OnceCell<HeadClasses>,
    mark: &MarkSpec,
    rules: &[u32],
) -> Option<HeadSplit> {
    let compounds: Vec<u32> = rules
        .iter()
        .copied()
        .filter(|&r| matches!(g.mrules[r as usize], MorphRuleDef::Compounding(_)))
        .collect();
    if compounds.is_empty() {
        return None;
    }
    let keep = classes
        .get_or_init(|| HeadClasses::build(g))
        .keep(&compounds)?;
    let mut compound = MarkSpec::default();
    let mut other = mark.clone();
    for &r in &compounds {
        compound.tags.insert(Tag::rule(r));
        other.tags.remove(&Tag::rule(r));
    }
    let rest = !other.tags.is_empty() || other.any_nonhead || !other.changed_layers.is_empty();
    Some(HeadSplit {
        compound,
        other: rest.then_some(other),
        excluded: keep.iter().filter(|k| !**k).count(),
        keep,
        cap_fallbacks: classes
            .get_or_init(|| HeadClasses::build(g))
            .cap_fallbacks(),
    })
}

/// The per-word gate of a followed query made only of environments, or why it has none.
fn environment_gate(
    g: &Grammar,
    spec: &QuerySpec,
    members: &[MemberReport],
    entries: &[u32],
    rules: &[u32],
) -> (Option<env_gate::EnvGate>, Option<&'static str>) {
    if spec.objects.iter().any(|o| o.kind != KIND_ENVIRONMENT) {
        return (None, None);
    }
    let q: std::collections::BTreeSet<String> = spec
        .objects
        .iter()
        .zip(members)
        .filter(|(_, m)| m.status == MemberStatus::Followed)
        .filter_map(|(o, _)| o.id.clone())
        .collect();
    let mut gate = env_gate::EnvGate::default();
    for &i in entries {
        if let Err(why) = env_gate::root_entry(g, &g.entries[i as usize].allomorphs, &q, &mut gate)
        {
            return (None, Some(why));
        }
    }
    for &i in rules {
        let Some(passes) = g.mrules[i as usize].affix_allomorphs() else {
            return (None, Some("wide.non-affix-rule"));
        };
        if let Err(why) = env_gate::affix_rule(g, passes, &q, &mut gate) {
            return (None, Some(why));
        }
    }
    (Some(gate), None)
}

#[cfg(test)]
mod reach_tests;
#[cfg(test)]
mod tests;
