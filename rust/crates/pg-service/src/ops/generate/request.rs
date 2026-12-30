//! Closed, versioned requests for exact FieldWorks MSA-addressed generation.

use std::fs::File;
use std::io::Read;

use crate::grammar_runtime::RuleIdentities;
use pg_grammar::model::{AllomorphId, Grammar, MRuleId, MorphRuleDef};
use pg_parse::morpher::{AllomorphFilter, GenMorpheme};
use pg_parse::source_identity::{
    resolve_authored_morpheme, resolve_fw_entry_msa, ResolvedMorphemeOwner, SourceIdentityError,
};
use pg_snapshot::FwClass;
use serde::Deserialize;

/// Maximum request document size read from disk, including whitespace.
pub const MAX_GENERATE_REQUEST_BYTES: usize = 64 * 1024;
/// Maximum number of selected morphemes, including the root.
pub const MAX_GENERATE_REQUEST_MORPHEMES: usize = 64;

#[derive(Debug, PartialEq, Eq)]
pub enum GenerateRequestError {
    InvalidJson(String),
    RequestTooLarge {
        limit: usize,
    },
    RequestRead {
        path: String,
        detail: String,
    },
    UnsupportedSchemaVersion {
        found: u32,
    },
    TooManyMorphemes {
        limit: usize,
    },
    NonCanonicalGuid {
        path: String,
        value: String,
    },
    WrongRootMsaClass {
        found: String,
    },
    UnsupportedMsaClass {
        path: String,
        found: String,
    },
    UnsupportedFormSelection {
        path: String,
        form_guid: String,
    },
    UnknownForm {
        path: String,
        form_guid: String,
    },
    AuthoredIdentityUnavailable,
    UnknownEntry {
        entry_guid: String,
    },
    UnknownMsa {
        msa_guid: String,
    },
    MsaNotOwnedByEntry {
        entry_guid: String,
        msa_guid: String,
    },
    AmbiguousIdentity {
        entry_guid: String,
        msa_guid: String,
    },
    GenerationResourceLimit {
        detail: String,
    },
    MixedSelectors,
    /// A supplied `pgl_` root where no session lexicon can hold it: a cold `generate` without `--lexicon`, or a morpheme other than the root.
    SuppliedRootUnavailable {
        path: String,
        entry_guid: String,
        why: &'static str,
    },
    /// A supplied root request that names an MSA, a form, or a class other than `MoStemMsa`.
    SuppliedRootField {
        field: &'static str,
        found: String,
    },
    /// A `pgl_` id that is not a valid lexicon entry id.
    InvalidSuppliedId {
        entry_guid: String,
        detail: String,
    },
    /// A `morphemes[].ruleId` that matches no compiled morphological rule trace key.
    UnknownRule {
        path: String,
        rule_id: String,
    },
    /// A `morphemes[]` entry whose `ruleId` disagrees with its `entryGuid`, `msaGuid`, or `msaClass`.
    RuleIdentityMismatch {
        path: String,
        rule_id: String,
        detail: String,
    },
}

impl std::fmt::Display for GenerateRequestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidJson(detail) => write!(f, "InvalidGenerateRequest: {detail}"),
            Self::RequestTooLarge { limit } => {
                write!(f, "GenerateRequestTooLarge: request exceeds {limit} bytes")
            }
            Self::RequestRead { path, detail } => {
                write!(f, "GenerateRequestRead: cannot read {path}: {detail}")
            }
            Self::UnsupportedSchemaVersion { found } => write!(
                f,
                "UnsupportedGenerateRequestVersion: schemaVersion {found}; supported version is 1"
            ),
            Self::TooManyMorphemes { limit } => write!(
                f,
                "GenerateRequestTooManyMorphemes: request exceeds {limit} selected morphemes"
            ),
            Self::NonCanonicalGuid { path, value } => write!(
                f,
                "GenerateRequestNonCanonicalGuid: {path} must be a lowercase hyphenated GUID, got {value:?}"
            ),
            Self::WrongRootMsaClass { found } => write!(
                f,
                "GenerateRequestWrongRootMsaClass: root.msaClass must be MoStemMsa, got {found}"
            ),
            Self::UnsupportedMsaClass { path, found } => write!(
                f,
                "GenerateRequestUnsupportedMsaClass: {path}.msaClass {found:?} is unsupported"
            ),
            Self::UnsupportedFormSelection { path, form_guid } => write!(
                f,
                "UnsupportedFormSelection: {path}={form_guid}; an affix is a rule with no allomorph choice, so formGuid selects a form only for the root or a stem morpheme"
            ),
            Self::UnknownForm { path, form_guid } => write!(
                f,
                "GenerateRequestUnknownForm: {path}={form_guid} is not a form of that entry"
            ),
            Self::AuthoredIdentityUnavailable => write!(
                f,
                "AuthoredIdentityUnavailable: this grammar has no FieldWorks entry/MSA identities for request mode; use positional <MorphemeId> selectors with HC XML, or load an imported FieldWorks snapshot"
            ),
            Self::UnknownEntry { entry_guid } => {
                write!(f, "GenerateRequestUnknownEntry: no compiled source entry {entry_guid}")
            }
            Self::UnknownMsa { msa_guid } => {
                write!(f, "GenerateRequestUnknownMsa: no compiled source MSA {msa_guid}")
            }
            Self::MsaNotOwnedByEntry {
                entry_guid,
                msa_guid,
            } => write!(
                f,
                "GenerateRequestMsaNotOwnedByEntry: MSA {msa_guid} is not owned by entry {entry_guid}"
            ),
            Self::AmbiguousIdentity {
                entry_guid,
                msa_guid,
            } => write!(
                f,
                "GenerateRequestAmbiguousIdentity: entry {entry_guid} and MSA {msa_guid} resolve to multiple compiled morphemes"
            ),
            Self::GenerationResourceLimit { detail } => {
                write!(f, "GenerateRequestResourceLimit: {detail}")
            }
            Self::MixedSelectors => write!(
                f,
                "GenerateRequestMixedSelectors: use either positional <MorphemeId> selectors or --request <request.json>, not both"
            ),
            Self::SuppliedRootUnavailable {
                path,
                entry_guid,
                why,
            } => write!(
                f,
                "GenerateRequestSuppliedRootUnavailable: {path} {entry_guid} is a supplied root, and {why}"
            ),
            Self::SuppliedRootField { field, found } => write!(
                f,
                "GenerateRequestSuppliedRootField: root.{field} {found:?} does not apply to a supplied root; leave it out (its class comes from the entry's class signature) or send MoStemMsa as msaClass"
            ),
            Self::InvalidSuppliedId { entry_guid, detail } => write!(
                f,
                "GenerateRequestInvalidSuppliedId: root.entryGuid {entry_guid:?} is not a lexicon entry id: {detail}"
            ),
            Self::UnknownRule { path, rule_id } => write!(
                f,
                "GenerateRequestUnknownRule: {path}.ruleId {rule_id:?} matches no compiled morphological rule"
            ),
            Self::RuleIdentityMismatch {
                path,
                rule_id,
                detail,
            } => write!(
                f,
                "GenerateRequestRuleIdentityMismatch: {path}.ruleId {rule_id:?} {detail}"
            ),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GenerateRequestV1 {
    schema_version: u32,
    root: AuthoredMorphemeRef,
    morphemes: Vec<AuthoredMorphemeRef>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AuthoredMorphemeRef {
    /// Required on `root` and when `ruleId` is omitted; optional alongside `ruleId` (cross-checked when sent).
    #[serde(default)]
    entry_guid: Option<String>,
    /// Required for a grammar entry unless `ruleId` is supplied; absent (not even `null`) for a supplied root.
    #[serde(default, deserialize_with = "deserialize_present_string")]
    msa_guid: Option<Option<String>>,
    #[serde(default)]
    msa_class: Option<AuthoredMsaClass>,
    /// Absent (not even `null`) for a supplied root; nullable for a grammar entry.
    #[serde(default, deserialize_with = "deserialize_present_string")]
    form_guid: Option<Option<String>>,
    /// Exact morphological rule trace key matching `constrain`'s `nextMorphemes[].ruleId`. Allowed on `morphemes[]` only.
    #[serde(default)]
    rule_id: Option<String>,
}

/// Preserves field presence vs explicit JSON `null`: absent -> `None`, `null` -> `Some(None)`, string -> `Some(Some(s))`.
fn deserialize_present_string<'de, D>(deserializer: D) -> Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Some(Option::deserialize(deserializer)?))
}

#[derive(Debug)]
enum AuthoredMsaClass {
    Stem,
    Inflectional,
    Derivational,
    UnclassifiedAffix,
    Unsupported(String),
}

impl AuthoredMsaClass {
    fn from_wire(value: String) -> Self {
        match value.as_str() {
            "MoStemMsa" => Self::Stem,
            "MoInflAffMsa" => Self::Inflectional,
            "MoDerivAffMsa" => Self::Derivational,
            "MoUnclassifiedAffixMsa" => Self::UnclassifiedAffix,
            _ => Self::Unsupported(value),
        }
    }

    fn class(&self) -> Option<FwClass> {
        match self {
            Self::Stem => Some(FwClass::MoStemMsa),
            Self::Inflectional => Some(FwClass::MoInflAffMsa),
            Self::Derivational => Some(FwClass::MoDerivAffMsa),
            Self::UnclassifiedAffix => Some(FwClass::MoUnclassifiedAffixMsa),
            Self::Unsupported(_) => None,
        }
    }

    fn wire_name(&self) -> &str {
        match self {
            Self::Stem => "MoStemMsa",
            Self::Inflectional => "MoInflAffMsa",
            Self::Derivational => "MoDerivAffMsa",
            Self::UnclassifiedAffix => "MoUnclassifiedAffixMsa",
            Self::Unsupported(value) => value,
        }
    }
}

impl<'de> serde::Deserialize<'de> for AuthoredMsaClass {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        String::deserialize(deserializer).map(Self::from_wire)
    }
}

/// The four FieldWorks MSA classes accepted for authored entry/MSA resolution.
pub const SUPPORTED_MSA_CLASSES: [FwClass; 4] = [
    FwClass::MoStemMsa,
    FwClass::MoInflAffMsa,
    FwClass::MoDerivAffMsa,
    FwClass::MoUnclassifiedAffixMsa,
];

/// Resolves an authored `(entry_guid, msa_guid)` across all four supported MSA classes,
/// returning the unique compiled owner and its [`FwClass`].
pub fn resolve_authored_morpheme_any_class(
    grammar: &Grammar,
    entry_guid: &str,
    msa_guid: &str,
) -> Result<(ResolvedMorphemeOwner, FwClass), SourceIdentityError> {
    let mut hits = Vec::new();
    let mut ambiguous = false;
    let mut unavailable = false;
    let mut unknown_entry = false;
    let mut not_owned = false;
    for class in SUPPORTED_MSA_CLASSES {
        match resolve_authored_morpheme(grammar, entry_guid, msa_guid, class) {
            Ok(found) => hits.push((found.owner, class)),
            Err(SourceIdentityError::AmbiguousIdentity) => ambiguous = true,
            Err(SourceIdentityError::EmptyLexicon) => {
                return Err(SourceIdentityError::EmptyLexicon);
            }
            Err(SourceIdentityError::AuthoredIdentityUnavailable) => unavailable = true,
            Err(SourceIdentityError::UnknownEntry) => unknown_entry = true,
            Err(SourceIdentityError::MsaNotOwnedByEntry) => not_owned = true,
            Err(SourceIdentityError::UnknownMsa | SourceIdentityError::UnsupportedMsaClass) => {}
        }
    }
    if unavailable {
        return Err(SourceIdentityError::AuthoredIdentityUnavailable);
    }
    if ambiguous || hits.len() > 1 {
        return Err(SourceIdentityError::AmbiguousIdentity);
    }
    match hits.pop() {
        Some(hit) => Ok(hit),
        None if unknown_entry => Err(SourceIdentityError::UnknownEntry),
        None if not_owned => Err(SourceIdentityError::MsaNotOwnedByEntry),
        None => Err(SourceIdentityError::UnknownMsa),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedMorphemeRef {
    pub entry_guid: String,
    pub msa_guid: String,
    /// When absent, the server resolves the MSA class from the compiled grammar (matching `effects`).
    pub msa_class: Option<FwClass>,
    /// The MoForm GUID the request forces, when it gave one.
    pub form_guid: Option<String>,
    /// Exact morphological rule trace key from `constrain` (`TraceRuleIdentities`), when supplied.
    pub rule_id: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ValidatedGenerateRequest {
    pub root: ValidatedMorphemeRef,
    pub morphemes: Vec<ValidatedMorphemeRef>,
}

pub fn parse_request_json(bytes: &[u8]) -> Result<ValidatedGenerateRequest, GenerateRequestError> {
    if bytes.len() > MAX_GENERATE_REQUEST_BYTES {
        return Err(GenerateRequestError::RequestTooLarge {
            limit: MAX_GENERATE_REQUEST_BYTES,
        });
    }
    let request: GenerateRequestV1 = serde_json::from_slice(bytes)
        .map_err(|error| GenerateRequestError::InvalidJson(error.to_string()))?;
    if request.schema_version != 1 {
        return Err(GenerateRequestError::UnsupportedSchemaVersion {
            found: request.schema_version,
        });
    }
    if request.morphemes.len().saturating_add(1) > MAX_GENERATE_REQUEST_MORPHEMES {
        return Err(GenerateRequestError::TooManyMorphemes {
            limit: MAX_GENERATE_REQUEST_MORPHEMES,
        });
    }

    let root = validate_morpheme_ref(request.root, "root", true)?;
    let morphemes = request
        .morphemes
        .into_iter()
        .enumerate()
        .map(|(index, item)| validate_morpheme_ref(item, &format!("morphemes[{index}]"), false))
        .collect::<Result<Vec<_>, _>>()?;
    if let Some(root_class) = root.msa_class {
        if root_class != FwClass::MoStemMsa {
            return Err(GenerateRequestError::WrongRootMsaClass {
                found: format_msa_class(root_class),
            });
        }
    }

    Ok(ValidatedGenerateRequest { root, morphemes })
}

/// One morpheme reference taken from a JSON value, validated as a request's own morphemes are; `path` names it in errors.
pub fn morpheme_ref_from_value(
    value: &serde_json::Value,
    path: &str,
) -> Result<ValidatedMorphemeRef, GenerateRequestError> {
    let item: AuthoredMorphemeRef = serde_json::from_value(value.clone())
        .map_err(|error| GenerateRequestError::InvalidJson(format!("{path}: {error}")))?;
    validate_morpheme_ref(item, path, false)
}

/// Whether `entry_guid` names a lexicon entry the user supplied (`pgl_...`) rather than a FieldWorks entry.
pub fn is_supplied_entry_id(entry_guid: &str) -> bool {
    entry_guid.starts_with("pgl_")
}

fn validate_morpheme_ref(
    item: AuthoredMorphemeRef,
    path: &str,
    may_be_supplied: bool,
) -> Result<ValidatedMorphemeRef, GenerateRequestError> {
    if let Some(raw_rule_id) = item.rule_id {
        if may_be_supplied {
            return Err(GenerateRequestError::InvalidJson(format!(
                "{path}: ruleId is only allowed on morphemes[]"
            )));
        }
        let rule_id = raw_rule_id.trim();
        if rule_id.is_empty() {
            return Err(GenerateRequestError::InvalidJson(format!(
                "{path}: ruleId must not be empty"
            )));
        }
        let entry_guid = match item.entry_guid {
            Some(eg) => {
                if is_supplied_entry_id(&eg) {
                    return Err(GenerateRequestError::SuppliedRootUnavailable {
                        path: format!("{path}.entryGuid"),
                        entry_guid: eg,
                        why: "only the request's root may be one",
                    });
                }
                if !is_canonical_guid(&eg) {
                    return Err(GenerateRequestError::NonCanonicalGuid {
                        path: format!("{path}.entryGuid"),
                        value: eg,
                    });
                }
                eg
            }
            None => String::new(),
        };
        let msa_guid = match item.msa_guid {
            Some(Some(mg)) => {
                if !is_canonical_guid(&mg) {
                    return Err(GenerateRequestError::NonCanonicalGuid {
                        path: format!("{path}.msaGuid"),
                        value: mg,
                    });
                }
                mg
            }
            Some(None) => {
                return Err(GenerateRequestError::InvalidJson(format!(
                    "{path}: msaGuid must be a string, got null"
                )));
            }
            None => String::new(),
        };
        let form_guid = item.form_guid.flatten();
        if let Some(form_guid) = form_guid.as_deref() {
            if !is_canonical_guid(form_guid) {
                return Err(GenerateRequestError::NonCanonicalGuid {
                    path: format!("{path}.formGuid"),
                    value: form_guid.into(),
                });
            }
        }
        let msa_class = match item.msa_class {
            Some(class) => {
                let Some(resolved) = class.class() else {
                    return Err(GenerateRequestError::UnsupportedMsaClass {
                        path: path.into(),
                        found: class.wire_name().into(),
                    });
                };
                Some(resolved)
            }
            None => None,
        };
        return Ok(ValidatedMorphemeRef {
            entry_guid,
            msa_guid,
            msa_class,
            form_guid,
            rule_id: Some(rule_id.to_string()),
        });
    }
    let entry_guid = item.entry_guid.ok_or_else(|| {
        GenerateRequestError::InvalidJson(format!("{path}: missing field `entryGuid`"))
    })?;
    if is_supplied_entry_id(&entry_guid) {
        if !may_be_supplied {
            return Err(GenerateRequestError::SuppliedRootUnavailable {
                path: format!("{path}.entryGuid"),
                entry_guid,
                why: "only the request's root may be one",
            });
        }
        pg_lexicon::EntryId::parse(&entry_guid).map_err(|e| {
            GenerateRequestError::InvalidSuppliedId {
                entry_guid: entry_guid.clone(),
                detail: e.message,
            }
        })?;
        if let Some(msa_guid) = item.msa_guid {
            return Err(GenerateRequestError::SuppliedRootField {
                field: "msaGuid",
                found: msa_guid.unwrap_or_else(|| "null".into()),
            });
        }
        if let Some(class) = &item.msa_class {
            if class.class() != Some(FwClass::MoStemMsa) {
                return Err(GenerateRequestError::SuppliedRootField {
                    field: "msaClass",
                    found: class.wire_name().into(),
                });
            }
        }
        if let Some(form_guid) = item.form_guid {
            return Err(GenerateRequestError::SuppliedRootField {
                field: "formGuid",
                found: form_guid.unwrap_or_else(|| "null".into()),
            });
        }
        return Ok(ValidatedMorphemeRef {
            entry_guid,
            msa_guid: String::new(),
            msa_class: Some(FwClass::MoStemMsa),
            form_guid: None,
            rule_id: None,
        });
    }
    let msa_guid = match item.msa_guid {
        Some(Some(guid)) => guid,
        Some(None) => {
            return Err(GenerateRequestError::InvalidJson(format!(
                "{path}: msaGuid must be a string, got null"
            )));
        }
        None => {
            return Err(GenerateRequestError::InvalidJson(format!(
                "{path}: missing field `msaGuid`"
            )));
        }
    };
    let form_guid = item.form_guid.flatten();
    let msa_class = match item.msa_class {
        Some(class) => {
            let Some(resolved) = class.class() else {
                return Err(GenerateRequestError::UnsupportedMsaClass {
                    path: path.into(),
                    found: class.wire_name().into(),
                });
            };
            Some(resolved)
        }
        None => None,
    };
    for (field, value) in [("entryGuid", &entry_guid), ("msaGuid", &msa_guid)] {
        if !is_canonical_guid(value) {
            return Err(GenerateRequestError::NonCanonicalGuid {
                path: format!("{path}.{field}"),
                value: value.clone(),
            });
        }
    }
    if let Some(form_guid) = form_guid.as_deref() {
        if !is_canonical_guid(form_guid) {
            return Err(GenerateRequestError::NonCanonicalGuid {
                path: format!("{path}.formGuid"),
                value: form_guid.into(),
            });
        }
    }
    Ok(ValidatedMorphemeRef {
        entry_guid,
        msa_guid,
        msa_class,
        form_guid,
        rule_id: None,
    })
}

pub fn is_canonical_guid(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => *byte == b'-',
            _ => byte.is_ascii_digit() || (b'a'..=b'f').contains(byte),
        })
}

pub fn format_msa_class(class: FwClass) -> String {
    match class {
        FwClass::MoStemMsa => "MoStemMsa",
        FwClass::MoInflAffMsa => "MoInflAffMsa",
        FwClass::MoDerivAffMsa => "MoDerivAffMsa",
        FwClass::MoUnclassifiedAffixMsa => "MoUnclassifiedAffixMsa",
        _ => "unsupported",
    }
    .into()
}

pub fn read_request_file(path: &str) -> Result<ValidatedGenerateRequest, GenerateRequestError> {
    let mut file = File::open(path).map_err(|error| GenerateRequestError::RequestRead {
        path: path.into(),
        detail: error.to_string(),
    })?;
    let mut bytes = Vec::with_capacity(MAX_GENERATE_REQUEST_BYTES + 1);
    file.by_ref()
        .take((MAX_GENERATE_REQUEST_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|error| GenerateRequestError::RequestRead {
            path: path.into(),
            detail: error.to_string(),
        })?;
    parse_request_json(&bytes)
}

/// What a validated request resolves to: the root, the other morphemes in request order, and the allomorph filter any `formGuid` implies.
pub struct ResolvedRequest {
    pub root: pg_grammar::model::LexEntryId,
    pub others: Vec<GenMorpheme>,
    pub filter: AllomorphFilter,
}

/// The allomorphs of `entry` whose compiled source carries `form_guid`; `UnknownForm` when none does.
fn allomorphs_of_form(
    grammar: &Grammar,
    entry: pg_grammar::model::LexEntryId,
    form_guid: &str,
    path: &str,
) -> Result<Vec<AllomorphId>, GenerateRequestError> {
    let admitted: Vec<AllomorphId> = grammar.entries[entry.0 as usize]
        .allomorphs
        .iter()
        .map(|allomorph| allomorph.id)
        .filter(|id| {
            grammar
                .allomorph_sources
                .get(id.0 as usize)
                .is_some_and(|source| {
                    source
                        .form_guids
                        .iter()
                        .any(|guid| guid.as_deref() == Some(form_guid))
                })
        })
        .collect();
    if admitted.is_empty() {
        return Err(GenerateRequestError::UnknownForm {
            path: path.into(),
            form_guid: form_guid.into(),
        });
    }
    Ok(admitted)
}

/// The compiled owners a validated request addresses, and the allomorph filter its `formGuid`s ask for.
pub fn resolve_request(
    grammar: &Grammar,
    request: &ValidatedGenerateRequest,
) -> Result<ResolvedRequest, GenerateRequestError> {
    resolve_request_cached(grammar, request, None)
}

pub(crate) fn resolve_request_cached(
    grammar: &Grammar,
    request: &ValidatedGenerateRequest,
    rule_identities: Option<&RuleIdentities>,
) -> Result<ResolvedRequest, GenerateRequestError> {
    if is_supplied_entry_id(&request.root.entry_guid) {
        return Err(GenerateRequestError::SuppliedRootUnavailable {
            path: "root.entryGuid".into(),
            entry_guid: request.root.entry_guid.clone(),
            why: "only a serve session whose `lexicon` holds it (or generate --requests --lexicon) can generate from one",
        });
    }
    let root = match request.root.msa_class {
        Some(msa_class) => resolve_fw_entry_msa(
            grammar,
            &request.root.entry_guid,
            &request.root.msa_guid,
            msa_class,
        )
        .map_err(|error| map_identity_error(error, &request.root))?,
        None => {
            if grammar.entries.is_empty() {
                return Err(GenerateRequestError::AuthoredIdentityUnavailable);
            }
            match resolve_authored_morpheme_any_class(
                grammar,
                &request.root.entry_guid,
                &request.root.msa_guid,
            )
            .map_err(|error| map_identity_error(error, &request.root))?
            {
                (ResolvedMorphemeOwner::LexicalEntry(entry), FwClass::MoStemMsa) => entry,
                (_, class) => {
                    return Err(GenerateRequestError::WrongRootMsaClass {
                        found: format_msa_class(class),
                    });
                }
            }
        }
    };
    let mut filter = AllomorphFilter::default();
    if let Some(form_guid) = request.root.form_guid.as_deref() {
        filter.root = Some(allomorphs_of_form(
            grammar,
            root,
            form_guid,
            "root.formGuid",
        )?);
    }
    let ResolvedOthers {
        others,
        filter: others_filter,
    } = resolve_others_cached(grammar, request, rule_identities)?;
    filter.others = others_filter.others;
    Ok(ResolvedRequest {
        root,
        others,
        filter,
    })
}

/// The request's morphemes after the root, resolved, and the allomorph filter their `formGuid`s imply (`root` left unset).
pub struct ResolvedOthers {
    pub others: Vec<GenMorpheme>,
    pub filter: AllomorphFilter,
}

/// Resolves `morphemes[].ruleId` against `TraceRuleIdentities` and cross-checks any accompanying identity fields.
fn resolve_by_rule_id(
    grammar: &Grammar,
    rule_by_key: &std::collections::HashMap<String, MRuleId>,
    path: &str,
    item: &ValidatedMorphemeRef,
    key: &str,
) -> Result<ResolvedMorphemeOwner, GenerateRequestError> {
    let Some(&mrid) = rule_by_key.get(key) else {
        return Err(GenerateRequestError::UnknownRule {
            path: path.into(),
            rule_id: key.into(),
        });
    };
    let has_entry = !item.entry_guid.is_empty();
    let has_msa = !item.msa_guid.is_empty();
    if has_entry || has_msa || item.msa_class.is_some() {
        let Some(morpheme) = grammar
            .mrules
            .get(mrid.0 as usize)
            .and_then(|d| d.morpheme())
        else {
            return Err(GenerateRequestError::RuleIdentityMismatch {
                path: path.into(),
                rule_id: key.into(),
                detail: "names a compounding rule, which has no entryGuid, msaGuid, or msaClass"
                    .into(),
            });
        };
        let Some(info) = grammar.morphemes.get(morpheme.0 as usize) else {
            return Err(GenerateRequestError::RuleIdentityMismatch {
                path: path.into(),
                rule_id: key.into(),
                detail: "has no morpheme metadata to match entryGuid, msaGuid, or msaClass".into(),
            });
        };
        if has_entry {
            let actual = info.owner.as_ref().map(|o| o.entry_guid.as_str());
            if actual != Some(item.entry_guid.as_str()) {
                return Err(GenerateRequestError::RuleIdentityMismatch {
                    path: path.into(),
                    rule_id: key.into(),
                    detail: format!("does not match entryGuid {:?}", item.entry_guid),
                });
            }
        }
        if has_msa {
            let rep = grammar.representative_msa(&item.msa_guid);
            if info.source_msa_guid.as_deref() != Some(rep) {
                return Err(GenerateRequestError::RuleIdentityMismatch {
                    path: path.into(),
                    rule_id: key.into(),
                    detail: format!("does not match msaGuid {:?}", item.msa_guid),
                });
            }
        }
        if let Some(expected_class) = item.msa_class {
            if info.source_msa_class != Some(expected_class) {
                return Err(GenerateRequestError::RuleIdentityMismatch {
                    path: path.into(),
                    rule_id: key.into(),
                    detail: format!(
                        "does not match msaClass {:?}",
                        format_msa_class(expected_class)
                    ),
                });
            }
        }
    }
    Ok(ResolvedMorphemeOwner::MorphologicalRule(mrid))
}

/// Returns the unique clitic affix-process rule compiled from a dual-compiled clitic `MoStemMsa` entry, if one exists.
fn unique_clitic_mrule(
    grammar: &Grammar,
    entry: pg_grammar::model::LexEntryId,
    entry_guid: &str,
    msa_guid: &str,
) -> Option<MRuleId> {
    let entry_def = grammar.entries.get(entry.0 as usize)?;
    let entry_info = grammar.morphemes.get(entry_def.morpheme.0 as usize)?;
    if entry_info.source_msa_class != Some(FwClass::MoStemMsa)
        || entry_info.source_infl_type_guid.is_some()
    {
        return None;
    }
    let rep = grammar.representative_msa(msa_guid);
    let mut matches = grammar
        .mrules
        .iter()
        .enumerate()
        .filter_map(|(index, rule)| {
            let MorphRuleDef::AffixProcess(def) = rule else {
                return None;
            };
            if !grammar.affix_rule_is_clitic(def) {
                return None;
            }
            let info = grammar.morphemes.get(def.morpheme.0 as usize)?;
            let owner_ok = info
                .owner
                .as_ref()
                .is_some_and(|owner| owner.entry_guid == entry_guid);
            (owner_ok
                && info.source_msa_guid.as_deref() == Some(rep)
                && info.source_msa_class == Some(FwClass::MoStemMsa)
                && info.source_infl_type_guid.is_none())
            .then_some(MRuleId(index as u32))
        });
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}

/// Returns whether `entry` can satisfy any authored compounding rule's non-head syntactic and MPR gates.
fn entry_matches_authored_compounding(
    grammar: &Grammar,
    entry: pg_grammar::model::LexEntryId,
) -> bool {
    let Some(entry_def) = grammar.entries.get(entry.0 as usize) else {
        return false;
    };
    let entry_syn = grammar.fs_interner.get(entry_def.syn_fs);
    grammar.mrules.iter().any(|rule| {
        let MorphRuleDef::Compounding(c) = rule else {
            return false;
        };
        if c.source_guid.is_none() {
            return false;
        }
        // Derived or inflected non-heads can change features or MPRs before compounding.
        if c.inflect_before_compounding || c.derive_before_compounding {
            return true;
        }
        pg_featstruct::is_unifiable(
            entry_syn,
            grammar.fs_interner.get(c.non_head_required_syn_fs),
        ) && c
            .non_head_prod_restrictions_mpr
            .compound_match(&entry_def.mpr)
    })
}

/// The compiled owners of the request's morphemes after the root; the root, grammar entry or supplied, is resolved apart.
pub fn resolve_others(
    grammar: &Grammar,
    request: &ValidatedGenerateRequest,
) -> Result<ResolvedOthers, GenerateRequestError> {
    resolve_others_cached(grammar, request, None)
}

pub(crate) fn resolve_others_cached(
    grammar: &Grammar,
    request: &ValidatedGenerateRequest,
    rule_identities: Option<&RuleIdentities>,
) -> Result<ResolvedOthers, GenerateRequestError> {
    let owned_rules;
    let rule_by_key = if request.morphemes.iter().any(|m| m.rule_id.is_some()) {
        if let Some(cached) = rule_identities {
            Some(&cached.key_to_rule)
        } else {
            owned_rules = RuleIdentities::build(grammar);
            Some(&owned_rules.key_to_rule)
        }
    } else {
        None
    };
    let mut filter = AllomorphFilter::default();
    let mut others = Vec::with_capacity(request.morphemes.len());
    for (index, item) in request.morphemes.iter().enumerate() {
        let item_path = format!("morphemes[{index}]");
        let owner = if let Some(rule_id) = item.rule_id.as_deref() {
            resolve_by_rule_id(
                grammar,
                rule_by_key.expect("built when any item has rule_id"),
                &item_path,
                item,
                rule_id,
            )?
        } else {
            let resolved = match item.msa_class {
                Some(msa_class) => {
                    resolve_authored_morpheme(grammar, &item.entry_guid, &item.msa_guid, msa_class)
                        .map(|found| found.owner)
                }
                None => {
                    resolve_authored_morpheme_any_class(grammar, &item.entry_guid, &item.msa_guid)
                        .map(|(owner, _)| owner)
                }
            }
            .map_err(|error| map_identity_error(error, item))?;
            // Promote dual-compiled clitic `MoStemMsa` entries to their clitic rule unless an authored compounding rule can take the entry as a non-head.
            match resolved {
                ResolvedMorphemeOwner::LexicalEntry(entry) if item.form_guid.is_none() => {
                    match unique_clitic_mrule(grammar, entry, &item.entry_guid, &item.msa_guid) {
                        Some(mrid) if !entry_matches_authored_compounding(grammar, entry) => {
                            ResolvedMorphemeOwner::MorphologicalRule(mrid)
                        }
                        _ => resolved,
                    }
                }
                _ => resolved,
            }
        };
        let path = format!("{item_path}.formGuid");
        let forms = match (&owner, item.form_guid.as_deref()) {
            (_, None) => None,
            (ResolvedMorphemeOwner::LexicalEntry(entry), Some(guid)) => {
                Some(allomorphs_of_form(grammar, *entry, guid, &path)?)
            }
            (ResolvedMorphemeOwner::MorphologicalRule(_), Some(guid)) => {
                return Err(GenerateRequestError::UnsupportedFormSelection {
                    path,
                    form_guid: guid.into(),
                })
            }
        };
        filter.others.push(forms);
        others.push(match owner {
            ResolvedMorphemeOwner::LexicalEntry(entry) => GenMorpheme::NonHead(entry),
            ResolvedMorphemeOwner::MorphologicalRule(rule) => GenMorpheme::Rule(rule),
        });
    }
    Ok(ResolvedOthers { others, filter })
}

pub fn generate_request_words(
    grammar: &std::sync::Arc<Grammar>,
    config: &pg_parse::EngineConfig,
    request: &ValidatedGenerateRequest,
) -> Result<Vec<String>, GenerateRequestError> {
    let ResolvedRequest {
        root,
        others,
        filter,
    } = resolve_request(grammar, request)?;

    let morpher = config
        .for_generation()
        .build(std::sync::Arc::clone(grammar));
    let outcome = morpher.generate_words_bounded_filtered(
        root,
        &others,
        pg_featstruct::FeatureStruct::EMPTY,
        &filter,
    );
    if let Some(reason) = outcome.stop_reason {
        return Err(GenerateRequestError::GenerationResourceLimit {
            detail: reason.to_string(),
        });
    }
    Ok(outcome.surfaces)
}

fn map_identity_error(
    error: SourceIdentityError,
    item: &ValidatedMorphemeRef,
) -> GenerateRequestError {
    match error {
        SourceIdentityError::EmptyLexicon | SourceIdentityError::AuthoredIdentityUnavailable => {
            GenerateRequestError::AuthoredIdentityUnavailable
        }
        SourceIdentityError::UnknownEntry => GenerateRequestError::UnknownEntry {
            entry_guid: item.entry_guid.clone(),
        },
        SourceIdentityError::UnknownMsa => GenerateRequestError::UnknownMsa {
            msa_guid: item.msa_guid.clone(),
        },
        SourceIdentityError::MsaNotOwnedByEntry => GenerateRequestError::MsaNotOwnedByEntry {
            entry_guid: item.entry_guid.clone(),
            msa_guid: item.msa_guid.clone(),
        },
        SourceIdentityError::AmbiguousIdentity => GenerateRequestError::AmbiguousIdentity {
            entry_guid: item.entry_guid.clone(),
            msa_guid: item.msa_guid.clone(),
        },
        SourceIdentityError::UnsupportedMsaClass => GenerateRequestError::UnsupportedMsaClass {
            path: "request".into(),
            found: item
                .msa_class
                .map(format_msa_class)
                .unwrap_or_else(|| "unknown".into()),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENTRY: &str = "00000000-0000-0000-0000-000000000030";
    const MSA: &str = "00000000-0000-0000-0000-000000000032";

    fn request(root_class: &str) -> String {
        format!(
            r#"{{"schemaVersion":1,"root":{{"entryGuid":"{ENTRY}","msaGuid":"{MSA}","msaClass":"{root_class}"}},"morphemes":[]}}"#
        )
    }

    #[test]
    fn generate_request_rejects_unknown_fields_at_every_object_level() {
        let json =
            request("MoStemMsa").replace("\"morphemes\":[]", "\"morphemes\":[],\"fallback\":true");
        assert!(matches!(
            parse_request_json(json.as_bytes()),
            Err(GenerateRequestError::InvalidJson(_))
        ));

        let json = request("MoStemMsa").replace("\"msaGuid\":", "\"extra\":1,\"msaGuid\":");
        assert!(matches!(
            parse_request_json(json.as_bytes()),
            Err(GenerateRequestError::InvalidJson(_))
        ));
    }

    #[test]
    fn generate_request_refuses_unsupported_versions_and_msa_classes() {
        let json = request("MoStemMsa").replace("schemaVersion\":1", "schemaVersion\":2");
        assert_eq!(
            parse_request_json(json.as_bytes()),
            Err(GenerateRequestError::UnsupportedSchemaVersion { found: 2 })
        );
        assert!(matches!(
            parse_request_json(request("MoCompoundRule").as_bytes()),
            Err(GenerateRequestError::UnsupportedMsaClass { .. })
        ));
    }

    #[test]
    fn generate_request_refuses_noncanonical_guids_and_wrong_root_class() {
        let invalid = request("MoStemMsa").replace(ENTRY, "00000000-0000-0000-0000-00000000003A");
        assert!(matches!(
            parse_request_json(invalid.as_bytes()),
            Err(GenerateRequestError::NonCanonicalGuid { .. })
        ));
        assert!(matches!(
            parse_request_json(request("MoInflAffMsa").as_bytes()),
            Err(GenerateRequestError::WrongRootMsaClass { .. })
        ));
    }

    #[test]
    fn generate_request_keeps_form_selectors_and_refuses_noncanonical_ones() {
        let root_form = request("MoStemMsa").replace(
            "\"msaClass\":\"MoStemMsa\"",
            "\"msaClass\":\"MoStemMsa\",\"formGuid\":\"00000000-0000-0000-0000-000000000031\"",
        );
        let parsed = parse_request_json(root_form.as_bytes()).expect("a canonical formGuid parses");
        assert_eq!(
            parsed.root.form_guid.as_deref(),
            Some("00000000-0000-0000-0000-000000000031")
        );
        let noncanonical = root_form.replace("000000000031", "00000000003G");
        assert!(matches!(
            parse_request_json(noncanonical.as_bytes()),
            Err(GenerateRequestError::NonCanonicalGuid { path, .. }) if path == "root.formGuid"
        ));
    }

    #[test]
    fn generate_request_enforces_finite_document_and_chain_limits() {
        assert_eq!(
            parse_request_json(&vec![b' '; MAX_GENERATE_REQUEST_BYTES + 1]),
            Err(GenerateRequestError::RequestTooLarge {
                limit: MAX_GENERATE_REQUEST_BYTES
            })
        );
        let extra = format!(
            "{{\"entryGuid\":\"{ENTRY}\",\"msaGuid\":\"{MSA}\",\"msaClass\":\"MoStemMsa\"}}"
        );
        let json = format!(
            "{{\"schemaVersion\":1,\"root\":{{\"entryGuid\":\"{ENTRY}\",\"msaGuid\":\"{MSA}\",\"msaClass\":\"MoStemMsa\"}},\"morphemes\":[{}]}}",
            std::iter::repeat_n(extra, MAX_GENERATE_REQUEST_MORPHEMES)
                .collect::<Vec<_>>()
                .join(",")
        );
        assert_eq!(
            parse_request_json(json.as_bytes()),
            Err(GenerateRequestError::TooManyMorphemes {
                limit: MAX_GENERATE_REQUEST_MORPHEMES
            })
        );
    }

    #[test]
    fn generate_request_accepts_omitted_or_null_msa_class() {
        let omitted = format!(
            r#"{{"schemaVersion":1,"root":{{"entryGuid":"{ENTRY}","msaGuid":"{MSA}"}},"morphemes":[{{"entryGuid":"{ENTRY}","msaGuid":"{MSA}"}}]}}"#
        );
        let parsed = parse_request_json(omitted.as_bytes()).expect("omitted msaClass parses");
        assert_eq!(parsed.root.msa_class, None);
        assert_eq!(parsed.morphemes[0].msa_class, None);

        let null_class = format!(
            r#"{{"schemaVersion":1,"root":{{"entryGuid":"{ENTRY}","msaGuid":"{MSA}","msaClass":null}},"morphemes":[]}}"#
        );
        let parsed = parse_request_json(null_class.as_bytes()).expect("null msaClass parses");
        assert_eq!(parsed.root.msa_class, None);
    }

    #[test]
    fn generate_request_refuses_explicit_null_msa_or_form_on_supplied_root() {
        let id = pg_lexicon::EntryId::from_bytes([0x11; 16])
            .as_str()
            .to_string();
        for field in ["msaGuid", "formGuid"] {
            let json = format!(
                r#"{{"schemaVersion":1,"root":{{"entryGuid":"{id}","{field}":null}},"morphemes":[]}}"#
            );
            assert_eq!(
                parse_request_json(json.as_bytes()),
                Err(GenerateRequestError::SuppliedRootField {
                    field,
                    found: "null".into(),
                }),
                "{field}"
            );
        }
        let null_grammar_msa = format!(
            r#"{{"schemaVersion":1,"root":{{"entryGuid":"{ENTRY}","msaGuid":null}},"morphemes":[]}}"#
        );
        assert!(matches!(
            parse_request_json(null_grammar_msa.as_bytes()),
            Err(GenerateRequestError::InvalidJson(msg)) if msg.contains("got null")
        ));
    }

    #[test]
    fn generate_request_validates_rule_id_syntax_and_rejects_on_root() {
        let rule_only = format!(
            r#"{{"schemaVersion":1,"root":{{"entryGuid":"{ENTRY}","msaGuid":"{MSA}"}},"morphemes":[{{"ruleId":"affix-key#mrule#1"}}]}}"#
        );
        let parsed = parse_request_json(rule_only.as_bytes()).expect("ruleId-only parses");
        assert_eq!(
            parsed.morphemes[0].rule_id.as_deref(),
            Some("affix-key#mrule#1")
        );
        assert_eq!(parsed.morphemes[0].entry_guid, "");
        assert_eq!(parsed.morphemes[0].msa_guid, "");

        let with_ids = format!(
            r#"{{"schemaVersion":1,"root":{{"entryGuid":"{ENTRY}","msaGuid":"{MSA}"}},"morphemes":[{{"ruleId":"affix-key","entryGuid":"{ENTRY}","msaGuid":"{MSA}","msaClass":"MoInflAffMsa"}}]}}"#
        );
        let parsed = parse_request_json(with_ids.as_bytes()).expect("ruleId + ids parses");
        assert_eq!(parsed.morphemes[0].rule_id.as_deref(), Some("affix-key"));
        assert_eq!(parsed.morphemes[0].entry_guid, ENTRY);
        assert_eq!(parsed.morphemes[0].msa_guid, MSA);
        assert_eq!(parsed.morphemes[0].msa_class, Some(FwClass::MoInflAffMsa));

        let on_root = format!(
            r#"{{"schemaVersion":1,"root":{{"entryGuid":"{ENTRY}","msaGuid":"{MSA}","ruleId":"r1"}},"morphemes":[]}}"#
        );
        assert!(matches!(
            parse_request_json(on_root.as_bytes()),
            Err(GenerateRequestError::InvalidJson(msg)) if msg.contains("ruleId")
        ));

        let empty_rule = format!(
            r#"{{"schemaVersion":1,"root":{{"entryGuid":"{ENTRY}","msaGuid":"{MSA}"}},"morphemes":[{{"ruleId":"  "}}]}}"#
        );
        assert!(matches!(
            parse_request_json(empty_rule.as_bytes()),
            Err(GenerateRequestError::InvalidJson(msg)) if msg.contains("must not be empty")
        ));

        let missing_entry_no_rule = format!(
            r#"{{"schemaVersion":1,"root":{{"entryGuid":"{ENTRY}","msaGuid":"{MSA}"}},"morphemes":[{{"msaGuid":"{MSA}"}}]}}"#
        );
        assert!(matches!(
            parse_request_json(missing_entry_no_rule.as_bytes()),
            Err(GenerateRequestError::InvalidJson(msg)) if msg.contains("entryGuid")
        ));
    }
}
