use pg_lexicon::*;
use std::sync::Arc;

const XML: &str = r#"<HermitCrabInput><Language><Name>RuntimeTest</Name><PartsOfSpeech><PartOfSpeech id="posN"><Name>Noun</Name></PartOfSpeech></PartsOfSpeech><CharacterDefinitionTable id="t"><Name>T</Name><SegmentDefinitions><SegmentDefinition id="a"><Representations><Representation>a</Representation></Representations></SegmentDefinition><SegmentDefinition id="b"><Representations><Representation>b</Representation></Representations></SegmentDefinition></SegmentDefinitions></CharacterDefinitionTable><Strata><Stratum characterDefinitionTable="t"><Name>S</Name><LexicalEntries><LexicalEntry id="official-a" partOfSpeech="posN"><Allomorphs><Allomorph id="aa"><PhoneticShape>a</PhoneticShape></Allomorph></Allomorphs></LexicalEntry></LexicalEntries></Stratum></Strata></Language></HermitCrabInput>"#;

fn runtime(source: &str) -> SuppliedLexiconRuntime {
    SuppliedLexiconRuntime::new(Arc::new(pg_grammar::load(source).unwrap()), source).unwrap()
}

fn entry(signature: SignatureId, stem: &str) -> SuppliedEntry {
    let date = LexicalDate::parse("2026-07-22 12:00:00.123").unwrap();
    SuppliedEntry {
        id: EntryId::from_bytes([7; 16]),
        stem: stem.into(),
        gloss: String::new(),
        signatures: vec![signature],
        date_created: date.clone(),
        date_modified: date,
        authority: EntryAuthority::Supplied,
        state: ValidationState::Active,
    }
}

fn document(rt: &SuppliedLexiconRuntime, stem: &str) -> LexiconDocument {
    let signature = rt.catalog().signatures()[0].clone();
    LexiconDocument {
        schema_version: LEXICON_SCHEMA_VERSION,
        grammar_name: "RuntimeTest".into(),
        source_grammar_fingerprint: rt.source_fingerprint().into(),
        gloss_language: None,
        signatures: vec![signature.clone()],
        entries: vec![entry(signature.id, stem)],
    }
}

#[test]
fn versioned_document_round_trips_and_preserves_schema() {
    let rt = runtime(XML);
    let report = rt.import_document(document(&rt, "b")).unwrap();
    assert!(report.exact_match);
    let exported = rt.export_document();
    assert_eq!(exported.schema_version, 2);
    assert_eq!(exported.grammar_name, "RuntimeTest");
    assert_eq!(exported.entries.len(), 1);
    assert_eq!(
        serde_json::from_str::<LexiconDocument>(&serde_json::to_string(&exported).unwrap())
            .unwrap(),
        exported
    );
    assert!(!rt.parse_word("b").structured.is_empty());
}

#[test]
fn schema_and_grammar_name_are_hard_stops_and_import_is_atomic() {
    let rt = runtime(XML);
    rt.import_document(document(&rt, "b")).unwrap();
    let before = rt.snapshot();
    let mut unsupported = document(&rt, "a");
    unsupported.schema_version += 1;
    assert_eq!(
        rt.import_document(unsupported).unwrap_err().code,
        "unsupported_schema"
    );
    let mut wrong_name = document(&rt, "a");
    wrong_name.grammar_name = "Other".into();
    assert_eq!(
        rt.import_document(wrong_name).unwrap_err().code,
        "grammar_name_mismatch"
    );
    assert!(Arc::ptr_eq(&before, &rt.snapshot()));
}

#[test]
fn deterministic_fingerprint_and_changed_build_reconcile() {
    assert_eq!(
        grammar_source_fingerprint(XML),
        grammar_source_fingerprint(XML)
    );
    assert_ne!(
        grammar_source_fingerprint(XML),
        grammar_source_fingerprint(&(XML.to_owned() + " "))
    );
    let old = runtime(XML);
    let doc = document(&old, "b");
    let changed_source = XML.replace("<Name>Noun</Name>", "<Name>Renamed noun</Name>");
    let changed = runtime(&changed_source);
    let report = changed.import_document(doc).unwrap();
    assert!(!report.exact_match);
    assert!(report.compatible_migration);
    assert!(!changed.parse_word("b").structured.is_empty());
}

#[test]
fn duplicate_entries_conflicting_mappings_and_missing_mappings_reject_atomically() {
    let rt = runtime(XML);
    let good = document(&rt, "b");
    rt.import_document(good.clone()).unwrap();
    let before = rt.snapshot();

    let mut duplicate = good.clone();
    duplicate.entries.push(duplicate.entries[0].clone());
    assert_eq!(
        rt.import_document(duplicate).unwrap_err().code,
        "duplicate_entry_id"
    );

    let mut conflict = good.clone();
    let mut second = conflict.signatures[0].clone();
    second.pos.as_mut().unwrap().label = "conflict".into();
    conflict.signatures.push(second);
    assert_eq!(
        rt.import_document(conflict).unwrap_err().code,
        "conflicting_signature_mapping"
    );

    let mut missing = good;
    missing.signatures.clear();
    assert_eq!(
        rt.import_document(missing).unwrap_err().code,
        "missing_signature_mapping"
    );
    assert!(Arc::ptr_eq(&before, &rt.snapshot()));
}

#[test]
fn incompatible_entries_are_retained_inactive_and_valid_entries_publish_together() {
    let rt = runtime(XML);
    let mut doc = document(&rt, "b");
    let mut invalid = doc.entries[0].clone();
    invalid.id = EntryId::from_bytes([8; 16]);
    invalid.stem = "z".into();
    doc.entries.push(invalid);
    let report = rt.import_document(doc).unwrap();
    assert_eq!(report.inactive_entries.len(), 1);
    let snapshot = rt.snapshot();
    assert_eq!(snapshot.entries().len(), 2);
    assert!(snapshot
        .entries()
        .iter()
        .any(|entry| matches!(entry.state, ValidationState::Inactive { .. })));
    assert!(!rt.parse_word("b").structured.is_empty());
}

#[test]
fn missing_current_signature_is_inactive_and_retains_last_known_labels() {
    let old = runtime(XML);
    let old_doc = document(&old, "b");
    let old_label = old_doc.signatures[0].pos.as_ref().unwrap().label.clone();
    let incompatible_source = XML
        .replace("id=\"posN\"", "id=\"posOther\"")
        .replace("partOfSpeech=\"posN\"", "partOfSpeech=\"posOther\"")
        .replace("<Name>Noun</Name>", "<Name>Other class</Name>");
    let changed = runtime(&incompatible_source);
    let report = changed.import_document(old_doc).unwrap();
    assert_eq!(report.inactive_entries.len(), 1);
    let exported = changed.export_document();
    assert_eq!(
        exported.signatures[0].pos.as_ref().unwrap().label,
        old_label
    );
    assert!(matches!(
        exported.entries[0].state,
        ValidationState::Inactive { .. }
    ));
}

#[test]
fn compatible_signatures_refresh_readable_labels() {
    let old = runtime(XML);
    let doc = document(&old, "b");
    let renamed_source = XML.replace("<Name>Noun</Name>", "<Name>Current noun label</Name>");
    let changed = runtime(&renamed_source);
    changed.import_document(doc).unwrap();
    assert_eq!(
        changed.export_document().signatures[0]
            .pos
            .as_ref()
            .unwrap()
            .label,
        "Current noun label"
    );
}

#[test]
fn promotion_supersedes_by_shared_128_bits_and_complete_override_restores_supplied_authority() {
    let id = EntryId::from_bytes([7; 16]);
    let official_id = id.to_dotnet_guid_string().unwrap();
    let promoted_source = XML.replace("official-a", &official_id);
    let rt = runtime(&promoted_source);
    let mut doc = document(&rt, "b");
    let report = rt.import_document(doc.clone()).unwrap();
    assert_eq!(report.superseded_entries, vec![id.clone()]);
    assert!(matches!(
        rt.export_document().entries[0].state,
        ValidationState::Superseded { .. }
    ));
    assert!(rt.parse_word("b").structured.is_empty());

    doc.entries[0].authority = EntryAuthority::SuppliedOverride {
        official_entry_id: official_id,
        note: Some("keep supplied record".into()),
    };
    rt.import_document(doc).unwrap();
    assert!(matches!(
        rt.export_document().entries[0].state,
        ValidationState::Active
    ));
    assert!(rt.parse_word("a").structured.is_empty());
    assert!(!rt.parse_word("b").structured.is_empty());
}

#[test]
fn incomplete_override_and_duplicate_signature_references_reject_without_publish() {
    let rt = runtime(XML);
    let good = document(&rt, "b");
    rt.import_document(good.clone()).unwrap();
    let before = rt.snapshot();

    let mut duplicate_signature = good.clone();
    let repeated = duplicate_signature.entries[0].signatures[0].clone();
    duplicate_signature.entries[0].signatures.push(repeated);
    assert_eq!(
        rt.import_document(duplicate_signature).unwrap_err().code,
        "duplicate_signature_reference"
    );

    let mut incomplete = good;
    incomplete.entries[0].authority = EntryAuthority::SuppliedOverride {
        official_entry_id: "not-the-promoted-entry".into(),
        note: None,
    };
    assert_eq!(
        rt.import_document(incomplete).unwrap_err().code,
        "invalid_override"
    );
    assert!(Arc::ptr_eq(&before, &rt.snapshot()));
}

#[test]
fn concurrent_readers_observe_complete_old_or_new_snapshots() {
    let grammar = Arc::new(pg_grammar::load(XML).unwrap());
    let rt = Arc::new(SuppliedLexiconRuntime::new(grammar.clone(), XML).unwrap());
    let populated = document(&rt, "b");
    let mut empty = populated.clone();
    empty.entries.clear();
    empty.signatures.clear();

    let writer_rt = rt.clone();
    let writer = std::thread::spawn(move || {
        for i in 0..100 {
            writer_rt
                .import_document(if i % 2 == 0 {
                    populated.clone()
                } else {
                    empty.clone()
                })
                .unwrap();
        }
    });
    let readers: Vec<_> = (0..4)
        .map(|_| {
            let reader_rt = rt.clone();
            let grammar = grammar.clone();
            std::thread::spawn(move || {
                for _ in 0..100 {
                    let snapshot = reader_rt.snapshot();
                    let parsed = pg_parse::Morpher::new_with_overlay(
                        grammar.clone(),
                        100_000,
                        snapshot.overlay().clone(),
                    )
                    .parse_word("b");
                    assert_eq!(parsed.structured.is_empty(), snapshot.entries().is_empty());
                }
            })
        })
        .collect();
    writer.join().unwrap();
    for reader in readers {
        reader.join().unwrap();
    }
}

struct IDs;
impl IdSource for IDs {
    fn next_128(&mut self) -> Result<[u8; 16], StructuredError> {
        Ok([9; 16])
    }
}
struct Times;
impl Clock for Times {
    fn now(&mut self) -> LexicalDate {
        LexicalDate::parse("2026-07-22 13:00:00.000").unwrap()
    }
}

#[test]
fn ordinary_mutations_validate_before_atomic_snapshot_publication() {
    let grammar = Arc::new(pg_grammar::load(XML).unwrap());
    let rt = SuppliedLexiconRuntime::with_sources(grammar, XML, IDs, Times).unwrap();
    let before = rt.snapshot();
    let signature = rt.catalog().signatures()[0].id.clone();
    assert_eq!(
        rt.add(AddRequest {
            stem: "z".into(),
            gloss: String::new(),
            signatures: vec![signature.clone()],
            expected_revision: None,
        })
        .unwrap_err()
        .code,
        "invalid_shape"
    );
    assert!(Arc::ptr_eq(&before, &rt.snapshot()));

    let added = rt
        .add(AddRequest {
            stem: "b".into(),
            gloss: String::new(),
            signatures: vec![signature],
            expected_revision: None,
        })
        .unwrap();
    assert!(added.changed);
    assert!(!rt.parse_word("b").structured.is_empty());
    assert!(
        rt.remove(RemoveRequest {
            id: added.value.id,
            expected_revision: Some(added.revision),
        })
        .unwrap()
        .changed
    );
    assert!(rt.parse_word("b").structured.is_empty());
}

struct PanicOnceId(bool);
impl IdSource for PanicOnceId {
    fn next_128(&mut self) -> Result<[u8; 16], StructuredError> {
        if !self.0 {
            self.0 = true;
            panic!("forced ID source panic");
        }
        Ok([11; 16])
    }
}

struct PanicOnceClock(bool);
impl Clock for PanicOnceClock {
    fn now(&mut self) -> LexicalDate {
        if !self.0 {
            self.0 = true;
            panic!("forced clock panic");
        }
        LexicalDate::parse("2026-07-22 14:00:00.000").unwrap()
    }
}

fn add_b(rt: &SuppliedLexiconRuntime) -> Result<MutationResult<SuppliedEntry>, StructuredError> {
    rt.add(AddRequest {
        stem: "b".into(),
        gloss: String::new(),
        signatures: vec![rt.catalog().signatures()[0].id.clone()],
        expected_revision: None,
    })
}

#[test]
fn poisoned_id_source_and_mutation_locks_recover_without_publishing_partial_state() {
    let grammar = Arc::new(pg_grammar::load(XML).unwrap());
    let rt = SuppliedLexiconRuntime::with_sources(grammar, XML, PanicOnceId(false), Times).unwrap();
    let before = rt.snapshot();
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| add_b(&rt))).is_err());
    assert!(Arc::ptr_eq(&before, &rt.snapshot()));
    assert!(add_b(&rt).unwrap().changed);
}

#[test]
fn poisoned_clock_and_mutation_locks_recover_without_publishing_partial_state() {
    let grammar = Arc::new(pg_grammar::load(XML).unwrap());
    let rt =
        SuppliedLexiconRuntime::with_sources(grammar, XML, IDs, PanicOnceClock(false)).unwrap();
    let before = rt.snapshot();
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| add_b(&rt))).is_err());
    assert!(Arc::ptr_eq(&before, &rt.snapshot()));
    assert!(add_b(&rt).unwrap().changed);
}

#[test]
fn stale_replace_after_newer_mutation_preserves_snapshot_and_revision() {
    let rt = runtime(XML);
    let stale_revision = rt.snapshot().revision().clone();
    let replacement = document(&rt, "b");
    rt.set_gloss_language(SetGlossLanguageRequest {
        gloss_language: Some("en".into()),
        expected_revision: None,
    })
    .unwrap();
    let before = rt.snapshot();
    let error = rt
        .import(ImportRequest {
            document: replacement,
            expected_revision: Some(stale_revision),
        })
        .unwrap_err();
    assert_eq!(error.code, "revision_conflict");
    assert!(Arc::ptr_eq(&before, &rt.snapshot()));
    assert_eq!(before.revision(), rt.snapshot().revision());
}

#[test]
fn exact_export_reimport_and_canonical_reordering_are_semantic_noops() {
    let rt = runtime(XML);
    let mut initial = document(&rt, "b");
    let mut second = initial.entries[0].clone();
    second.id = EntryId::from_bytes([8; 16]);
    second.stem = "a".into();
    initial.entries.push(second);
    rt.import_document(initial).unwrap();

    let before = rt.snapshot();
    let exact = rt.export_document();
    let report = rt.import_document(exact.clone()).unwrap();
    assert!(!report.changed);
    assert_eq!(&report.revision, before.revision());
    assert!(Arc::ptr_eq(&before, &rt.snapshot()));

    let mut reordered = exact;
    reordered.source_grammar_fingerprint = "sha256_previous_build".into();
    reordered.entries.reverse();
    reordered.signatures.reverse();
    for entry in &mut reordered.entries {
        entry.signatures.reverse();
    }
    let json = serde_json::to_string(&reordered).unwrap();
    let report = rt
        .import_json(&json, Some(before.revision().clone()))
        .unwrap();
    assert!(!report.changed);
    assert!(report.compatible_migration);
    assert!(Arc::ptr_eq(&before, &rt.snapshot()));
}

#[test]
fn changed_import_publishes_exactly_one_new_revision() {
    let rt = runtime(XML);
    rt.import_document(document(&rt, "b")).unwrap();
    let before = rt.snapshot();
    let mut changed = rt.export_document();
    changed.entries[0].stem = "a".into();
    let report = rt
        .import(ImportRequest {
            document: changed,
            expected_revision: Some(before.revision().clone()),
        })
        .unwrap();
    assert!(report.changed);
    let after = rt.snapshot();
    assert!(!Arc::ptr_eq(&before, &after));
    assert_ne!(before.revision(), after.revision());
    assert_eq!(&report.revision, after.revision());
}

#[test]
fn import_json_refuses_an_unknown_key_at_any_depth_and_leaves_the_lexicon_alone() {
    let rt = runtime(XML);
    let good = serde_json::to_value(document(&rt, "b")).unwrap();
    let mut top = good.clone();
    top["extra"] = serde_json::json!(1);
    let mut entry = good.clone();
    entry["entries"][0]["extra"] = serde_json::json!(1);
    let mut class = good.clone();
    class["signatures"][0]["extra"] = serde_json::json!(1);
    let mut authority = good.clone();
    authority["entries"][0]["state"] =
        serde_json::json!({"inactive": {"diagnostics": [], "extra": 1}});
    for bad in [top, entry, class, authority] {
        let error = rt.import_json(&bad.to_string(), None).unwrap_err();
        assert_eq!(error.code, "invalid_import_json", "{bad}");
    }
    assert!(rt.snapshot().entries().is_empty());
    assert!(rt.import_json(&good.to_string(), None).is_ok());
}

#[test]
fn a_fingerprint_mismatch_is_a_compatible_migration_for_import() {
    let rt = runtime(XML);
    let mut other = document(&rt, "b");
    other.source_grammar_fingerprint = "sha256_previous_build".into();
    let report = rt.import_document(other).unwrap();
    assert!(!report.exact_match && report.compatible_migration && report.changed);
}

#[test]
fn a_wildcard_morpher_guesses_every_class_and_leaves_the_lexicon_alone() {
    let rt = runtime(XML);
    let before = rt.snapshot();
    let shared_before = rt.morpher(&before);
    let wild = rt.wildcard_morpher(10).unwrap();
    assert!(wild.has_supplied_roots());
    let guess = pg_parse::ParseOptions::default().with_guess_root(true);
    let out = wild.parse_word_opts("bb", &guess);
    assert_eq!(out.structured.len(), rt.catalog().len());
    let root = preview_root_of(&out.structured[0]);
    assert_eq!(root, rt.catalog().signatures()[0].id);
    // The lexicon, its revision and the shared parser never see the wildcards.
    let after = rt.snapshot();
    assert_eq!(before.revision(), after.revision());
    assert!(!after.has_roots());
    assert!(!rt.morpher(&after).has_supplied_roots());
    assert!(std::sync::Arc::ptr_eq(&shared_before, &rt.morpher(&after)));
    assert!(rt.parse_word("bb").structured.is_empty());
}

/// The wildcard parser reads the base parser's rule cache, and a revision change builds a new one for both.
#[test]
fn the_wildcard_morpher_shares_the_base_rule_cache_once_per_revision() {
    let rt = runtime(XML);
    let first = rt.snapshot();
    let base = rt.morpher(&first);
    let wild = rt.wildcard_morpher(10).unwrap();
    assert!(wild.shares_rule_cache_with(&base));
    assert!(rt
        .wildcard_morpher(3)
        .unwrap()
        .shares_rule_cache_with(&base));

    add_b(&rt).unwrap();
    let second = rt.snapshot();
    let new_base = rt.morpher(&second);
    assert!(
        !new_base.shares_rule_cache_with(&base),
        "a revision change rebuilds the cache"
    );
    let new_wild = rt.wildcard_morpher(10).unwrap();
    assert!(new_wild.shares_rule_cache_with(&new_base));
    assert!(!new_wild.shares_rule_cache_with(&wild));
}

#[test]
fn shared_base_morpher_reuses_rule_cache_across_revisions_and_previews() {
    let grammar = Arc::new(pg_grammar::load(XML).unwrap());
    let policy = pg_parse::EngineConfig::browser();
    let base = Arc::new(policy.build(Arc::clone(&grammar)));
    let shared = SuppliedLexiconRuntime::with_policy(Arc::clone(&grammar), XML, policy)
        .unwrap()
        .sharing_rule_cache_with(Arc::clone(&base));
    let unshared = SuppliedLexiconRuntime::with_policy(Arc::clone(&grammar), XML, policy).unwrap();

    let sig = shared.catalog().signatures()[0].id.clone();
    let snap0 = shared.snapshot();
    assert!(shared.morpher(&snap0).shares_rule_cache_with(&base));
    assert!(shared
        .wildcard_morpher(10)
        .unwrap()
        .shares_rule_cache_with(&base));
    let preview_before = shared
        .preview_morpher(&[PreviewCandidate {
            stem: "b",
            signatures: std::slice::from_ref(&sig),
        }])
        .unwrap();
    assert!(preview_before.shares_rule_cache_with(&base));
    let unshared_preview_before = unshared
        .preview_morpher(&[PreviewCandidate {
            stem: "b",
            signatures: std::slice::from_ref(&sig),
        }])
        .unwrap();

    add_b(&shared).unwrap();
    unshared.import_document(shared.export_document()).unwrap();
    let snap1 = shared.snapshot();
    let unshared_snap1 = unshared.snapshot();
    assert!(shared.morpher(&snap1).shares_rule_cache_with(&base));
    assert!(shared
        .wildcard_morpher(10)
        .unwrap()
        .shares_rule_cache_with(&base));
    let preview_after = shared
        .preview_morpher(&[PreviewCandidate {
            stem: "b",
            signatures: std::slice::from_ref(&sig),
        }])
        .unwrap();
    assert!(preview_after.shares_rule_cache_with(&base));
    let outcome_key = |o: pg_parse::ParseOutcome| {
        (
            o.analyses,
            o.structured,
            o.capped,
            o.capture_capped,
            o.word_mem_capped,
            o.invalid_shape,
            o.work_steps,
            o.timed_out,
            o.guessed,
            o.candidates_generated,
        )
    };
    for word in ["a", "b", "bb"] {
        assert_eq!(
            outcome_key(shared.morpher(&snap1).parse_word(word)),
            outcome_key(unshared.morpher(&unshared_snap1).parse_word(word))
        );
    }
    assert_eq!(
        outcome_key(preview_before.parse_word("b")),
        outcome_key(unshared_preview_before.parse_word("b"))
    );
    assert_eq!(
        outcome_key(preview_after.parse_word("b")),
        outcome_key(
            unshared
                .preview_morpher(&[PreviewCandidate {
                    stem: "b",
                    signatures: std::slice::from_ref(&sig),
                }])
                .unwrap()
                .parse_word("b")
        )
    );

    // Mismatched cache switches are ignored rather than silently sharing the wrong cache.
    let alt_policy =
        pg_parse::EngineConfig::browser().with_switches(pg_parse::engine_config::EngineSwitches {
            mpr_pair_gate: false,
            ..pg_parse::engine_config::EngineSwitches::production()
        });
    let mismatched = SuppliedLexiconRuntime::with_policy(Arc::clone(&grammar), XML, alt_policy)
        .unwrap()
        .sharing_rule_cache_with(Arc::clone(&base));
    let snap_m = mismatched.snapshot();
    assert!(!mismatched.morpher(&snap_m).shares_rule_cache_with(&base));
    assert!(mismatched
        .morpher(&snap_m)
        .matches_rule_cache_switches(&alt_policy.switches));
}

fn preview_root_of(analysis: &pg_parse::WordAnalysis) -> SignatureId {
    preview_root(analysis.supplied_root.as_ref().unwrap())
        .unwrap()
        .1
}

#[test]
fn class_info_sample_roots_follow_the_lexicon_revision_and_hold_within_one() {
    let rt = runtime(XML);
    let id = rt.catalog().signatures()[0].id.clone();
    let before = rt.class_infos();
    assert_eq!(
        before[&id].sample_roots,
        vec!["a"],
        "the grammar's own root"
    );
    assert_eq!(before[&id].name, "Noun");
    assert!(
        Arc::ptr_eq(&before, &rt.class_infos()),
        "one table per revision"
    );
    rt.import_document(document(&rt, "b")).unwrap();
    let after = rt.class_infos();
    assert_eq!(
        after[&id].sample_roots,
        vec!["a", "b"],
        "grammar roots first, then the added stem of the class"
    );
    assert_eq!(after[&id].parts.len(), 1);
    assert!(
        Arc::ptr_eq(&after, &rt.class_infos()),
        "stable within the revision"
    );
    assert_eq!(
        before[&id].sample_roots,
        vec!["a"],
        "the earlier revision's table is untouched"
    );
    rt.import_document(document(&rt, "a")).unwrap();
    assert_eq!(
        rt.class_infos()[&id].sample_roots,
        vec!["a"],
        "a form shows once"
    );
}
