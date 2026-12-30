//! Exact grammatical class signatures for runtime-supplied ordinary stems.
//!
//! Identity is `sig_` plus the lowercase hexadecimal SHA-256 digest of a canonical UTF-8 JSON
//! object containing authored POS, syntactic-feature/value, and MPR IDs. Object fields have the
//! fixed order `pos`, `features`, `mpr`; feature rows and symbolic/MPR ID arrays are sorted by
//! authored ID. Display labels and grammar-local dense IDs are deliberately absent.
//! `pos` is persistently encoded as one authored ID; entries with multiple POS bits are rejected.

use std::collections::{HashMap, HashSet};

use pg_featstruct::{FeatureStruct, FeatureValue, FsId};
use pg_grammar::model::{Grammar, SynFeatureKind};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct SignatureId(String);

impl SignatureId {
    pub fn parse(value: &str) -> Result<Self, String> {
        let digest = value
            .strip_prefix("sig_")
            .ok_or_else(|| "signature id must start with sig_".to_string())?;
        if digest.len() != 64
            || !digest
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err("signature id digest must be 64 lowercase hexadecimal characters".into());
        }
        Ok(Self(value.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    fn from_digest(digest: &[u8]) -> Self {
        let mut value = String::with_capacity(4 + digest.len() * 2);
        value.push_str("sig_");
        for byte in digest {
            use std::fmt::Write;
            write!(&mut value, "{byte:02x}").expect("writing to String cannot fail");
        }
        Self(value)
    }
}

impl<'de> Deserialize<'de> for SignatureId {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Self::parse(&value).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct AuthoredRef {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct CanonicalFeature {
    pub feature: AuthoredRef,
    pub value: CanonicalFeatureValue,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub enum CanonicalFeatureValue {
    Symbolic(Vec<AuthoredRef>),
    Complex(Vec<CanonicalFeature>),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ClassSignature {
    pub id: SignatureId,
    pub pos: Option<AuthoredRef>,
    pub features: Vec<CanonicalFeature>,
    pub mpr: Vec<AuthoredRef>,
    pub canonical_encoding: String,
    pub entry_count: usize,
}

/// What a user needs to name a class: its name, the parts the name is made of, optional abbreviation/description, and a few roots to recognise it by.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ClassInfo {
    /// The inflection-class name users know (`class 9/10`); with no inflection class, the part of speech, else the project's rule features, else `unnamed class`.
    pub name: String,
    /// The part of speech, then each inflection class and rule feature of the class, in the order of `mpr`.
    pub parts: Vec<ClassPart>,
    /// Authored abbreviation of the class's primary label (inflection class, else POS, else rule feature), omitted when absent or empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub abbreviation: Option<String>,
    /// Authored description of the class's primary label (inflection class, else POS, else rule feature), omitted when absent or empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// At most three citation forms (NFC, distinct) of roots in this class: the grammar's own first, in grammar order, then added stems in spelling order.
    pub sample_roots: Vec<String>,
}

/// One authored part of a class name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ClassPart {
    pub kind: ClassPartKind,
    pub id: String,
    pub name: String,
}

/// What a [`ClassPart`] is: the part of speech, a FieldWorks inflection class, or any other MPR feature of the class.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub enum ClassPartKind {
    Pos,
    InflectionClass,
    RuleFeature,
}

/// Most roots a class shows as examples.
pub const MAX_SAMPLE_ROOTS: usize = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedSignature {
    pub signature: ClassSignature,
    pub syn_fs: FsId,
    pub mpr: pg_grammar::model::MprSet,
    pub stratum: pg_grammar::model::StratumId,
}

#[derive(Debug, Clone, Default)]
pub struct ClassCatalog {
    signatures: Vec<ClassSignature>,
    resolved: Vec<ResolvedSignature>,
    /// The info of each signature with the grammar's own sample roots only, aligned with `signatures`.
    infos: Vec<ClassInfo>,
    resolved_by_id: HashMap<SignatureId, usize>,
    /// Authored IDs of the grammar's `inflClasses` MPR group members.
    inflection_classes: std::collections::BTreeSet<String>,
    /// Authored IDs of all MPR features defined in the grammar.
    known_mpr_ids: std::collections::BTreeSet<String>,
}

#[derive(Serialize)]
struct Identity<'a> {
    pos: Option<&'a str>,
    features: Vec<IdentityFeature<'a>>,
    mpr: Vec<&'a str>,
}

#[derive(Serialize)]
struct IdentityFeature<'a> {
    id: &'a str,
    #[serde(flatten)]
    value: IdentityValue<'a>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
enum IdentityValue<'a> {
    Symbolic(Vec<&'a str>),
    Complex(Vec<IdentityFeature<'a>>),
}

impl ClassCatalog {
    pub fn from_grammar(grammar: &Grammar) -> Result<Self, String> {
        Self::build_with_digest(grammar, signature_id)
    }

    /// Every identity class a parsed root can have ([`identity_class_id`]), whether or not an added stem can be stored in it: the classes of all entries with a form to parse, counting every such entry.
    pub fn of_parsable_roots(grammar: &Grammar) -> Result<Self, String> {
        Self::build(grammar, signature_id, |entry| {
            entry.allomorphs.iter().any(|a| !a.is_pattern)
                && identity_class_id(grammar, entry).is_some()
        })
    }

    fn build_with_digest(
        grammar: &Grammar,
        digest: impl Fn(&str) -> SignatureId,
    ) -> Result<Self, String> {
        Self::build(grammar, digest, |entry| {
            !(entry.is_partial()
                || entry.family.is_some()
                || !grammar.morphemes[entry.morpheme.0 as usize]
                    .co_occurrence
                    .is_empty()
                || !entry.allomorphs.iter().any(is_free_plain))
        })
    }

    fn build(
        grammar: &Grammar,
        digest: impl Fn(&str) -> SignatureId,
        counts: impl Fn(&pg_grammar::model::LexEntryDef) -> bool,
    ) -> Result<Self, String> {
        let mut resolved: Vec<ResolvedSignature> = Vec::new();
        let mut roots: Vec<Vec<String>> = Vec::new();
        let mut by_encoding: HashMap<String, usize> = HashMap::new();
        let mut seen_ids: HashSet<SignatureId> = HashSet::new();
        for entry in &grammar.entries {
            if !counts(entry) {
                continue;
            }
            let (pos, features, mpr, canonical_encoding) = entry_identity(grammar, entry)?;
            let id = digest(&canonical_encoding);
            let citation = citation_form(entry);
            if let Some(&at) = by_encoding.get(&canonical_encoding) {
                resolved[at].signature.entry_count += 1;
                push_sample(&mut roots[at], citation);
                continue;
            }
            if !seen_ids.insert(id.clone()) {
                return Err(format!(
                    "signature digest collision for {canonical_encoding}"
                ));
            }
            by_encoding.insert(canonical_encoding.clone(), resolved.len());
            let signature = ClassSignature {
                id,
                pos,
                features,
                mpr,
                canonical_encoding,
                entry_count: 1,
            };
            let mut sample = Vec::new();
            push_sample(&mut sample, citation);
            roots.push(sample);
            resolved.push(ResolvedSignature {
                signature,
                syn_fs: entry.syn_fs,
                mpr: entry.mpr.clone(),
                stratum: grammar.morphemes[entry.morpheme.0 as usize].stratum,
            });
        }
        let mut paired: Vec<(ResolvedSignature, Vec<String>)> =
            resolved.into_iter().zip(roots).collect();
        paired.sort_by(|a, b| a.0.signature.id.cmp(&b.0.signature.id));
        let inflection_classes = inflection_class_ids(grammar);
        let known_mpr_ids = grammar
            .mpr_features
            .iter()
            .map(|def| def.xml_id.clone())
            .collect();
        let infos = paired
            .iter()
            .map(|(r, sample)| {
                class_info(grammar, &r.signature, &inflection_classes, sample.clone())
            })
            .collect();
        let resolved: Vec<ResolvedSignature> = paired.into_iter().map(|(r, _)| r).collect();
        let resolved_by_id: HashMap<SignatureId, usize> = resolved
            .iter()
            .enumerate()
            .map(|(idx, r)| (r.signature.id.clone(), idx))
            .collect();
        let signatures = resolved.iter().map(|r| r.signature.clone()).collect();
        Ok(Self {
            signatures,
            resolved,
            infos,
            resolved_by_id,
            inflection_classes,
            known_mpr_ids,
        })
    }

    /// The info of every class, in signature id order, with `added` stems (NFC or NFD, any order) of a class filling the sample roots the grammar's own roots leave free. The grammar's roots come first, then added stems by spelling; a form shows once.
    pub fn infos_with<'a>(
        &self,
        added: impl IntoIterator<Item = (&'a SignatureId, &'a str)>,
    ) -> Vec<(SignatureId, ClassInfo)> {
        let mut by_class: std::collections::BTreeMap<&SignatureId, Vec<String>> =
            std::collections::BTreeMap::new();
        for (id, stem) in added {
            by_class.entry(id).or_default().push(nfc(stem));
        }
        self.signatures
            .iter()
            .zip(&self.infos)
            .map(|(signature, info)| {
                let mut info = info.clone();
                if let Some(mut stems) = by_class.remove(&signature.id) {
                    stems.sort();
                    for stem in stems {
                        push_sample(&mut info.sample_roots, stem);
                    }
                }
                (signature.id.clone(), info)
            })
            .collect()
    }

    /// The signatures a root guessed from the lexical-pattern `entry` may be stored under, the exact class of the
    /// pattern first. They are the catalog's signatures with the pattern's part of speech; a pattern with none
    /// offers every signature. A pattern whose class cannot be read offers none.
    pub fn for_pattern_entry(
        &self,
        grammar: &Grammar,
        entry: &pg_grammar::model::LexEntryDef,
    ) -> Vec<&ClassSignature> {
        let Ok((pos, _, _, encoding)) = entry_identity(grammar, entry) else {
            return Vec::new();
        };
        let (mut exact, mut same_pos): (Vec<_>, Vec<_>) = self
            .signatures
            .iter()
            .filter(|signature| {
                pos.is_none()
                    || signature.pos.as_ref().map(|p| &p.id) == pos.as_ref().map(|p| &p.id)
            })
            .partition(|signature| signature.canonical_encoding == encoding);
        exact.append(&mut same_pos);
        exact
    }

    /// The signature whose class is exactly `entry`'s, if the catalog holds it.
    pub fn exact_for_pattern_entry(
        &self,
        grammar: &Grammar,
        entry: &pg_grammar::model::LexEntryDef,
    ) -> Option<&ClassSignature> {
        let (_, _, _, encoding) = entry_identity(grammar, entry).ok()?;
        self.signatures
            .iter()
            .find(|signature| signature.canonical_encoding == encoding)
    }

    /// Signatures in this catalog matching `old`'s part-of-speech ID and inflection-class IDs, in signature ID order.
    /// Returns empty when `old` references an MPR ID absent from this grammar, because it may have been an inflection class.
    pub fn successor_candidates(&self, old: &ClassSignature) -> Vec<&ClassSignature> {
        let Some(old_infl) = self.known_inflection_classes(old) else {
            return Vec::new();
        };
        let old_pos = old.pos.as_ref().map(|p| p.id.as_str());
        self.signatures
            .iter()
            .filter(|candidate| {
                candidate.pos.as_ref().map(|p| p.id.as_str()) == old_pos
                    && self.signature_inflection_classes(candidate) == old_infl
            })
            .collect()
    }

    fn signature_inflection_classes<'a>(&self, signature: &'a ClassSignature) -> Vec<&'a str> {
        let mut infl: Vec<&'a str> = signature
            .mpr
            .iter()
            .filter(|m| self.inflection_classes.contains(&m.id))
            .map(|m| m.id.as_str())
            .collect();
        infl.sort_unstable();
        infl.dedup();
        infl
    }

    fn known_inflection_classes<'a>(&self, signature: &'a ClassSignature) -> Option<Vec<&'a str>> {
        let mut infl = Vec::new();
        for m in &signature.mpr {
            if self.inflection_classes.contains(&m.id) {
                infl.push(m.id.as_str());
            } else if !self.known_mpr_ids.contains(&m.id) {
                // An MPR ID absent from the new grammar may have been an inflection class, so it cannot safely match.
                return None;
            }
        }
        infl.sort_unstable();
        infl.dedup();
        Some(infl)
    }

    pub fn len(&self) -> usize {
        self.signatures.len()
    }

    pub fn is_empty(&self) -> bool {
        self.signatures.is_empty()
    }

    pub fn signatures(&self) -> &[ClassSignature] {
        &self.signatures
    }

    /// Every class with what a root of it carries, in signature id order.
    pub fn resolved_all(&self) -> &[ResolvedSignature] {
        &self.resolved
    }

    pub fn resolved(&self, id: &SignatureId) -> Option<&ResolvedSignature> {
        self.resolved_by_id.get(id).map(|&idx| &self.resolved[idx])
    }
}

pub(crate) fn nfc(text: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    text.nfc().collect()
}

/// A root allomorph a user can type as a word of its own, with no condition on where it appears.
fn is_free_plain(a: &pg_grammar::model::RootAllomorphDef) -> bool {
    !a.is_bound
        && !a.is_pattern
        && a.environments.is_empty()
        && a.stem_name.is_none()
        && a.co_occurrence.is_empty()
}

/// The text of the entry's first plain root allomorph, the form a user would look it up by; an entry with none (a root [`ClassCatalog::of_parsable_roots`] alone counts) gives its first literal allomorph.
fn citation_form(entry: &pg_grammar::model::LexEntryDef) -> String {
    entry
        .allomorphs
        .iter()
        .find(|a| is_free_plain(a))
        .or_else(|| entry.allomorphs.iter().find(|a| !a.is_pattern))
        .map(|a| nfc(&a.shape.text))
        .unwrap_or_default()
}

/// Adds `form` to `sample` unless it is empty, already there or the list is full.
fn push_sample(sample: &mut Vec<String>, form: String) {
    if !form.is_empty() && sample.len() < MAX_SAMPLE_ROOTS && !sample.contains(&form) {
        sample.push(form);
    }
}

/// The ids of the MPR features that are FieldWorks inflection classes: the members of the compiled `inflClasses` group.
fn inflection_class_ids(grammar: &Grammar) -> std::collections::BTreeSet<String> {
    let mut ids = std::collections::BTreeSet::new();
    for group in grammar
        .mpr_groups
        .iter()
        .filter(|g| g.name.as_deref() == Some("inflClasses"))
    {
        for (index, def) in grammar.mpr_features.iter().enumerate() {
            let in_group = pg_grammar::model::MprId::try_from(index)
                .is_ok_and(|id| group.members.contains(id));
            if in_group {
                ids.insert(def.xml_id.clone());
            }
        }
    }
    ids
}

fn clean_nfc(value: Option<&str>) -> Option<String> {
    let trimmed = value?.trim();
    (!trimmed.is_empty()).then(|| nfc(trimmed))
}

fn class_info(
    grammar: &Grammar,
    signature: &ClassSignature,
    inflection_classes: &std::collections::BTreeSet<String>,
    sample_roots: Vec<String>,
) -> ClassInfo {
    let mut parts = Vec::new();
    if let Some(pos) = &signature.pos {
        parts.push(ClassPart {
            kind: ClassPartKind::Pos,
            id: pos.id.clone(),
            name: pos.label.clone(),
        });
    }
    for m in &signature.mpr {
        parts.push(ClassPart {
            kind: if inflection_classes.contains(&m.id) {
                ClassPartKind::InflectionClass
            } else {
                ClassPartKind::RuleFeature
            },
            id: m.id.clone(),
            name: m.label.clone(),
        });
    }
    let joined = |kind: ClassPartKind| {
        parts
            .iter()
            .filter(|p| p.kind == kind && !p.name.is_empty())
            .map(|p| p.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let primary_kind = [
        ClassPartKind::InflectionClass,
        ClassPartKind::Pos,
        ClassPartKind::RuleFeature,
    ]
    .into_iter()
    .find(|&kind| parts.iter().any(|p| p.kind == kind && !p.name.is_empty()));
    let name = primary_kind
        .map(joined)
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "unnamed class".to_string());
    let (abbreviation, description) = match primary_kind {
        Some(ClassPartKind::Pos) => {
            let (abbr, desc) = signature
                .pos
                .as_ref()
                .map_or((None, None), |p| grammar.syn_features.pos_display(&p.id));
            (clean_nfc(abbr), clean_nfc(desc))
        }
        Some(kind @ (ClassPartKind::InflectionClass | ClassPartKind::RuleFeature)) => {
            let mut abbrs = Vec::new();
            let mut descs = Vec::new();
            for part in parts.iter().filter(|p| p.kind == kind) {
                if let Some(def) = grammar.mpr_features.iter().find(|d| d.xml_id == part.id) {
                    if let Some(a) = clean_nfc(def.abbreviation.as_deref()) {
                        abbrs.push(a);
                    }
                    if let Some(d) = clean_nfc(def.description.as_deref()) {
                        descs.push(d);
                    }
                }
            }
            (
                (!abbrs.is_empty()).then(|| abbrs.join(", ")),
                (!descs.is_empty()).then(|| descs.join("; ")),
            )
        }
        None => (None, None),
    };
    ClassInfo {
        name,
        parts,
        abbreviation,
        description,
        sample_roots,
    }
}

/// What an entry's class is: part of speech, syntactic features, MPR features and the canonical text they hash from.
type EntryIdentity = (
    Option<AuthoredRef>,
    Vec<CanonicalFeature>,
    Vec<AuthoredRef>,
    String,
);

/// The id of `entry`'s identity class, the class a root of it has whatever the catalog counts; `None` unless the entry names exactly one part of speech.
pub fn identity_class_id(
    grammar: &Grammar,
    entry: &pg_grammar::model::LexEntryDef,
) -> Option<SignatureId> {
    let (pos, _, _, encoding) = entry_identity(grammar, entry).ok()?;
    pos.map(|_| signature_id(&encoding))
}

/// The one place an entry's class identity is computed, for the catalog and for a lexical-pattern entry alike.
fn entry_identity(
    grammar: &Grammar,
    entry: &pg_grammar::model::LexEntryDef,
) -> Result<EntryIdentity, String> {
    let fs = grammar.fs_interner.get(entry.syn_fs);
    let features = resolve_features(grammar, fs)?;
    let pos = resolve_pos(grammar, fs)?;
    let mut mpr = Vec::new();
    for id in entry.mpr.iter() {
        let def = grammar
            .mpr_feature(id)
            .ok_or_else(|| format!("MPR id {} has no authored identity", id.0))?;
        mpr.push(AuthoredRef {
            id: def.xml_id.clone(),
            label: def.name.clone(),
        });
    }
    mpr.sort_by(|a, b| a.id.cmp(&b.id));
    let canonical_encoding = encode_identity(pos.as_ref(), &features, &mpr)?;
    Ok((pos, features, mpr, canonical_encoding))
}

fn resolve_pos(grammar: &Grammar, fs: &FeatureStruct) -> Result<Option<AuthoredRef>, String> {
    let Some(FeatureValue::Symbolic(bits)) = fs.get(grammar.syn_features.pos) else {
        return Ok(None);
    };
    let SynFeatureKind::Symbolic { symbols, .. } =
        &grammar.syn_features.features[grammar.syn_features.pos.0 as usize].kind
    else {
        return Err("POS feature is not symbolic".into());
    };
    let indexes: Vec<u32> = (0..symbols.len() as u32).filter(|&i| bits.get(i)).collect();
    if indexes.len() > 1 {
        return Err("class signatures require exactly one authored part of speech".into());
    }
    let Some(index) = indexes.first().copied() else {
        return Ok(None);
    };
    Ok(symbols.get(index as usize).map(|(id, label)| AuthoredRef {
        id: id.clone(),
        label: label.clone(),
    }))
}

/// Resolves the entries of a syntactic `FeatureStruct` into sorted [`CanonicalFeature`] values.
pub fn resolve_features(
    grammar: &Grammar,
    fs: &FeatureStruct,
) -> Result<Vec<CanonicalFeature>, String> {
    let mut out = Vec::new();
    for (feat_id, value) in fs.entries() {
        let def = grammar
            .syn_features
            .features
            .get(feat_id.0 as usize)
            .ok_or_else(|| format!("feature id {} has no definition", feat_id.0))?;
        let value = match (value, &def.kind) {
            (FeatureValue::Symbolic(bits), SynFeatureKind::Symbolic { symbols, .. }) => {
                let mut values: Vec<AuthoredRef> = symbols
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| bits.get(*i as u32))
                    .map(|(_, (id, label))| AuthoredRef {
                        id: id.clone(),
                        label: label.clone(),
                    })
                    .collect();
                values.sort_by(|a, b| a.id.cmp(&b.id));
                CanonicalFeatureValue::Symbolic(values)
            }
            (FeatureValue::Complex(nested), SynFeatureKind::Complex) => {
                CanonicalFeatureValue::Complex(resolve_features(grammar, nested)?)
            }
            _ => return Err(format!("feature {} value kind mismatch", def.xml_id)),
        };
        out.push(CanonicalFeature {
            feature: AuthoredRef {
                id: def.xml_id.clone(),
                label: def.name.clone(),
            },
            value,
        });
    }
    out.sort_by(|a, b| a.feature.id.cmp(&b.feature.id));
    Ok(out)
}

fn encode_identity(
    pos: Option<&AuthoredRef>,
    features: &[CanonicalFeature],
    mpr: &[AuthoredRef],
) -> Result<String, String> {
    fn feature(f: &CanonicalFeature) -> IdentityFeature<'_> {
        IdentityFeature {
            id: &f.feature.id,
            value: match &f.value {
                CanonicalFeatureValue::Symbolic(values) => {
                    IdentityValue::Symbolic(values.iter().map(|v| v.id.as_str()).collect())
                }
                CanonicalFeatureValue::Complex(values) => {
                    IdentityValue::Complex(values.iter().map(feature).collect())
                }
            },
        }
    }
    serde_json::to_string(&Identity {
        pos: pos.map(|p| p.id.as_str()),
        features: features.iter().map(feature).collect(),
        mpr: mpr.iter().map(|m| m.id.as_str()).collect(),
    })
    .map_err(|e| e.to_string())
}

fn signature_id(canonical: &str) -> SignatureId {
    let digest = Sha256::digest(canonical.as_bytes());
    SignatureId::from_digest(&digest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_duplicates_dedup_before_a_forced_digest_collision_is_reported() {
        let xml = r#"<HermitCrabInput><Language><Name>T</Name><PartsOfSpeech><PartOfSpeech id="p"><Name>p</Name></PartOfSpeech></PartsOfSpeech><MorphologicalPhonologicalRuleFeatures><MorphologicalPhonologicalRuleFeature id="a">x</MorphologicalPhonologicalRuleFeature><MorphologicalPhonologicalRuleFeature id="b">x</MorphologicalPhonologicalRuleFeature></MorphologicalPhonologicalRuleFeatures><CharacterDefinitionTable id="t"><Name>T</Name><SegmentDefinitions><SegmentDefinition id="s"><Representations><Representation>a</Representation></Representations></SegmentDefinition></SegmentDefinitions></CharacterDefinitionTable><Strata><Stratum characterDefinitionTable="t"><Name>S</Name><LexicalEntries><LexicalEntry id="e1" partOfSpeech="p" ruleFeatures="a"><Allomorphs><Allomorph id="x1"><PhoneticShape>a</PhoneticShape></Allomorph></Allomorphs></LexicalEntry><LexicalEntry id="e2" partOfSpeech="p" ruleFeatures="a"><Allomorphs><Allomorph id="x2"><PhoneticShape>a</PhoneticShape></Allomorph></Allomorphs></LexicalEntry><LexicalEntry id="e3" partOfSpeech="p" ruleFeatures="b"><Allomorphs><Allomorph id="x3"><PhoneticShape>a</PhoneticShape></Allomorph></Allomorphs></LexicalEntry></LexicalEntries></Stratum></Strata></Language></HermitCrabInput>"#;
        let grammar = pg_grammar::load(xml).unwrap();
        let forced = SignatureId::parse(&format!("sig_{}", "0".repeat(64))).unwrap();
        let err = ClassCatalog::build_with_digest(&grammar, |_| forced.clone()).unwrap_err();
        assert!(err.contains("digest collision"), "{err}");
    }

    #[test]
    fn family_and_partial_roots_have_a_class_only_the_parsable_catalog_counts() {
        let entry = |id: &str, extra: &str, head: &str| {
            format!(
                r#"<LexicalEntry id="{id}" partOfSpeech="p"{extra}><Allomorphs><Allomorph id="a{id}"><PhoneticShape>a</PhoneticShape></Allomorph></Allomorphs>{head}</LexicalEntry>"#
            )
        };
        let entries = [
            entry("free", "", ""),
            entry("kin", r#" family="f""#, ""),
            entry(
                "part",
                r#" partial="true""#,
                r#"<AssignedHeadFeatures><FeatureValue feature="num" symbolValues="pl" /></AssignedHeadFeatures>"#,
            ),
        ]
        .concat();
        let xml = format!(
            r#"<HermitCrabInput><Language><Name>T</Name><PartsOfSpeech><PartOfSpeech id="p"><Name>p</Name></PartOfSpeech></PartsOfSpeech><CharacterDefinitionTable id="t"><Name>T</Name><SegmentDefinitions><SegmentDefinition id="s"><Representations><Representation>a</Representation></Representations></SegmentDefinition></SegmentDefinitions></CharacterDefinitionTable><HeadFeatures><SymbolicFeature id="num"><Name>num</Name><Symbols><Symbol id="pl">pl</Symbol></Symbols></SymbolicFeature></HeadFeatures><Families><Family id="f">f</Family></Families><Strata><Stratum characterDefinitionTable="t"><Name>S</Name><LexicalEntries>{entries}</LexicalEntries></Stratum></Strata></Language></HermitCrabInput>"#
        );
        let grammar = pg_grammar::load(&xml).unwrap();
        let stored = ClassCatalog::from_grammar(&grammar).unwrap();
        let parsable = ClassCatalog::of_parsable_roots(&grammar).unwrap();
        let ids: Vec<_> = grammar
            .entries
            .iter()
            .map(|e| identity_class_id(&grammar, e).expect("has a part of speech"))
            .collect();
        assert_eq!(ids[0], ids[1], "a family member is in the plain class");
        assert_ne!(ids[0], ids[2]);
        assert_eq!(stored.len(), 1);
        assert_eq!(stored.signatures()[0].entry_count, 1);
        assert_eq!(parsable.len(), 2);
        for id in &ids {
            assert!(parsable.resolved(id).is_some());
        }
    }

    #[test]
    fn build_dedups_and_sorts_identically_with_hashmap_lookup() {
        let entry = |id: &str, mpr: &str, shape: &str| {
            let rf = if mpr.is_empty() {
                String::new()
            } else {
                format!(r#" ruleFeatures="{mpr}""#)
            };
            format!(
                r#"<LexicalEntry id="{id}" partOfSpeech="p"{rf}><Allomorphs><Allomorph id="a{id}"><PhoneticShape>{shape}</PhoneticShape></Allomorph></Allomorphs></LexicalEntry>"#
            )
        };
        let entries = [
            entry("e1", "b", "a"),
            entry("e2", "a", "a"),
            entry("e3", "b", "a"),
            entry("e4", "", "a"),
            entry("e5", "a", "a"),
            entry("e6", "b", "a"),
            entry("e7", "a b", "a"),
        ]
        .concat();
        let xml = format!(
            r#"<HermitCrabInput><Language><Name>T</Name><PartsOfSpeech><PartOfSpeech id="p"><Name>p</Name></PartOfSpeech></PartsOfSpeech><MorphologicalPhonologicalRuleFeatures><MorphologicalPhonologicalRuleFeature id="a">a</MorphologicalPhonologicalRuleFeature><MorphologicalPhonologicalRuleFeature id="b">b</MorphologicalPhonologicalRuleFeature></MorphologicalPhonologicalRuleFeatures><CharacterDefinitionTable id="t"><Name>T</Name><SegmentDefinitions><SegmentDefinition id="s"><Representations><Representation>a</Representation></Representations></SegmentDefinition></SegmentDefinitions></CharacterDefinitionTable><Strata><Stratum characterDefinitionTable="t"><Name>S</Name><LexicalEntries>{entries}</LexicalEntries></Stratum></Strata></Language></HermitCrabInput>"#
        );
        let grammar = pg_grammar::load(&xml).unwrap();
        let catalog = ClassCatalog::from_grammar(&grammar).unwrap();
        assert_eq!(catalog.len(), 4);
        assert_eq!(catalog.resolved_all().len(), 4);
        for pair in catalog.signatures().windows(2) {
            assert!(pair[0].id < pair[1].id, "signatures must be sorted by id");
        }
        let mut total = 0usize;
        for sig in catalog.signatures() {
            let resolved = catalog.resolved(&sig.id).expect("O(1) lookup hits");
            assert_eq!(&resolved.signature, sig);
            total += sig.entry_count;
            let expected = match sig
                .mpr
                .iter()
                .map(|m| m.id.as_str())
                .collect::<Vec<_>>()
                .as_slice()
            {
                [] => 1,
                ["a"] => 2,
                ["b"] => 3,
                ["a", "b"] => 1,
                other => panic!("unexpected mpr set: {other:?}"),
            };
            assert_eq!(sig.entry_count, expected);
        }
        assert_eq!(total, 7);
        let missing = SignatureId::parse(&format!("sig_{}", "f".repeat(64))).unwrap();
        assert!(catalog.resolved(&missing).is_none());
    }
}
