use super::super::*;
use sha2::{Digest, Sha256};

const SINGLE_HEADER_GUID: &str = "00000000-0000-0000-0000-000000000001";

fn one_header_digest(class_name: &str, raw_guid: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(format!("{class_name}\t{raw_guid}\n").as_bytes());
    format!("{:x}", hasher.finalize())
}

fn one_header_provenance(ordered_header_sha256: String) -> ConversionProvenance {
    ConversionProvenance {
        schema_version: CONVERSION_PROVENANCE_SCHEMA_VERSION,
        source_inventory_status: SourceInventoryStatus::ImportedComplete,
        source_census: RawSourceCensus {
            total_occurrences: 1,
            class_occurrences: BTreeMap::from([("LexEntry".into(), 1)]),
            ordered_header_sha256,
            ..RawSourceCensus::default()
        },
        source_objects: vec![RawSourceObject {
            ordinal: 1,
            class_name: "LexEntry".into(),
            raw_guid: SINGLE_HEADER_GUID.into(),
            canonical_guid: Some(SINGLE_HEADER_GUID.into()),
            handled: true,
            inventory_kind: Some(InventoryKind::Entry),
            retained: true,
            duplicate: false,
        }],
        ..ConversionProvenance::default()
    }
}

#[test]
fn object_identity_carries_the_given_guid() {
    let key = InventoryKey::object(InventoryKind::Entry, "guid-1");
    assert_eq!(
        key,
        InventoryKey {
            kind: InventoryKind::Entry,
            identity: InventoryIdentity::Object {
                guid: "guid-1".to_string()
            },
        }
    );
}

#[test]
fn attachment_identity_carries_owner_target_and_role() {
    let key = InventoryKey::attachment(InventoryKind::Environment, "owner", "target", "role");
    assert_eq!(
        key,
        InventoryKey {
            kind: InventoryKind::Environment,
            identity: InventoryIdentity::Attachment {
                owner_guid: "owner".to_string(),
                target_guid: "target".to_string(),
                role: "role".to_string(),
            },
        }
    );
}

#[test]
fn expansion_identity_carries_owner_members_and_role() {
    let key = InventoryKey::expansion(
        InventoryKind::Template,
        "owner",
        vec!["m1".to_string(), "m2".to_string()],
        "slots",
    );
    assert_eq!(
        key,
        InventoryKey {
            kind: InventoryKind::Template,
            identity: InventoryIdentity::Expansion {
                owner_guid: "owner".to_string(),
                member_guids: vec!["m1".to_string(), "m2".to_string()],
                role: "slots".to_string(),
            },
        }
    );
}

#[test]
fn setting_identity_carries_only_a_name() {
    let key = InventoryKey::setting(InventoryKind::ParserSetting, "activeParser");
    assert_eq!(
        key,
        InventoryKey {
            kind: InventoryKind::ParserSetting,
            identity: InventoryIdentity::Setting {
                name: "activeParser".to_string()
            },
        }
    );
}

#[test]
fn inventory_key_btreeset_round_trips_through_json_in_sorted_order() {
    let mut set = BTreeSet::new();
    set.insert(InventoryKey::object(InventoryKind::Sense, "zzz"));
    set.insert(InventoryKey::object(InventoryKind::Entry, "aaa"));
    set.insert(InventoryKey::setting(InventoryKind::ParserSetting, "x"));

    let sorted_before: Vec<_> = set.iter().cloned().collect();
    let json = serde_json::to_string(&set).expect("BTreeSet<InventoryKey> must serialize");
    let round_tripped: BTreeSet<InventoryKey> =
        serde_json::from_str(&json).expect("must deserialize back");
    let sorted_after: Vec<_> = round_tripped.iter().cloned().collect();

    assert_eq!(sorted_before, sorted_after);
    assert_eq!(set, round_tripped);
}

#[test]
fn synthetic_provenance_is_current_schema_version_and_synthetic_status() {
    let provenance = ConversionProvenance::synthetic();
    assert_eq!(
        provenance.schema_version,
        CONVERSION_PROVENANCE_SCHEMA_VERSION
    );
    assert_eq!(
        provenance.source_inventory_status,
        SourceInventoryStatus::Synthetic
    );
}

#[test]
fn validate_accepts_version_zero_with_unknown_status() {
    let provenance = ConversionProvenance {
        schema_version: 0,
        source_inventory_status: SourceInventoryStatus::Unknown,
        ..ConversionProvenance::default()
    };
    assert!(provenance.validate().is_ok());
}

#[test]
fn validate_accepts_version_one_with_a_resolved_status() {
    let provenance = ConversionProvenance {
        schema_version: 1,
        source_inventory_status: SourceInventoryStatus::ImportedComplete,
        ..ConversionProvenance::default()
    };
    assert!(provenance.validate().is_ok());
}

#[test]
fn minimal_for_compile_emits_valid_v1_stub_and_keeps_compile_digest_fields() {
    let mut full = one_header_provenance(one_header_digest("LexEntry", SINGLE_HEADER_GUID));
    let key = InventoryKey::object(InventoryKind::Entry, SINGLE_HEADER_GUID);
    full.graph_to_snapshot.authored.insert(key.clone());
    full.graph_to_snapshot.represented.insert(key.clone());
    full.import_load_decisions.push(LoadDecision {
        subject: key,
        pipeline_stage: LoadPipelineStage::Import,
        decision_ordinal: 0,
        context_key: String::new(),
        disposition: LoadDisposition::Represented,
        loaded: Some(true),
        reason_code: LoadReasonCode::Represented,
        effective_value_json: None,
        issue_code: None,
    });
    full.import_issues.push(ConversionIssue {
        code: crate::ImportWarningCode::Unregistered("test.note".to_string()),
        class: IssueClass::MigrationDifference,
        source: None,
        fatal: false,
        message: "retained".to_string(),
    });
    full.writing_systems_read = Some(true);

    let minimal = full.minimal_for_compile();
    assert_eq!(minimal.schema_version, 1);
    assert_eq!(
        minimal.source_inventory_status,
        SourceInventoryStatus::ImportedComplete
    );
    assert_eq!(minimal.source_census, full.source_census);
    assert_eq!(minimal.import_issues, full.import_issues);
    assert_eq!(minimal.writing_systems_read, Some(true));
    assert!(minimal.source_objects.is_empty());
    assert_eq!(minimal.graph_to_snapshot, ConversionInventory::default());
    assert!(minimal.import_load_decisions.is_empty());
    assert!(minimal.validate().is_ok());
    assert!(minimal.is_minimal_stub());
    assert!(!full.is_minimal_stub());

    // A historical v1 snapshot carrying graphToSnapshot entries is not a minimal stub.
    let mut historical_v1 = minimal;
    historical_v1
        .graph_to_snapshot
        .authored
        .insert(InventoryKey::object(
            InventoryKind::Entry,
            SINGLE_HEADER_GUID,
        ));
    assert!(!historical_v1.is_minimal_stub());
}

#[test]
fn minimal_for_compile_keeps_v0_when_status_is_unknown() {
    let unknown = ConversionProvenance {
        schema_version: 0,
        source_inventory_status: SourceInventoryStatus::Unknown,
        writing_systems_read: None,
        ..ConversionProvenance::default()
    };
    let minimal = unknown.minimal_for_compile();
    assert_eq!(minimal.schema_version, 0);
    assert_eq!(
        minimal.source_inventory_status,
        SourceInventoryStatus::Unknown
    );
    assert!(minimal.validate().is_ok());
    assert!(!minimal.is_minimal_stub());
}

#[test]
fn validate_accepts_current_provenance_with_one_row_per_header() {
    let provenance = one_header_provenance(one_header_digest("LexEntry", SINGLE_HEADER_GUID));
    assert!(provenance.validate().is_ok());
}

#[test]
fn validate_rejects_current_provenance_with_a_mismatched_header_digest() {
    let provenance = one_header_provenance("not-the-header-digest".into());
    assert!(matches!(
        provenance.validate(),
        Err(ProvenanceError::SourceHeaderDigestDoesNotMatch)
    ));
}

#[test]
fn validate_rejects_current_provenance_without_each_source_header() {
    let provenance = ConversionProvenance {
        schema_version: CONVERSION_PROVENANCE_SCHEMA_VERSION,
        source_inventory_status: SourceInventoryStatus::ImportedComplete,
        source_census: RawSourceCensus {
            total_occurrences: 1,
            ..RawSourceCensus::default()
        },
        ..ConversionProvenance::default()
    };
    assert!(matches!(
        provenance.validate(),
        Err(ProvenanceError::SourceObjectsDoNotMatchCensus)
    ));
}

#[test]
fn validate_rejects_version_zero_with_a_resolved_status() {
    let provenance = ConversionProvenance {
        schema_version: 0,
        source_inventory_status: SourceInventoryStatus::ImportedComplete,
        ..ConversionProvenance::default()
    };
    assert!(matches!(
        provenance.validate(),
        Err(ProvenanceError::VersionZeroRequiresUnknownStatus { .. })
    ));
}

#[test]
fn validate_rejects_version_one_with_unknown_status() {
    let provenance = ConversionProvenance {
        schema_version: 1,
        source_inventory_status: SourceInventoryStatus::Unknown,
        ..ConversionProvenance::default()
    };
    assert!(matches!(
        provenance.validate(),
        Err(ProvenanceError::VersionOneForbidsUnknownStatus)
    ));
}

#[test]
fn validate_rejects_an_unrecognized_schema_version_regardless_of_status() {
    let provenance = ConversionProvenance {
        schema_version: 3,
        source_inventory_status: SourceInventoryStatus::ImportedComplete,
        ..ConversionProvenance::default()
    };
    assert!(matches!(
        provenance.validate(),
        Err(ProvenanceError::UnsupportedSchemaVersion { found: 3 })
    ));
}

#[test]
fn invariants_hold_for_a_well_formed_sequence() {
    let mut r = SelectionRecorder::default();
    let key = InventoryKey::object(InventoryKind::Entry, "g1");
    r.authored(key.clone());
    r.considered(key.clone());
    r.selected(key.clone());
    r.represented(key);
    assert!(r.check_invariants().is_ok());
}

#[test]
fn owner_rejection_without_issue_closes_selected_inventory() {
    let mut r = SelectionRecorder::for_stage(LoadPipelineStage::Import);
    let key = InventoryKey::object(InventoryKind::PhonologicalContext, "g1");
    r.authored(key.clone());
    r.considered(key.clone());
    r.selected(key.clone());
    r.rejected_without_issue(LoadDecisionDraft {
        subject: key.clone(),
        pipeline_stage: LoadPipelineStage::Import,
        context_key: "phonContext:g1:FeatureStructure".into(),
        disposition: LoadDisposition::Rejected,
        loaded: Some(false),
        reason_code: LoadReasonCode::ConversionIssue("missingRequiredField".into()),
        effective_value_json: Some("{\"missingField\":\"FeatureStructure\"}".into()),
        issue_code: None,
    });

    assert!(r.check_invariants().is_ok());
    assert!(r.inventory.rejected.contains(&key));
}

#[test]
fn invariants_reject_selected_without_considered() {
    let mut r = SelectionRecorder::default();
    let key = InventoryKey::object(InventoryKind::Entry, "g1");
    r.authored(key.clone());
    r.selected(key);
    assert!(r.check_invariants().is_err());
}

#[test]
fn invariants_reject_considered_without_authored_or_synthesized() {
    let mut r = SelectionRecorder::default();
    let key = InventoryKey::object(InventoryKind::Entry, "g1");
    r.considered(key);
    assert!(r.check_invariants().is_err());
}

#[test]
fn invariants_reject_represented_and_rejected_together() {
    let mut r = SelectionRecorder::default();
    let key = InventoryKey::object(InventoryKind::Entry, "g1");
    r.authored(key.clone());
    r.considered(key.clone());
    r.selected(key.clone());
    r.represented(key.clone());
    r.rejected(
        key,
        ConversionIssue {
            code: crate::ImportWarningCode::Unregistered("test.code".to_string()),
            class: IssueClass::UnrepresentableForHc,
            source: None,
            fatal: false,
            message: "test".to_string(),
        },
    );
    assert!(r.check_invariants().is_err());
}

#[test]
fn revoke_represented_moves_the_key_to_rejected_and_off_represented() {
    let mut r = SelectionRecorder::default();
    let key = InventoryKey::object(InventoryKind::Msa, "g1");
    r.authored(key.clone());
    r.considered(key.clone());
    r.selected(key.clone());
    r.represented(key.clone());
    r.revoke_represented(
        key.clone(),
        ConversionIssue {
            code: crate::ImportWarningCode::Unregistered("test.revoked".to_string()),
            class: IssueClass::UnreachableInGrammar,
            source: None,
            fatal: false,
            message: "test".to_string(),
        },
    );
    assert!(!r.inventory.represented.contains(&key));
    assert!(r.inventory.rejected.contains(&key));
    assert!(r.check_invariants().is_ok());
}

#[test]
#[should_panic(expected = "key was not represented")]
fn revoke_represented_panics_on_a_key_that_was_never_represented() {
    let mut r = SelectionRecorder::default();
    let key = InventoryKey::object(InventoryKind::Msa, "g1");
    r.authored(key.clone());
    r.considered(key.clone());
    r.selected(key.clone());
    r.revoke_represented(
        key,
        ConversionIssue {
            code: crate::ImportWarningCode::Unregistered("test.revoked".to_string()),
            class: IssueClass::UnreachableInGrammar,
            source: None,
            fatal: false,
            message: "test".to_string(),
        },
    );
}

#[test]
fn record_text_use_is_independent_of_the_stage_invariants() {
    let mut r = SelectionRecorder::default();
    r.record_text_use(
        SourceRef {
            kind: crate::FwClass::MoForm,
            id: "allo-1".to_string(),
        },
        "quma",
    );
    assert_eq!(
        r.text_uses(),
        &[(
            SourceRef {
                kind: crate::FwClass::MoForm,
                id: "allo-1".to_string(),
            },
            "quma".to_string(),
        )]
    );
    // Recording usage touches no stage set, so an otherwise-empty recorder still satisfies its own invariants.
    assert!(r.check_invariants().is_ok());
}

#[test]
fn noted_issue_does_not_mark_a_retained_source_object_rejected() {
    let mut r = SelectionRecorder::default();
    r.noted(ConversionIssue {
        code: crate::ImportWarningCode::Unregistered("test.retained-object-note".to_string()),
        class: IssueClass::MigrationDifference,
        source: Some(SourceRef {
            kind: crate::FwClass::PhPhoneme,
            id: "phoneme-1".to_string(),
        }),
        fatal: false,
        message: "a retained phoneme has an ignored feature value".to_string(),
    });

    assert!(r.check_invariants().is_ok());
    let (inventory, issues) = r.finish();
    assert!(inventory.rejected.is_empty());
    assert_eq!(issues.len(), 1);
}

#[test]
fn synthesized_satisfies_the_authored_or_synthesized_requirement() {
    let mut r = SelectionRecorder::default();
    let key = InventoryKey::object(InventoryKind::Msa, "synth-1");
    r.synthesized(key.clone());
    r.considered(key.clone());
    r.selected(key.clone());
    r.represented(key);
    assert!(r.check_invariants().is_ok());
}

#[test]
fn from_stage_derives_exactly_the_three_loss_categories() {
    let clean = InventoryKey::object(InventoryKind::Entry, "clean");
    let omit_a = InventoryKey::object(InventoryKind::Msa, "omit-a");
    let omit_b = InventoryKey::object(InventoryKind::Msa, "omit-b");
    let unclassified_a = InventoryKey::object(InventoryKind::Allomorph, "unclassified-a");
    let unclassified_b = InventoryKey::object(InventoryKind::Allomorph, "unclassified-b");
    let synth_only_a = InventoryKey::object(InventoryKind::NaturalClass, "synth-only-a");
    let synth_only_b = InventoryKey::object(InventoryKind::NaturalClass, "synth-only-b");

    let inventory = ConversionInventory {
        authored: [clean.clone()].into_iter().collect(),
        considered: [clean.clone(), omit_a.clone(), omit_b.clone()]
            .into_iter()
            .collect(),
        selected: [clean.clone(), omit_a.clone(), omit_b.clone()]
            .into_iter()
            .collect(),
        represented: [
            clean.clone(),
            unclassified_a.clone(),
            unclassified_b.clone(),
        ]
        .into_iter()
        .collect(),
        rejected: BTreeSet::new(),
        synthesized: [synth_only_a.clone(), synth_only_b.clone()]
            .into_iter()
            .collect(),
    };

    let delta = InventoryDelta::from_stage(inventory.clone(), Vec::new());

    assert_eq!(
        delta.silently_omitted,
        [omit_a.clone(), omit_b.clone()].into_iter().collect()
    );
    assert_eq!(
        delta.unclassified,
        [unclassified_a.clone(), unclassified_b.clone()]
            .into_iter()
            .collect()
    );
    assert_eq!(
        delta.synthesized_only,
        [synth_only_a.clone(), synth_only_b.clone()]
            .into_iter()
            .collect()
    );
    assert!(!delta.silently_omitted.contains(&clean));
    assert!(!delta.unclassified.contains(&clean));
    assert!(!delta.synthesized_only.contains(&clean));
    assert_eq!(delta.inventory, inventory);
    assert!(delta.issues.is_empty());
}

#[test]
fn has_load_decision_matches_a_scan_of_every_recorded_decision() {
    let mut r = SelectionRecorder::default();
    let kinds = [
        InventoryKind::Entry,
        InventoryKind::Msa,
        InventoryKind::RuleFeature,
    ];
    let stages = [
        LoadPipelineStage::Import,
        LoadPipelineStage::Compile,
        LoadPipelineStage::Compact,
    ];
    let guids = ["a", "b", "b0", "c"];
    for (index, guid) in guids.iter().enumerate() {
        for (kind_index, kind) in kinds.iter().enumerate() {
            if (index + kind_index) % 2 == 0 {
                continue;
            }
            let stage = stages[(index + kind_index) % stages.len()];
            let context_keys: &[&str] = match (index + kind_index) % 3 {
                0 => &["", "owner:x"],
                1 => &["owner:x"],
                _ => &["\u{0}", "z"],
            };
            for context_key in context_keys {
                r.record_load_decision(LoadDecisionDraft {
                    subject: InventoryKey::object(*kind, *guid),
                    pipeline_stage: stage,
                    context_key: (*context_key).into(),
                    disposition: LoadDisposition::MetadataOnly,
                    loaded: None,
                    reason_code: LoadReasonCode::MetadataOnly,
                    effective_value_json: None,
                    issue_code: None,
                });
            }
        }
    }
    let mut hits = 0;
    for guid in guids.iter().chain(&["", "aa", "d"]) {
        for kind in kinds {
            for stage in stages {
                let key = InventoryKey::object(kind, *guid);
                let scanned = r
                    .load_decisions
                    .iter()
                    .any(|decision| decision.subject == key && decision.pipeline_stage == stage);
                assert_eq!(
                    r.has_load_decision(&key, stage),
                    scanned,
                    "{key:?} {stage:?}"
                );
                hits += usize::from(scanned);
            }
        }
    }
    assert!(hits > 0 && hits < guids.len() * kinds.len() * stages.len());
}
