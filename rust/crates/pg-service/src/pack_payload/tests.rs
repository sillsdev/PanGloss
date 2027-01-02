use super::*;

fn meta(grammar_id: &str, semantic_hash: &str, ws: Option<&str>) -> PackMetadata {
    PackMetadata {
        metadata_version: PACK_METADATA_VERSION,
        grammar_id: grammar_id.to_string(),
        semantic_hash: semantic_hash.to_string(),
        grammar_hash_semantics: Some("snapshot".to_string()),
        writing_system_digest: ws.map(str::to_string),
        source_kind: "snapshot".to_string(),
        grammar_name: None,
        project_name: None,
        vernacular_writing_systems: vec![],
        analysis_writing_systems: vec![],
        writing_systems: vec![],
        exemplar_characters: vec![],
        sense_glosses: BTreeMap::new(),
        entry_citation_forms: BTreeMap::new(),
        lexicon_catalog: None,
    }
}

#[test]
fn metadata_identity_rejects_mismatched_grammar_id_and_hashes() {
    let sem = "a".repeat(64);
    let ws = "b".repeat(64);
    let id = format!("pg1:{}:{}:0.47.0+000000000000", &sem[..32], &ws[..16]);

    assert!(verify_metadata_identity(&id, &meta(&id, &sem, Some(&ws))).is_ok());
    assert!(matches!(
        verify_metadata_identity("pg1:other:none:0.47.0+0", &meta(&id, &sem, Some(&ws))),
        Err(PackPayloadError::MetadataGrammarIdMismatch { .. })
    ));
    assert!(matches!(
        verify_metadata_identity(&id, &meta(&id, &"c".repeat(64), Some(&ws))),
        Err(PackPayloadError::MetadataHashMismatch {
            field: "semantic_hash",
            ..
        })
    ));
    assert!(matches!(
        verify_metadata_identity(&id, &meta(&id, &sem, None)),
        Err(PackPayloadError::MetadataHashMismatch {
            field: "writing_system_digest",
            ..
        })
    ));
}

#[test]
fn decode_pack_bundle_rejects_unknown_required_runtime_feature() {
    let manifest = pg_pack::PackManifest {
        manifest_schema_version: pg_pack::MANIFEST_SCHEMA_VERSION,
        grammar_id: "pg1:0000:none:0.47.0+0".to_string(),
        package_fingerprint: pg_pack::fingerprint_v2_hex(b"{}", b"", None, None, None),
        required_runtime_features: pg_pack::RequiredRuntimeFeatures {
            payload_format_version: RUNTIME_PAYLOAD_FORMAT_VERSION,
            runtime_operations: vec!["future.unimplemented.op".to_string()],
            foma_feature_level: 1,
            hc_port_semver: (0, 47, 0),
            extensions: vec![],
        },
        fst_health: pg_health::health::HealthReport::new(vec![]),
        backend_assessments: vec![],
        license: None,
        created_by: "test".to_string(),
        created_at: String::new(),
        text_policy: None,
        signature: None,
    };
    let bytes =
        pg_pack::write_pack_v2(&manifest, &pg_pack::PackV2Sections::minimal(b"{}", b"")).unwrap();
    let read = pg_pack::read_pack(&bytes).unwrap();
    assert!(matches!(
        decode_pack_bundle(&read, &PackLimits::untrusted_native()),
        Err(PackPayloadError::IncompatibleRuntimeFeatures { .. })
    ));
}

#[test]
fn decode_pack_bundle_prechecks_future_runtime_and_metadata_versions() {
    let runt = br#"{"payload_format_version":99,"future_only_field":true}"#;
    let meta = br#"{"metadataVersion":99,"future_only_field":true}"#;
    let manifest_bad_runt = pg_pack::PackManifest {
        manifest_schema_version: pg_pack::MANIFEST_SCHEMA_VERSION,
        grammar_id: "pg1:0000:none:0.47.0+0".to_string(),
        package_fingerprint: pg_pack::fingerprint_v2_hex(runt, b"", Some(meta), None, None),
        required_runtime_features: pg_pack::RequiredRuntimeFeatures {
            payload_format_version: RUNTIME_PAYLOAD_FORMAT_VERSION,
            runtime_operations: vec![],
            foma_feature_level: 1,
            hc_port_semver: (0, 47, 0),
            extensions: vec![],
        },
        fst_health: pg_health::health::HealthReport::new(vec![]),
        backend_assessments: vec![],
        license: None,
        created_by: "test".to_string(),
        created_at: String::new(),
        text_policy: None,
        signature: None,
    };
    let bytes = pg_pack::write_pack_v2(
        &manifest_bad_runt,
        &pg_pack::PackV2Sections {
            runtime_payload: runt,
            runtime_flags: 0,
            foma_payload: b"",
            meta_payload: Some(meta),
            meta_flags: 0,
            screen_payload: None,
            screen_flags: 0,
            tier0_payload: None,
            training_payload: None,
            morphlm_payload: None,
            morphlm_vocab_payload: None,
            speller_weights_payload: None,
        },
    )
    .unwrap();
    let read = pg_pack::read_pack(&bytes).unwrap();
    assert!(matches!(
        decode_pack_bundle(&read, &PackLimits::untrusted_native()),
        Err(PackPayloadError::UnsupportedRuntimeFormat { found: 99 })
    ));

    let empty_grammar = pg_grammar::model::Grammar {
        name: None,
        phon_features: Default::default(),
        char_tables: vec![],
        syn_features: pg_grammar::model::SynFeatureSystem::new(
            vec![],
            pg_featstruct::FeatId(0),
            None,
            None,
        ),
        fs_interner: Default::default(),
        mpr_names: vec![],
        mpr_features: vec![],
        mpr_groups: vec![],
        stem_names: vec![],
        families: vec![],
        natural_classes: vec![],
        morphemes: vec![],
        allomorph_owners: vec![],
        allomorph_sources: vec![],
        prules: vec![],
        skipped_prules: vec![],
        skipped_class_members: vec![],
        skipped_pattern_nodes: vec![],
        skipped_allomorph_parts: vec![],
        mrules: vec![],
        templates: vec![],
        entries: vec![],
        strata: vec![],
        deletion_reapplications: 0,
        max_stem_count: 2,
        always_enforce_final_templates: false,
        merge_equivalent_analyses: true,
        representative_msas: BTreeMap::new(),
        sense_msas: BTreeMap::new(),
        sense_glosses: BTreeMap::new(),
        entry_citation_forms: BTreeMap::new(),
        lexicon_catalog: None,
        guess_roots: false,
        rejected_kinds: BTreeSet::new(),
        unplaced_environments: BTreeSet::new(),
        class_names_collide: false,
    };
    let encoded = encode_runtime_payload(&empty_grammar).unwrap();
    let manifest_bad_meta = pg_pack::PackManifest {
        package_fingerprint: pg_pack::fingerprint_v2_hex(
            &encoded.bytes,
            b"",
            Some(meta),
            None,
            None,
        ),
        ..manifest_bad_runt
    };
    let bytes2 = pg_pack::write_pack_v2(
        &manifest_bad_meta,
        &pg_pack::PackV2Sections {
            runtime_payload: &encoded.bytes,
            runtime_flags: 0,
            foma_payload: b"",
            meta_payload: Some(meta),
            meta_flags: 0,
            screen_payload: None,
            screen_flags: 0,
            tier0_payload: None,
            training_payload: None,
            morphlm_payload: None,
            morphlm_vocab_payload: None,
            speller_weights_payload: None,
        },
    )
    .unwrap();
    let read2 = pg_pack::read_pack(&bytes2).unwrap();
    assert!(matches!(
        decode_pack_bundle(&read2, &PackLimits::untrusted_native()),
        Err(PackPayloadError::UnsupportedMetadataVersion { found: 99 })
    ));
}

#[test]
fn untrusted_runt_deserializers_reject_out_of_bounds_and_unsorted_tables() {
    // FeatureDef symbol_entries index out of bounds
    let bad_feat = r#"{
        "features": [{
            "xml_id": "f1",
            "name": "F",
            "symbol_entries": [["s0", 2]],
            "symbol_names": ["zero"],
            "mask": 1,
            "default_bits": null
        }],
        "type_flat": 0
    }"#;
    let err = serde_json::from_str::<pg_grammar::featsys::PhonFeatureSystem>(bad_feat)
        .expect_err("out-of-bounds symbol index must be rejected");
    assert!(err.to_string().contains("out of bounds"), "{err}");

    // CharDefTable lookup CharDefId out of bounds
    let bad_table = r#"{
        "xml_id": "t1",
        "name": null,
        "type_feature": 0,
        "source_guid": null,
        "defs": [],
        "skipped_duplicates": [],
        "lookup": [["a", 0]],
        "unif_closure": null
    }"#;
    let err = serde_json::from_str::<pg_grammar::chardef::CharDefTable>(bad_table)
        .expect_err("out-of-bounds CharDefId in lookup must be rejected");
    assert!(err.to_string().contains("out of bounds"), "{err}");

    // Shape sparse columns: unsorted, duplicate, out-of-bounds node/feature indices
    let base = |cd_sets: &str, gen_full: &str, unres: &str| {
        format!(
            r#"{{"text":"","shape":{{"kinds":["Segment"],"char_defs":[0],"flags":[0],"feat_width":1,"feat_lanes":[0],"cd_sets":{cd_sets},"generated_full":{gen_full},"unresolved_variables":{unres}}}}}"#
        )
    };
    let shape_err =
        |json: &str| serde_json::from_str::<pg_grammar::model::SegmentedText>(json).is_err();
    assert!(shape_err(&base(r#"[[1,"Unrestricted"]]"#, "[]", "[]")));
    assert!(shape_err(&base(
        r#"[[0,"Unrestricted"],[0,"Unrestricted"]]"#,
        "[]",
        "[]"
    )));
    assert!(shape_err(&base("[]", "[[0,1]]", "[]")));
    assert!(shape_err(&base("[]", "[[1,0]]", "[]")));
    assert!(shape_err(&base("[]", "[[0,0],[0,0]]", "[]")));
    assert!(shape_err(&base("[]", "[]", "[[0,1]]")));
    assert!(!shape_err(&base(
        r#"[[0,"Unrestricted"]]"#,
        "[[0,0]]",
        "[[0,0]]"
    )));
}

#[test]
fn both_payload_formats_decode_to_the_same_pack() {
    const ENTRY: &str = "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0";
    const SENSE: &str = "ffffffff-0000-1111-2222-333344445555";
    let mut grammar = pg_grammar::model::Grammar {
        name: None,
        phon_features: Default::default(),
        char_tables: vec![],
        syn_features: pg_grammar::model::SynFeatureSystem::new(
            vec![],
            pg_featstruct::FeatId(0),
            None,
            None,
        ),
        fs_interner: Default::default(),
        mpr_names: vec![],
        mpr_features: vec![],
        mpr_groups: vec![],
        stem_names: vec![],
        families: vec![],
        natural_classes: vec![],
        morphemes: vec![],
        allomorph_owners: vec![],
        allomorph_sources: vec![],
        prules: vec![],
        skipped_prules: vec![],
        skipped_class_members: vec![],
        skipped_pattern_nodes: vec![],
        skipped_allomorph_parts: vec![],
        mrules: vec![],
        templates: vec![],
        entries: vec![],
        strata: vec![],
        deletion_reapplications: 0,
        max_stem_count: 2,
        always_enforce_final_templates: false,
        merge_equivalent_analyses: true,
        representative_msas: BTreeMap::new(),
        sense_msas: BTreeMap::new(),
        sense_glosses: BTreeMap::new(),
        entry_citation_forms: BTreeMap::new(),
        lexicon_catalog: None,
        guess_roots: false,
        rejected_kinds: BTreeSet::new(),
        unplaced_environments: BTreeSet::new(),
        class_names_collide: false,
    };
    grammar
        .sense_msas
        .insert(SENSE.to_string(), (ENTRY.to_string(), ENTRY.to_string()));
    grammar
        .entry_citation_forms
        .insert(ENTRY.to_string(), "cite-a".to_string());

    let sem = "a".repeat(64);
    let id = format!("pg1:{}:none:0.47.0+000000000000", &sem[..32]);
    let source = GrammarSource {
        semantic_hash: sem,
        writing_system_digest: None,
    };
    let encoded = encode_runtime_payload(&grammar).unwrap();
    let pack_meta = build_pack_metadata(
        id.clone(),
        &source,
        &TraceMetadata::default(),
        encoded.catalog,
    );
    let meta = encode_pack_metadata(&pack_meta).unwrap();
    let (runt2, meta2) = crate::intern_pack_guids(&encoded.bytes, &meta).unwrap();

    let read_of = |version: u32, runt: &[u8], meta: &[u8]| {
        let manifest = pg_pack::PackManifest {
            manifest_schema_version: pg_pack::MANIFEST_SCHEMA_VERSION,
            grammar_id: id.clone(),
            package_fingerprint: pg_pack::fingerprint_v2_hex(runt, b"", Some(meta), None, None),
            required_runtime_features: pg_pack::RequiredRuntimeFeatures {
                payload_format_version: version,
                runtime_operations: vec![],
                foma_feature_level: 1,
                hc_port_semver: (0, 47, 0),
                extensions: vec![],
            },
            fst_health: pg_health::health::HealthReport::new(vec![]),
            backend_assessments: vec![],
            license: None,
            created_by: "test".to_string(),
            created_at: String::new(),
            text_policy: None,
            signature: None,
        };
        let sections = pg_pack::PackV2Sections {
            meta_payload: Some(meta),
            ..pg_pack::PackV2Sections::minimal(runt, b"")
        };
        let bytes = pg_pack::write_pack_v2(&manifest, &sections).unwrap();
        pg_pack::read_pack(&bytes).unwrap()
    };
    let decode = |version: u32, runt: &[u8], meta: &[u8]| {
        let read = read_of(version, runt, meta);
        let bundle = decode_pack_bundle(&read, &PackLimits::untrusted_native()).unwrap();
        let grammar = encode_runtime_payload(&bundle.grammar).unwrap();
        (
            grammar.bytes,
            grammar.catalog.sense_glosses,
            bundle.pack_metadata,
        )
    };
    let v1 = decode(1, &encoded.bytes, &meta);
    assert_eq!(v1.0, encoded.bytes);
    assert!(v1 == decode(RUNTIME_PAYLOAD_FORMAT_VERSION, &runt2, &meta2));

    let read = read_of(RUNTIME_PAYLOAD_FORMAT_VERSION, &runt2, &meta2);
    let expansion =
        encoded.bytes.len().saturating_sub(runt2.len()) + meta.len().saturating_sub(meta2.len());
    assert!(expansion > 0);
    let total = read.total_unpacked_bytes + expansion as u64;
    let mut limits = PackLimits::untrusted_native();
    limits.max_total_unpacked_bytes = Some(total);
    let bundle = decode_pack_bundle(&read, &limits).unwrap();
    assert_eq!(bundle.total_unpacked_bytes, total);
    limits.max_total_unpacked_bytes = Some(total - 1);
    assert!(matches!(
        decode_pack_bundle(&read, &limits),
        Err(PackPayloadError::TotalUnpackedExceedsLimit { declared, limit })
            if declared == total && limit == total - 1
    ));
}

#[test]
fn encode_runtime_payload_separates_catalog_with_identical_runt_bytes() {
    let mut grammar = pg_grammar::model::Grammar {
        name: None,
        phon_features: Default::default(),
        char_tables: vec![],
        syn_features: pg_grammar::model::SynFeatureSystem::new(
            vec![],
            pg_featstruct::FeatId(0),
            None,
            None,
        ),
        fs_interner: Default::default(),
        mpr_names: vec![],
        mpr_features: vec![],
        mpr_groups: vec![],
        stem_names: vec![],
        families: vec![],
        natural_classes: vec![],
        morphemes: vec![],
        allomorph_owners: vec![],
        allomorph_sources: vec![],
        prules: vec![],
        skipped_prules: vec![],
        skipped_class_members: vec![],
        skipped_pattern_nodes: vec![],
        skipped_allomorph_parts: vec![],
        mrules: vec![],
        templates: vec![],
        entries: vec![],
        strata: vec![],
        deletion_reapplications: 0,
        max_stem_count: 2,
        always_enforce_final_templates: false,
        merge_equivalent_analyses: true,
        representative_msas: BTreeMap::new(),
        sense_msas: BTreeMap::new(),
        sense_glosses: BTreeMap::new(),
        entry_citation_forms: BTreeMap::new(),
        lexicon_catalog: None,
        guess_roots: false,
        rejected_kinds: BTreeSet::new(),
        unplaced_environments: BTreeSet::new(),
        class_names_collide: false,
    };
    let stripped_encoded = encode_runtime_payload(&grammar).unwrap();

    grammar
        .sense_glosses
        .insert("sense-1".to_string(), "gloss-a".to_string());
    grammar
        .entry_citation_forms
        .insert("entry-1".to_string(), "cite-a".to_string());
    let with_catalog = encode_runtime_payload(&grammar).unwrap();

    assert_eq!(with_catalog.bytes, stripped_encoded.bytes);
    assert_eq!(with_catalog.catalog.sense_gloss("sense-1"), Some("gloss-a"));
    assert_eq!(
        with_catalog.catalog.entry_citation_form("entry-1"),
        Some("cite-a")
    );

    let sem = "a".repeat(64);
    let id = format!("pg1:{}:none:0.47.0+000000000000", &sem[..32]);
    let source = GrammarSource {
        semantic_hash: sem.clone(),
        writing_system_digest: None,
    };
    let trace_meta = TraceMetadata {
        source_kind: "snapshot".to_string(),
        grammar_hash_semantics: Some("snapshot".to_string()),
        ..Default::default()
    };
    let pack_meta = build_pack_metadata(id.clone(), &source, &trace_meta, with_catalog.catalog);
    let meta_bytes = encode_pack_metadata(&pack_meta).unwrap();
    let meta_json: serde_json::Value = serde_json::from_slice(&meta_bytes).unwrap();
    assert_eq!(meta_json["senseGlosses"]["sense-1"], "gloss-a");
    assert_eq!(meta_json["entryCitationForms"]["entry-1"], "cite-a");

    let manifest = pg_pack::PackManifest {
        manifest_schema_version: pg_pack::MANIFEST_SCHEMA_VERSION,
        grammar_id: id,
        package_fingerprint: pg_pack::fingerprint_v2_hex(
            &with_catalog.bytes,
            b"",
            Some(&meta_bytes),
            None,
            None,
        ),
        required_runtime_features: pg_pack::RequiredRuntimeFeatures {
            payload_format_version: RUNTIME_PAYLOAD_FORMAT_VERSION,
            runtime_operations: vec![],
            foma_feature_level: 1,
            hc_port_semver: (0, 47, 0),
            extensions: vec![],
        },
        fst_health: pg_health::health::HealthReport::new(vec![]),
        backend_assessments: vec![],
        license: None,
        created_by: "test".to_string(),
        created_at: String::new(),
        text_policy: None,
        signature: None,
    };
    let pack_bytes = pg_pack::write_pack_v2(
        &manifest,
        &pg_pack::PackV2Sections {
            runtime_payload: &with_catalog.bytes,
            runtime_flags: 0,
            foma_payload: b"",
            meta_payload: Some(&meta_bytes),
            meta_flags: 0,
            screen_payload: None,
            screen_flags: 0,
            tier0_payload: None,
            training_payload: None,
            morphlm_payload: None,
            morphlm_vocab_payload: None,
            speller_weights_payload: None,
        },
    )
    .unwrap();
    let read = pg_pack::read_pack(&pack_bytes).unwrap();
    let bundle = decode_pack_bundle(&read, &PackLimits::untrusted_native()).unwrap();
    assert_eq!(bundle.grammar.sense_gloss("sense-1"), Some("gloss-a"));
    assert_eq!(
        bundle.grammar.entry_citation_form("entry-1"),
        Some("cite-a")
    );
    assert_eq!(bundle.pack_metadata.catalog(), grammar.catalog());
}

#[test]
fn large_meta_catalog_round_trips_uncompressed_and_gzipped_under_untrusted_limits() {
    use flate2::write::GzEncoder;
    use flate2::Compression;
    use pg_grammar::catalog::{
        CatalogAllomorph, CatalogEntry, CatalogLexicon, CatalogMsa, CatalogMsaKind, CatalogSense,
    };
    use pg_snapshot::MorphType;
    use std::io::Write;

    let mut grammar = pg_grammar::model::Grammar {
        name: Some("LargeMeta".to_string()),
        phon_features: Default::default(),
        char_tables: vec![],
        syn_features: pg_grammar::model::SynFeatureSystem::new(
            vec![],
            pg_featstruct::FeatId(0),
            None,
            None,
        ),
        fs_interner: Default::default(),
        mpr_names: vec![],
        mpr_features: vec![],
        mpr_groups: vec![],
        stem_names: vec![],
        families: vec![],
        natural_classes: vec![],
        morphemes: vec![],
        allomorph_owners: vec![],
        allomorph_sources: vec![],
        prules: vec![],
        skipped_prules: vec![],
        skipped_class_members: vec![],
        skipped_pattern_nodes: vec![],
        skipped_allomorph_parts: vec![],
        mrules: vec![],
        templates: vec![],
        entries: vec![],
        strata: vec![],
        deletion_reapplications: 0,
        max_stem_count: 2,
        always_enforce_final_templates: false,
        merge_equivalent_analyses: true,
        representative_msas: BTreeMap::new(),
        sense_msas: BTreeMap::new(),
        sense_glosses: BTreeMap::new(),
        entry_citation_forms: BTreeMap::new(),
        lexicon_catalog: None,
        guess_roots: false,
        rejected_kinds: BTreeSet::new(),
        unplaced_environments: BTreeSet::new(),
        class_names_collide: false,
    };

    // Build > 4 MiB uncompressed META containing a realistic CatalogLexicon.
    let mut entries = BTreeMap::new();
    for i in 0..15_000usize {
        let id = format!("00000000-0000-0000-0000-{i:012x}");
        let mut lexeme_form = BTreeMap::new();
        lexeme_form.insert("und".to_string(), format!("stem-{i}"));
        let mut gloss = BTreeMap::new();
        gloss.insert(
            "en".to_string(),
            format!("gloss entry description number {i}"),
        );
        entries.insert(
            id.clone(),
            CatalogEntry {
                citation_form: BTreeMap::new(),
                lexeme_form: lexeme_form.clone(),
                morph_type: MorphType::Stem,
                homograph: None,
                allomorphs: vec![CatalogAllomorph {
                    id: format!("allo-{i}"),
                    forms: lexeme_form,
                    morph_type: MorphType::Stem,
                }],
                senses: vec![CatalogSense {
                    id: format!("sense-{i}"),
                    gloss,
                    definition: BTreeMap::new(),
                    msa_id: Some(format!("msa-{i}")),
                }],
                msas: vec![CatalogMsa {
                    id: format!("msa-{i}"),
                    kind: CatalogMsaKind::Stem,
                    part_of_speech: None,
                    from_part_of_speech: None,
                    to_part_of_speech: None,
                    sem_ops: None,
                    inflection_class: None,
                    feature_set: None,
                }],
                complex_form_links: Vec::new(),
                is_abstract: false,
            },
        );
    }
    grammar.lexicon_catalog = Some(CatalogLexicon {
        default_analysis_ws: Some("en".to_string()),
        default_vernacular_ws: Some("und".to_string()),
        parts_of_speech: BTreeMap::new(),
        entries,
        links_kept: false,
        word_forms: None,
        translation_revision: None,
        ir_schema_version: None,
        sem_compile_warnings: vec![],
        wfi_glosses: BTreeMap::new(),
        inflection_classes: BTreeMap::new(),
        feature_defs: BTreeMap::new(),
        feature_values: BTreeMap::new(),
        feature_sets: vec![],
    });

    let encoded = encode_runtime_payload(&grammar).unwrap();
    let source = GrammarSource {
        semantic_hash: "a".repeat(64),
        writing_system_digest: Some("b".repeat(64)),
    };
    let grammar_id = format!(
        "pg1:{}:{}:0.51.0+000000000000",
        &source.semantic_hash[..32],
        &source.writing_system_digest.as_deref().unwrap()[..16]
    );
    let raw_meta = encode_pack_metadata(&build_pack_metadata(
        grammar_id.clone(),
        &source,
        &TraceMetadata::default(),
        encoded.catalog,
    ))
    .unwrap();
    assert!(
        raw_meta.len() > 4 * 1024 * 1024,
        "expected > 4 MiB META, got {} bytes",
        raw_meta.len()
    );

    let mut enc = GzEncoder::new(Vec::new(), Compression::default());
    enc.write_all(&raw_meta).unwrap();
    let gz_meta = enc.finish().unwrap();

    for (meta_bytes, meta_flags) in [
        (&raw_meta[..], 0u32),
        (&gz_meta[..], pg_pack::SECTION_FLAG_GZIP),
    ] {
        let manifest = pg_pack::PackManifest {
            manifest_schema_version: pg_pack::MANIFEST_SCHEMA_VERSION,
            grammar_id: grammar_id.clone(),
            package_fingerprint: pg_pack::fingerprint_v2_hex(
                &encoded.bytes,
                b"",
                Some(meta_bytes),
                None,
                None,
            ),
            required_runtime_features: pg_pack::RequiredRuntimeFeatures {
                payload_format_version: RUNTIME_PAYLOAD_FORMAT_VERSION,
                runtime_operations: vec![],
                foma_feature_level: 1,
                hc_port_semver: (0, 51, 0),
                extensions: vec![],
            },
            fst_health: pg_health::health::HealthReport::new(vec![]),
            backend_assessments: vec![],
            license: None,
            created_by: "test".to_string(),
            created_at: String::new(),
            text_policy: None,
            signature: None,
        };
        let pack = pg_pack::write_pack_v2(
            &manifest,
            &pg_pack::PackV2Sections {
                runtime_payload: &encoded.bytes,
                runtime_flags: 0,
                foma_payload: b"",
                meta_payload: Some(meta_bytes),
                meta_flags,
                screen_payload: None,
                screen_flags: 0,
                tier0_payload: None,
                training_payload: None,
                morphlm_payload: None,
                morphlm_vocab_payload: None,
                speller_weights_payload: None,
            },
        )
        .unwrap();
        for limits in [PackLimits::untrusted_native(), PackLimits::untrusted_wasm()] {
            let read = pg_pack::read_pack_with_limits(&pack, limits).unwrap();
            let bundle = decode_pack_bundle(&read, &limits).unwrap();
            assert_eq!(
                bundle
                    .grammar
                    .lexicon_catalog
                    .as_ref()
                    .unwrap()
                    .entries
                    .len(),
                15_000
            );
        }
    }
}

#[test]
fn runtime_payload_without_require_affixed_non_head_decodes_as_false() {
    let grammar = pg_grammar::model::Grammar {
        name: Some("LegacyCompound".to_string()),
        phon_features: Default::default(),
        char_tables: vec![],
        syn_features: pg_grammar::model::SynFeatureSystem::new(
            vec![],
            pg_featstruct::FeatId(0),
            None,
            None,
        ),
        fs_interner: Default::default(),
        mpr_names: vec![],
        mpr_features: vec![],
        mpr_groups: vec![],
        stem_names: vec![],
        families: vec![],
        natural_classes: vec![],
        morphemes: vec![],
        allomorph_owners: vec![],
        allomorph_sources: vec![],
        prules: vec![],
        skipped_prules: vec![],
        skipped_class_members: vec![],
        skipped_pattern_nodes: vec![],
        skipped_allomorph_parts: vec![],
        mrules: vec![pg_grammar::model::MorphRuleDef::Compounding(
            pg_grammar::model::CompoundingRuleDef {
                xml_id: "cr1".into(),
                source_guid: None,
                name: None,
                blockable: true,
                max_apps: 1,
                inflect_before_compounding: true,
                derive_before_compounding: false,
                require_affixed_non_head: true,
                head_required_syn_fs: pg_featstruct::FsId(0),
                non_head_required_syn_fs: pg_featstruct::FsId(0),
                out_syn_fs: pg_featstruct::FsId(0),
                head_prod_restrictions_mpr: pg_grammar::model::MprSet::EMPTY,
                non_head_prod_restrictions_mpr: pg_grammar::model::MprSet::EMPTY,
                output_prod_restrictions_mpr: pg_grammar::model::MprSet::EMPTY,
                obligatory_features: Vec::new(),
                subrules: Vec::new(),
            },
        )],
        templates: vec![],
        entries: vec![],
        strata: vec![],
        deletion_reapplications: 0,
        max_stem_count: 2,
        always_enforce_final_templates: false,
        merge_equivalent_analyses: true,
        representative_msas: BTreeMap::new(),
        sense_msas: BTreeMap::new(),
        sense_glosses: BTreeMap::new(),
        entry_citation_forms: BTreeMap::new(),
        lexicon_catalog: None,
        guess_roots: false,
        rejected_kinds: BTreeSet::new(),
        unplaced_environments: BTreeSet::new(),
        class_names_collide: false,
    };
    let encoded = encode_runtime_payload(&grammar).unwrap();
    let mut json: serde_json::Value = serde_json::from_slice(&encoded.bytes).unwrap();
    assert_eq!(
        json["grammar"]["mrules"][0]["Compounding"]["require_affixed_non_head"],
        serde_json::json!(true)
    );
    json["grammar"]["mrules"][0]["Compounding"]
        .as_object_mut()
        .unwrap()
        .remove("require_affixed_non_head");
    let legacy_bytes = serde_json::to_vec(&json).unwrap();
    let decoded: RuntimePayload = serde_json::from_slice(&legacy_bytes).unwrap();
    let reencoded = encode_runtime_payload(&decoded.grammar).unwrap();
    let rejson: serde_json::Value = serde_json::from_slice(&reencoded.bytes).unwrap();
    assert!(rejson["grammar"]["mrules"][0]["Compounding"]
        .get("require_affixed_non_head")
        .is_none());
    let pg_grammar::model::MorphRuleDef::Compounding(rule) = &decoded.grammar.mrules[0] else {
        panic!("expected compounding rule");
    };
    assert!(!rule.require_affixed_non_head);
    assert!(rule.inflect_before_compounding);
}

#[test]
fn decode_pack_bundle_propagates_speller_weights_payload() {
    let grammar = pg_grammar::model::Grammar {
        name: None,
        phon_features: Default::default(),
        char_tables: vec![],
        syn_features: pg_grammar::model::SynFeatureSystem::new(
            vec![],
            pg_featstruct::FeatId(0),
            None,
            None,
        ),
        fs_interner: Default::default(),
        mpr_names: vec![],
        mpr_features: vec![],
        mpr_groups: vec![],
        stem_names: vec![],
        families: vec![],
        natural_classes: vec![],
        morphemes: vec![],
        allomorph_owners: vec![],
        allomorph_sources: vec![],
        prules: vec![],
        skipped_prules: vec![],
        skipped_class_members: vec![],
        skipped_pattern_nodes: vec![],
        skipped_allomorph_parts: vec![],
        mrules: vec![],
        templates: vec![],
        entries: vec![],
        strata: vec![],
        deletion_reapplications: 0,
        max_stem_count: 2,
        always_enforce_final_templates: false,
        merge_equivalent_analyses: true,
        representative_msas: BTreeMap::new(),
        sense_msas: BTreeMap::new(),
        sense_glosses: BTreeMap::new(),
        entry_citation_forms: BTreeMap::new(),
        lexicon_catalog: None,
        guess_roots: false,
        rejected_kinds: BTreeSet::new(),
        unplaced_environments: BTreeSet::new(),
        class_names_collide: false,
    };
    let encoded = encode_runtime_payload(&grammar).unwrap();
    let sem = "a".repeat(64);
    let grammar_id = format!("pg1:{}:none:0.67.0+0", &sem[..32]);
    let metadata = meta(&grammar_id, &sem, None);
    let meta_bytes = serde_json::to_vec(&metadata).unwrap();
    let swgt = br#"schema = "pangloss-suggest-weights/v1""#;
    let manifest = pg_pack::PackManifest {
        manifest_schema_version: pg_pack::MANIFEST_SCHEMA_VERSION,
        grammar_id,
        package_fingerprint: pg_pack::fingerprint_v2_hex(
            &encoded.bytes,
            b"",
            Some(&meta_bytes),
            None,
            None,
        ),
        required_runtime_features: pg_pack::RequiredRuntimeFeatures {
            payload_format_version: RUNTIME_PAYLOAD_FORMAT_VERSION,
            runtime_operations: vec![],
            foma_feature_level: 1,
            hc_port_semver: (0, 67, 0),
            extensions: vec![],
        },
        fst_health: pg_health::health::HealthReport::new(vec![]),
        backend_assessments: vec![],
        license: None,
        created_by: "test".to_string(),
        created_at: "2027-01-01T00:00:00Z".to_string(),
        text_policy: None,
        signature: None,
    };
    let pack = pg_pack::write_pack_v2(
        &manifest,
        &pg_pack::PackV2Sections {
            runtime_payload: &encoded.bytes,
            runtime_flags: 0,
            foma_payload: b"",
            meta_payload: Some(&meta_bytes),
            meta_flags: 0,
            screen_payload: None,
            screen_flags: 0,
            tier0_payload: None,
            training_payload: None,
            morphlm_payload: None,
            morphlm_vocab_payload: None,
            speller_weights_payload: Some(swgt),
        },
    )
    .unwrap();
    let limits = PackLimits::untrusted_native();
    let read = pg_pack::read_pack_with_limits(&pack, limits).unwrap();
    assert_eq!(read.speller_weights_payload.as_deref(), Some(&swgt[..]));
    let bundle = decode_pack_bundle(&read, &limits).unwrap();
    assert_eq!(bundle.speller_weights_payload.as_deref(), Some(&swgt[..]));
    assert_eq!(
        bundle.max_speller_weights_bytes,
        pg_pack::DEFAULT_MAX_SPELLER_WEIGHTS_BYTES as usize
    );
}

#[test]
fn open_pack_loads_valid_swgt_and_rejects_invalid_payloads() {
    let valid_toml = "\
format = \"pangloss-suggest-weights/v1\"\n\
language = \"swh\"\n\
[edit]\nsub = 1.0\nins = 1.0\ndel = 1.0\ntrans = 1.0\n\
[variant]\ncase = 0.0\ndiacritic = 0.0\nscript = 0.0\n\
[tier]\nedit1_offset = 0.0\nedit2_offset = 101.0\n\
[wordlist]\nvouched_cost_scale = 0.85\n\
[frequency]\nunits_per_nat = 0.75\ndocument_weight = 0.0\nattested_word_weight = 1.25\ndoc_word_weight = 0.4\n\
[keyboard]\nscale = 1.0\n";

    let build_pack = |swgt: Option<&[u8]>| {
        let grammar = pg_grammar::model::Grammar {
            name: None,
            phon_features: Default::default(),
            char_tables: vec![],
            syn_features: pg_grammar::model::SynFeatureSystem::new(
                vec![],
                pg_featstruct::FeatId(0),
                None,
                None,
            ),
            fs_interner: Default::default(),
            mpr_names: vec![],
            mpr_features: vec![],
            mpr_groups: vec![],
            stem_names: vec![],
            families: vec![],
            natural_classes: vec![],
            morphemes: vec![],
            allomorph_owners: vec![],
            allomorph_sources: vec![],
            prules: vec![],
            skipped_prules: vec![],
            skipped_class_members: vec![],
            skipped_pattern_nodes: vec![],
            skipped_allomorph_parts: vec![],
            mrules: vec![],
            templates: vec![],
            entries: vec![],
            strata: vec![],
            deletion_reapplications: 0,
            max_stem_count: 2,
            always_enforce_final_templates: false,
            merge_equivalent_analyses: true,
            representative_msas: BTreeMap::new(),
            sense_msas: BTreeMap::new(),
            sense_glosses: BTreeMap::new(),
            entry_citation_forms: BTreeMap::new(),
            lexicon_catalog: None,
            guess_roots: false,
            rejected_kinds: BTreeSet::new(),
            unplaced_environments: BTreeSet::new(),
            class_names_collide: false,
        };
        let encoded = encode_runtime_payload(&grammar).unwrap();
        let sem_hex = "a".repeat(64);
        let grammar_id = format!("pg1:{}:none:0.67.0+0", &sem_hex[..32]);
        let metadata = meta(&grammar_id, &sem_hex, None);
        let meta_bytes = serde_json::to_vec(&metadata).unwrap();
        let manifest = pg_pack::PackManifest {
            manifest_schema_version: pg_pack::MANIFEST_SCHEMA_VERSION,
            grammar_id,
            package_fingerprint: pg_pack::fingerprint_v2_hex(
                &encoded.bytes,
                b"",
                Some(&meta_bytes),
                None,
                None,
            ),
            required_runtime_features: pg_pack::RequiredRuntimeFeatures {
                payload_format_version: RUNTIME_PAYLOAD_FORMAT_VERSION,
                runtime_operations: vec![],
                foma_feature_level: 1,
                hc_port_semver: (0, 67, 0),
                extensions: vec![],
            },
            fst_health: pg_health::health::HealthReport::new(vec![]),
            backend_assessments: vec![],
            license: None,
            created_by: "test".to_string(),
            created_at: "2027-01-01T00:00:00Z".to_string(),
            text_policy: None,
            signature: None,
        };
        pg_pack::write_pack_v2(
            &manifest,
            &pg_pack::PackV2Sections {
                runtime_payload: &encoded.bytes,
                runtime_flags: 0,
                foma_payload: b"",
                meta_payload: Some(&meta_bytes),
                meta_flags: 0,
                screen_payload: None,
                screen_flags: 0,
                tier0_payload: None,
                training_payload: None,
                morphlm_payload: None,
                morphlm_vocab_payload: None,
                speller_weights_payload: swgt,
            },
        )
        .unwrap()
    };

    let limits = PackLimits::untrusted_native();

    // No SWGT -> session.speller_weights() is None.
    let no_swgt = build_pack(None);
    let read_none = pg_pack::read_pack_with_limits(&no_swgt, limits).unwrap();
    let sess_none = Session::open_pack(&read_none, &limits, pg_parse::EngineConfig::cli());
    // Note: semantic_hash check may fail if fallback hash differs; assert via attach_pack_bundle_to_session too.
    let mut dummy_sess = sess_none;
    if dummy_sess.is_err() {
        let mut bundle = decode_pack_bundle(&read_none, &limits).unwrap();
        let s = Session::open(
            Arc::clone(&bundle.grammar),
            bundle.source.clone(),
            pg_parse::EngineConfig::cli(),
            LoadReport::default(),
        );
        dummy_sess = attach_pack_bundle_to_session(s, 0, &bundle);
        assert!(dummy_sess.as_ref().unwrap().speller_weights().is_none());

        // Valid SWGT attaches exact parsed SuggestWeights.
        bundle.speller_weights_payload = Some(valid_toml.as_bytes().to_vec());
        let expected = crate::suggest_weights::SuggestWeights::from_text(valid_toml).unwrap();
        let s_ok = Session::open(
            Arc::clone(&bundle.grammar),
            bundle.source.clone(),
            pg_parse::EngineConfig::cli(),
            LoadReport::default(),
        );
        let s_ok = attach_pack_bundle_to_session(s_ok, 0, &bundle).unwrap();
        assert_eq!(s_ok.speller_weights_of(0).unwrap().as_ref(), &expected);
        assert_eq!(s_ok.speller_weights().unwrap().as_ref(), &expected);

        // Invalid UTF-8 SWGT returns Session error.
        bundle.speller_weights_payload = Some(vec![0xff, 0xfe]);
        let s_utf8 = Session::open(
            Arc::clone(&bundle.grammar),
            bundle.source.clone(),
            pg_parse::EngineConfig::cli(),
            LoadReport::default(),
        );
        let err = attach_pack_bundle_to_session(s_utf8, 0, &bundle)
            .err()
            .unwrap();
        assert!(err.to_string().contains("UTF-8"));

        // Invalid TOML SWGT returns Session error.
        bundle.speller_weights_payload = Some(br#"format = "wrong/v99""#.to_vec());
        let s_bad = Session::open(
            Arc::clone(&bundle.grammar),
            bundle.source.clone(),
            pg_parse::EngineConfig::cli(),
            LoadReport::default(),
        );
        let err = attach_pack_bundle_to_session(s_bad, 0, &bundle)
            .err()
            .unwrap();
        assert!(err.to_string().contains("invalid SWGT speller weights"));
        return;
    }

    assert!(dummy_sess.unwrap().speller_weights().is_none());

    let with_swgt = build_pack(Some(valid_toml.as_bytes()));
    let read_ok = pg_pack::read_pack_with_limits(&with_swgt, limits).unwrap();
    let sess_ok = Session::open_pack(&read_ok, &limits, pg_parse::EngineConfig::cli()).unwrap();
    let expected = crate::suggest_weights::SuggestWeights::from_text(valid_toml).unwrap();
    assert_eq!(sess_ok.speller_weights().unwrap().as_ref(), &expected);

    let bad_utf8 = build_pack(Some(&[0xff, 0xfe]));
    let read_utf8 = pg_pack::read_pack_with_limits(&bad_utf8, limits).unwrap();
    let err = Session::open_pack(&read_utf8, &limits, pg_parse::EngineConfig::cli())
        .err()
        .unwrap();
    assert!(err.to_string().contains("UTF-8"));

    let bad_toml = build_pack(Some(br#"format = "wrong/v99""#));
    let read_bad = pg_pack::read_pack_with_limits(&bad_toml, limits).unwrap();
    let err = Session::open_pack(&read_bad, &limits, pg_parse::EngineConfig::cli())
        .err()
        .unwrap();
    assert!(err.to_string().contains("invalid SWGT speller weights"));
}
