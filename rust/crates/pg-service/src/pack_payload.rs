//! Encodes and decodes `.pgpack` container v2 `RUNT` (Option C) and `META` payloads (`#138`).
//!
//! [`crate::intern_pack_guids`] turns both sections' JSON into payload format 2.
//!
//! `RUNT` carries a versioned [`RuntimePayload`] containing the pure runtime `Grammar` tables
//! (with display-only `sense_glosses` and `entry_citation_forms` cleared so they remain separable
//! from display catalog metadata per Epic `#1484`). `META` carries [`PackMetadata`]: writing
//! systems, `grammarId`, `semantic_hash`, `writing_system_digest`, and display catalog maps.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use pg_grammar::catalog::GrammarCatalog;
use pg_grammar::model::{
    AffixTemplateDef, AllomorphOwner, AllomorphSource, FamilyDef, Grammar, LexEntryDef,
    MorphRuleDef, MorphemeInfo, MprFeatureDef, MprGroup, NaturalClass, PhonRuleDef,
    SkippedAllomorphPart, SkippedClassMember, SkippedPatternNode, SkippedPhonRule, StemNameDef,
    StratumDef,
};
use pg_pack::{PackLimits, ReadPack, Tier0AcceptedList, Tier0Error};
use pg_snapshot::{InventoryKind, WritingSystem};
use serde::{Deserialize, Serialize};

use crate::pack_guid_table::{expand_metadata, expand_runtime};
use crate::rich_trace::TraceMetadata;
use crate::session::{GrammarSource, LoadReport, Session};

/// The `RUNT` payload format [`crate::intern_pack_guids`] writes, with a GUID table shared with `META`.
pub const RUNTIME_PAYLOAD_FORMAT_VERSION: u32 = 2;
/// Every `RUNT` payload format this build reads: format 1 is plain JSON.
pub const SUPPORTED_RUNTIME_PAYLOAD_FORMATS: [u32; 2] = [1, RUNTIME_PAYLOAD_FORMAT_VERSION];
/// The `payload_format_version` member of the `RUNT` JSON, the same in formats 1 and 2.
const RUNTIME_JSON_VERSION: u32 = 1;
/// Current `META` payload format version inside `.pgpack` container v2.
pub const PACK_METADATA_VERSION: u32 = 1;

/// Errors raised when encoding or decoding `.pgpack` `RUNT`, `META`, `T0AC`, or `SCRN` payloads.
#[derive(Debug)]
pub enum PackPayloadError {
    EncodeRuntime(String),
    DecodeRuntime(String),
    UnsupportedRuntimeFormat {
        found: u32,
    },
    EncodeMetadata(String),
    DecodeMetadata(String),
    UnsupportedMetadataVersion {
        found: u32,
    },
    MetadataExceedsLimit {
        declared: usize,
        limit: usize,
    },
    MetadataGrammarIdMismatch {
        manifest: String,
        meta: String,
    },
    MetadataHashMismatch {
        grammar_id: String,
        field: &'static str,
    },
    IncompatibleRuntimeFeatures {
        required: Box<pg_pack::RequiredRuntimeFeatures>,
        provided: Box<pg_pack::ProvidedRuntimeFeatures>,
    },
    MissingMetadata,
    /// The pack's unpacked bytes, counting `RUNT` and `META` after GUID expansion, pass [`PackLimits::max_total_unpacked_bytes`].
    TotalUnpackedExceedsLimit {
        declared: u64,
        limit: u64,
    },
    Tier0(Tier0Error),
    Screen(String),
    GzipUnavailable {
        what: &'static str,
    },
    Decompress {
        what: &'static str,
        detail: String,
    },
    Session(String),
}

impl std::fmt::Display for PackPayloadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EncodeRuntime(e) => write!(f, "failed to serialize runtime payload: {e}"),
            Self::DecodeRuntime(e) => write!(f, "failed to decode runtime payload: {e}"),
            Self::UnsupportedRuntimeFormat { found } => write!(
                f,
                "unsupported runtime payload format version {found} (supported: {SUPPORTED_RUNTIME_PAYLOAD_FORMATS:?})"
            ),
            Self::EncodeMetadata(e) => write!(f, "failed to serialize pack metadata: {e}"),
            Self::DecodeMetadata(e) => write!(f, "failed to decode pack metadata: {e}"),
            Self::UnsupportedMetadataVersion { found } => write!(
                f,
                "unsupported pack metadata version {found} (expected {PACK_METADATA_VERSION})"
            ),
            Self::MetadataExceedsLimit { declared, limit } => {
                write!(f, "metadata payload length {declared} exceeds limit of {limit} byte(s)")
            }
            Self::MetadataGrammarIdMismatch { manifest, meta } => write!(
                f,
                "META grammarId {meta:?} does not match MNFT grammarId {manifest:?}"
            ),
            Self::MetadataHashMismatch { grammar_id, field } => write!(
                f,
                "META {field} does not match grammarId {grammar_id:?}"
            ),
            Self::IncompatibleRuntimeFeatures { required, provided } => write!(
                f,
                "pack requires runtime features this engine does not provide: required={required:?} provided={provided:?}"
            ),
            Self::MissingMetadata => write!(
                f,
                "missing META section required to reconstruct grammarId and writing systems"
            ),
            Self::TotalUnpackedExceedsLimit { declared, limit } => write!(
                f,
                "expanded pack is {declared} unpacked byte(s), over the limit of {limit}"
            ),
            Self::Tier0(e) => write!(f, "invalid T0AC section: {e}"),
            Self::Screen(e) => write!(f, "failed to decode SCRN cascade payload: {e}"),
            Self::GzipUnavailable { what } => write!(
                f,
                "gzip decompression requested for {what}, but this build lacks gzip support (wasm32 needs pg-service/pack-gzip)"
            ),
            Self::Decompress { what, detail } => write!(f, "failed to decompress {what}: {detail}"),
            Self::Session(e) => write!(f, "session error: {e}"),
        }
    }
}

impl std::error::Error for PackPayloadError {}

impl From<Tier0Error> for PackPayloadError {
    fn from(err: Tier0Error) -> Self {
        Self::Tier0(err)
    }
}

/// Versioned `RUNT` section payload: pure runtime `Grammar` tables (display maps omitted).
#[derive(Serialize, Deserialize)]
pub struct RuntimePayload {
    pub payload_format_version: u32,
    pub grammar: Grammar,
}

/// Versioned `META` section payload: grammar identity, writing systems, and display catalog.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PackMetadata {
    pub metadata_version: u32,
    pub grammar_id: String,
    pub semantic_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grammar_hash_semantics: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub writing_system_digest: Option<String>,
    pub source_kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grammar_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_name: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub vernacular_writing_systems: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub analysis_writing_systems: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub writing_systems: Vec<WritingSystem>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exemplar_characters: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub sense_glosses: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub entry_citation_forms: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lexicon_catalog: Option<pg_grammar::catalog::CatalogLexicon>,
}

impl PackMetadata {
    /// Clones display-only catalog maps from this metadata section into a [`GrammarCatalog`].
    pub fn catalog(&self) -> GrammarCatalog {
        GrammarCatalog::new(
            self.sense_glosses.clone(),
            self.entry_citation_forms.clone(),
        )
        .with_lexicon_catalog(self.lexicon_catalog.clone())
    }
}

/// Decoded `.pgpack` v2 sections ready to instantiate a [`Session`] or grammar slot.
pub struct LoadedPackBundle {
    pub grammar: Arc<Grammar>,
    pub source: GrammarSource,
    pub pack_metadata: PackMetadata,
    pub trace_metadata: TraceMetadata,
    pub text_policy: Option<String>,
    pub tier0: Option<Tier0AcceptedList>,
    pub training_payload: Option<Vec<u8>>,
    pub max_training_bytes: usize,
    /// Optional unsigned `MLM1` Enhancer Morph-LM payload from container v2 (ADR 0038).
    pub morphlm_payload: Option<Vec<u8>>,
    pub max_morphlm_bytes: usize,
    /// Optional unsigned `MLV1` Enhancer Morph-LM vocabulary index JSON from container v2.
    pub morphlm_vocab_payload: Option<Vec<u8>>,
    pub max_morphlm_vocab_bytes: usize,
    /// Optional unsigned `SWGT` speller-weights payload from container v2.
    pub speller_weights_payload: Option<Vec<u8>>,
    pub max_speller_weights_bytes: usize,
    pub screen_layers: Option<pg_cascade::CascadeLayers>,
    /// The finished screen of `screen_layers`, when the pack carries one.
    pub screen_tables: Option<pg_cascade::screen::Screen>,
    /// [`ReadPack::total_unpacked_bytes`] plus what GUID expansion added to `RUNT` and `META`.
    pub total_unpacked_bytes: u64,
}

impl LoadedPackBundle {
    /// The load diagnostics a pack's grammar has: a pack carries no import warnings, so only those read from the grammar itself.
    pub fn load_diagnostics(&self) -> serde_json::Value {
        let diagnostics: Vec<_> = pg_grammar::unsupported_rules::unsupported_rule_warnings(
            &self.grammar,
        )
        .iter()
        .map(pg_grammar::grammar_health::diagnostic::GrammarHealthDiagnostic::from_import_warning)
        .collect();
        serde_json::to_value(&diagnostics).expect("diagnostics serialize")
    }
}

/// Binds `pg_cascade::DecodeLimits` from `limits.version.max_screen_bytes`.
pub fn decode_limits_for_pack(limits: &PackLimits) -> pg_cascade::DecodeLimits {
    let max_bytes = usize::try_from(limits.version.max_screen_bytes).unwrap_or(usize::MAX);
    #[cfg(target_arch = "wasm32")]
    {
        pg_cascade::DecodeLimits::for_wasm(max_bytes)
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        pg_cascade::DecodeLimits::for_native(max_bytes)
    }
}

/// Encoded `RUNT` bytes plus the display-only [`GrammarCatalog`] separated into `META`.
pub struct EncodedRuntime {
    pub bytes: Vec<u8>,
    pub catalog: GrammarCatalog,
}

/// Borrows `Grammar` fields directly for streaming JSON serialization without a DOM copy.
#[derive(Serialize)]
struct PureGrammar<'a> {
    name: &'a Option<String>,
    phon_features: &'a pg_grammar::featsys::PhonFeatureSystem,
    char_tables: &'a [pg_grammar::chardef::CharDefTable],
    syn_features: &'a pg_grammar::model::SynFeatureSystem,
    fs_interner: &'a pg_featstruct::Interner<pg_featstruct::FeatureStruct>,
    mpr_names: &'a [String],
    mpr_features: &'a [MprFeatureDef],
    mpr_groups: &'a [MprGroup],
    stem_names: &'a [StemNameDef],
    families: &'a [FamilyDef],
    natural_classes: &'a [NaturalClass],
    morphemes: &'a [MorphemeInfo],
    allomorph_owners: &'a [AllomorphOwner],
    allomorph_sources: &'a [AllomorphSource],
    prules: &'a [PhonRuleDef],
    skipped_prules: &'a [SkippedPhonRule],
    skipped_class_members: &'a [SkippedClassMember],
    skipped_pattern_nodes: &'a [SkippedPatternNode],
    skipped_allomorph_parts: &'a [SkippedAllomorphPart],
    mrules: &'a [MorphRuleDef],
    templates: &'a [AffixTemplateDef],
    entries: &'a [LexEntryDef],
    strata: &'a [StratumDef],
    deletion_reapplications: u32,
    max_stem_count: u32,
    always_enforce_final_templates: bool,
    merge_equivalent_analyses: bool,
    representative_msas: &'a BTreeMap<String, String>,
    sense_msas: &'a BTreeMap<String, (String, String)>,
    sense_glosses: &'a BTreeMap<String, String>,
    entry_citation_forms: &'a BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    lexicon_catalog: &'a Option<pg_grammar::catalog::CatalogLexicon>,
    guess_roots: bool,
    rejected_kinds: &'a BTreeSet<InventoryKind>,
    unplaced_environments: &'a BTreeSet<String>,
    class_names_collide: bool,
}

/// Encodes `grammar` into a `RUNT` section (JSON bytes) and extracts display maps for `META`.
pub fn encode_runtime_payload(grammar: &Grammar) -> Result<EncodedRuntime, PackPayloadError> {
    #[derive(Serialize)]
    struct WireRuntime<'a> {
        payload_format_version: u32,
        grammar: PureGrammar<'a>,
    }

    let empty = BTreeMap::new();
    let wire = WireRuntime {
        payload_format_version: RUNTIME_JSON_VERSION,
        grammar: PureGrammar {
            name: &grammar.name,
            phon_features: &grammar.phon_features,
            char_tables: &grammar.char_tables,
            syn_features: &grammar.syn_features,
            fs_interner: &grammar.fs_interner,
            mpr_names: &grammar.mpr_names,
            mpr_features: &grammar.mpr_features,
            mpr_groups: &grammar.mpr_groups,
            stem_names: &grammar.stem_names,
            families: &grammar.families,
            natural_classes: &grammar.natural_classes,
            morphemes: &grammar.morphemes,
            allomorph_owners: &grammar.allomorph_owners,
            allomorph_sources: &grammar.allomorph_sources,
            prules: &grammar.prules,
            skipped_prules: &grammar.skipped_prules,
            skipped_class_members: &grammar.skipped_class_members,
            skipped_pattern_nodes: &grammar.skipped_pattern_nodes,
            skipped_allomorph_parts: &grammar.skipped_allomorph_parts,
            mrules: &grammar.mrules,
            templates: &grammar.templates,
            entries: &grammar.entries,
            strata: &grammar.strata,
            deletion_reapplications: grammar.deletion_reapplications,
            max_stem_count: grammar.max_stem_count,
            always_enforce_final_templates: grammar.always_enforce_final_templates,
            merge_equivalent_analyses: grammar.merge_equivalent_analyses,
            representative_msas: &grammar.representative_msas,
            sense_msas: &grammar.sense_msas,
            sense_glosses: &empty,
            entry_citation_forms: &empty,
            lexicon_catalog: &None,
            guess_roots: grammar.guess_roots,
            rejected_kinds: &grammar.rejected_kinds,
            unplaced_environments: &grammar.unplaced_environments,
            class_names_collide: grammar.class_names_collide,
        },
    };
    let bytes =
        serde_json::to_vec(&wire).map_err(|e| PackPayloadError::EncodeRuntime(e.to_string()))?;

    Ok(EncodedRuntime {
        bytes,
        catalog: GrammarCatalog::from_grammar(grammar),
    })
}

/// Encodes [`PackMetadata`] into canonical JSON bytes for the v2 `META` section.
pub fn encode_pack_metadata(meta: &PackMetadata) -> Result<Vec<u8>, PackPayloadError> {
    serde_json::to_vec(meta).map_err(|e| PackPayloadError::EncodeMetadata(e.to_string()))
}

/// Builds [`PackMetadata`] from `TraceMetadata`, `grammar_id`, `source`, and separated [`GrammarCatalog`].
pub fn build_pack_metadata(
    grammar_id: String,
    source: &GrammarSource,
    metadata: &TraceMetadata,
    catalog: GrammarCatalog,
) -> PackMetadata {
    PackMetadata {
        metadata_version: PACK_METADATA_VERSION,
        grammar_id,
        semantic_hash: source.semantic_hash.clone(),
        grammar_hash_semantics: metadata.grammar_hash_semantics.clone(),
        writing_system_digest: source.writing_system_digest.clone(),
        source_kind: metadata.source_kind.clone(),
        grammar_name: metadata.grammar_name.clone(),
        project_name: metadata.project_name.clone(),
        vernacular_writing_systems: metadata.vernacular_writing_systems.clone(),
        analysis_writing_systems: metadata.analysis_writing_systems.clone(),
        writing_systems: metadata.writing_systems.clone(),
        exemplar_characters: metadata.exemplar_characters.clone(),
        sense_glosses: catalog.sense_glosses,
        entry_citation_forms: catalog.entry_citation_forms,
        lexicon_catalog: catalog.lexicon_catalog,
    }
}

fn verify_metadata_identity(
    manifest_grammar_id: &str,
    meta: &PackMetadata,
) -> Result<(), PackPayloadError> {
    if meta.grammar_id != manifest_grammar_id {
        return Err(PackPayloadError::MetadataGrammarIdMismatch {
            manifest: manifest_grammar_id.to_string(),
            meta: meta.grammar_id.clone(),
        });
    }
    if let Some(rest) = meta.grammar_id.strip_prefix("pg1:") {
        let mut parts = rest.split(':');
        if let (Some(id_semantic), Some(id_ws)) = (parts.next(), parts.next()) {
            let expected_semantic: String = meta.semantic_hash.chars().take(32).collect();
            if expected_semantic != id_semantic {
                return Err(PackPayloadError::MetadataHashMismatch {
                    grammar_id: meta.grammar_id.clone(),
                    field: "semantic_hash",
                });
            }
            let expected_ws = meta
                .writing_system_digest
                .as_deref()
                .map_or_else(|| "none".to_string(), |d| d.chars().take(16).collect());
            if expected_ws != id_ws {
                return Err(PackPayloadError::MetadataHashMismatch {
                    grammar_id: meta.grammar_id.clone(),
                    field: "writing_system_digest",
                });
            }
        }
    }
    Ok(())
}

fn maybe_gunzip<'a>(
    what: &'static str,
    bytes: &'a [u8],
    flags: u32,
    max_bytes: u64,
) -> Result<Cow<'a, [u8]>, PackPayloadError> {
    if flags & pg_pack::SECTION_FLAG_GZIP == 0 {
        return Ok(Cow::Borrowed(bytes));
    }
    #[cfg(any(not(target_arch = "wasm32"), feature = "pack-gzip"))]
    {
        use std::io::Read;
        let mut out = Vec::new();
        let take_limit = max_bytes.saturating_add(1);
        let mut decoder = flate2::read::MultiGzDecoder::new(bytes).take(take_limit);
        decoder
            .read_to_end(&mut out)
            .map_err(|e| PackPayloadError::Decompress {
                what,
                detail: e.to_string(),
            })?;
        if out.len() as u64 > max_bytes {
            return Err(PackPayloadError::Decompress {
                what,
                detail: format!("decompressed payload exceeds {max_bytes} bytes"),
            });
        }
        Ok(Cow::Owned(out))
    }
    #[cfg(all(target_arch = "wasm32", not(feature = "pack-gzip")))]
    {
        let _ = (what, max_bytes);
        Err(PackPayloadError::GzipUnavailable { what })
    }
}

/// Native runtime-feature set this build provides for ADR 0004 `required ⊆ provided` checks.
pub fn provided_runtime_features() -> pg_pack::ProvidedRuntimeFeatures {
    let semver = (
        env!("CARGO_PKG_VERSION_MAJOR").parse().unwrap_or(0),
        env!("CARGO_PKG_VERSION_MINOR").parse().unwrap_or(0),
        env!("CARGO_PKG_VERSION_PATCH").parse().unwrap_or(0),
    );
    pg_pack::ProvidedRuntimeFeatures {
        payload_format_versions: SUPPORTED_RUNTIME_PAYLOAD_FORMATS.to_vec(),
        runtime_operations: vec![
            pg_health::runtime_features::RUNTIME_FEATURE_REDUPLICATION_PEEL.to_string(),
        ],
        foma_feature_level: 1,
        hc_port_semver: semver,
        extensions: Vec::new(),
    }
}

/// Decodes a validated [`ReadPack`] into runtime `Grammar`, `PackMetadata`, `T0AC`, and optional `SCRN`.
pub fn decode_pack_bundle(
    read: &ReadPack,
    limits: &PackLimits,
) -> Result<LoadedPackBundle, PackPayloadError> {
    let provided = provided_runtime_features();
    if !read
        .manifest
        .required_runtime_features
        .satisfied_by(&provided)
    {
        return Err(PackPayloadError::IncompatibleRuntimeFeatures {
            required: Box::new(read.manifest.required_runtime_features.clone()),
            provided: Box::new(provided),
        });
    }

    let runtime_bytes = maybe_gunzip(
        "RUNT",
        &read.runtime_payload,
        read.runtime_flags,
        limits.version.max_runtime_payload_bytes,
    )?;
    let stored_runtime_len = runtime_bytes.len();
    let (runtime_bytes, guids) =
        expand_runtime(&runtime_bytes, limits.version.max_runtime_payload_bytes)?;
    #[derive(Deserialize)]
    struct RuntimeVersionPeek {
        payload_format_version: u32,
    }
    let runtime_ver: RuntimeVersionPeek = serde_json::from_slice(&runtime_bytes)
        .map_err(|e| PackPayloadError::DecodeRuntime(e.to_string()))?;
    if runtime_ver.payload_format_version != RUNTIME_JSON_VERSION {
        return Err(PackPayloadError::UnsupportedRuntimeFormat {
            found: runtime_ver.payload_format_version,
        });
    }
    let mut runtime: RuntimePayload = serde_json::from_slice(&runtime_bytes)
        .map_err(|e| PackPayloadError::DecodeRuntime(e.to_string()))?;

    let raw_meta = read
        .meta_payload
        .as_deref()
        .ok_or(PackPayloadError::MissingMetadata)?;
    let meta_bytes = maybe_gunzip(
        "META",
        raw_meta,
        read.meta_flags,
        limits.version.max_meta_bytes,
    )?;
    let stored_meta_len = meta_bytes.len();
    let meta_bytes = expand_metadata(&meta_bytes, guids.as_ref(), limits.version.max_meta_bytes)?;
    let expansion = runtime_bytes.len().saturating_sub(stored_runtime_len) as u64
        + meta_bytes.len().saturating_sub(stored_meta_len) as u64;
    let total_unpacked_bytes = read.total_unpacked_bytes.saturating_add(expansion);
    if let Some(limit) = limits.max_total_unpacked_bytes {
        if total_unpacked_bytes > limit {
            return Err(PackPayloadError::TotalUnpackedExceedsLimit {
                declared: total_unpacked_bytes,
                limit,
            });
        }
    }
    let max_meta = usize::try_from(limits.version.max_meta_bytes).unwrap_or(usize::MAX);
    if meta_bytes.len() > max_meta {
        return Err(PackPayloadError::MetadataExceedsLimit {
            declared: meta_bytes.len(),
            limit: max_meta,
        });
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct MetaVersionPeek {
        metadata_version: u32,
    }
    let meta_ver: MetaVersionPeek = serde_json::from_slice(&meta_bytes)
        .map_err(|e| PackPayloadError::DecodeMetadata(e.to_string()))?;
    if meta_ver.metadata_version != PACK_METADATA_VERSION {
        return Err(PackPayloadError::UnsupportedMetadataVersion {
            found: meta_ver.metadata_version,
        });
    }
    let pack_metadata: PackMetadata = serde_json::from_slice(&meta_bytes)
        .map_err(|e| PackPayloadError::DecodeMetadata(e.to_string()))?;
    verify_metadata_identity(&read.manifest.grammar_id, &pack_metadata)?;

    pack_metadata.catalog().into_grammar(&mut runtime.grammar);

    let source = GrammarSource {
        semantic_hash: pack_metadata.semantic_hash.clone(),
        writing_system_digest: pack_metadata.writing_system_digest.clone(),
    };
    let trace_metadata = TraceMetadata {
        grammar_name: pack_metadata.grammar_name.clone(),
        grammar_hash: Some(pack_metadata.semantic_hash.clone()),
        grammar_hash_semantics: pack_metadata
            .grammar_hash_semantics
            .clone()
            .or_else(|| Some("pack-meta".to_string())),
        source_kind: pack_metadata.source_kind.clone(),
        project_name: pack_metadata.project_name.clone(),
        vernacular_writing_systems: pack_metadata.vernacular_writing_systems.clone(),
        analysis_writing_systems: pack_metadata.analysis_writing_systems.clone(),
        writing_system_digest: pack_metadata.writing_system_digest.clone(),
        writing_systems: pack_metadata.writing_systems.clone(),
        exemplar_characters: pack_metadata.exemplar_characters.clone(),
        snapshot: None,
    };

    let max_tier0 = usize::try_from(limits.version.max_tier0_bytes).unwrap_or(usize::MAX);
    let tier0 = match read.tier0_payload.as_deref() {
        Some(bytes) => Some(Tier0AcceptedList::decode(bytes, max_tier0)?),
        None => None,
    };

    let (screen_layers, screen_tables) = match read.screen_payload.as_deref() {
        Some(raw) => {
            let screen_bytes = maybe_gunzip(
                "SCRN",
                raw,
                read.screen_flags,
                limits.version.max_screen_bytes,
            )?;
            let decode_limits = decode_limits_for_pack(limits);
            let (layers, tables) = pg_cascade::CascadeLayers::decode_with_screen(
                &screen_bytes,
                decode_limits,
                pg_cascade::screen::ScreenCaps::default(),
            )
            .map_err(|e| PackPayloadError::Screen(e.to_string()))?;
            (Some(layers), tables)
        }
        None => (None, None),
    };

    let max_training_bytes =
        usize::try_from(limits.version.max_training_bytes).unwrap_or(usize::MAX);
    let max_morphlm_bytes = usize::try_from(limits.version.max_morphlm_bytes).unwrap_or(usize::MAX);
    let max_morphlm_vocab_bytes =
        usize::try_from(limits.version.max_morphlm_vocab_bytes).unwrap_or(usize::MAX);
    let max_speller_weights_bytes =
        usize::try_from(limits.version.max_speller_weights_bytes).unwrap_or(usize::MAX);
    Ok(LoadedPackBundle {
        grammar: Arc::new(runtime.grammar),
        source,
        pack_metadata,
        trace_metadata,
        text_policy: read.manifest.text_policy.clone(),
        tier0,
        training_payload: read.training_payload.clone(),
        max_training_bytes,
        morphlm_payload: read.morphlm_payload.clone(),
        max_morphlm_bytes,
        morphlm_vocab_payload: read.morphlm_vocab_payload.clone(),
        max_morphlm_vocab_bytes,
        speller_weights_payload: read.speller_weights_payload.clone(),
        max_speller_weights_bytes,
        screen_layers,
        screen_tables,
        total_unpacked_bytes,
    })
}

/// Applies decoded pack extras (`text_policy`, `T0AC`, `TRNG`, `MLM1`, `MLV1`, `SWGT`, and pre-built `SCRN`) onto `slot_idx`.
pub fn attach_pack_bundle_to_session(
    session: Session,
    slot_idx: usize,
    bundle: &LoadedPackBundle,
) -> Result<Session, PackPayloadError> {
    if let Some(tier0) = &bundle.tier0 {
        session.set_tier0_of(slot_idx, Arc::new(tier0.clone()));
    }
    if let Some(swgt_bytes) = bundle.speller_weights_payload.as_deref() {
        if swgt_bytes.len() > bundle.max_speller_weights_bytes {
            return Err(PackPayloadError::Session(format!(
                "SWGT speller weights ({} bytes) exceed limit of {} bytes",
                swgt_bytes.len(),
                bundle.max_speller_weights_bytes
            )));
        }
        let toml_text = std::str::from_utf8(swgt_bytes).map_err(|e| {
            PackPayloadError::Session(format!("SWGT speller weights are not valid UTF-8: {e}"))
        })?;
        let weights =
            crate::suggest_weights::SuggestWeights::from_text(toml_text).map_err(|e| {
                PackPayloadError::Session(format!("invalid SWGT speller weights: {}", e.message))
            })?;
        session
            .set_speller_weights_of(slot_idx, Arc::new(weights))
            .map_err(PackPayloadError::Session)?;
    }
    if let Some(training_bytes) = bundle.training_payload.as_deref() {
        let report = crate::morpheme_stats::pack::load_pack_training_into_session(
            &session,
            slot_idx,
            training_bytes,
            bundle.max_training_bytes,
        );
        session.set_training_report_of(slot_idx, Some(report));
    }
    if let Some(morphlm_bytes) = bundle.morphlm_payload.as_deref() {
        #[cfg(feature = "morphlm")]
        {
            let (runtime, report) = crate::ranking::load_verified_morphlm_with_vocab(
                morphlm_bytes,
                bundle.max_morphlm_bytes,
                bundle.morphlm_vocab_payload.as_deref(),
                bundle.max_morphlm_vocab_bytes,
                &bundle.source.semantic_hash,
                session.grammar_of(slot_idx),
            );
            if let Some(runtime) = runtime {
                session.set_morphlm_of(slot_idx, runtime);
            }
            session.set_morphlm_report_of(slot_idx, report);
        }
        #[cfg(not(feature = "morphlm"))]
        {
            let _ = (morphlm_bytes, bundle.max_morphlm_bytes);
            session.set_morphlm_report_of(
                slot_idx,
                crate::ranking::MorphLmReport {
                    status: crate::ranking::MorphLmStatus::Ignored,
                    grammar_hash: None,
                    vocab_hash: None,
                    reason: Some("feature_disabled".to_string()),
                    message: Some(
                        "MLM1 weights present in pack, but pg-service was built without the `morphlm` feature"
                            .to_string(),
                    ),
                },
            );
        }
    }
    let session = match &bundle.screen_layers {
        Some(layers) => session.with_slot_precompiled_screen(
            slot_idx,
            layers.clone(),
            bundle.screen_tables.as_ref().map(|screen| screen.fork()),
        ),
        None => session,
    };
    if bundle.text_policy.is_some() {
        return session
            .with_slot_pgpack_text_policy(slot_idx, bundle.text_policy.as_deref())
            .map_err(|e| PackPayloadError::Session(e.message));
    }
    Ok(session)
}

impl Session {
    /// Opens a single-grammar [`Session`] from a validated `.pgpack` container.
    pub fn open_pack(
        read: &ReadPack,
        limits: &PackLimits,
        config: pg_parse::EngineConfig,
    ) -> Result<Self, PackPayloadError> {
        let bundle = decode_pack_bundle(read, limits)?;
        let report = LoadReport {
            diagnostics: bundle.load_diagnostics(),
            metadata: bundle.trace_metadata.clone(),
            ..Default::default()
        };
        let session = Session::open(
            Arc::clone(&bundle.grammar),
            bundle.source.clone(),
            config,
            report,
        );
        attach_pack_bundle_to_session(session, 0, &bundle)
    }
}

#[cfg(test)]
mod tests;
