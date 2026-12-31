//! `.pgpack` `TRNG` section envelope and `ready.trainingCounts` report types (`#1340`).

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::document::MorphemeStats;
use super::training::{LoadError, Training};
use crate::ranking::SurfaceWordCounts;
use crate::Session;

/// The `schema` string of the `TRNG` section JSON envelope.
pub const PACK_STATS_SCHEMA: &str = "pangloss.pack-morpheme-stats";
/// The `schemaVersion` of the `TRNG` section JSON envelope (no surface-word counts).
pub const PACK_STATS_SCHEMA_VERSION: u32 = 1;
/// The `schemaVersion` of the `TRNG` section JSON envelope carrying optional sorted NFC `wordCounts`.
pub const PACK_STATS_SCHEMA_VERSION_V2: u32 = 2;

/// Provenance recorded inside a `.pgpack` `TRNG` envelope alongside verbatim `pangloss.morpheme-stats/2`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PackMorphemeStatsSource {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub corpus_name: Option<String>,
    pub word_total: u64,
    pub parse_rate: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rights: Option<String>,
}

/// Versioned JSON envelope carried by the optional `.pgpack` v2 `TRNG` section.
///
/// Wraps [`MorphemeStats`] v2 unchanged so one reader validates both sidecar files and packed counts.
/// `TRNG` sits outside `package_fingerprint` and the Ed25519 publisher signature; it is protected
/// by the container's outer SHA-256 and this envelope's `stats_sha256` (plus `word_counts_sha256`
/// when `schema_version == 2`, which carries non-empty sorted NFC `word_counts`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PackMorphemeStats {
    pub schema: String,
    pub schema_version: u32,
    pub stats_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grammar_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub semantic_hash: Option<String>,
    pub source: PackMorphemeStatsSource,
    pub stats: MorphemeStats,
    /// SHA-256 over the canonical compact JSON serialization of `wordCounts` (v2 only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub word_counts_sha256: Option<String>,
    /// Optional sorted unique NFC corpus surface-word counts `[["word", count], ...]` (v2 only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub word_counts: Option<Vec<(String, u32)>>,
}

/// Status of training counts reported on `ready.trainingCounts` (and `ready.grammars[].trainingCounts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum TrainingCountsStatus {
    Loaded,
    Mismatch,
    Ignored,
}

/// Where training counts came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum TrainingCountsOrigin {
    Pack,
    File,
    Op,
}

/// Provenance summary surfaced on `ready.trainingCounts.source`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct TrainingCountsSource {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub corpus_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub word_total: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parse_rate: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rights: Option<String>,
    pub sha256: String,
}

/// Details reported when training counts could not be loaded or did not match the grammar inventory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct TrainingMismatch {
    pub reason: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grammar_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document_grammar_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grammar_id: Option<String>,
}

/// Additive `ready.trainingCounts` (and `ready.grammars[].trainingCounts`) status object (`#1340`).
/// Omitted entirely when no training counts are present so sessions without counts remain wire-identical.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct TrainingCountsReport {
    pub status: TrainingCountsStatus,
    pub origin: TrainingCountsOrigin,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<TrainingCountsSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mismatch: Option<TrainingMismatch>,
}

/// Computes lowercase-hex SHA-256 over the canonical compact JSON serialization of `stats`.
pub fn canonical_stats_sha256(stats: &MorphemeStats) -> Result<String, String> {
    let bytes = serde_json::to_vec(stats).map_err(|e| e.to_string())?;
    Ok(Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// Computes lowercase-hex SHA-256 over the canonical compact JSON serialization of `word_counts`.
pub fn canonical_word_counts_sha256(word_counts: &[(String, u32)]) -> Result<String, String> {
    let bytes = serde_json::to_vec(word_counts).map_err(|e| e.to_string())?;
    Ok(Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// Wraps a `pangloss.morpheme-stats/2` document and its provenance into canonical `TRNG` v1 JSON bytes.
pub fn encode_pack_morpheme_stats(
    stats: &MorphemeStats,
    corpus_name: Option<String>,
    rights: Option<String>,
    grammar_id: Option<String>,
    semantic_hash: Option<String>,
) -> Result<Vec<u8>, String> {
    encode_pack_morpheme_stats_with_words(
        stats,
        corpus_name,
        rights,
        grammar_id,
        semantic_hash,
        None,
    )
}

/// Wraps a `pangloss.morpheme-stats/2` document and optional sorted NFC surface-word counts into
/// canonical `TRNG` JSON bytes. Emits `schemaVersion: 1` when `word_counts` is `None` (byte-identical
/// to [`encode_pack_morpheme_stats`]), and `schemaVersion: 2` when `word_counts` is `Some`.
pub fn encode_pack_morpheme_stats_with_words(
    stats: &MorphemeStats,
    corpus_name: Option<String>,
    rights: Option<String>,
    grammar_id: Option<String>,
    semantic_hash: Option<String>,
    word_counts: Option<&[(String, u32)]>,
) -> Result<Vec<u8>, String> {
    if stats.schema != super::document::SCHEMA
        || stats.schema_version != super::document::SCHEMA_VERSION
    {
        return Err(format!(
            "expected {} version {}, found {} version {}",
            super::document::SCHEMA,
            super::document::SCHEMA_VERSION,
            stats.schema,
            stats.schema_version
        ));
    }
    if stats.split_scale != super::document::SPLIT_SCALE {
        return Err(format!(
            "splitScale must be {}, not {}",
            super::document::SPLIT_SCALE,
            stats.split_scale
        ));
    }
    let stats_sha256 = canonical_stats_sha256(stats)?;
    let (schema_version, word_counts_sha256, word_counts_owned) = match word_counts {
        None => (PACK_STATS_SCHEMA_VERSION, None, None),
        Some(pairs) => {
            SurfaceWordCounts::from_sorted_pairs(pairs)?;
            let sha = canonical_word_counts_sha256(pairs)?;
            (
                PACK_STATS_SCHEMA_VERSION_V2,
                Some(sha),
                Some(pairs.to_vec()),
            )
        }
    };
    let parse_rate = if stats.totals.types == 0 {
        0.0
    } else {
        stats.totals.parsed_types as f64 / stats.totals.types as f64
    };
    let envelope = PackMorphemeStats {
        schema: PACK_STATS_SCHEMA.to_string(),
        schema_version,
        stats_sha256,
        grammar_id,
        semantic_hash,
        source: PackMorphemeStatsSource {
            corpus_name,
            word_total: stats.totals.tokens,
            parse_rate,
            rights,
        },
        stats: stats.clone(),
        word_counts_sha256,
        word_counts: word_counts_owned,
    };
    serde_json::to_vec(&envelope).map_err(|e| e.to_string())
}

/// Decodes and integrity-checks a `TRNG` section envelope against `max_bytes`, `statsSha256`, and (for v2) `wordCountsSha256`.
pub fn decode_pack_morpheme_stats(
    bytes: &[u8],
    max_bytes: usize,
) -> Result<PackMorphemeStats, Box<TrainingMismatch>> {
    decode_pack_morpheme_stats_with_counts(bytes, max_bytes).map(|(env, _)| env)
}

/// Like [`decode_pack_morpheme_stats`], also returning the validated v2 [`SurfaceWordCounts`] so callers avoid rebuilding it.
pub(crate) fn decode_pack_morpheme_stats_with_counts(
    bytes: &[u8],
    max_bytes: usize,
) -> Result<(PackMorphemeStats, Option<SurfaceWordCounts>), Box<TrainingMismatch>> {
    if bytes.len() > max_bytes {
        return Err(Box::new(TrainingMismatch {
            reason: "too_large".to_string(),
            message: format!(
                "TRNG section length {} exceeds limit of {max_bytes} byte(s)",
                bytes.len()
            ),
            document_digest: None,
            grammar_digest: None,
            document_grammar_id: None,
            grammar_id: None,
        }));
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct EnvelopeVersionPeek {
        schema: String,
        schema_version: u32,
        #[serde(default)]
        grammar_id: Option<String>,
    }
    let peek: EnvelopeVersionPeek = serde_json::from_slice(bytes).map_err(|e| {
        Box::new(TrainingMismatch {
            reason: "decode_error".to_string(),
            message: format!("invalid TRNG envelope JSON: {e}"),
            document_digest: None,
            grammar_digest: None,
            document_grammar_id: None,
            grammar_id: None,
        })
    })?;
    if peek.schema != PACK_STATS_SCHEMA
        || (peek.schema_version != PACK_STATS_SCHEMA_VERSION
            && peek.schema_version != PACK_STATS_SCHEMA_VERSION_V2)
    {
        return Err(Box::new(TrainingMismatch {
            reason: "unsupported_schema".to_string(),
            message: format!(
                "expected {PACK_STATS_SCHEMA} version {PACK_STATS_SCHEMA_VERSION} or {PACK_STATS_SCHEMA_VERSION_V2}, found {} version {}",
                peek.schema, peek.schema_version
            ),
            document_digest: None,
            grammar_digest: None,
            document_grammar_id: peek.grammar_id,
            grammar_id: None,
        }));
    }
    let envelope: PackMorphemeStats = serde_json::from_slice(bytes).map_err(|e| {
        Box::new(TrainingMismatch {
            reason: "decode_error".to_string(),
            message: format!("invalid TRNG envelope JSON: {e}"),
            document_digest: None,
            grammar_digest: None,
            document_grammar_id: peek.grammar_id,
            grammar_id: None,
        })
    })?;
    let actual_sha = canonical_stats_sha256(&envelope.stats).map_err(|e| {
        Box::new(TrainingMismatch {
            reason: "decode_error".to_string(),
            message: format!("failed to canonicalize TRNG stats: {e}"),
            document_digest: None,
            grammar_digest: None,
            document_grammar_id: envelope.grammar_id.clone(),
            grammar_id: None,
        })
    })?;
    if envelope.stats_sha256 != actual_sha {
        return Err(Box::new(TrainingMismatch {
            reason: "sha256_mismatch".to_string(),
            message: format!(
                "TRNG statsSha256 mismatch: envelope says {}, computed {actual_sha}",
                envelope.stats_sha256
            ),
            document_digest: Some(envelope.stats.inventory_digest),
            grammar_digest: None,
            document_grammar_id: envelope.grammar_id,
            grammar_id: None,
        }));
    }
    if envelope.schema_version == PACK_STATS_SCHEMA_VERSION
        && (envelope.word_counts.is_some() || envelope.word_counts_sha256.is_some())
    {
        return Err(Box::new(TrainingMismatch {
            reason: "decode_error".to_string(),
            message: "TRNG schemaVersion 1 cannot carry wordCounts or wordCountsSha256".to_string(),
            document_digest: Some(envelope.stats.inventory_digest),
            grammar_digest: None,
            document_grammar_id: envelope.grammar_id,
            grammar_id: None,
        }));
    }
    let word_counts = if envelope.schema_version == PACK_STATS_SCHEMA_VERSION_V2 {
        match (&envelope.word_counts, &envelope.word_counts_sha256) {
            (Some(pairs), Some(expected)) => {
                let actual = canonical_word_counts_sha256(pairs).map_err(|e| {
                    Box::new(TrainingMismatch {
                        reason: "decode_error".to_string(),
                        message: format!("failed to canonicalize TRNG wordCounts: {e}"),
                        document_digest: Some(envelope.stats.inventory_digest.clone()),
                        grammar_digest: None,
                        document_grammar_id: envelope.grammar_id.clone(),
                        grammar_id: None,
                    })
                })?;
                if expected != &actual {
                    return Err(Box::new(TrainingMismatch {
                        reason: "sha256_mismatch".to_string(),
                        message: format!(
                            "TRNG wordCountsSha256 mismatch: envelope says {expected}, computed {actual}"
                        ),
                        document_digest: Some(envelope.stats.inventory_digest),
                        grammar_digest: None,
                        document_grammar_id: envelope.grammar_id,
                        grammar_id: None,
                    }));
                }
                let wc = SurfaceWordCounts::from_sorted_pairs(pairs).map_err(|e| {
                    Box::new(TrainingMismatch {
                        reason: "decode_error".to_string(),
                        message: format!("invalid TRNG wordCounts: {e}"),
                        document_digest: Some(envelope.stats.inventory_digest.clone()),
                        grammar_digest: None,
                        document_grammar_id: envelope.grammar_id.clone(),
                        grammar_id: None,
                    })
                })?;
                Some(wc)
            }
            (Some(_), None) => {
                return Err(Box::new(TrainingMismatch {
                    reason: "decode_error".to_string(),
                    message: "TRNG schemaVersion 2 requires wordCountsSha256 with wordCounts"
                        .to_string(),
                    document_digest: Some(envelope.stats.inventory_digest),
                    grammar_digest: None,
                    document_grammar_id: envelope.grammar_id,
                    grammar_id: None,
                }));
            }
            (None, Some(_)) => {
                return Err(Box::new(TrainingMismatch {
                    reason: "decode_error".to_string(),
                    message: "TRNG schemaVersion 2 wordCountsSha256 present without wordCounts"
                        .to_string(),
                    document_digest: Some(envelope.stats.inventory_digest),
                    grammar_digest: None,
                    document_grammar_id: envelope.grammar_id,
                    grammar_id: None,
                }));
            }
            (None, None) => {
                return Err(Box::new(TrainingMismatch {
                    reason: "decode_error".to_string(),
                    message: "TRNG schemaVersion 2 requires wordCounts and wordCountsSha256"
                        .to_string(),
                    document_digest: Some(envelope.stats.inventory_digest),
                    grammar_digest: None,
                    document_grammar_id: envelope.grammar_id,
                    grammar_id: None,
                }));
            }
        }
    } else {
        None
    };
    Ok((envelope, word_counts))
}

/// Validates and attaches a `.pgpack` `TRNG` payload onto `session`'s `slot_idx`.
///
/// Never fails session startup: on corrupt envelopes, `statsSha256` failure, or inventory-digest
/// mismatch, leaves the slot without pack training counts and returns a structured report.
///
/// Compatibility is governed by `stats.inventory_digest` (`#1340` / D15): a grammar edit that
/// leaves the morpheme/group inventory intact keeps counts valid even if `grammarId` changed.
pub(crate) fn load_pack_training_into_session(
    session: &Session,
    slot_idx: usize,
    training_bytes: &[u8],
    max_bytes: usize,
) -> TrainingCountsReport {
    let (envelope, word_counts) =
        match decode_pack_morpheme_stats_with_counts(training_bytes, max_bytes) {
            Ok(decoded) => decoded,
            Err(mut mismatch) => {
                mismatch.grammar_id = Some(session.grammar_id_of(slot_idx).to_string());
                return TrainingCountsReport {
                    status: TrainingCountsStatus::Ignored,
                    origin: TrainingCountsOrigin::Pack,
                    source: None,
                    mismatch: Some(*mismatch),
                };
            }
        };
    let source = TrainingCountsSource {
        corpus_name: envelope.source.corpus_name,
        word_total: Some(envelope.source.word_total),
        parse_rate: Some(envelope.source.parse_rate),
        rights: envelope.source.rights,
        sha256: envelope.stats_sha256,
    };
    match Training::load_for(session, slot_idx, &envelope.stats) {
        Ok(training) => {
            let training = match word_counts {
                Some(wc) => training.with_word_counts(Arc::new(wc)),
                None => training,
            };
            session.replace_training_of(slot_idx, Some(training));
            TrainingCountsReport {
                status: TrainingCountsStatus::Loaded,
                origin: TrainingCountsOrigin::Pack,
                source: Some(source),
                mismatch: None,
            }
        }
        Err(LoadError::Inventory { document, grammar }) => {
            let slot_grammar_id = session.grammar_id_of(slot_idx).to_string();
            let doc_grammar_id = envelope.grammar_id;
            let mismatch = TrainingMismatch {
                reason: "inventory_digest".to_string(),
                message: format!(
                    "the counts are for another grammar inventory: the document says {document}, this grammar's is {grammar}"
                ),
                document_digest: Some(document),
                grammar_digest: Some(grammar),
                document_grammar_id: doc_grammar_id,
                grammar_id: Some(slot_grammar_id),
            };
            TrainingCountsReport {
                status: TrainingCountsStatus::Mismatch,
                origin: TrainingCountsOrigin::Pack,
                source: Some(source),
                mismatch: Some(mismatch),
            }
        }
        Err(err) => {
            let reason = match err {
                LoadError::Format(_) => "document",
                LoadError::Row(_) => "row",
                LoadError::TooLarge { .. } => "too_large",
                LoadError::Inventory { .. } => unreachable!(),
            };
            TrainingCountsReport {
                status: TrainingCountsStatus::Ignored,
                origin: TrainingCountsOrigin::Pack,
                source: Some(source),
                mismatch: Some(TrainingMismatch {
                    reason: reason.to_string(),
                    message: err.to_string(),
                    document_digest: Some(envelope.stats.inventory_digest),
                    grammar_digest: None,
                    document_grammar_id: envelope.grammar_id,
                    grammar_id: Some(session.grammar_id_of(slot_idx).to_string()),
                }),
            }
        }
    }
}

/// Reads a `.pgpack` `TRNG` payload against `grammar` alone, for a command with no [`Session`] (`parse` and `batch` ranking readings).
///
/// Fails with the same reasons [`load_pack_training_into_session`] reports: a corrupt envelope, an
/// inventory the grammar does not have (`inventory_digest`), or a document that cannot be read.
pub fn load_pack_training_for_grammar(
    grammar: &pg_grammar::model::Grammar,
    training_bytes: &[u8],
    max_bytes: usize,
) -> Result<Training, Box<TrainingMismatch>> {
    let (envelope, _) = decode_pack_morpheme_stats_with_counts(training_bytes, max_bytes)?;
    Training::load_for_grammar(grammar, &envelope.stats).map_err(|err| {
        let (reason, grammar_digest) = match &err {
            LoadError::Inventory { grammar, .. } => ("inventory_digest", Some(grammar.clone())),
            LoadError::Format(_) => ("document", None),
            LoadError::Row(_) => ("row", None),
            LoadError::TooLarge { .. } => ("too_large", None),
        };
        Box::new(TrainingMismatch {
            reason: reason.to_string(),
            message: err.to_string(),
            document_digest: Some(envelope.stats.inventory_digest.clone()),
            grammar_digest,
            document_grammar_id: envelope.grammar_id.clone(),
            grammar_id: None,
        })
    })
}

/// Computes the grammar's `pangloss.morpheme-stats` inventory digest for pack-time checks.
pub fn inventory_digest_of(grammar: &pg_grammar::model::Grammar) -> Result<String, String> {
    super::inventory::Inventory::of(grammar).map(|inv| inv.digest)
}

#[cfg(test)]
mod tests {
    use pg_parse::EngineConfig;
    use serde_json::json;

    use super::*;

    const XML: &str = r#"<HermitCrabInput><Language><Name>T</Name><PartsOfSpeech><PartOfSpeech id="n"><Name>n</Name></PartOfSpeech></PartsOfSpeech><CharacterDefinitionTable id="t"><Name>T</Name><SegmentDefinitions><SegmentDefinition id="a"><Representations><Representation>a</Representation></Representations></SegmentDefinition><SegmentDefinition id="b"><Representations><Representation>b</Representation></Representations></SegmentDefinition></SegmentDefinitions></CharacterDefinitionTable><Strata><Stratum characterDefinitionTable="t"><Name>S</Name><LexicalEntries><LexicalEntry id="official-a" partOfSpeech="n"><Gloss>official</Gloss><Allomorphs><Allomorph id="ao"><PhoneticShape>a</PhoneticShape></Allomorph></Allomorphs></LexicalEntry></LexicalEntries></Stratum></Strata></Language></HermitCrabInput>"#;

    fn sample_stats(session: &Session) -> MorphemeStats {
        crate::morpheme_stats::count_texts(session, [std::io::Cursor::new("a a\n")], 1).unwrap()
    }

    #[test]
    fn encode_decode_roundtrip_and_validation() {
        let session = Session::open_hc_xml(XML, EngineConfig::cli()).unwrap();
        let stats = sample_stats(&session);

        let encoded = encode_pack_morpheme_stats(
            &stats,
            Some("Test Corpus".into()),
            Some("CC0-1.0".into()),
            Some("pg1:aaa:none:0.47.0+0".into()),
            Some("a".repeat(64)),
        )
        .unwrap();
        let decoded = decode_pack_morpheme_stats(&encoded, 1024 * 1024).unwrap();
        assert_eq!(decoded.schema, PACK_STATS_SCHEMA);
        assert_eq!(decoded.schema_version, PACK_STATS_SCHEMA_VERSION);
        assert_eq!(decoded.source.corpus_name.as_deref(), Some("Test Corpus"));
        assert_eq!(decoded.source.rights.as_deref(), Some("CC0-1.0"));
        assert_eq!(decoded.source.word_total, stats.totals.tokens);
        assert_eq!(decoded.stats, stats);

        // Encode rejects wrong schema, schemaVersion, and splitScale.
        let mut bad = stats.clone();
        bad.schema = "other.schema".into();
        assert!(encode_pack_morpheme_stats(&bad, None, None, None, None).is_err());

        let mut bad = stats.clone();
        bad.schema_version = 99;
        assert!(encode_pack_morpheme_stats(&bad, None, None, None, None).is_err());

        let mut bad = stats;
        bad.split_scale = 1;
        assert!(encode_pack_morpheme_stats(&bad, None, None, None, None).is_err());

        // Decode rejects oversized envelopes before parsing.
        let err = decode_pack_morpheme_stats(&encoded, encoded.len() - 1).unwrap_err();
        assert_eq!(err.reason, "too_large");

        // Decode rejects invalid JSON.
        let err = decode_pack_morpheme_stats(b"{not-json", 1024).unwrap_err();
        assert_eq!(err.reason, "decode_error");

        // Decode pre-checks schemaVersion so future shapes report unsupported_schema, not decode_error.
        let future_v3 = serde_json::to_vec(&json!({
            "schema": PACK_STATS_SCHEMA,
            "schemaVersion": 3,
            "futureOnlyField": true,
            "stats": { "completelyDifferentShape": 42 }
        }))
        .unwrap();
        let err = decode_pack_morpheme_stats(&future_v3, 1024).unwrap_err();
        assert_eq!(err.reason, "unsupported_schema");

        // Decode rejects wrong schema string via pre-check.
        let wrong_schema = serde_json::to_vec(&json!({
            "schema": "pangloss.other",
            "schemaVersion": 1,
            "extra": true
        }))
        .unwrap();
        let err = decode_pack_morpheme_stats(&wrong_schema, 1024).unwrap_err();
        assert_eq!(err.reason, "unsupported_schema");

        // Decode rejects corrupted statsSha256.
        let mut val: serde_json::Value = serde_json::from_slice(&encoded).unwrap();
        val["statsSha256"] = json!("f".repeat(64));
        let bad_sha = serde_json::to_vec(&val).unwrap();
        let err = decode_pack_morpheme_stats(&bad_sha, 1024 * 1024).unwrap_err();
        assert_eq!(err.reason, "sha256_mismatch");
    }

    #[test]
    fn load_pack_training_reports_loaded_mismatch_and_ignored() {
        let session = Session::open_hc_xml(XML, EngineConfig::cli()).unwrap();
        let stats = sample_stats(&session);

        // Matching inventory loads cleanly.
        let ok_bytes = encode_pack_morpheme_stats(
            &stats,
            Some("C".into()),
            None,
            Some("pg1:old:none:0.47.0+0".into()),
            None,
        )
        .unwrap();
        let report = load_pack_training_into_session(&session, 0, &ok_bytes, 1024 * 1024);
        assert_eq!(report.status, TrainingCountsStatus::Loaded);
        assert_eq!(report.origin, TrainingCountsOrigin::Pack);
        assert!(session.training().is_some());

        // Mismatched inventoryDigest reports mismatch cleanly.
        let mut stale = stats.clone();
        stale.inventory_digest = "sha256:0000".into();
        let stale_bytes = encode_pack_morpheme_stats(
            &stale,
            None,
            None,
            Some("pg1:other:none:0.47.0+0".into()),
            None,
        )
        .unwrap();
        let session2 = Session::open_hc_xml(XML, EngineConfig::cli()).unwrap();
        let report = load_pack_training_into_session(&session2, 0, &stale_bytes, 1024 * 1024);
        assert_eq!(report.status, TrainingCountsStatus::Mismatch);
        assert_eq!(report.mismatch.as_ref().unwrap().reason, "inventory_digest");
        assert_eq!(
            report
                .mismatch
                .as_ref()
                .unwrap()
                .document_grammar_id
                .as_deref(),
            Some("pg1:other:none:0.47.0+0")
        );
        assert!(session2.training().is_none());

        // Valid envelope with invalid row reports ignored cleanly.
        let mut bad_row = stats;
        bad_row.roots = vec!["missing-root".into()];
        let bad_row_bytes = encode_pack_morpheme_stats(&bad_row, None, None, None, None).unwrap();
        let session3 = Session::open_hc_xml(XML, EngineConfig::cli()).unwrap();
        let report = load_pack_training_into_session(&session3, 0, &bad_row_bytes, 1024 * 1024);
        assert_eq!(report.status, TrainingCountsStatus::Ignored);
        assert_eq!(report.mismatch.as_ref().unwrap().reason, "row");
        assert!(session3.training().is_none());
    }

    #[test]
    fn pack_training_reads_against_a_grammar_alone_and_scores_a_reading() {
        let session = Session::open_hc_xml(XML, EngineConfig::cli()).unwrap();
        let stats = sample_stats(&session);
        let bytes = encode_pack_morpheme_stats(&stats, None, None, None, None).unwrap();
        let training = load_pack_training_for_grammar(session.grammar(), &bytes, 1024 * 1024)
            .expect("matching inventory loads");
        let morpher = session.parse_morpher();
        let outcome = morpher.parse_word_opts("a", &morpher.project_parse_options());
        let scores = super::super::reading_rank::shape_scores(&training, &outcome.structured);
        assert_eq!(scores.len(), outcome.structured.len());
        assert!(scores
            .iter()
            .all(|s| s.is_some_and(|p| p > 0.0 && p <= 1.0)));

        let mut stale = stats;
        stale.inventory_digest = "sha256:0000".into();
        let bytes = encode_pack_morpheme_stats(&stale, None, None, None, None).unwrap();
        let Err(err) = load_pack_training_for_grammar(session.grammar(), &bytes, 1024 * 1024)
        else {
            panic!("another inventory is refused");
        };
        assert_eq!(err.reason, "inventory_digest");
        let Err(err) = load_pack_training_for_grammar(session.grammar(), b"{not-json", 1024) else {
            panic!("a corrupt envelope is refused");
        };
        assert_eq!(err.reason, "decode_error");
    }

    #[test]
    fn trng_v2_word_counts_roundtrip_and_validation() {
        let session = Session::open_hc_xml(XML, EngineConfig::cli()).unwrap();
        let stats = sample_stats(&session);
        let words = vec![("a".to_string(), 42u32), ("b".to_string(), 3u32)];

        // v1 stays v1 and omits v2 fields completely.
        let v1 =
            encode_pack_morpheme_stats_with_words(&stats, None, None, None, None, None).unwrap();
        let v1_val: serde_json::Value = serde_json::from_slice(&v1).unwrap();
        assert_eq!(v1_val["schemaVersion"], 1);
        assert!(v1_val.get("wordCounts").is_none());
        assert!(v1_val.get("wordCountsSha256").is_none());

        // v2 carries sorted NFC wordCounts + wordCountsSha256 and loads into Session::training().
        let v2 = encode_pack_morpheme_stats_with_words(
            &stats,
            Some("C".into()),
            None,
            None,
            None,
            Some(&words),
        )
        .unwrap();
        let decoded = decode_pack_morpheme_stats(&v2, 1024 * 1024).unwrap();
        assert_eq!(decoded.schema_version, PACK_STATS_SCHEMA_VERSION_V2);
        assert_eq!(decoded.word_counts.as_deref(), Some(words.as_slice()));
        assert!(decoded.word_counts_sha256.is_some());

        let report = load_pack_training_into_session(&session, 0, &v2, 1024 * 1024);
        assert_eq!(report.status, TrainingCountsStatus::Loaded);
        let loaded_wc = session
            .training()
            .expect("training loaded")
            .word_counts()
            .cloned()
            .expect("word_counts attached");
        assert_eq!(loaded_wc.get("a"), 42);
        assert_eq!(loaded_wc.get("b"), 3);
        assert_eq!(loaded_wc.max_count(), 42);

        // Encode rejects unsorted, duplicate, zero, and non-NFC wordCounts.
        assert!(encode_pack_morpheme_stats_with_words(
            &stats,
            None,
            None,
            None,
            None,
            Some(&[("b".into(), 1), ("a".into(), 1)]),
        )
        .is_err());
        assert!(encode_pack_morpheme_stats_with_words(
            &stats,
            None,
            None,
            None,
            None,
            Some(&[("a".into(), 1), ("a".into(), 2)]),
        )
        .is_err());
        assert!(encode_pack_morpheme_stats_with_words(
            &stats,
            None,
            None,
            None,
            None,
            Some(&[("a".into(), 0)]),
        )
        .is_err());
        assert!(encode_pack_morpheme_stats_with_words(
            &stats,
            None,
            None,
            None,
            None,
            Some(&[("e\u{0301}".into(), 1)]),
        )
        .is_err());

        // Decode rejects v1 carrying v2 fields.
        let mut bad_v1: serde_json::Value = serde_json::from_slice(&v1).unwrap();
        bad_v1["wordCounts"] = json!([["a", 1]]);
        let err = decode_pack_morpheme_stats(&serde_json::to_vec(&bad_v1).unwrap(), 1024 * 1024)
            .unwrap_err();
        assert_eq!(err.reason, "decode_error");

        // Decode rejects corrupted wordCountsSha256.
        let mut bad_sha: serde_json::Value = serde_json::from_slice(&v2).unwrap();
        bad_sha["wordCountsSha256"] = json!("0".repeat(64));
        let err = decode_pack_morpheme_stats(&serde_json::to_vec(&bad_sha).unwrap(), 1024 * 1024)
            .unwrap_err();
        assert_eq!(err.reason, "sha256_mismatch");

        // Decode rejects unsorted wordCounts inside v2 even with matching wordCountsSha256.
        let unsorted = vec![("b".to_string(), 1u32), ("a".to_string(), 1u32)];
        let mut bad_order: serde_json::Value = serde_json::from_slice(&v2).unwrap();
        bad_order["wordCounts"] = json!(unsorted);
        bad_order["wordCountsSha256"] = json!(canonical_word_counts_sha256(&unsorted).unwrap());
        let err = decode_pack_morpheme_stats(&serde_json::to_vec(&bad_order).unwrap(), 1024 * 1024)
            .unwrap_err();
        assert_eq!(err.reason, "decode_error");

        // Decode rejects empty wordCounts inside v2.
        let empty_sha = canonical_word_counts_sha256(&[]).unwrap();
        let mut empty_wc: serde_json::Value = serde_json::from_slice(&v2).unwrap();
        empty_wc["wordCounts"] = json!([]);
        empty_wc["wordCountsSha256"] = json!(empty_sha);
        let err = decode_pack_morpheme_stats(&serde_json::to_vec(&empty_wc).unwrap(), 1024 * 1024)
            .unwrap_err();
        assert_eq!(err.reason, "decode_error");

        // Decode rejects v2 missing wordCountsSha256.
        let mut no_sha: serde_json::Value = serde_json::from_slice(&v2).unwrap();
        no_sha.as_object_mut().unwrap().remove("wordCountsSha256");
        let err = decode_pack_morpheme_stats(&serde_json::to_vec(&no_sha).unwrap(), 1024 * 1024)
            .unwrap_err();
        assert_eq!(err.reason, "decode_error");

        // Decode rejects v2 missing both wordCounts and wordCountsSha256.
        let mut empty_v2: serde_json::Value = serde_json::from_slice(&v2).unwrap();
        empty_v2.as_object_mut().unwrap().remove("wordCounts");
        empty_v2.as_object_mut().unwrap().remove("wordCountsSha256");
        let err = decode_pack_morpheme_stats(&serde_json::to_vec(&empty_v2).unwrap(), 1024 * 1024)
            .unwrap_err();
        assert_eq!(err.reason, "decode_error");

        // Decode rejects v2 with wordCountsSha256 but no wordCounts.
        let mut sha_only: serde_json::Value = serde_json::from_slice(&v2).unwrap();
        sha_only.as_object_mut().unwrap().remove("wordCounts");
        let err = decode_pack_morpheme_stats(&serde_json::to_vec(&sha_only).unwrap(), 1024 * 1024)
            .unwrap_err();
        assert_eq!(err.reason, "decode_error");

        // Encode rejects empty wordCounts slice.
        assert!(
            encode_pack_morpheme_stats_with_words(&stats, None, None, None, None, Some(&[]),)
                .is_err()
        );
    }
}
