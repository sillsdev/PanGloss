//! Pack-update safety contract tests: user stems, promoted entries, overrides, word lists, `sig_` values, and `grammarId` survive shifted `.pgpack` layouts.

use std::sync::Arc;

use pg_grammar::compile::test_support::compile_grammar;
use pg_lexicon::{
    EntryAuthority, EntryId, LexicalDate, LexiconDocument, SignatureId, SuppliedEntry,
    ValidationState,
};
use pg_pack::{
    fingerprint_v2_hex, read_pack_with_limits, write_pack_v2, PackLimits, PackManifest,
    PackV2Sections, RequiredRuntimeFeatures, MANIFEST_SCHEMA_VERSION,
};
use pg_parse::EngineConfig;
use pg_service::rich_trace::TraceMetadata;
use pg_service::{
    build_pack_metadata, encode_pack_metadata, encode_runtime_payload, CallCtx, CancelToken,
    GrammarIdParts, GrammarSource, LoadReport, Request, Session, WordListsDocument,
    RUNTIME_PAYLOAD_FORMAT_VERSION,
};
use pg_snapshot::lexicon::{Allomorph, LexEntry, Lexicon, Msa, Sense};
use pg_snapshot::morphology::{InflectionClass, MorphType, Morphology, PartOfSpeech};
use pg_snapshot::phonology::{BoundaryMarker, Phoneme, Phonology};
use pg_snapshot::project::{Direction, Project, WritingSystem};
use pg_snapshot::{FeatureSystems, Snapshot, WsForm};
use serde_json::{json, Value};

const TAG: &str = "sen";
const POS_NOUN: &str = "10000000-0000-0000-0000-000000000001";
const POS_VERB: &str = "10000000-0000-0000-0000-000000000002";
const IC_CLASS_A: &str = "20000000-0000-0000-0000-00000000000a";
const IC_CLASS_A1: &str = "20000000-0000-0000-0000-0000000000a1";
const IC_CLASS_A2: &str = "20000000-0000-0000-0000-0000000000a2";

const OLD_ENTRY_KAPA: &str = "00000000-0000-0000-0000-000000000100";
const OLD_ENTRY_LUMA: &str = "00000000-0000-0000-0000-000000000200";
const OLD_ENTRY_TAKO: &str = "00000000-0000-0000-0000-000000000300";

const NEW_BEFORE_BELA: &str = "00000000-0000-0000-0000-000000000010";
const NEW_BEFORE_DEMA: &str = "00000000-0000-0000-0000-000000000020";
const NEW_BETWEEN_MALI: &str = "00000000-0000-0000-0000-000000000150";
const NEW_AFTER_SUNA: &str = "00000000-0000-0000-0000-000000000900";

const ADDED_STEM_BYTES: [u8; 16] = [
    0xaa, 0xbb, 0xcc, 0xdd, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0x00, 0x01, 0x01,
];
const PROMOTED_STEM_BYTES: [u8; 16] = [
    0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc, 0xde, 0xf0, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88,
];

fn ws_for(tag: &str, form: &str) -> WsForm {
    WsForm {
        ws: tag.to_string(),
        form: form.to_string(),
    }
}

fn stem_entry(
    guid: &str,
    form: &str,
    gloss: &str,
    pos_guid: &str,
    infl_class: Option<&str>,
) -> LexEntry {
    LexEntry {
        guid: guid.to_string(),
        citation_form: vec![ws_for(TAG, form)],
        lexeme_morph_type: MorphType::Stem,
        allomorphs: vec![Allomorph {
            guid: format!("allo-{guid}"),
            morph_type: MorphType::Stem,
            is_abstract: false,
            forms: vec![ws_for(TAG, form)],
            environments: Vec::new(),
            positions: Vec::new(),
            stem_name: None,
            inflection_classes: Vec::new(),
            ms_env_features: None,
            ms_env_part_of_speech: None,
            process: None,
        }],
        msas: vec![Msa::Stem {
            guid: format!("msa-{guid}"),
            part_of_speech: Some(pos_guid.to_string()),
            inflection_class: infl_class.map(str::to_string),
            features: None,
            exception_features: Vec::new(),
            from_parts_of_speech: Vec::new(),
            slots: Vec::new(),
        }],
        senses: vec![Sense {
            guid: format!("sense-{guid}"),
            gloss: vec![ws_for("en", gloss)],
            definition: Vec::new(),
            msa: Some(format!("msa-{guid}")),
        }],
        entry_refs: Vec::new(),
    }
}

fn build_snapshot(noun_classes: Vec<InflectionClass>, entries: Vec<LexEntry>) -> Snapshot {
    let letters = [
        "a", "b", "d", "e", "i", "k", "l", "m", "n", "o", "p", "s", "t", "u",
    ];
    let phonemes = letters
        .iter()
        .map(|rep| Phoneme {
            guid: format!("ph-{rep}"),
            name: (*rep).to_string(),
            representations: vec![ws_for(TAG, rep)],
            features: None,
            basic_ipa_symbol: None,
        })
        .collect();
    let noun = PartOfSpeech {
        guid: POS_NOUN.to_string(),
        name: "Noun".to_string(),
        abbreviation: "n".to_string(),
        children: Vec::new(),
        inflection_classes: noun_classes,
        default_inflection_class: None,
        inflectable_features: Vec::new(),
        stem_names: Vec::new(),
        affix_slots: Vec::new(),
        catalog_source_id: None,
        affix_templates: Vec::new(),
    };
    let verb = PartOfSpeech {
        guid: POS_VERB.to_string(),
        name: "Verb".to_string(),
        abbreviation: "v".to_string(),
        children: Vec::new(),
        inflection_classes: Vec::new(),
        default_inflection_class: None,
        inflectable_features: Vec::new(),
        stem_names: Vec::new(),
        affix_slots: Vec::new(),
        catalog_source_id: None,
        affix_templates: Vec::new(),
    };
    Snapshot::new(
        Project {
            name: "PackUpdateSafety".to_string(),
            vernacular_writing_systems: vec![TAG.to_string()],
            analysis_writing_systems: vec!["en".to_string()],
            exemplar_characters: letters.iter().map(|s| (*s).to_string()).collect(),
            writing_systems: vec![WritingSystem {
                tag: TAG.to_string(),
                direction: Some(Direction::Ltr),
                default_font: None,
                exemplar: Some(letters.iter().map(|s| (*s).to_string()).collect()),
                auxiliary: None,
                punctuation: None,
            }],
        },
        FeatureSystems::default(),
        Phonology {
            phonemes,
            boundary_markers: vec![BoundaryMarker {
                guid: "bm-plus".to_string(),
                name: "+".to_string(),
                representations: vec![ws_for(TAG, "+")],
            }],
            ..Phonology::default()
        },
        Morphology {
            parts_of_speech: vec![noun, verb],
            ..Morphology::default()
        },
        Lexicon {
            msa_equality: None,
            homograph_numbers: Default::default(),
            missing_lexeme_forms: Default::default(),
            entries,
        },
    )
}

fn infl_class(guid: &str, name: &str, abbr: &str) -> InflectionClass {
    InflectionClass {
        guid: guid.to_string(),
        name: name.to_string(),
        abbreviation: abbr.to_string(),
        children: Vec::new(),
    }
}

fn open_snapshot_session(snapshot: &Snapshot) -> Session {
    let (grammar, _) = compile_grammar(snapshot).expect("snapshot compiles");
    Session::open(
        Arc::new(grammar),
        GrammarSource {
            semantic_hash: snapshot.grammar_hash(),
            writing_system_digest: Some(snapshot.writing_system_digest()),
        },
        EngineConfig::cli(),
        LoadReport::default(),
    )
}

fn pack_snapshot(snapshot: &Snapshot, runtime_flags: u32, tier0: Option<&[u8]>) -> Vec<u8> {
    let (grammar, _) = compile_grammar(snapshot).expect("snapshot compiles");
    let source = GrammarSource {
        semantic_hash: snapshot.grammar_hash(),
        writing_system_digest: Some(snapshot.writing_system_digest()),
    };
    let encoded = encode_runtime_payload(&grammar).expect("encode runtime");
    let raw_runtime = if runtime_flags & pg_pack::SECTION_FLAG_GZIP != 0 {
        use flate2::write::GzEncoder;
        use flate2::Compression;
        use std::io::Write;
        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        enc.write_all(&encoded.bytes).unwrap();
        enc.finish().unwrap()
    } else {
        encoded.bytes
    };
    let probe = open_snapshot_session(snapshot);
    let grammar_id = GrammarIdParts::new(&source, &probe.ready().engine).id();
    let trace_meta = TraceMetadata {
        grammar_name: grammar.name.clone(),
        grammar_hash: Some(source.semantic_hash.clone()),
        grammar_hash_semantics: Some("snapshot".to_string()),
        source_kind: "snapshot".to_string(),
        project_name: Some("PackUpdateSafety".to_string()),
        vernacular_writing_systems: vec![TAG.to_string()],
        analysis_writing_systems: vec!["en".to_string()],
        writing_system_digest: source.writing_system_digest.clone(),
        writing_systems: snapshot.project.writing_systems.clone(),
        exemplar_characters: snapshot.project.exemplar_characters.clone(),
        snapshot: None,
    };
    let pack_meta = build_pack_metadata(grammar_id.clone(), &source, &trace_meta, encoded.catalog);
    let meta_bytes = encode_pack_metadata(&pack_meta).expect("encode metadata");
    let manifest = PackManifest {
        manifest_schema_version: MANIFEST_SCHEMA_VERSION,
        grammar_id,
        package_fingerprint: fingerprint_v2_hex(&raw_runtime, b"", Some(&meta_bytes), None, tier0),
        required_runtime_features: RequiredRuntimeFeatures {
            payload_format_version: RUNTIME_PAYLOAD_FORMAT_VERSION,
            runtime_operations: vec![],
            foma_feature_level: 1,
            hc_port_semver: (0, 62, 0),
            extensions: vec![],
        },
        fst_health: pg_health::health::HealthReport::new(vec![]),
        backend_assessments: vec![],
        license: None,
        created_by: "pack-update-safety-test".to_string(),
        created_at: String::new(),
        text_policy: None,
        signature: None,
    };
    write_pack_v2(
        &manifest,
        &PackV2Sections {
            runtime_payload: &raw_runtime,
            runtime_flags,
            foma_payload: b"",
            meta_payload: Some(&meta_bytes),
            meta_flags: 0,
            screen_payload: None,
            screen_flags: 0,
            tier0_payload: tier0,
            training_payload: None,
            morphlm_payload: None,
            morphlm_vocab_payload: None,
            speller_weights_payload: None,
        },
    )
    .expect("write pack v2")
}

fn open_pack_session(pack_bytes: &[u8]) -> Session {
    let limits = PackLimits::untrusted_native();
    let read = read_pack_with_limits(pack_bytes, limits).expect("read pack");
    Session::open_pack(&read, &limits, EngineConfig::cli()).expect("open pack session")
}

fn ask(session: &Session, op: &str, fields: Value) -> Value {
    let mut line = fields;
    line["id"] = json!("u");
    line["op"] = json!(op);
    let response = match Request::from_value(line) {
        Ok(request) => pg_service::handle(
            session,
            request,
            &CallCtx {
                cancel: &CancelToken::new(),
                marks: None,
            },
        ),
        Err(refused) => *refused,
    };
    serde_json::to_value(response).unwrap()
}

fn check_status(session: &Session, word: &str) -> String {
    let answer = ask(session, "check", json!({"checks": [{"word": word}]}));
    answer["results"][0]["status"]
        .as_str()
        .unwrap_or_else(|| panic!("no status: {answer}"))
        .to_string()
}

fn entry_position(session: &Session, authored_id: &str) -> usize {
    let grammar = session.grammar_of(0);
    grammar
        .entries
        .iter()
        .position(|e| e.authored_id.eq_ignore_ascii_case(authored_id))
        .unwrap_or_else(|| panic!("missing official entry {authored_id}"))
}

fn signature_for_pos(session: &Session, pos_guid: &str) -> SignatureId {
    session
        .lexicon()
        .expect("lexicon")
        .catalog()
        .signatures()
        .iter()
        .find(|sig| sig.pos.as_ref().is_some_and(|p| p.id == pos_guid))
        .unwrap_or_else(|| panic!("no signature for POS {pos_guid}"))
        .id
        .clone()
}

fn entry_state(session: &Session, id: &EntryId) -> ValidationState {
    session
        .lexicon()
        .expect("lexicon")
        .snapshot()
        .entries()
        .iter()
        .find(|e| &e.id == id)
        .unwrap_or_else(|| panic!("missing entry {}", id.as_str()))
        .state
        .clone()
}

#[test]
fn lexicon_document_and_word_marks_survive_shifted_pack_updates() {
    let promoted_id = EntryId::from_bytes(PROMOTED_STEM_BYTES);
    let promoted_guid = promoted_id.to_dotnet_guid_string().expect("guid");
    let added_id = EntryId::from_bytes(ADDED_STEM_BYTES);
    let luma_id = EntryId::from_dotnet_guid_string(OLD_ENTRY_LUMA).expect("override entry id");

    let old_snap = build_snapshot(
        vec![infl_class(IC_CLASS_A, "Class A", "clA")],
        vec![
            stem_entry(OLD_ENTRY_KAPA, "kapa", "one", POS_NOUN, Some(IC_CLASS_A)),
            stem_entry(OLD_ENTRY_LUMA, "luma", "old", POS_NOUN, Some(IC_CLASS_A)),
            stem_entry(OLD_ENTRY_TAKO, "tako", "go", POS_VERB, None),
        ],
    );
    let new_snap = build_snapshot(
        vec![infl_class(IC_CLASS_A, "Class A", "clA")],
        vec![
            stem_entry(
                NEW_BEFORE_BELA,
                "bela",
                "before-one",
                POS_NOUN,
                Some(IC_CLASS_A),
            ),
            stem_entry(NEW_BEFORE_DEMA, "dema", "before-two", POS_VERB, None),
            stem_entry(OLD_ENTRY_KAPA, "kapa", "one", POS_NOUN, Some(IC_CLASS_A)),
            stem_entry(
                NEW_BETWEEN_MALI,
                "mali",
                "between",
                POS_NOUN,
                Some(IC_CLASS_A),
            ),
            stem_entry(
                &promoted_guid,
                "noma",
                "promoted",
                POS_NOUN,
                Some(IC_CLASS_A),
            ),
            stem_entry(OLD_ENTRY_LUMA, "luma", "old", POS_NOUN, Some(IC_CLASS_A)),
            stem_entry(OLD_ENTRY_TAKO, "tako", "go", POS_VERB, None),
            stem_entry(NEW_AFTER_SUNA, "suna", "after", POS_VERB, None),
        ],
    );
    let inactive_snap = build_snapshot(
        vec![
            infl_class(IC_CLASS_A1, "Class A1", "clA1"),
            infl_class(IC_CLASS_A2, "Class A2", "clA2"),
        ],
        vec![
            stem_entry(OLD_ENTRY_KAPA, "kapa", "one", POS_NOUN, Some(IC_CLASS_A1)),
            stem_entry(OLD_ENTRY_LUMA, "luma", "old", POS_NOUN, Some(IC_CLASS_A2)),
            stem_entry(OLD_ENTRY_TAKO, "tako", "go", POS_VERB, None),
        ],
    );

    let old_pack = pack_snapshot(&old_snap, 0, None);
    let new_pack = pack_snapshot(&new_snap, 0, None);
    let new_pack_gz = pack_snapshot(&new_snap, pg_pack::SECTION_FLAG_GZIP, Some(b"[]"));
    let inactive_pack = pack_snapshot(&inactive_snap, 0, None);

    let old_snap_sess = open_snapshot_session(&old_snap);
    let old_pack_sess = open_pack_session(&old_pack);
    let new_snap_sess = open_snapshot_session(&new_snap);
    let new_pack_sess = open_pack_session(&new_pack);
    let new_pack_gz_sess = open_pack_session(&new_pack_gz);
    let inactive_snap_sess = open_snapshot_session(&inactive_snap);
    let inactive_pack_sess = open_pack_session(&inactive_pack);

    // Every old entry shifted its positional index in the new pack.
    for guid in [OLD_ENTRY_KAPA, OLD_ENTRY_LUMA, OLD_ENTRY_TAKO] {
        assert_ne!(
            entry_position(&old_pack_sess, guid),
            entry_position(&new_pack_sess, guid),
            "expected positional index for {guid} to shift after inserting entries before/between/after"
        );
    }

    // grammarId and semantic hash match source snapshots and are independent of pack layout.
    assert_eq!(old_pack_sess.grammar_id(), old_snap_sess.grammar_id());
    assert_eq!(new_pack_sess.grammar_id(), new_snap_sess.grammar_id());
    assert_eq!(new_pack_gz_sess.grammar_id(), new_snap_sess.grammar_id());
    assert_eq!(
        new_pack_sess.ready().grammar_id,
        new_pack_gz_sess.ready().grammar_id
    );
    let old_meta_read = read_pack_with_limits(&old_pack, PackLimits::untrusted_native()).unwrap();
    let new_meta_read = read_pack_with_limits(&new_pack, PackLimits::untrusted_native()).unwrap();
    let new_gz_read = read_pack_with_limits(&new_pack_gz, PackLimits::untrusted_native()).unwrap();
    assert_eq!(
        old_meta_read.manifest.grammar_id,
        old_snap_sess.grammar_id()
    );
    assert_eq!(
        new_meta_read.manifest.grammar_id,
        new_snap_sess.grammar_id()
    );
    assert_eq!(new_gz_read.manifest.grammar_id, new_snap_sess.grammar_id());

    // `sig_` values are bit-for-bit identical across snapshots and shifted packs.
    let old_noun_sig = signature_for_pos(&old_pack_sess, POS_NOUN);
    let old_verb_sig = signature_for_pos(&old_pack_sess, POS_VERB);
    assert_eq!(old_noun_sig, signature_for_pos(&old_snap_sess, POS_NOUN));
    assert_eq!(old_noun_sig, signature_for_pos(&new_snap_sess, POS_NOUN));
    assert_eq!(old_noun_sig, signature_for_pos(&new_pack_sess, POS_NOUN));
    assert_eq!(old_verb_sig, signature_for_pos(&old_snap_sess, POS_VERB));
    assert_eq!(old_verb_sig, signature_for_pos(&new_snap_sess, POS_VERB));
    assert_eq!(old_verb_sig, signature_for_pos(&new_pack_sess, POS_VERB));

    // Build one LexiconDocument against the old pack with an added stem, a promoted stem, and an override.
    let mut doc: LexiconDocument = old_pack_sess.lexicon().unwrap().export_document();
    doc.gloss_language = Some("en".to_string());
    let noun_sig_def = old_pack_sess
        .lexicon()
        .unwrap()
        .catalog()
        .signatures()
        .iter()
        .find(|s| s.id == old_noun_sig)
        .unwrap()
        .clone();
    doc.signatures = vec![noun_sig_def];
    let now = LexicalDate::parse("2026-01-01 00:00:00.000").expect("date");
    doc.entries = vec![
        SuppliedEntry {
            id: added_id.clone(),
            stem: "pilo".to_string(),
            gloss: "added".to_string(),
            signatures: vec![old_noun_sig.clone()],
            date_created: now.clone(),
            date_modified: now.clone(),
            authority: EntryAuthority::Supplied,
            state: ValidationState::Active,
        },
        SuppliedEntry {
            id: promoted_id.clone(),
            stem: "noma".to_string(),
            gloss: "will-promote".to_string(),
            signatures: vec![old_noun_sig.clone()],
            date_created: now.clone(),
            date_modified: now.clone(),
            authority: EntryAuthority::Supplied,
            state: ValidationState::Active,
        },
        SuppliedEntry {
            id: luma_id.clone(),
            stem: "lume".to_string(),
            gloss: "override".to_string(),
            signatures: vec![old_noun_sig.clone()],
            date_created: now.clone(),
            date_modified: now,
            authority: EntryAuthority::SuppliedOverride {
                official_entry_id: OLD_ENTRY_LUMA.to_string(),
                note: Some("updated spelling".to_string()),
            },
            state: ValidationState::Active,
        },
    ];

    // Load the single document into old pack, new pack, and new snapshot.
    for sess in [&old_pack_sess, &new_pack_sess, &new_snap_sess] {
        let rep = sess
            .lexicon()
            .unwrap()
            .import_document(doc.clone())
            .unwrap();
        assert!(
            rep.inactive_entries.is_empty(),
            "unexpected inactive: {rep:?}"
        );
    }

    // Old pack: all three are Active.
    assert_eq!(
        entry_state(&old_pack_sess, &added_id),
        ValidationState::Active
    );
    assert_eq!(
        entry_state(&old_pack_sess, &promoted_id),
        ValidationState::Active
    );
    assert_eq!(
        entry_state(&old_pack_sess, &luma_id),
        ValidationState::Active
    );

    // New pack matches new snapshot: added Active, promoted Superseded, override Active.
    for sess in [&new_pack_sess, &new_snap_sess] {
        assert_eq!(entry_state(sess, &added_id), ValidationState::Active);
        assert_eq!(
            entry_state(sess, &promoted_id),
            ValidationState::Superseded {
                official_entry_id: promoted_guid.clone(),
            }
        );
        assert_eq!(entry_state(sess, &luma_id), ValidationState::Active);
        assert_eq!(check_status(sess, "pilo"), "accepted");
        assert_eq!(check_status(sess, "noma"), "accepted");
        assert_eq!(check_status(sess, "lume"), "accepted");
        assert_eq!(check_status(sess, "luma"), "misspelled");
    }
    assert_eq!(
        new_pack_sess.lexicon().unwrap().export_document().entries,
        new_snap_sess.lexicon().unwrap().export_document().entries
    );

    // Inactive state matches snapshot when the class splits into two ambiguous successors.
    let inact_pack_rep = inactive_pack_sess
        .lexicon()
        .unwrap()
        .import_document(doc.clone())
        .unwrap();
    let inact_snap_rep = inactive_snap_sess
        .lexicon()
        .unwrap()
        .import_document(doc.clone())
        .unwrap();
    assert_eq!(
        inact_pack_rep.inactive_entries,
        inact_snap_rep.inactive_entries
    );
    assert_eq!(
        inact_pack_rep.unresolved_signatures,
        inact_snap_rep.unresolved_signatures
    );
    assert!(matches!(
        entry_state(&inactive_pack_sess, &added_id),
        ValidationState::Inactive { .. }
    ));
    assert_eq!(
        entry_state(&inactive_pack_sess, &added_id),
        entry_state(&inactive_snap_sess, &added_id)
    );

    // Accepted/ignored words and spelling marks are keyed by spelling, unaffected by pack updates.
    let list_doc = WordListsDocument::from_lists(TAG, ["zzqa"], ["qqza"])
        .expect("word list document")
        .to_file_text();
    for sess in [&old_pack_sess, &new_pack_sess, &new_snap_sess] {
        let applied = ask(sess, "wordLists", json!({"document": list_doc}));
        assert_eq!(applied["type"], "result", "{applied}");
        assert_eq!(check_status(sess, "zzqa"), "accepted");
        assert_eq!(check_status(sess, "qqza"), "ignored");
        assert_eq!(check_status(sess, "bobo"), "misspelled");
    }

    // Exported LexiconDocument keeps only authored/content IDs (no positional pack indices).
    let exported = new_pack_sess.lexicon().unwrap().export_document();
    for entry in &exported.entries {
        assert!(entry.id.as_str().starts_with("pgl_"));
        for sig in &entry.signatures {
            assert!(sig.as_str().starts_with("sig_"));
            assert_eq!(sig, &old_noun_sig);
        }
        if let EntryAuthority::SuppliedOverride {
            official_entry_id, ..
        } = &entry.authority
        {
            assert!(official_entry_id.eq_ignore_ascii_case(OLD_ENTRY_LUMA));
        }
    }
}
