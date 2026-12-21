//! Closed, versioned requests for exact FieldWorks MSA-addressed generation.

use std::fs::File;
use std::io::Read;

use pg_grammar::model::{AllomorphId, Grammar};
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
    /// A supplied `pgl_` root where no session lexicon can hold it: a cold `generate`, or a morpheme other than the root.
    SuppliedRootUnavailable {
        path: String,
        entry_guid: String,
        why: &'static str,
    },
    /// A supplied root request that names an MSA, or a class other than a stem: a supplied root has neither.
    SuppliedRootField {
        field: &'static str,
        found: String,
    },
    /// A `pgl_` id that is not a lexicon entry id.
    InvalidSuppliedId {
        entry_guid: String,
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
            Self::MixedSelectors => write!(
                f,
                "GenerateRequestMixedSelectors: use either positional <MorphemeId> selectors or --request <request.json>, not both"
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
    entry_guid: String,
    /// Required for a grammar entry; a supplied root has no MSA, so it is refused there.
    #[serde(default)]
    msa_guid: Option<String>,
    /// Required for a grammar entry; a supplied root takes its class from its class signature.
    #[serde(default)]
    msa_class: Option<AuthoredMsaClass>,
    #[serde(default)]
    form_guid: Option<String>,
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedMorphemeRef {
    pub entry_guid: String,
    pub msa_guid: String,
    pub msa_class: FwClass,
    /// The MoForm GUID the request forces, when it gave one.
    pub form_guid: Option<String>,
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
    if root.msa_class != FwClass::MoStemMsa {
        return Err(GenerateRequestError::WrongRootMsaClass {
            found: format_msa_class(root.msa_class),
        });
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

/// Whether `entry_guid` names a lexicon entry the user supplied (`pgl_...`) and not a FieldWorks entry.
pub fn is_supplied_entry_id(entry_guid: &str) -> bool {
    entry_guid.starts_with("pgl_")
}

fn validate_morpheme_ref(
    item: AuthoredMorphemeRef,
    path: &str,
    may_be_supplied: bool,
) -> Result<ValidatedMorphemeRef, GenerateRequestError> {
    if is_supplied_entry_id(&item.entry_guid) {
        if !may_be_supplied {
            return Err(GenerateRequestError::SuppliedRootUnavailable {
                path: format!("{path}.entryGuid"),
                entry_guid: item.entry_guid,
                why: "only the request's root may be one",
            });
        }
        pg_lexicon::EntryId::parse(&item.entry_guid).map_err(|e| {
            GenerateRequestError::InvalidSuppliedId {
                entry_guid: item.entry_guid.clone(),
                detail: e.message,
            }
        })?;
        if let Some(msa_guid) = item.msa_guid {
            return Err(GenerateRequestError::SuppliedRootField {
                field: "msaGuid",
                found: msa_guid,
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
                found: form_guid,
            });
        }
        return Ok(ValidatedMorphemeRef {
            entry_guid: item.entry_guid,
            msa_guid: String::new(),
            msa_class: FwClass::MoStemMsa,
            form_guid: None,
        });
    }
    let missing =
        |field: &str| GenerateRequestError::InvalidJson(format!("{path}: missing field `{field}`"));
    let msa_guid = item.msa_guid.ok_or_else(|| missing("msaGuid"))?;
    let item_msa_class = item.msa_class.ok_or_else(|| missing("msaClass"))?;
    let Some(msa_class) = item_msa_class.class() else {
        return Err(GenerateRequestError::UnsupportedMsaClass {
            path: path.into(),
            found: item_msa_class.wire_name().into(),
        });
    };
    for (field, value) in [("entryGuid", &item.entry_guid), ("msaGuid", &msa_guid)] {
        if !is_canonical_guid(value) {
            return Err(GenerateRequestError::NonCanonicalGuid {
                path: format!("{path}.{field}"),
                value: value.clone(),
            });
        }
    }
    if let Some(form_guid) = item.form_guid.as_deref() {
        if !is_canonical_guid(form_guid) {
            return Err(GenerateRequestError::NonCanonicalGuid {
                path: format!("{path}.formGuid"),
                value: form_guid.into(),
            });
        }
    }
    Ok(ValidatedMorphemeRef {
        entry_guid: item.entry_guid,
        msa_guid,
        msa_class,
        form_guid: item.form_guid,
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
    if is_supplied_entry_id(&request.root.entry_guid) {
        return Err(GenerateRequestError::SuppliedRootUnavailable {
            path: "root.entryGuid".into(),
            entry_guid: request.root.entry_guid.clone(),
            why: "only a serve session whose `lexicon` holds it can generate from one",
        });
    }
    let root = resolve_fw_entry_msa(
        grammar,
        &request.root.entry_guid,
        &request.root.msa_guid,
        request.root.msa_class,
    )
    .map_err(|error| map_identity_error(error, &request.root))?;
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
    } = resolve_others(grammar, request)?;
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

/// The compiled owners of the request's morphemes after the root; the root, grammar entry or supplied, is resolved apart.
pub fn resolve_others(
    grammar: &Grammar,
    request: &ValidatedGenerateRequest,
) -> Result<ResolvedOthers, GenerateRequestError> {
    let mut filter = AllomorphFilter::default();
    let mut others = Vec::with_capacity(request.morphemes.len());
    for (index, item) in request.morphemes.iter().enumerate() {
        let resolved =
            resolve_authored_morpheme(grammar, &item.entry_guid, &item.msa_guid, item.msa_class)
                .map_err(|error| map_identity_error(error, item))?;
        let path = format!("morphemes[{index}].formGuid");
        let forms = match (&resolved.owner, item.form_guid.as_deref()) {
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
        others.push(match resolved.owner {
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
            found: format_msa_class(item.msa_class),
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
}
