//! Unit tests over the hand-written synthetic fixture `tests/data/fixture.fwdata`, covering the full extraction surface plus dangling-reference and unknown-morph-type warnings.

use pg_grammar::compile::test_support::compile_grammar;

use std::path::{Path, PathBuf};

use pg_snapshot::{
    InventoryKey, InventoryKind, LoadDisposition, LoadPipelineStage, LoadReasonCode, Msa,
    NaturalClass, PhonologicalRule,
};

fn fixture_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/fixture.fwdata")
}

fn fixture_variant(dir: &Path, old: &str, new: &str) -> PathBuf {
    let source = fixture_source();
    assert!(
        source.contains(old),
        "fixture variant replacement must match"
    );
    let variant = source.replacen(old, new, 1);
    let path = dir.join("variant.fwdata");
    std::fs::write(&path, variant).unwrap();
    path
}

#[test]
fn compound_side_attachment_does_not_claim_an_unselected_msa_object() {
    let dir = tempfile::tempdir().unwrap();
    let mut source = fixture_source();
    let morph_data_header = r#"<rt class="MoMorphData" guid="00000000-0000-0000-0000-000000000003" ownerguid="00000000-0000-0000-0000-000000000001">"#;
    let morph_data_start = source
        .find(morph_data_header)
        .expect("fixture must have its MoMorphData record");
    let morph_data_end = morph_data_start
        + source[morph_data_start..]
            .find("</rt>")
            .expect("MoMorphData record must close")
        + "</rt>".len();
    source.insert_str(
        morph_data_end - "</rt>".len(),
        "\n<CompoundRules>\n<objsur guid=\"00000000-0000-0000-0000-000000000071\" t=\"o\" />\n</CompoundRules>",
    );

    let compound_records = r#"
<rt class="MoEndoCompound" guid="00000000-0000-0000-0000-000000000071" ownerguid="00000000-0000-0000-0000-000000000003">
<Disabled val="False" />
<HeadLast val="False" />
<LeftMsa>
<objsur guid="00000000-0000-0000-0000-000000000072" t="o" />
</LeftMsa>
</rt>
<rt class="MoStemMsa" guid="00000000-0000-0000-0000-000000000072" ownerguid="00000000-0000-0000-0000-000000000071">
<PartOfSpeech>
<objsur guid="00000000-0000-0000-0000-00000000000b" t="r" />
</PartOfSpeech>
</rt>
"#;
    let language_project_end = "</languageproject>";
    assert!(
        source.contains(language_project_end),
        "fixture must have a language project close tag"
    );
    source = source.replacen(
        language_project_end,
        &format!("{compound_records}{language_project_end}"),
        1,
    );
    let path = dir.path().join("compound-only-msa.fwdata");
    std::fs::write(&path, source).unwrap();

    let (snapshot, _) = pg_fwdata::import_file(&path).expect("compound-only MSA must import");
    let inventory = &snapshot.conversion_provenance.graph_to_snapshot;
    let msa = InventoryKey::object(InventoryKind::Msa, "00000000-0000-0000-0000-000000000072");
    let attachment = InventoryKey::attachment(
        InventoryKind::Msa,
        "00000000-0000-0000-0000-000000000071",
        "00000000-0000-0000-0000-000000000072",
        "left",
    );

    assert!(inventory.authored.contains(&msa));
    assert!(inventory.considered.contains(&msa));
    assert!(inventory.selected.contains(&msa));
    assert!(inventory.represented.contains(&msa));
    assert!(inventory.represented.contains(&attachment));
    assert!(snapshot
        .conversion_provenance
        .import_load_decisions
        .iter()
        .any(|decision| {
            decision.subject == msa
                && decision.pipeline_stage == LoadPipelineStage::Import
                && decision.disposition == LoadDisposition::Represented
                && decision.loaded == Some(true)
                && decision.reason_code == LoadReasonCode::Represented
        }));
    assert!(snapshot
        .morphology
        .compound_rules
        .iter()
        .any(|rule| { rule.guid() == "00000000-0000-0000-0000-000000000071" }));
}

/// A compound rule's member MSA carrying inflection features (`MsFeatures`): the form the rule states for the member (#939). `HCLoader` ignores the field; PanGloss reads it into the member requirement.
#[test]
fn compound_member_msa_inflection_features_are_imported() {
    let dir = tempfile::tempdir().unwrap();
    let mut source = fixture_source();
    let morph_data_header = r#"<rt class="MoMorphData" guid="00000000-0000-0000-0000-000000000003" ownerguid="00000000-0000-0000-0000-000000000001">"#;
    let start = source.find(morph_data_header).expect("MoMorphData record");
    let end = start + source[start..].find("</rt>").unwrap() + "</rt>".len();
    source.insert_str(
        end - "</rt>".len(),
        "\n<CompoundRules>\n<objsur guid=\"00000000-0000-0000-0000-000000000071\" t=\"o\" />\n</CompoundRules>",
    );
    let compound_records = r#"
<rt class="MoEndoCompound" guid="00000000-0000-0000-0000-000000000071" ownerguid="00000000-0000-0000-0000-000000000003">
<Disabled val="False" />
<HeadLast val="True" />
<LeftMsa>
<objsur guid="00000000-0000-0000-0000-000000000072" t="o" />
</LeftMsa>
</rt>
<rt class="MoStemMsa" guid="00000000-0000-0000-0000-000000000072" ownerguid="00000000-0000-0000-0000-000000000071">
<MsFeatures>
<objsur guid="00000000-0000-0000-0000-000000000073" t="o" />
</MsFeatures>
<PartOfSpeech>
<objsur guid="00000000-0000-0000-0000-00000000000b" t="r" />
</PartOfSpeech>
</rt>
<rt class="FsFeatStruc" guid="00000000-0000-0000-0000-000000000073" ownerguid="00000000-0000-0000-0000-000000000072">
<FeatureSpecs>
<objsur guid="00000000-0000-0000-0000-000000000074" t="o" />
</FeatureSpecs>
</rt>
<rt class="FsClosedValue" guid="00000000-0000-0000-0000-000000000074" ownerguid="00000000-0000-0000-0000-000000000073">
<Feature>
<objsur guid="00000000-0000-0000-0000-000000000007" t="r" />
</Feature>
<Value>
<objsur guid="00000000-0000-0000-0000-000000000009" t="r" />
</Value>
</rt>
"#;
    source = source.replacen(
        "</languageproject>",
        &format!("{compound_records}</languageproject>"),
        1,
    );
    let path = dir.path().join("compound-member-features.fwdata");
    std::fs::write(&path, source).unwrap();

    let (snapshot, _) = pg_fwdata::import_file(&path).expect("imports");
    let rule = snapshot
        .morphology
        .compound_rules
        .iter()
        .find(|r| r.guid() == "00000000-0000-0000-0000-000000000071")
        .expect("the compound rule");
    let pg_snapshot::morphology::CompoundRule::Endocentric { left, right, .. } = rule else {
        panic!("endocentric");
    };
    let features = left
        .features
        .as_ref()
        .expect("the member's stated features");
    assert_eq!(features.values.len(), 1);
    assert_eq!(
        features.values[0].feature,
        "00000000-0000-0000-0000-000000000007"
    );
    assert!(right.features.is_none(), "an absent MSA states nothing");
}

fn parser_parameters_variant(dir: &Path, replacement: &str) -> PathBuf {
    let source = fixture_source();
    let opening = "<ParserParameters>";
    let closing = "</ParserParameters>";
    let start = source
        .find(opening)
        .expect("fixture ParserParameters opening needle must be present");
    let end = start
        + source[start..]
            .find(closing)
            .expect("fixture ParserParameters closing needle must be present")
        + closing.len();
    let mut variant = source;
    variant.replace_range(start..end, replacement);
    let path = dir.join("variant.fwdata");
    std::fs::write(&path, variant).unwrap();
    path
}

fn omitted_parser_parameters_variant(dir: &Path) -> PathBuf {
    let source = fixture_source();
    let opening = "<ParserParameters>";
    let closing = "</ParserParameters>";
    let start = source
        .find(opening)
        .expect("fixture ParserParameters opening needle must be present");
    let end = start
        + source[start..]
            .find(closing)
            .expect("fixture ParserParameters closing needle must be present")
        + closing.len();
    let mut variant = source;
    variant.replace_range(start..end, "");
    let path = dir.join("variant.fwdata");
    std::fs::write(&path, variant).unwrap();
    path
}

#[test]
fn unreferenced_feature_structure_gets_an_explicit_import_reason() {
    let dir = tempfile::tempdir().unwrap();
    let unattached = r#"<rt class="FsFeatStruc" guid="00000000-0000-0000-0000-0000000000fe"><FeatureSpecs/></rt>"#;
    let path = fixture_variant(
        dir.path(),
        "</languageproject>",
        &format!("{unattached}</languageproject>"),
    );

    let (snapshot, _) = pg_fwdata::import_file(&path).expect("fixture must import");
    let key = InventoryKey::object(
        InventoryKind::FeatureStructure,
        "00000000-0000-0000-0000-0000000000fe",
    );
    assert!(snapshot
        .conversion_provenance
        .import_load_decisions
        .iter()
        .any(|decision| {
            decision.subject == key
                && decision.pipeline_stage == LoadPipelineStage::Import
                && decision.disposition == LoadDisposition::NotConsidered
                && decision.reason_code == LoadReasonCode::Unreferenced
        }));
}

const NEGATED_CODE: pg_snapshot::ImportWarningCode =
    pg_snapshot::ImportWarningCode::FeatureNegatedValueUnsupported;

fn assert_negated_value_refused(path: &Path, spec_suffix: &str, structure_guid: &str) {
    let (snapshot, _) = pg_fwdata::import_file(path).expect("negated value must still import");
    let issue = snapshot
        .conversion_provenance
        .import_issues
        .iter()
        .find(|i| {
            i.source
                .as_ref()
                .is_some_and(|s| s.id.ends_with(spec_suffix))
        })
        .expect("negated value must raise an import issue");
    assert!(issue.fatal);
    assert_eq!(issue.code, NEGATED_CODE);
    assert_eq!(issue.class, pg_snapshot::IssueClass::UnrepresentableForHc);
    let key = InventoryKey::object(InventoryKind::FeatureStructure, structure_guid);
    assert!(snapshot
        .conversion_provenance
        .import_load_decisions
        .iter()
        .any(|d| d.subject == key && d.disposition == LoadDisposition::Rejected));
    let err = compile_grammar(&snapshot).expect_err("compile_project must refuse");
    assert!(
        err.issues()
            .iter()
            .any(|i| i.code == NEGATED_CODE && i.fatal),
        "refusal must carry the negated-value code"
    );
}

/// Divergence 026 / issue #82: HCLoader.LoadFeatureStruct casts every non-closed spec to IFsComplexValue and throws on an FsNegatedValue; PanGloss must refuse it, never drop the negation.
#[test]
fn negated_feature_value_is_refused_not_silently_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let path = fixture_variant(
        dir.path(),
        r#"<rt class="FsClosedValue" guid="00000000-0000-0000-0000-000000000035""#,
        r#"<rt class="FsNegatedValue" guid="00000000-0000-0000-0000-000000000035""#,
    );
    assert_negated_value_refused(
        &path,
        "000000000035",
        "00000000-0000-0000-0000-000000000034",
    );
}

/// The negated value sits in a structure nested under a complex value; the nested structure must be rejected too.
#[test]
fn negated_feature_value_in_a_nested_structure_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let nested = r#"<rt class="FsComplexValue" guid="00000000-0000-0000-0000-000000000035" ownerguid="00000000-0000-0000-0000-000000000034"><Feature><objsur guid="00000000-0000-0000-0000-000000000007" t="r" /></Feature><Value><objsur guid="00000000-0000-0000-0000-0000000000a1" t="o" /></Value></rt>
<rt class="FsFeatStruc" guid="00000000-0000-0000-0000-0000000000a1" ownerguid="00000000-0000-0000-0000-000000000035"><FeatureSpecs><objsur guid="00000000-0000-0000-0000-0000000000a2" t="o" /></FeatureSpecs></rt>
<rt class="FsNegatedValue" guid="00000000-0000-0000-0000-0000000000a2" ownerguid="00000000-0000-0000-0000-0000000000a1"><Feature><objsur guid="00000000-0000-0000-0000-000000000007" t="r" /></Feature><Value><objsur guid="00000000-0000-0000-0000-000000000009" t="r" /></Value></rt>
"#;
    let source = fixture_source();
    let start = source
        .find(r#"<rt class="FsClosedValue" guid="00000000-0000-0000-0000-000000000035""#)
        .unwrap();
    let end = start + source[start..].find("</rt>").unwrap() + "</rt>\n".len();
    let path = dir.path().join("variant.fwdata");
    std::fs::write(
        &path,
        format!("{}{nested}{}", &source[..start], &source[end..]),
    )
    .unwrap();
    assert_negated_value_refused(
        &path,
        "0000000000a2",
        "00000000-0000-0000-0000-0000000000a1",
    );
}

fn assert_invalid_active_parser_source(path: &Path) {
    match pg_fwdata::import_file(path).unwrap_err() {
        pg_fwdata::ImportError::InvalidSource { code, .. } => {
            assert_eq!(
                code,
                pg_snapshot::ImportWarningCode::InvalidSourceActiveParser
            )
        }
        other => panic!("expected invalid parser source error, got {other:?}"),
    }
}

#[test]
fn imports_without_error() {
    let (_, report) = pg_fwdata::import_file(&fixture_path()).expect("fixture must import");
    // At least the unknown-morph-type allomorph and the dangling environment guid should be reported.
    assert!(
        !report.warnings.is_empty(),
        "expected at least the deliberately-planted warnings"
    );
}

#[test]
fn extracts_project_writing_systems() {
    let (snap, _) = pg_fwdata::import_file(&fixture_path()).unwrap();
    assert_eq!(snap.project.vernacular_writing_systems, vec!["fx"]);
    assert_eq!(snap.project.analysis_writing_systems, vec!["en"]);
    assert_eq!(snap.project.name, "fixture");
}

#[test]
fn extracts_feature_system() {
    let (snap, _) = pg_fwdata::import_file(&fixture_path()).unwrap();
    let fs = &snap.feature_systems.morphosyntactic;
    assert_eq!(fs.closed_features.len(), 1);
    let number = &fs.closed_features[0];
    assert_eq!(number.name, "Number");
    assert_eq!(number.values.len(), 2);
    assert_eq!(number.values[0].abbreviation, "sg");
    assert_eq!(number.values[1].abbreviation, "pl");
}

#[test]
fn extracts_phonemes_and_boundary_markers() {
    let (snap, _) = pg_fwdata::import_file(&fixture_path()).unwrap();
    assert_eq!(snap.phonology.phonemes.len(), 3);
    let names: Vec<_> = snap
        .phonology
        .phonemes
        .iter()
        .map(|p| p.name.as_str())
        .collect();
    assert!(names.contains(&"a"));
    assert!(names.contains(&"t"));
    assert!(names.contains(&"d"));
    assert_eq!(snap.phonology.boundary_markers.len(), 1);
}

#[test]
fn extracts_one_natural_class() {
    let (snap, _) = pg_fwdata::import_file(&fixture_path()).unwrap();
    assert_eq!(snap.phonology.natural_classes.len(), 1);
    match &snap.phonology.natural_classes[0] {
        NaturalClass::Segments { name, phonemes, .. } => {
            assert_eq!(name, "V");
            assert_eq!(phonemes.len(), 1);
        }
        other => panic!("expected a segments-based natural class, got {other:?}"),
    }
}

#[test]
fn extracts_one_environment() {
    let (snap, _) = pg_fwdata::import_file(&fixture_path()).unwrap();
    assert_eq!(snap.phonology.environments.len(), 1);
    assert_eq!(snap.phonology.environments[0].representation, "/[V]_");
}

#[test]
fn extracts_one_rewrite_rule() {
    let (snap, _) = pg_fwdata::import_file(&fixture_path()).unwrap();
    assert_eq!(snap.phonology.rules.len(), 1);
    match &snap.phonology.rules[0] {
        PhonologicalRule::Rewrite(r) => {
            assert_eq!(r.name, "Voicing");
            assert_eq!(r.structural_description.len(), 1);
            assert_eq!(r.right_hand_sides.len(), 1);
            assert!(r.right_hand_sides[0].left_context.is_some());
        }
        other => panic!("expected a rewrite rule, got {other:?}"),
    }
}

#[test]
fn extracts_affix_template_with_slot() {
    let (snap, _) = pg_fwdata::import_file(&fixture_path()).unwrap();
    let verb = snap
        .morphology
        .parts_of_speech
        .iter()
        .find(|p| p.name == "Verb")
        .expect("Verb POS must be present");
    assert_eq!(verb.affix_slots.len(), 1);
    assert_eq!(verb.affix_templates.len(), 1);
    let template = &verb.affix_templates[0];
    assert_eq!(
        template.suffix_slots,
        vec![verb.affix_slots[0].guid.clone()]
    );
    assert!(template.is_final);
}

#[test]
fn extracts_inflectional_affix_msa_filling_the_slot() {
    let (snap, _) = pg_fwdata::import_file(&fixture_path()).unwrap();
    let suffix_entry = snap
        .lexicon
        .entries
        .iter()
        .find(|e| e.citation_form.iter().any(|f| f.form == "-s"))
        .expect("the -s entry must be present");
    assert_eq!(suffix_entry.msas.len(), 1);
    match &suffix_entry.msas[0] {
        Msa::Inflectional {
            slots, features, ..
        } => {
            assert_eq!(slots.len(), 1);
            assert!(features.is_some());
        }
        other => panic!("expected an inflectional MSA, got {other:?}"),
    }
}

#[test]
fn three_entries_imported() {
    let (snap, _) = pg_fwdata::import_file(&fixture_path()).unwrap();
    assert_eq!(snap.lexicon.entries.len(), 3);
}

#[test]
fn unknown_morph_type_allomorph_is_skipped_with_a_warning() {
    let (snap, report) = pg_fwdata::import_file(&fixture_path()).unwrap();
    let run_entry = snap
        .lexicon
        .entries
        .iter()
        .find(|e| e.citation_form.iter().any(|f| f.form == "ranna"))
        .expect("the run entry must be present");
    // Only the valid lexeme-form allomorph should have survived; the extra alternate form with an unrecognized morph-type guid must have been dropped.
    assert_eq!(run_entry.allomorphs.len(), 1);
    assert!(report.warnings.iter().any(|warning| {
        warning.code == pg_snapshot::ImportWarningCode::FwdataUnknownMorphTypeGuid.wire()
            && warning.subjects.iter().any(|subject| {
                subject.guid.as_deref() == Some("00000000-0000-0000-0000-000000000044")
            })
    }));
}

/// Simulfix and suprafix are known morph types: the allomorph imports with its type and no warning (#149).
#[test]
fn simulfix_and_suprafix_allomorphs_import_with_their_type() {
    let dir = tempfile::tempdir().unwrap();
    for (guid, expected) in [
        ("d7f713dc", pg_snapshot::MorphType::Simulfix),
        ("d7f713de", pg_snapshot::MorphType::Suprafix),
    ] {
        let path = fixture_variant(
            dir.path(),
            "guid=\"d7f713dd-e8cf",
            &format!("guid=\"{guid}-e8cf"),
        );
        let (snap, report) = pg_fwdata::import_file(&path).unwrap();
        let allomorph = snap
            .lexicon
            .entries
            .iter()
            .flat_map(|e| &e.allomorphs)
            .find(|a| a.guid == "00000000-0000-0000-0000-000000000051")
            .expect("the affix allomorph must be kept");
        assert_eq!(allomorph.morph_type, expected);
        assert!(
            !report.warnings.iter().any(|w| {
                w.code.contains("morph-type")
                    && w.subjects.iter().any(|subject| {
                        subject.guid.as_deref() == Some("00000000-0000-0000-0000-000000000051")
                    })
            }),
            "{:?}",
            report.warnings
        );
    }
}

/// The unrecognized-morph-type-guid warning carries a specific, stable code, so a future reword of the message is never itself a code change.
#[test]
fn unknown_morph_type_warning_carries_its_stable_code() {
    let (_, report) = pg_fwdata::import_file(&fixture_path()).unwrap();
    let hit = report
        .warnings
        .iter()
        .find(|warning| {
            warning.subjects.iter().any(|subject| {
                subject.guid.as_deref() == Some("00000000-0000-0000-0000-000000000044")
            })
        })
        .expect("the unrecognized-morph-type warning must be present");
    assert_eq!(
        hit.code,
        pg_snapshot::ImportWarningCode::FwdataUnknownMorphTypeGuid.wire()
    );
}

#[test]
fn unknown_morph_type_warning_names_the_skipped_form_and_fieldworks_action() {
    let (_, report) = pg_fwdata::import_file(&fixture_path()).unwrap();
    let warning = report
        .warnings
        .iter()
        .find(|warning| warning.code == "fwdata.unknown-morph-type-guid")
        .expect("the unrecognized-morph-type warning must be present");

    assert_eq!(
        warning.message,
        "Allomorph 'xxx' has an unknown morph type and was skipped."
    );
    assert_eq!(warning.subjects.len(), 2);
    assert_eq!(warning.subjects[0].class, pg_snapshot::FwClass::MoForm);
    assert_eq!(
        warning.subjects[0].guid.as_deref(),
        Some("00000000-0000-0000-0000-000000000044")
    );
    assert_eq!(warning.subjects[0].name.as_deref(), Some("xxx"));
    assert_eq!(warning.subjects[1].class, pg_snapshot::FwClass::Unknown);
    assert_eq!(
        warning.subjects[1].status,
        pg_snapshot::FwSubjectStatus::UnresolvedReference
    );
    assert_eq!(
        warning.subjects[1].guid.as_deref(),
        Some("00000000-0000-0000-0000-00000000abcd")
    );
    assert_eq!(
        warning.subjects[1].source_class.as_deref(),
        Some("MoMorphType")
    );
}

#[test]
fn dangling_environment_reference_does_not_crash_import() {
    let (snap, _) = pg_fwdata::import_file(&fixture_path()).unwrap();
    let suffix_entry = snap
        .lexicon
        .entries
        .iter()
        .find(|e| e.citation_form.iter().any(|f| f.form == "-s"))
        .unwrap();
    // The dangling guid is still carried through (pg-fwdata doesn't dereference environment guids on allomorphs); `Snapshot::validate()` is where it's flagged.
    assert_eq!(suffix_entry.allomorphs.len(), 1);
    assert_eq!(suffix_entry.allomorphs[0].environments.len(), 2);
    let warnings = snap.validate();
    assert!(warnings
        .iter()
        .any(|w| w.contains("00000000-0000-0000-0000-0000000000ff")));
}

/// Import tolerates the dangling `PhEnvironment` reference above; `pg_grammar::compile_project` does not.
#[test]
fn compile_project_refuses_this_fixture_over_the_dangling_environment_reference() {
    let (snap, _) = pg_fwdata::import_file(&fixture_path()).unwrap();
    let err = compile_grammar(&snap).expect_err(
        "this fixture's dangling PhEnvironment reference is a fatal import issue; \
         compile_project must refuse it under the default SemanticLossPolicy::Refuse",
    );
    let codes: Vec<_> = err
        .issues()
        .iter()
        .map(|issue| issue.code.clone())
        .collect();
    assert!(
        codes.contains(&pg_snapshot::ImportWarningCode::FwdataDanglingReference),
        "refusal must name the dangling-reference code; got {codes:?}"
    );
}

/// Two structurally different situations -- import-time "unrecognized morph-type guid" and validate-time "dangling environment reference" -- must get different codes.
#[test]
fn structurally_different_warnings_get_different_codes() {
    let (snap, report) = pg_fwdata::import_file(&fixture_path()).unwrap();
    let morph_type_warning = report
        .warnings
        .iter()
        .find(|warning| {
            warning.subjects.iter().any(|subject| {
                subject.guid.as_deref() == Some("00000000-0000-0000-0000-000000000044")
            })
        })
        .expect("the unrecognized-morph-type warning must be present");
    let validate_warnings = snap.validate();
    let dangling_env_warning = validate_warnings
        .iter()
        .find(|w| w.contains("00000000-0000-0000-0000-0000000000ff"))
        .expect("the dangling-environment warning must be present");
    assert_ne!(morph_type_warning.code, dangling_env_warning.code);
    assert_eq!(morph_type_warning.code, "fwdata.unknown-morph-type-guid");
    assert_eq!(dangling_env_warning.code, "snapshot.dangling-reference");
}

/// The warning keeps linguist-facing prose instead of exposing the raw morph-type identifier.
#[test]
fn unknown_morph_type_warning_uses_linguist_facing_prose() {
    let (_, report) = pg_fwdata::import_file(&fixture_path()).unwrap();
    let hit = report
        .warnings
        .iter()
        .find(|warning| {
            warning.subjects.iter().any(|subject| {
                subject.guid.as_deref() == Some("00000000-0000-0000-0000-000000000044")
            })
        })
        .expect("the unrecognized-morph-type warning must be present");
    assert_eq!(
        hit.message,
        "Allomorph 'xxx' has an unknown morph type and was skipped."
    );
}

#[test]
fn fixture_reports_active_parser_and_xample_caps() {
    let (snapshot, _report) = pg_fwdata::import_file(&fixture_path()).unwrap();
    let pp = &snapshot.morphology.parser_parameters;
    assert_eq!(pp.active_parser, pg_snapshot::ActiveParser::Hc);
    assert_eq!(pp.xample.max_prefixes, Some(2));
    assert_eq!(pp.xample.max_analyses_to_return, Some(10));
}

#[test]
fn malformed_xample_cap_is_a_nonfatal_import_warning() {
    let dir = tempfile::tempdir().unwrap();
    let path = fixture_variant(
        dir.path(),
        "&lt;MaxPrefixes&gt;2&lt;/MaxPrefixes&gt;",
        "&lt;MaxPrefixes&gt;many&lt;/MaxPrefixes&gt;",
    );
    let (snapshot, report) = pg_fwdata::import_file(&path).unwrap();
    assert_eq!(
        snapshot.morphology.parser_parameters.xample.max_prefixes,
        None
    );
    let warning = report
        .warnings
        .iter()
        .find(|warning| warning.code == "fwdata.invalid-parser-parameter")
        .expect("invalid cap must be reported");
    assert!(warning.message.contains("MaxPrefixes"));
    assert_eq!(warning.subjects.len(), 1);
    assert_eq!(warning.subjects[0].class, pg_snapshot::FwClass::Project);
    assert_eq!(warning.subjects[0].name.as_deref(), Some("variant"));
    assert_eq!(
        warning.subjects[0].status,
        pg_snapshot::FwSubjectStatus::ProjectSettings
    );
    assert_eq!(warning.subjects[0].guid, None);
    assert_eq!(
        warning.subjects[0].field.as_deref(),
        Some("XAmple.MaxPrefixes")
    );
    assert_eq!(
        report
            .warnings
            .iter()
            .filter(|warning| warning.code == "fwdata.invalid-parser-parameter")
            .count(),
        1
    );
}

#[test]
fn omitted_parser_parameters_field_defaults_to_xample() {
    let dir = tempfile::tempdir().unwrap();
    let path = omitted_parser_parameters_variant(dir.path());
    let (snapshot, _) = pg_fwdata::import_file(&path).unwrap();
    assert_eq!(
        snapshot.morphology.parser_parameters.active_parser,
        pg_snapshot::ActiveParser::XAmple
    );
}

#[test]
fn present_parser_parameters_without_uni_is_a_fatal_import_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = parser_parameters_variant(dir.path(), "<ParserParameters/>");
    assert_invalid_active_parser_source(&path);
}

#[test]
fn present_empty_uni_is_a_fatal_import_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = parser_parameters_variant(dir.path(), "<ParserParameters><Uni/></ParserParameters>");
    assert_invalid_active_parser_source(&path);
}

#[test]
fn present_whitespace_uni_is_a_fatal_import_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = parser_parameters_variant(
        dir.path(),
        "<ParserParameters><Uni> \n\t</Uni></ParserParameters>",
    );
    assert_invalid_active_parser_source(&path);
}

#[test]
fn invalid_active_parser_is_a_fatal_import_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = fixture_variant(
        dir.path(),
        "&lt;ActiveParser&gt;HC&lt;/ActiveParser&gt;",
        "&lt;ActiveParser&gt;Toneparser&lt;/ActiveParser&gt;",
    );
    let error = pg_fwdata::import_file(&path).unwrap_err();
    match error {
        pg_fwdata::ImportError::InvalidSource { code, .. } => {
            assert_eq!(
                code,
                pg_snapshot::ImportWarningCode::InvalidSourceActiveParser
            )
        }
        other => panic!("expected invalid active parser error, got {other:?}"),
    }
}

#[test]
fn malformed_parser_parameters_are_a_fatal_import_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = fixture_variant(
        dir.path(),
        "&lt;ActiveParser&gt;HC&lt;/ActiveParser&gt;",
        "&lt;ActiveParser&gt;XAmple",
    );
    let error = pg_fwdata::import_file(&path).unwrap_err();
    match error {
        pg_fwdata::ImportError::InvalidSource { code, .. } => {
            assert_eq!(
                code,
                pg_snapshot::ImportWarningCode::InvalidSourceActiveParser
            )
        }
        other => panic!("expected malformed parser parameters error, got {other:?}"),
    }
}

#[test]
fn import_is_deterministic() {
    let (snap1, report1) = pg_fwdata::import_file(&fixture_path()).unwrap();
    let (snap2, report2) = pg_fwdata::import_file(&fixture_path()).unwrap();
    assert_eq!(snap1.to_json(), snap2.to_json());
    assert_eq!(report1.warnings, report2.warnings);
}

/// The fixture's "-s" allomorph has a dangling `PhoneEnv` guid and the "ranna" entry's extra allomorph an unrecognized morph type; both are recorder rejections, so this import is not clean.
#[test]
fn fixture_conversion_provenance_reports_its_two_known_issues() {
    let (snapshot, _report) = pg_fwdata::import_file(&fixture_path()).unwrap();
    let provenance = &snapshot.conversion_provenance;
    assert_eq!(
        provenance.source_inventory_status,
        pg_snapshot::SourceInventoryStatus::ImportedWithFatalIssues
    );
    assert_ne!(
        provenance.source_inventory_status,
        pg_snapshot::SourceInventoryStatus::Synthetic
    );
    assert_eq!(provenance.import_issues.len(), 2);
    let env_issue = provenance
        .import_issues
        .iter()
        .find(|i| i.code == pg_snapshot::ImportWarningCode::FwdataDanglingReference)
        .expect("the dangling environment issue must be present");
    assert!(env_issue.fatal);
    assert_eq!(env_issue.class, pg_snapshot::IssueClass::InvalidSource);
    assert_eq!(
        env_issue.source.as_ref().unwrap().id,
        "00000000-0000-0000-0000-0000000000ff"
    );
    assert!(env_issue
        .message
        .contains("00000000-0000-0000-0000-000000000051"));

    let morph_type_issue = provenance
        .import_issues
        .iter()
        .find(|i| i.code == pg_snapshot::ImportWarningCode::FwdataUnknownMorphTypeGuid)
        .expect("the unknown-morph-type issue must be present");
    assert!(!morph_type_issue.fatal);
    assert_eq!(
        morph_type_issue.class,
        pg_snapshot::IssueClass::UnrepresentableForHc
    );

    let census = &provenance.source_census;
    assert!(census.total_occurrences > 0);
    assert_eq!(
        provenance.source_objects.len() as u64,
        census.total_occurrences
    );
    assert!(provenance
        .source_objects
        .iter()
        .enumerate()
        .all(|(index, object)| object.ordinal == index as u64 + 1));
    let class_sum: u64 = census.class_occurrences.values().sum();
    assert_eq!(class_sum, census.total_occurrences);
    assert_eq!(census.unhandled_class_occurrences.len(), 0);
    assert_eq!(census.ordered_header_sha256.len(), 64);
    assert!(census
        .ordered_header_sha256
        .chars()
        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));

    let (snapshot2, _report2) = pg_fwdata::import_file(&fixture_path()).unwrap();
    assert_eq!(provenance, &snapshot2.conversion_provenance);
    assert_eq!(
        census.ordered_header_sha256,
        snapshot2
            .conversion_provenance
            .source_census
            .ordered_header_sha256
    );
}

#[test]
fn reordering_unordered_retained_records_keeps_imported_group_facts_stable() {
    let dir = tempfile::tempdir().unwrap();
    let project = r#"<rt class="LangProject" guid="00000000-0000-0000-0000-000000000001"/>"#;
    let first = r#"<rt class="MoAdhocProhibGr" guid="00000000-0000-0000-0000-000000000020"><Name><AUni ws="en">Second</AUni></Name></rt>"#;
    let second = r#"<rt class="MoAdhocProhibGr" guid="00000000-0000-0000-0000-000000000010"><Name><AUni ws="en">First</AUni></Name></rt>"#;
    let prefix = format!("<languageproject>{project}");
    let suffix = "</languageproject>";
    let first_path = dir.path().join("first.fwdata");
    let second_path = dir.path().join("second.fwdata");
    std::fs::write(&first_path, format!("{prefix}{first}{second}{suffix}")).unwrap();
    std::fs::write(&second_path, format!("{prefix}{second}{first}{suffix}")).unwrap();

    let (left, _) = pg_fwdata::import_file(&first_path).unwrap();
    let (right, _) = pg_fwdata::import_file(&second_path).unwrap();
    let groups = left.morphology.adhoc_prohibition_groups.as_ref().unwrap();
    assert_eq!(
        groups,
        right.morphology.adhoc_prohibition_groups.as_ref().unwrap()
    );
    assert_eq!(groups[0].guid, "00000000-0000-0000-0000-000000000010");
    assert_eq!(
        left.conversion_provenance.graph_to_snapshot,
        right.conversion_provenance.graph_to_snapshot
    );
    assert_eq!(
        left.conversion_provenance.import_load_decisions,
        right.conversion_provenance.import_load_decisions
    );
}

#[test]
fn duplicating_an_allowed_class_guid_yields_one_fatal_issue_and_the_first_content_wins() {
    let dir = tempfile::tempdir().unwrap();
    let source = fixture_source();
    let needle = r#"<rt class="LexEntry" guid="00000000-0000-0000-0000-000000000050">"#;
    assert!(
        source.contains(needle),
        "fixture must contain the -s LexEntry header"
    );
    // Duplicate the "-s" LexEntry header with a visibly different citation form in the copy, appended at the end.
    let duplicate_block = r#"<rt class="LexEntry" guid="00000000-0000-0000-0000-000000000050">
<CitationForm>
<AUni ws="fx">zzz-duplicate</AUni>
</CitationForm>
</rt>
"#;
    let variant = source.replacen(
        "</languageproject>",
        &format!("{duplicate_block}</languageproject>"),
        1,
    );
    let path = dir.path().join("variant.fwdata");
    std::fs::write(&path, variant).unwrap();

    let (snapshot, _report) = pg_fwdata::import_file(&path).unwrap();
    let provenance = &snapshot.conversion_provenance;
    assert_eq!(
        provenance.source_inventory_status,
        pg_snapshot::SourceInventoryStatus::ImportedWithFatalIssues
    );
    let duplicate_issues: Vec<_> = provenance
        .import_issues
        .iter()
        .filter(|issue| issue.code == pg_snapshot::ImportWarningCode::InvalidSourceDuplicateGuid)
        .collect();
    assert_eq!(duplicate_issues.len(), 1);
    assert!(duplicate_issues[0].fatal);
    assert!(provenance
        .import_load_decisions
        .iter()
        .any(
            |decision| decision.reason_code == pg_snapshot::LoadReasonCode::DuplicateHeader
                && decision.disposition == pg_snapshot::LoadDisposition::Rejected
        ));
    assert!(provenance.source_objects.iter().any(|object| {
        object.class_name == "LexEntry"
            && object.raw_guid == "00000000-0000-0000-0000-000000000050"
            && object.duplicate
            && !object.retained
    }));

    let suffix_entries: Vec<_> = snapshot
        .lexicon
        .entries
        .iter()
        .filter(|e| e.guid == "00000000-0000-0000-0000-000000000050")
        .collect();
    assert_eq!(
        suffix_entries.len(),
        1,
        "the duplicated entry must appear once"
    );
    assert!(
        suffix_entries[0]
            .citation_form
            .iter()
            .any(|f| f.form == "-s"),
        "the FIRST occurrence's content must win"
    );
}

#[test]
fn unknown_class_record_is_census_only_and_raises_no_issue() {
    let dir = tempfile::tempdir().unwrap();
    let source = fixture_source();
    let injected = r#"<rt class="ZzUnknown" guid="00000000-0000-0000-0000-0000000000zz">
</rt>
"#;
    let variant = source.replacen(
        "</languageproject>",
        &format!("{injected}</languageproject>"),
        1,
    );
    let path = dir.path().join("variant.fwdata");
    std::fs::write(&path, variant).unwrap();

    let (snapshot, _report) = pg_fwdata::import_file(&path).unwrap();
    let provenance = &snapshot.conversion_provenance;
    assert!(!provenance.import_issues.iter().any(|issue| {
        issue
            .source
            .as_ref()
            .is_some_and(|s| s.kind == pg_snapshot::FwClass::Unknown)
    }));
    assert_eq!(
        provenance
            .source_census
            .unhandled_class_occurrences
            .get("ZzUnknown"),
        Some(&1)
    );
    let unknown = provenance
        .source_objects
        .iter()
        .find(|object| object.class_name == "ZzUnknown")
        .unwrap();
    assert_eq!(unknown.raw_guid, "00000000-0000-0000-0000-0000000000zz");
    assert_eq!(unknown.canonical_guid, None);
    assert_eq!(unknown.inventory_kind, None);
    assert!(!unknown.handled);
    assert!(!unknown.retained);
}

#[test]
fn missing_guid_on_an_allowed_class_is_a_fatal_issue_and_drops_the_record() {
    let dir = tempfile::tempdir().unwrap();
    let source = fixture_source();
    let needle = r#"<rt class="LexEntry" guid="00000000-0000-0000-0000-000000000050">"#;
    assert!(
        source.contains(needle),
        "fixture must contain the -s LexEntry header"
    );
    let variant = source.replacen(needle, r#"<rt class="LexEntry">"#, 1);
    let path = dir.path().join("variant.fwdata");
    std::fs::write(&path, variant).unwrap();

    let (snapshot, _report) = pg_fwdata::import_file(&path).unwrap();
    let provenance = &snapshot.conversion_provenance;
    assert_eq!(
        provenance.source_inventory_status,
        pg_snapshot::SourceInventoryStatus::ImportedWithFatalIssues
    );
    let missing_issues: Vec<_> = provenance
        .import_issues
        .iter()
        .filter(|issue| issue.code == pg_snapshot::ImportWarningCode::InvalidSourceMissingGuid)
        .collect();
    assert_eq!(missing_issues.len(), 1);
    assert!(missing_issues[0].fatal);
    assert!(provenance
        .import_load_decisions
        .iter()
        .any(
            |decision| decision.reason_code == pg_snapshot::LoadReasonCode::MissingGuid
                && decision.disposition == pg_snapshot::LoadDisposition::Rejected
        ));
    assert!(provenance.source_objects.iter().any(|object| {
        object.class_name == "LexEntry" && object.raw_guid.is_empty() && !object.retained
    }));
    assert!(!snapshot
        .lexicon
        .entries
        .iter()
        .any(|e| e.guid == "00000000-0000-0000-0000-000000000050"));
}

#[test]
fn unknown_class_duplicate_before_an_allowed_class_keeps_the_recognized_record() {
    let dir = tempfile::tempdir().unwrap();
    let source = fixture_source();
    let needle = r#"<rt class="LexEntry" guid="00000000-0000-0000-0000-000000000050">"#;
    assert!(
        source.contains(needle),
        "fixture must contain the -s LexEntry header"
    );
    // Inject an unknown-class record sharing the "-s" LexEntry's guid, placed BEFORE it in document order.
    let injected = r#"<rt class="ZzUnknown" guid="00000000-0000-0000-0000-000000000050">
</rt>
"#;
    let variant = source.replacen(needle, &format!("{injected}{needle}"), 1);
    let path = dir.path().join("variant.fwdata");
    std::fs::write(&path, variant).unwrap();

    let (snapshot, _report) = pg_fwdata::import_file(&path).unwrap();
    let provenance = &snapshot.conversion_provenance;
    let duplicate_issues: Vec<_> = provenance
        .import_issues
        .iter()
        .filter(|issue| issue.code == pg_snapshot::ImportWarningCode::InvalidSourceDuplicateGuid)
        .collect();
    assert_eq!(duplicate_issues.len(), 1);
    let source = duplicate_issues[0].source.as_ref().unwrap();
    assert_eq!(source.kind, pg_snapshot::FwClass::Unknown);
    assert_eq!(source.id, "00000000-0000-0000-0000-000000000050");
    let suffix_entries: Vec<_> = snapshot
        .lexicon
        .entries
        .iter()
        .filter(|e| e.guid == "00000000-0000-0000-0000-000000000050")
        .collect();
    assert_eq!(
        suffix_entries.len(),
        1,
        "the recognized LexEntry must be kept"
    );
}

#[test]
fn conversion_provenance_round_trips_through_json() {
    let (snapshot, _report) = pg_fwdata::import_file(&fixture_path()).unwrap();
    let round_tripped = pg_snapshot::Snapshot::from_json(&snapshot.to_json()).unwrap();
    assert_eq!(
        round_tripped.conversion_provenance,
        snapshot.conversion_provenance
    );
}

#[test]
fn graph_to_snapshot_inventory_has_authored_keys_and_no_unaccounted_selections() {
    let (snapshot, _report) = pg_fwdata::import_file(&fixture_path()).unwrap();
    let inventory = &snapshot.conversion_provenance.graph_to_snapshot;
    assert!(!inventory.authored.is_empty());

    // A non-empty difference here must be pinned as a named ratchet, never silently accepted.
    let unconsidered: Vec<_> = inventory
        .authored
        .difference(&inventory.considered)
        .collect();
    assert!(
        unconsidered.is_empty(),
        "authored but never considered: {unconsidered:?}"
    );

    // Every selected key must end up represented or rejected -- nothing may vanish silently.
    let unaccounted: Vec<_> = inventory
        .selected
        .iter()
        .filter(|k| !inventory.represented.contains(k) && !inventory.rejected.contains(k))
        .collect();
    assert!(
        unaccounted.is_empty(),
        "selected but neither represented nor rejected: {unaccounted:?}"
    );
}

#[test]
fn every_represented_allomorphs_environment_attachment_is_represented_or_rejected() {
    use pg_snapshot::{InventoryIdentity, InventoryKind};

    let (snapshot, _report) = pg_fwdata::import_file(&fixture_path()).unwrap();
    let inventory = &snapshot.conversion_provenance.graph_to_snapshot;
    for entry in &snapshot.lexicon.entries {
        for allomorph in &entry.allomorphs {
            let allomorph_key =
                pg_snapshot::InventoryKey::object(InventoryKind::Allomorph, allomorph.guid.clone());
            if !inventory.represented.contains(&allomorph_key) {
                continue;
            }
            for env_guid in &allomorph.environments {
                let attachment = pg_snapshot::InventoryKey::attachment(
                    InventoryKind::Environment,
                    allomorph.guid.clone(),
                    env_guid.clone(),
                    "environment",
                );
                let accounted = inventory.represented.contains(&attachment)
                    || inventory.rejected.contains(&attachment);
                assert!(
                    accounted,
                    "allomorph {} environment {env_guid} attachment {:?} was never accounted for",
                    allomorph.guid,
                    InventoryIdentity::Attachment {
                        owner_guid: allomorph.guid.clone(),
                        target_guid: env_guid.clone(),
                        role: "environment".to_string(),
                    }
                );
            }
        }
    }
}

/// A multi-line needle goes through this rather than an embedded `\n`, which stays LF regardless of this source file's own line endings.
fn crlf(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\n', "\r\n")
}

/// Normalize the fixture to CRLF as every multiline mutation needle is.
fn fixture_source() -> String {
    crlf(&std::fs::read_to_string(fixture_path()).unwrap())
}

/// Drops the "-s" allomorph's dangling `PhoneEnv` reference (`00000000-0000-0000-0000-0000000000ff`), leaving only its real environment -- the base fixture's one fatal issue removed.
fn repair_dangling_environment(source: &str) -> String {
    let needle = crlf(
        r#"<PhoneEnv>
<objsur guid="00000000-0000-0000-0000-000000000017" t="r" />
<objsur guid="00000000-0000-0000-0000-0000000000ff" t="r" />
</PhoneEnv>"#,
    );
    assert!(
        source.contains(&needle),
        "fixture PhoneEnv shape must match"
    );
    let replacement = crlf(
        r#"<PhoneEnv>
<objsur guid="00000000-0000-0000-0000-000000000017" t="r" />
</PhoneEnv>"#,
    );
    source.replacen(&needle, &replacement, 1)
}

#[test]
fn fixture_without_the_dangling_environment_imports_complete() {
    let dir = tempfile::tempdir().unwrap();
    let repaired = repair_dangling_environment(&fixture_source());
    let path = dir.path().join("variant.fwdata");
    std::fs::write(&path, repaired).unwrap();

    let (snapshot, _report) = pg_fwdata::import_file(&path).unwrap();
    assert_eq!(
        snapshot.conversion_provenance.source_inventory_status,
        pg_snapshot::SourceInventoryStatus::ImportedComplete
    );
    let inventory = &snapshot.conversion_provenance.graph_to_snapshot;
    assert!(inventory
        .authored
        .difference(&inventory.considered)
        .next()
        .is_none());
    let unaccounted = inventory
        .selected
        .iter()
        .filter(|k| !inventory.represented.contains(k) && !inventory.rejected.contains(k))
        .count();
    assert_eq!(unaccounted, 0);
}

/// A stale ad-hoc morpheme prohibition (unreachable slot) stays a non-fatal warning, never a recorder issue -- built on the environment-repaired fixture so `ImportedComplete` isn't confounded by the base fixture's unrelated dangling reference.
#[test]
fn disabling_the_affix_template_makes_the_inflectional_prohibition_stale_but_nonfatal() {
    let dir = tempfile::tempdir().unwrap();
    let source = repair_dangling_environment(&fixture_source());
    let disabled_needle = crlf(
        r#"<rt class="MoInflAffixTemplate" guid="00000000-0000-0000-0000-00000000000e" ownerguid="00000000-0000-0000-0000-00000000000c">
<Disabled val="False" />"#,
    );
    let disabled_replacement = crlf(
        r#"<rt class="MoInflAffixTemplate" guid="00000000-0000-0000-0000-00000000000e" ownerguid="00000000-0000-0000-0000-00000000000c">
<Disabled val="True" />"#,
    );
    assert!(
        source.contains(&disabled_needle),
        "fixture template shape must match"
    );
    let source = source.replacen(&disabled_needle, &disabled_replacement, 1);
    let prohibition = crlf(
        r#"<rt class="MoMorphAdhocProhib" guid="00000000-0000-0000-0000-000000000060" ownerguid="00000000-0000-0000-0000-000000000003">
<Adjacency val="0" />
<Disabled val="False" />
<FirstMorpheme>
<objsur guid="00000000-0000-0000-0000-000000000052" t="r" />
</FirstMorpheme>
</rt>
"#,
    );
    let owner_needle = crlf(
        r#"<rt class="MoMorphData" guid="00000000-0000-0000-0000-000000000003" ownerguid="00000000-0000-0000-0000-000000000001">"#,
    );
    let owner_replacement = crlf(&format!(
        "{}\n<AdhocCoProhibitions>\n<objsur guid=\"00000000-0000-0000-0000-000000000060\" t=\"o\" />\n</AdhocCoProhibitions>",
        owner_needle.trim_end()
    ));
    let with_prohibition = source.replacen(
        &owner_needle,
        &format!("{prohibition}{owner_replacement}"),
        1,
    );
    let path = dir.path().join("variant.fwdata");
    std::fs::write(&path, with_prohibition).unwrap();

    let (snapshot, report) = pg_fwdata::import_file(&path).unwrap();
    assert!(report
        .warnings
        .iter()
        .any(|w| w.code == "fwdata.stale-adhoc-prohibition"));
    // The unrecognized-morph-type issue is the fixture's only remaining (non-fatal) one; staleness adds none.
    assert_eq!(snapshot.conversion_provenance.import_issues.len(), 1);
    assert!(!snapshot.conversion_provenance.import_issues[0].fatal);
    assert_eq!(
        snapshot.conversion_provenance.source_inventory_status,
        pg_snapshot::SourceInventoryStatus::ImportedComplete
    );
}

/// D(c): a `Disabled` `PhRegularRule` is considered but never selected, rejected, or issued.
#[test]
fn a_disabled_phonological_rule_is_considered_but_not_selected() {
    use pg_snapshot::{InventoryKey, InventoryKind};

    let dir = tempfile::tempdir().unwrap();
    let path = fixture_variant(
        dir.path(),
        &crlf(
            r#"<rt class="PhRegularRule" guid="00000000-0000-0000-0000-000000000018" ownerguid="00000000-0000-0000-0000-000000000004">
<Direction val="0" />
<Disabled val="False" />"#,
        ),
        &crlf(
            r#"<rt class="PhRegularRule" guid="00000000-0000-0000-0000-000000000018" ownerguid="00000000-0000-0000-0000-000000000004">
<Direction val="0" />
<Disabled val="True" />"#,
        ),
    );
    let (snapshot, _report) = pg_fwdata::import_file(&path).unwrap();
    let inventory = &snapshot.conversion_provenance.graph_to_snapshot;
    let key = InventoryKey::object(
        InventoryKind::PhonologicalRule,
        "00000000-0000-0000-0000-000000000018".to_string(),
    );
    assert!(inventory.considered.contains(&key));
    assert!(!inventory.selected.contains(&key));
    assert!(!inventory.represented.contains(&key));
    assert!(!inventory.rejected.contains(&key));
    assert!(snapshot.phonology.rules.is_empty());
    assert!(snapshot
        .conversion_provenance
        .import_load_decisions
        .iter()
        .any(|decision| decision.subject == key
            && decision.disposition == pg_snapshot::LoadDisposition::NotConsidered
            && decision.reason_code == pg_snapshot::LoadReasonCode::Disabled));
}

/// A second `PhPhonemeSet`'s phonemes are considered but never selected; `ONLY_FIRST_USED` stays non-fatal.
#[test]
fn a_second_phoneme_set_is_considered_but_not_selected() {
    use pg_snapshot::{InventoryKey, InventoryKind};

    let dir = tempfile::tempdir().unwrap();
    let source = fixture_source();
    let needle = crlf(
        r#"<PhonemeSets>
<objsur guid="00000000-0000-0000-0000-00000000000f" t="o" />
</PhonemeSets>"#,
    );
    assert!(
        source.contains(&needle),
        "fixture PhonemeSets shape must match"
    );
    let second_set = crlf(
        r#"<rt class="PhPhonemeSet" guid="00000000-0000-0000-0000-000000000070" ownerguid="00000000-0000-0000-0000-000000000004">
<Name>
<AUni ws="en">Second</AUni>
</Name>
<Phonemes>
<objsur guid="00000000-0000-0000-0000-000000000071" t="o" />
</Phonemes>
</rt>
<rt class="PhPhoneme" guid="00000000-0000-0000-0000-000000000071" ownerguid="00000000-0000-0000-0000-000000000070">
<Codes>
<objsur guid="00000000-0000-0000-0000-000000000072" t="o" />
</Codes>
<Name>
<AUni ws="fx">z</AUni>
</Name>
</rt>
<rt class="PhCode" guid="00000000-0000-0000-0000-000000000072" ownerguid="00000000-0000-0000-0000-000000000071">
<Representation>
<AUni ws="fx">z</AUni>
</Representation>
</rt>
"#,
    );
    let replacement = crlf(
        "<PhonemeSets>\n<objsur guid=\"00000000-0000-0000-0000-00000000000f\" t=\"o\" />\n<objsur guid=\"00000000-0000-0000-0000-000000000070\" t=\"o\" />\n</PhonemeSets>",
    );
    let variant = source.replacen(&needle, &replacement, 1).replacen(
        "</languageproject>",
        &format!("{second_set}</languageproject>"),
        1,
    );
    let path = dir.path().join("variant.fwdata");
    std::fs::write(&path, variant).unwrap();

    let (snapshot, report) = pg_fwdata::import_file(&path).unwrap();
    assert!(report
        .warnings
        .iter()
        .any(|w| w.code == "fwdata.only-first-used"));
    let inventory = &snapshot.conversion_provenance.graph_to_snapshot;
    let key = InventoryKey::object(
        InventoryKind::Phoneme,
        "00000000-0000-0000-0000-000000000071".to_string(),
    );
    assert!(inventory.considered.contains(&key));
    assert!(!inventory.selected.contains(&key));
    assert!(!snapshot.phonology.phonemes.iter().any(|p| p.name == "z"));
    assert!(snapshot
        .conversion_provenance
        .import_load_decisions
        .iter()
        .any(|decision| decision.subject == key
            && decision.disposition == pg_snapshot::LoadDisposition::NotConsidered
            && decision.reason_code
                == pg_snapshot::LoadReasonCode::AdditionalPhonemeSetNotSelected));
    // The base fixture's own two known issues carry through unchanged; the skipped set adds none.
    assert_eq!(snapshot.conversion_provenance.import_issues.len(), 2);
}

#[test]
fn an_unreferenced_environment_gets_an_import_reason() {
    let dir = tempfile::tempdir().unwrap();
    let source = fixture_source();
    let environment = crlf(
        r#"<rt class="PhEnvironment" guid="00000000-0000-0000-0000-000000000073">
<Name><AUni ws="en">unused</AUni></Name>
<StringRepresentation><Uni>_</Uni></StringRepresentation>
</rt>
"#,
    );
    let variant = source.replacen(
        "</languageproject>",
        &format!("{environment}</languageproject>"),
        1,
    );
    let path = dir.path().join("variant.fwdata");
    std::fs::write(&path, variant).unwrap();

    let (snapshot, _) = pg_fwdata::import_file(&path).unwrap();
    let key = pg_snapshot::InventoryKey::object(
        pg_snapshot::InventoryKind::Environment,
        "00000000-0000-0000-0000-000000000073",
    );
    assert!(snapshot
        .conversion_provenance
        .import_load_decisions
        .iter()
        .any(|decision| decision.subject == key
            && decision.disposition == pg_snapshot::LoadDisposition::NotConsidered
            && decision.reason_code == pg_snapshot::LoadReasonCode::Unreferenced));
}

fn phoneme_set_warning_variant(
    first_guid: &str,
    first_record: Option<&str>,
) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let source = fixture_source();
    let needle = crlf(
        r#"<PhonemeSets>
<objsur guid="00000000-0000-0000-0000-00000000000f" t="o" />
</PhonemeSets>"#,
    );
    assert!(
        source.contains(&needle),
        "fixture PhonemeSets shape must match"
    );
    let old_set = crlf(
        r#"<rt class="PhPhonemeSet" guid="00000000-0000-0000-0000-00000000000f" ownerguid="00000000-0000-0000-0000-000000000004">
<BoundaryMarkers>
<objsur guid="00000000-0000-0000-0000-000000000014" t="o" />
</BoundaryMarkers>
<Name>
<AUni ws="en">Main</AUni>
</Name>
<Phonemes>
<objsur guid="00000000-0000-0000-0000-000000000010" t="o" />
<objsur guid="00000000-0000-0000-0000-000000000012" t="o" />
<objsur guid="00000000-0000-0000-0000-00000000001b" t="o" />
</Phonemes>
</rt>"#,
    );
    assert!(
        source.contains(&old_set),
        "fixture first phoneme set must match"
    );
    let replacement = crlf(&format!(
        "<PhonemeSets>\n<objsur guid=\"{first_guid}\" t=\"o\" />\n<objsur guid=\"00000000-0000-0000-0000-000000000070\" t=\"o\" />\n</PhonemeSets>"
    ));
    let first_set = first_record.map(crlf).unwrap_or_default();
    let second_set = crlf(
        r#"<rt class="PhPhonemeSet" guid="00000000-0000-0000-0000-000000000070" ownerguid="00000000-0000-0000-0000-000000000004">
<Name><AUni ws="en">Second</AUni></Name>
</rt>"#,
    );
    let variant = source
        .replacen(&needle, &replacement, 1)
        .replacen(&old_set, &first_set, 1)
        .replacen(
            "</languageproject>",
            &format!("{second_set}</languageproject>"),
            1,
        );
    let path = dir.path().join("variant.fwdata");
    std::fs::write(&path, variant).unwrap();
    (dir, path)
}

fn warning_json(warning: &pg_snapshot::Warning) -> serde_json::Value {
    use pg_grammar::grammar_health::diagnostic::GrammarHealthDiagnostic;
    use pg_grammar::grammar_health::link::{FieldWorksProject, FieldWorksProjectSource};
    use pg_grammar::grammar_health::render::render_json;
    use pg_grammar::grammar_health::report::GrammarHealthReport;

    let report =
        GrammarHealthReport::new(vec![GrammarHealthDiagnostic::from_import_warning(warning)])
            .unwrap()
            .with_fieldworks_project(FieldWorksProject {
                name: Some("fixture".to_string()),
                source: Some(FieldWorksProjectSource::FwdataPath),
            });
    serde_json::from_str(&render_json(&report).unwrap()).unwrap()
}

#[test]
fn prerelease_finding3_missing_first_phoneme_set_warning_keeps_owner_and_unresolved_target() {
    let (_dir, path) = phoneme_set_warning_variant("00000000-0000-0000-0000-0000000000e0", None);
    let (_, report) = pg_fwdata::import_file(&path).unwrap();
    let warning = report
        .warnings
        .iter()
        .find(|warning| warning.code == "fwdata.only-first-used")
        .unwrap();
    assert_eq!(warning.subjects.len(), 2);
    assert_eq!(warning.subjects[0].class, pg_snapshot::FwClass::Unknown);
    assert_eq!(
        warning.subjects[0].guid.as_deref(),
        Some("00000000-0000-0000-0000-000000000004")
    );
    assert_eq!(warning.subjects[0].field.as_deref(), Some("PhonemeSets"));
    assert_eq!(
        warning.subjects[1].class,
        pg_snapshot::FwClass::PhPhonemeSet
    );
    assert_eq!(
        warning.subjects[1].status,
        pg_snapshot::FwSubjectStatus::UnresolvedReference
    );
    assert_eq!(
        warning.subjects[1].guid.as_deref(),
        Some("00000000-0000-0000-0000-0000000000e0")
    );
    assert_eq!(
        warning.subjects[1].source_class.as_deref(),
        Some("PhPhonemeSet")
    );
    assert_eq!(warning.subjects[1].field.as_deref(), Some("PhonemeSets"));

    let json = warning_json(warning);
    let subjects = json["diagnostics"][0]["subjects"].as_array().unwrap();
    assert_eq!(json["fieldworks_project"]["name"], "fixture");
    assert_eq!(subjects[1]["fieldworks"]["status"], "unavailable");
    assert_eq!(
        subjects[1]["fieldworks"]["guid"],
        "00000000-0000-0000-0000-0000000000e0"
    );
    assert_eq!(subjects[1]["fieldworks"]["reason"], "unresolved_reference");
}

#[test]
fn prerelease_finding3_wrongclass_first_phoneme_set_warning_keeps_expected_and_actual_subjects() {
    let (_dir, path) = phoneme_set_warning_variant(
        "00000000-0000-0000-0000-00000000000f",
        Some(
            r#"<rt class="CmPossibility" guid="00000000-0000-0000-0000-00000000000f" ownerguid="00000000-0000-0000-0000-000000000004"><Name><AUni ws="en">Wrong first</AUni></Name></rt>"#,
        ),
    );
    let (_, report) = pg_fwdata::import_file(&path).unwrap();
    let warning = report
        .warnings
        .iter()
        .find(|warning| warning.code == "fwdata.only-first-used")
        .unwrap();
    assert_eq!(warning.subjects.len(), 3);
    assert_eq!(
        warning.subjects[0].guid.as_deref(),
        Some("00000000-0000-0000-0000-000000000004")
    );
    assert_eq!(
        warning.subjects[1].class,
        pg_snapshot::FwClass::PhPhonemeSet
    );
    assert_eq!(
        warning.subjects[1].status,
        pg_snapshot::FwSubjectStatus::UnresolvedReference
    );
    assert_eq!(
        warning.subjects[1].guid.as_deref(),
        Some("00000000-0000-0000-0000-00000000000f")
    );
    assert_eq!(
        warning.subjects[1].source_class.as_deref(),
        Some("PhPhonemeSet")
    );
    assert_eq!(warning.subjects[2].class, pg_snapshot::FwClass::Unknown);
    assert_eq!(
        warning.subjects[2].source_class.as_deref(),
        Some("CmPossibility")
    );
    assert_eq!(
        warning.subjects[2].guid.as_deref(),
        Some("00000000-0000-0000-0000-00000000000f")
    );
    let json = warning_json(warning);
    let subjects = json["diagnostics"][0]["subjects"].as_array().unwrap();
    assert_eq!(subjects[1]["fieldworks"]["status"], "unavailable");
    assert_eq!(subjects[1]["fieldworks"]["reason"], "unresolved_reference");
    assert_eq!(subjects[2]["status"], "object");
    assert_eq!(subjects[2]["kind"], "Unknown");
    assert_eq!(subjects[2]["source_class"], "CmPossibility");
    assert_eq!(subjects[2]["guid"], "00000000-0000-0000-0000-00000000000f");
}

fn morph_type_target_variant(record: Option<&str>) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let mut source = fixture_source();
    if let Some(record) = record {
        source = source.replacen(
            "</languageproject>",
            &format!("{}\r\n</languageproject>", crlf(record)),
            1,
        );
    }
    let path = dir.path().join("variant.fwdata");
    std::fs::write(&path, source).unwrap();
    (dir, path)
}

fn unknown_morph_type_warning(path: &Path) -> pg_snapshot::Warning {
    let (_, report) = pg_fwdata::import_file(path).unwrap();
    report
        .warnings
        .into_iter()
        .find(|warning| warning.code == "fwdata.unknown-morph-type-guid")
        .unwrap()
}

#[test]
fn prerelease_finding4_missing_morph_type_target_is_unresolved_in_import_and_health_json() {
    let (_dir, path) = morph_type_target_variant(None);
    let warning = unknown_morph_type_warning(&path);
    assert_eq!(warning.subjects.len(), 2);
    assert_eq!(warning.subjects[0].class, pg_snapshot::FwClass::MoForm);
    assert_eq!(
        warning.subjects[0].guid.as_deref(),
        Some("00000000-0000-0000-0000-000000000044")
    );
    assert_eq!(warning.subjects[0].field.as_deref(), Some("MorphType"));
    assert_eq!(warning.subjects[1].class, pg_snapshot::FwClass::Unknown);
    assert_eq!(
        warning.subjects[1].status,
        pg_snapshot::FwSubjectStatus::UnresolvedReference
    );
    assert_eq!(
        warning.subjects[1].guid.as_deref(),
        Some("00000000-0000-0000-0000-00000000abcd")
    );
    assert_eq!(
        warning.subjects[1].source_class.as_deref(),
        Some("MoMorphType")
    );
    assert_eq!(warning.subjects[1].field.as_deref(), Some("MorphType"));

    let json = warning_json(&warning);
    let subject = &json["diagnostics"][0]["subjects"][1];
    assert_eq!(json["fieldworks_project"]["name"], "fixture");
    assert_eq!(subject["fieldworks"]["status"], "unavailable");
    assert_eq!(subject["fieldworks"]["reason"], "unresolved_reference");
    assert!(subject["fieldworks"]["url"].is_null());
}

#[test]
fn prerelease_finding4_present_morph_type_target_retains_actual_source_identity() {
    let (_dir, path) = morph_type_target_variant(Some(
        r#"<rt class="MoMorphType" guid="00000000-0000-0000-0000-00000000abcd"><Name><AUni ws="en">Unknown type</AUni></Name></rt>"#,
    ));
    let warning = unknown_morph_type_warning(&path);
    assert_eq!(warning.subjects.len(), 2);
    assert_eq!(warning.subjects[1].class, pg_snapshot::FwClass::Unknown);
    assert_eq!(
        warning.subjects[1].status,
        pg_snapshot::FwSubjectStatus::Object
    );
    assert_eq!(
        warning.subjects[1].guid.as_deref(),
        Some("00000000-0000-0000-0000-00000000abcd")
    );
    assert_eq!(
        warning.subjects[1].source_class.as_deref(),
        Some("MoMorphType")
    );
    assert_eq!(warning.subjects[1].name.as_deref(), Some("Unknown type"));
}

#[test]
fn prerelease_finding4_wrongclass_morph_type_target_keeps_expected_and_actual_subjects() {
    let (_dir, path) = morph_type_target_variant(Some(
        r#"<rt class="CmPossibility" guid="00000000-0000-0000-0000-00000000abcd"><Name><AUni ws="en">Wrong type</AUni></Name></rt>"#,
    ));
    let warning = unknown_morph_type_warning(&path);
    assert_eq!(warning.subjects.len(), 3);
    assert_eq!(warning.subjects[0].class, pg_snapshot::FwClass::MoForm);
    assert_eq!(warning.subjects[1].class, pg_snapshot::FwClass::Unknown);
    assert_eq!(
        warning.subjects[1].status,
        pg_snapshot::FwSubjectStatus::UnresolvedReference
    );
    assert_eq!(
        warning.subjects[1].source_class.as_deref(),
        Some("MoMorphType")
    );
    assert_eq!(warning.subjects[2].class, pg_snapshot::FwClass::Unknown);
    assert_eq!(
        warning.subjects[2].status,
        pg_snapshot::FwSubjectStatus::Object
    );
    assert_eq!(
        warning.subjects[2].source_class.as_deref(),
        Some("CmPossibility")
    );
    assert_eq!(
        warning.subjects[2].guid.as_deref(),
        Some("00000000-0000-0000-0000-00000000abcd")
    );
}

fn affix_template_with_dangling_slot_variant(dir: &Path, disabled: &str) -> PathBuf {
    let source = fixture_source();
    let needle = crlf(
        r#"<rt class="MoInflAffixTemplate" guid="00000000-0000-0000-0000-00000000000e" ownerguid="00000000-0000-0000-0000-00000000000c">
<Disabled val="False" />
<Final val="True" />
<Name>
<AUni ws="en">VerbTemplate</AUni>
</Name>
<SuffixSlots>
<objsur guid="00000000-0000-0000-0000-00000000000d" t="r" />
</SuffixSlots>
</rt>"#,
    );
    assert!(
        source.contains(&needle),
        "fixture affix template shape must match"
    );
    let replacement = crlf(&format!(
        r#"<rt class="MoInflAffixTemplate" guid="00000000-0000-0000-0000-00000000000e" ownerguid="00000000-0000-0000-0000-00000000000c">
<Disabled val="{disabled}" />
<Final val="True" />
<Name>
<AUni ws="en">VerbTemplate</AUni>
</Name>
<SuffixSlots>
<objsur guid="00000000-0000-0000-0000-00000000000d" t="r" />
<objsur guid="00000000-0000-0000-0000-0000000000dd" t="r" />
</SuffixSlots>
</rt>"#
    ));
    let variant = source.replacen(&needle, &replacement, 1);
    let path = dir.join("variant.fwdata");
    std::fs::write(&path, variant).unwrap();
    path
}

/// An active template's dangling slot reference is a fatal `InvalidSource` issue naming the template guid.
#[test]
fn an_active_templates_dangling_slot_is_fatal() {
    use pg_snapshot::{InventoryKey, InventoryKind};

    let dir = tempfile::tempdir().unwrap();
    let path = affix_template_with_dangling_slot_variant(dir.path(), "False");
    let (snapshot, _report) = pg_fwdata::import_file(&path).unwrap();
    let inventory = &snapshot.conversion_provenance.graph_to_snapshot;
    let attachment = InventoryKey::attachment(
        InventoryKind::TemplateSlot,
        "00000000-0000-0000-0000-00000000000e".to_string(),
        "00000000-0000-0000-0000-0000000000dd".to_string(),
        "slot",
    );
    assert!(inventory.rejected.contains(&attachment));
    let issue = snapshot
        .conversion_provenance
        .import_issues
        .iter()
        .find(|i| {
            i.source
                .as_ref()
                .is_some_and(|s| s.id == "00000000-0000-0000-0000-0000000000dd")
        })
        .expect("the dangling slot issue must be present");
    assert!(issue.fatal);
    assert_eq!(issue.class, pg_snapshot::IssueClass::InvalidSource);
    assert!(snapshot
        .conversion_provenance
        .import_load_decisions
        .iter()
        .any(|decision| decision.reason_code == pg_snapshot::LoadReasonCode::MissingReference));
    assert!(issue
        .message
        .contains("00000000-0000-0000-0000-00000000000e"));
    assert_eq!(
        snapshot.conversion_provenance.source_inventory_status,
        pg_snapshot::SourceInventoryStatus::ImportedWithFatalIssues
    );
}

/// The same dangling slot reference on a disabled template is non-fatal.
#[test]
fn a_disabled_templates_dangling_slot_is_nonfatal() {
    use pg_snapshot::{InventoryKey, InventoryKind};

    let dir = tempfile::tempdir().unwrap();
    let path = affix_template_with_dangling_slot_variant(dir.path(), "True");
    let (snapshot, _report) = pg_fwdata::import_file(&path).unwrap();
    let inventory = &snapshot.conversion_provenance.graph_to_snapshot;
    let attachment = InventoryKey::attachment(
        InventoryKind::TemplateSlot,
        "00000000-0000-0000-0000-00000000000e".to_string(),
        "00000000-0000-0000-0000-0000000000dd".to_string(),
        "slot",
    );
    assert!(inventory.rejected.contains(&attachment));
    let issue = snapshot
        .conversion_provenance
        .import_issues
        .iter()
        .find(|i| {
            i.source
                .as_ref()
                .is_some_and(|s| s.id == "00000000-0000-0000-0000-0000000000dd")
        })
        .expect("the dangling slot issue must be present");
    assert!(!issue.fatal);
}

fn compound_rule_with_dangling_left_msa_variant(dir: &Path, disabled: &str) -> PathBuf {
    let source = fixture_source();
    let compound_rule = crlf(&format!(
        r#"<rt class="MoEndoCompound" guid="00000000-0000-0000-0000-000000000080" ownerguid="00000000-0000-0000-0000-000000000003">
<Disabled val="{disabled}" />
<HeadLast val="False" />
<LeftMsa>
<objsur guid="00000000-0000-0000-0000-0000000000ee" t="r" />
</LeftMsa>
</rt>
"#
    ));
    let owner_needle = crlf(
        r#"<rt class="MoMorphData" guid="00000000-0000-0000-0000-000000000003" ownerguid="00000000-0000-0000-0000-000000000001">"#,
    );
    let owner_replacement = crlf(&format!(
        "{}\n<CompoundRules>\n<objsur guid=\"00000000-0000-0000-0000-000000000080\" t=\"o\" />\n</CompoundRules>",
        owner_needle.trim_end()
    ));
    assert!(
        source.contains(&owner_needle),
        "fixture MoMorphData shape must match"
    );
    let variant = source.replacen(
        &owner_needle,
        &format!("{compound_rule}{owner_replacement}"),
        1,
    );
    let path = dir.join("variant.fwdata");
    std::fs::write(&path, variant).unwrap();
    path
}

/// An active compound rule's dangling `LeftMsa` reference is a fatal `InvalidSource` issue.
#[test]
fn an_active_compound_rules_dangling_left_msa_is_fatal() {
    use pg_snapshot::{InventoryKey, InventoryKind};

    let dir = tempfile::tempdir().unwrap();
    let path = compound_rule_with_dangling_left_msa_variant(dir.path(), "False");
    let (snapshot, _report) = pg_fwdata::import_file(&path).unwrap();
    let inventory = &snapshot.conversion_provenance.graph_to_snapshot;
    let attachment = InventoryKey::attachment(
        InventoryKind::Msa,
        "00000000-0000-0000-0000-000000000080".to_string(),
        "00000000-0000-0000-0000-0000000000ee".to_string(),
        "left",
    );
    assert!(inventory.considered.contains(&attachment));
    assert!(inventory.selected.contains(&attachment));
    assert!(inventory.rejected.contains(&attachment));
    let issue = snapshot
        .conversion_provenance
        .import_issues
        .iter()
        .find(|i| {
            i.source
                .as_ref()
                .is_some_and(|s| s.id == "00000000-0000-0000-0000-0000000000ee")
        })
        .expect("the dangling LeftMsa issue must be present");
    assert!(issue.fatal);
    assert_eq!(issue.class, pg_snapshot::IssueClass::InvalidSource);
}

/// The same dangling `LeftMsa` reference on a `Disabled` compound rule is non-fatal.
#[test]
fn a_disabled_compound_rules_dangling_left_msa_is_nonfatal() {
    let dir = tempfile::tempdir().unwrap();
    let path = compound_rule_with_dangling_left_msa_variant(dir.path(), "True");
    let (snapshot, _report) = pg_fwdata::import_file(&path).unwrap();
    let issue = snapshot
        .conversion_provenance
        .import_issues
        .iter()
        .find(|i| {
            i.source
                .as_ref()
                .is_some_and(|s| s.id == "00000000-0000-0000-0000-0000000000ee")
        })
        .expect("the dangling LeftMsa issue must be present");
    assert!(!issue.fatal);
}

/// A `FsClosedFeature` value guid that does not resolve to a `FsSymFeatVal` is a fatal, recorded attachment rejection.
#[test]
fn a_dangling_closed_feature_value_is_fatal() {
    use pg_snapshot::{InventoryKey, InventoryKind};

    let dir = tempfile::tempdir().unwrap();
    let source = fixture_source();
    let needle = crlf(
        r#"<Values>
<objsur guid="00000000-0000-0000-0000-000000000008" t="o" />
<objsur guid="00000000-0000-0000-0000-000000000009" t="o" />
</Values>"#,
    );
    assert!(source.contains(&needle), "fixture Values shape must match");
    let replacement = crlf(
        r#"<Values>
<objsur guid="00000000-0000-0000-0000-000000000008" t="o" />
<objsur guid="00000000-0000-0000-0000-000000000009" t="o" />
<objsur guid="00000000-0000-0000-0000-0000000000cc" t="r" />
</Values>"#,
    );
    let variant = source.replacen(&needle, &replacement, 1);
    let path = dir.path().join("variant.fwdata");
    std::fs::write(&path, variant).unwrap();

    let (snapshot, report) = pg_fwdata::import_file(&path).unwrap();
    let warning = report
        .warnings
        .iter()
        .find(|warning| {
            warning.code == "fwdata.dangling-reference"
                && warning
                    .message
                    .contains("00000000-0000-0000-0000-0000000000cc")
        })
        .expect("the dangling feature-value warning must be present");
    let owner = warning
        .subjects
        .iter()
        .find(|subject| subject.guid.as_deref() == Some("00000000-0000-0000-0000-000000000007"))
        .expect("the owning closed feature must be a subject");
    assert_eq!(owner.class, pg_snapshot::FwClass::FsClosedFeature);
    assert_eq!(owner.name.as_deref(), Some("Number"));
    assert_eq!(owner.source_class.as_deref(), Some("FsClosedFeature"));
    assert_eq!(owner.field.as_deref(), Some("Values"));
    let unresolved = warning
        .subjects
        .iter()
        .find(|subject| subject.guid.as_deref() == Some("00000000-0000-0000-0000-0000000000cc"))
        .expect("the missing expected value must be a subject");
    assert_eq!(unresolved.class, pg_snapshot::FwClass::FsSymFeatVal);
    assert_eq!(
        unresolved.status,
        pg_snapshot::FwSubjectStatus::UnresolvedReference
    );
    assert_eq!(unresolved.source_class.as_deref(), Some("FsSymFeatVal"));
    assert_eq!(unresolved.field.as_deref(), Some("Values"));
    assert_eq!(unresolved.opens_in, None);
    assert!(snapshot
        .conversion_provenance
        .import_load_decisions
        .iter()
        .any(|decision| decision.reason_code == pg_snapshot::LoadReasonCode::MissingReference));
    let inventory = &snapshot.conversion_provenance.graph_to_snapshot;
    let attachment = InventoryKey::attachment(
        InventoryKind::FeatureValue,
        "00000000-0000-0000-0000-000000000007".to_string(),
        "00000000-0000-0000-0000-0000000000cc".to_string(),
        "value",
    );
    assert!(inventory.considered.contains(&attachment));
    assert!(inventory.selected.contains(&attachment));
    assert!(inventory.rejected.contains(&attachment));
    let issue = snapshot
        .conversion_provenance
        .import_issues
        .iter()
        .find(|i| {
            i.source
                .as_ref()
                .is_some_and(|s| s.id == "00000000-0000-0000-0000-0000000000cc")
        })
        .expect("the dangling feature value issue must be present");
    assert!(issue.fatal);
    assert_eq!(issue.class, pg_snapshot::IssueClass::InvalidSource);
    let number = snapshot
        .feature_systems
        .morphosyntactic
        .closed_features
        .iter()
        .find(|f| f.name == "Number")
        .unwrap();
    assert_eq!(
        number.values.len(),
        2,
        "the dangling value must not appear in the output"
    );
}

/// An object reference that resolves to the wrong FW class names the owner, expected target, and actual target.
#[test]
fn wrong_class_closed_feature_value_keeps_all_source_identities() {
    let dir = tempfile::tempdir().unwrap();
    let source = fixture_source();
    let needle = crlf(
        r#"<Values>
<objsur guid="00000000-0000-0000-0000-000000000008" t="o" />
<objsur guid="00000000-0000-0000-0000-000000000009" t="o" />
</Values>"#,
    );
    assert!(source.contains(&needle), "fixture Values shape must match");
    let replacement = crlf(
        r#"<Values>
<objsur guid="00000000-0000-0000-0000-000000000008" t="o" />
<objsur guid="00000000-0000-0000-0000-000000000017" t="r" />
</Values>"#,
    );
    let variant = source.replacen(&needle, &replacement, 1);
    let path = dir.path().join("wrong-class.fwdata");
    std::fs::write(&path, variant).unwrap();

    let (snapshot, report) = pg_fwdata::import_file(&path).unwrap();
    let warning = report
        .warnings
        .iter()
        .find(|warning| {
            warning.code == "fwdata.unexpected-class"
                && warning
                    .message
                    .contains("00000000-0000-0000-0000-000000000017")
        })
        .expect("the wrong-class feature-value warning must be present");
    let owner = warning
        .subjects
        .iter()
        .find(|subject| {
            subject.class == pg_snapshot::FwClass::FsClosedFeature
                && subject.guid.as_deref() == Some("00000000-0000-0000-0000-000000000007")
                && subject.name.as_deref() == Some("Number")
        })
        .expect("the source feature must be named");
    assert_eq!(owner.source_class.as_deref(), Some("FsClosedFeature"));
    assert_eq!(owner.field.as_deref(), Some("Values"));
    let unresolved = warning
        .subjects
        .iter()
        .find(|subject| {
            subject.class == pg_snapshot::FwClass::FsSymFeatVal
                && subject.guid.as_deref() == Some("00000000-0000-0000-0000-000000000017")
                && subject.status == pg_snapshot::FwSubjectStatus::UnresolvedReference
        })
        .expect("the expected feature value must be named");
    assert_eq!(unresolved.source_class.as_deref(), Some("FsSymFeatVal"));
    assert_eq!(unresolved.field.as_deref(), Some("Values"));
    let actual = warning
        .subjects
        .iter()
        .find(|subject| {
            subject.class == pg_snapshot::FwClass::PhEnvironment
                && subject.guid.as_deref() == Some("00000000-0000-0000-0000-000000000017")
                && subject.status == pg_snapshot::FwSubjectStatus::Object
        })
        .expect("the actual object class must be named");
    assert_eq!(actual.name.as_deref(), Some("afterVowel"));
    assert_eq!(actual.source_class.as_deref(), Some("PhEnvironment"));
    assert_eq!(actual.field.as_deref(), Some("Values"));
    assert!(snapshot
        .conversion_provenance
        .import_load_decisions
        .iter()
        .any(|decision| decision.reason_code == pg_snapshot::LoadReasonCode::WrongKindReference));
}

/// Missing fields are localized to the object and FieldWorks field that the extractor needs.
#[test]
fn missing_lexeme_form_warning_names_its_entry_and_field() {
    let dir = tempfile::tempdir().unwrap();
    let needle = crlf(
        r#"<LexemeForm>
<objsur guid="00000000-0000-0000-0000-000000000031" t="o" />
</LexemeForm>"#,
    );
    let path = fixture_variant(dir.path(), &needle, "");
    let (_, report) = pg_fwdata::import_file(&path).unwrap();
    let warning = report
        .warnings
        .iter()
        .find(|warning| {
            warning.code == "fwdata.missing-required-field"
                && warning
                    .message
                    .contains("00000000-0000-0000-0000-000000000030")
        })
        .expect("missing LexemeForm must be reported");
    assert_eq!(warning.subjects.len(), 1);
    let owner = &warning.subjects[0];
    assert_eq!(owner.class, pg_snapshot::FwClass::LexEntry);
    assert_eq!(
        owner.guid.as_deref(),
        Some("00000000-0000-0000-0000-000000000030")
    );
    assert_eq!(owner.name.as_deref(), Some("kat"));
    assert_eq!(owner.source_class.as_deref(), Some("LexEntry"));
    assert_eq!(owner.field.as_deref(), Some("LexemeForm"));
}

/// Every parser-parameter setting physically present in the fixture's `ParserParameters` `<Uni>` is recorded as authored/considered/selected/represented.
#[test]
fn fixture_records_the_parser_settings_present_in_its_source() {
    use pg_snapshot::{InventoryKey, InventoryKind};

    let (snapshot, _report) = pg_fwdata::import_file(&fixture_path()).unwrap();
    let inventory = &snapshot.conversion_provenance.graph_to_snapshot;
    for name in [
        "ActiveParser",
        "XAmple.MaxNulls",
        "XAmple.MaxPrefixes",
        "XAmple.MaxAnalysesToReturn",
    ] {
        let key = InventoryKey::setting(InventoryKind::ParserSetting, name.to_string());
        assert!(inventory.authored.contains(&key), "{name} must be authored");
        assert!(
            inventory.represented.contains(&key),
            "{name} must be represented"
        );
    }
    let strata_key =
        InventoryKey::setting(InventoryKind::StrataConfiguration, "Strata".to_string());
    assert!(inventory.authored.contains(&strata_key));
    assert!(inventory.represented.contains(&strata_key));

    // Absent fields must never be authored.
    let absent_accept = InventoryKey::setting(
        InventoryKind::ParserSetting,
        "AcceptUnspecifiedGraphemes".to_string(),
    );
    assert!(!inventory.authored.contains(&absent_accept));
    let absent_xample = InventoryKey::setting(
        InventoryKind::ParserSetting,
        "XAmple.MaxInfixes".to_string(),
    );
    assert!(!inventory.authored.contains(&absent_xample));
}

/// A malformed `XAmple` cap yields a rejected setting atom alongside the unchanged legacy warning.
#[test]
fn malformed_xample_cap_yields_a_rejected_setting_and_the_unchanged_warning() {
    use pg_snapshot::{InventoryKey, InventoryKind};

    let dir = tempfile::tempdir().unwrap();
    let path = fixture_variant(
        dir.path(),
        "&lt;MaxPrefixes&gt;2&lt;/MaxPrefixes&gt;",
        "&lt;MaxPrefixes&gt;many&lt;/MaxPrefixes&gt;",
    );
    let (snapshot, report) = pg_fwdata::import_file(&path).unwrap();

    let warning_count = report
        .warnings
        .iter()
        .filter(|w| w.code == "fwdata.invalid-parser-parameter")
        .count();
    assert_eq!(warning_count, 1, "the legacy warning must be unchanged");

    let inventory = &snapshot.conversion_provenance.graph_to_snapshot;
    let key = InventoryKey::setting(
        InventoryKind::ParserSetting,
        "XAmple.MaxPrefixes".to_string(),
    );
    assert!(inventory.authored.contains(&key));
    assert!(inventory.considered.contains(&key));
    assert!(inventory.selected.contains(&key));
    assert!(inventory.rejected.contains(&key));
    assert!(!inventory.represented.contains(&key));
    let issue = snapshot
        .conversion_provenance
        .import_issues
        .iter()
        .find(|i| i.code == pg_snapshot::ImportWarningCode::FwdataInvalidParserParameter)
        .expect("the rejected setting's issue must be present");
    assert!(!issue.fatal);
    assert_eq!(issue.class, pg_snapshot::IssueClass::MalformedSource);
}

/// An imported entry with two equal stem MSAs carries their liblcm equality, and the compile loads the sense-bearing one for both.
#[test]
fn imported_equal_msas_merge_into_the_sense_bearing_one() {
    let dir = tempfile::tempdir().unwrap();
    let source = fixture_source()
        .replacen(
            "<objsur guid=\"00000000-0000-0000-0000-000000000042\" t=\"o\" />",
            "<objsur guid=\"00000000-0000-0000-0000-0000000000e4\" t=\"o\" /><objsur guid=\"00000000-0000-0000-0000-000000000042\" t=\"o\" />",
            1,
        )
        .replacen(
            "</languageproject>",
            "<rt class=\"MoStemMsa\" guid=\"00000000-0000-0000-0000-0000000000e4\" ownerguid=\"00000000-0000-0000-0000-000000000040\">\n<PartOfSpeech>\n<objsur guid=\"00000000-0000-0000-0000-00000000000c\" t=\"r\" />\n</PartOfSpeech>\n</rt>\n</languageproject>",
            1,
        );
    assert!(
        source.contains("0000000000e4\" t=\"o\""),
        "MSA reference inserted"
    );
    let path = dir.path().join("equal-msas.fwdata");
    std::fs::write(&path, source).unwrap();
    let (snapshot, _) = pg_fwdata::import_file(&path).expect("fixture imports");
    let equality = snapshot
        .lexicon
        .msa_equality
        .as_ref()
        .expect("a fresh import records MSA equality");
    let pairs: Vec<(&str, Vec<&str>)> = equality
        .iter()
        .map(|e| {
            (
                e.msa.as_str(),
                e.equal_to.iter().map(String::as_str).collect(),
            )
        })
        .collect();
    assert_eq!(
        pairs,
        vec![
            (
                "00000000-0000-0000-0000-0000000000e4",
                vec!["00000000-0000-0000-0000-000000000042"]
            ),
            (
                "00000000-0000-0000-0000-000000000042",
                vec!["00000000-0000-0000-0000-0000000000e4"]
            ),
        ]
    );
    assert!(snapshot.morphology.parser_parameters.merge_msas);
    let grammar = pg_grammar::compile_project(
        &snapshot,
        &pg_grammar::compile::CompileOptions::measure_only(),
    )
    .expect("compiles")
    .grammar;
    assert_eq!(
        grammar.representative_msa("00000000-0000-0000-0000-0000000000e4"),
        "00000000-0000-0000-0000-000000000042",
        "the first MSA has no sense, so the later sense-bearing one represents it"
    );
}

#[test]
fn do_not_use_for_parsing_is_ignored_like_fieldworks() {
    // FieldWorks never reads the flag in ParserCore, HCLoader or XAmple (#154).
    let dir = tempfile::tempdir().unwrap();
    let (baseline, _) = pg_fwdata::import_file(&fixture_path()).unwrap();
    let entry = r#"<rt class="LexEntry" guid="00000000-0000-0000-0000-000000000030">"#;
    for value in ["True", "False", "maybe"] {
        let path = fixture_variant(
            dir.path(),
            entry,
            &format!("{entry}<DoNotUseForParsing val=\"{value}\" />"),
        );
        let (snapshot, _, delta) = pg_fwdata::import_file_measured(&path).unwrap();
        assert!(delta.silently_omitted.is_empty());
        assert_eq!(snapshot.lexicon, baseline.lexicon, "val={value}");
        assert!(snapshot
            .conversion_provenance
            .import_load_decisions
            .iter()
            .all(|d| d.reason_code.as_str() != "doNotUseForParsing"));
    }
}

fn ref_types_of(source: &str) -> Vec<(pg_snapshot::RefType, &'static str)> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("project.fwdata");
    std::fs::write(&path, source).unwrap();
    let (snapshot, _) = pg_fwdata::import_file(&path).expect("project must import");
    snapshot
        .lexicon
        .entries
        .iter()
        .flat_map(|entry| &entry.entry_refs)
        .map(|entry_ref| {
            let kind = match entry_ref {
                pg_snapshot::EntryRef::Variant { .. } => "variant",
                pg_snapshot::EntryRef::ComplexForm { .. } => "complexForm",
            };
            (entry_ref.ref_type(), kind)
        })
        .collect()
}

#[test]
fn entry_ref_carries_fieldworks_ref_type_even_with_no_types() {
    let source = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../pg-parse/tests/data/variant-complex-form-ref-senseless-entry/project.fwdata"),
    )
    .unwrap();
    assert_eq!(
        ref_types_of(&source),
        vec![(pg_snapshot::RefType::ComplexForm, "complexForm")]
    );
    let typeless = source.replacen(
        "<ComplexEntryTypes>\n<objsur guid=\"1f6ae209-141a-40db-983c-bee93af0ca3c\" t=\"r\" />\n</ComplexEntryTypes>\n",
        "",
        1,
    );
    assert_ne!(typeless, source, "the type list must be removed");
    assert_eq!(
        ref_types_of(&typeless),
        vec![(pg_snapshot::RefType::ComplexForm, "variant")],
        "RefType 1 with no types is a complex form whose type lists read variant"
    );
    let variant = typeless.replacen("<RefType val=\"1\" />", "<RefType val=\"0\" />", 1);
    assert_eq!(
        ref_types_of(&variant),
        vec![(pg_snapshot::RefType::Variant, "variant")]
    );
}

#[test]
fn an_unknown_ref_type_raises_a_warning_and_reads_variant() {
    let source = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../pg-parse/tests/data/variant-complex-form-ref-senseless-entry/project.fwdata"),
    )
    .unwrap();
    let odd = source.replacen("<RefType val=\"1\" />", "<RefType val=\"7\" />", 1);
    assert_ne!(odd, source);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("project.fwdata");
    std::fs::write(&path, odd).unwrap();
    let (snapshot, report) = pg_fwdata::import_file(&path).expect("project must import");
    let entry_ref = snapshot
        .lexicon
        .entries
        .iter()
        .flat_map(|entry| &entry.entry_refs)
        .next()
        .unwrap();
    assert_eq!(entry_ref.ref_type(), pg_snapshot::RefType::Variant);
    let raised = report
        .warnings
        .iter()
        .any(|warning| warning.code.as_str() == "fwdata.unrecognized-enum-value");
    assert!(raised, "{:?}", report.warnings);
    let issues = &snapshot.conversion_provenance.import_issues;
    assert!(
        issues
            .iter()
            .any(|issue| issue.message.contains("unexpected RefType") && !issue.fatal),
        "{issues:?}"
    );
}

#[test]
fn reads_the_catalog_source_id_of_a_part_of_speech_and_none_when_absent() {
    let dir = tempfile::tempdir().unwrap();
    let noun_name = crlf("<AUni ws=\"en\">Noun</AUni>\n</Name>");
    let id = crlf("\n<CatalogSourceId>\n<Uni>ProperNoun</Uni>\n</CatalogSourceId>");
    let path = fixture_variant(dir.path(), &noun_name, &format!("{noun_name}{id}"));
    let (snap, _) = pg_fwdata::import_file(&path).unwrap();
    let id_of = |name: &str| {
        snap.morphology
            .parts_of_speech
            .iter()
            .find(|p| p.name == name)
            .unwrap_or_else(|| panic!("{name} POS must be present"))
            .catalog_source_id
            .clone()
    };
    assert_eq!(id_of("Noun").as_deref(), Some("ProperNoun"));
    assert_eq!(id_of("Verb"), None);
}

/// Motif writes the before-compounding options beside `maxApps`; an import reads them and the compiled rule carries them (#905).
#[test]
fn imported_inflect_before_compounding_reaches_the_compiled_rule() {
    use pg_snapshot::{CompoundConstituentRequirement, CompoundOutcome, CompoundRule};
    let rule_guid = "00000000-0000-0000-0000-0000000000c1";
    let dir = tempfile::tempdir().unwrap();
    // The stock fixture refuses to compile over a dangling environment reference; drop it so only the option decides.
    let dangling = "<objsur guid=\"00000000-0000-0000-0000-0000000000ff\" t=\"r\" />";
    let mut source = fixture_source();
    assert!(source.contains(dangling));
    source = source.replacen(dangling, "", 1);
    let old = "&lt;/HC&gt;";
    assert!(source.contains(old));
    let new = format!(
        "{old}&lt;CompoundRules&gt;&lt;CompoundRule guid=&quot;{rule_guid}&quot; inflectBeforeCompounding=&quot;true&quot; deriveBeforeCompounding=&quot;false&quot;/&gt;&lt;/CompoundRules&gt;"
    );
    source = source.replacen(old, &new, 1);
    let path = dir.path().join("variant.fwdata");
    std::fs::write(&path, source).unwrap();

    let (mut snapshot, _) = pg_fwdata::import_file(&path).unwrap();
    let options = &snapshot
        .morphology
        .parser_parameters
        .compound_rule_before_compounding;
    assert_eq!(options.len(), 1);
    assert_eq!(options[0].compound_rule, rule_guid);
    assert!(options[0].inflect_before_compounding && !options[0].derive_before_compounding);

    snapshot
        .morphology
        .compound_rules
        .push(CompoundRule::Endocentric {
            guid: rule_guid.to_string(),
            name: "Invented".to_string(),
            disabled: false,
            head_last: false,
            left: CompoundConstituentRequirement::default(),
            right: CompoundConstituentRequirement::default(),
            overriding: CompoundOutcome::default(),
        });
    let (grammar, _warnings) = compile_grammar(&snapshot).expect("loads");
    let flags: Vec<_> = grammar
        .mrules
        .iter()
        .filter_map(|r| match r {
            pg_grammar::model::MorphRuleDef::Compounding(c)
                if c.name.as_deref() == Some("Invented") =>
            {
                Some((c.inflect_before_compounding, c.derive_before_compounding))
            }
            _ => None,
        })
        .collect();
    assert_eq!(flags, [(true, false)]);
}

#[test]
fn phonology_descriptions_extracted_for_phonemes_natural_classes_and_rules() {
    let dir = tempfile::tempdir().unwrap();
    let baseline = fixture_path();
    let (base_snapshot, _) = pg_fwdata::import_file(&baseline).unwrap();
    assert!(base_snapshot.phonology.descriptions.is_empty());

    let mut source = std::fs::read_to_string(&baseline).unwrap();
    source = source.replace(
        "<Name>\n<AUni ws=\"fx\">t</AUni>\n</Name>",
        "<Description>\n<AStr ws=\"en\"><Run ws=\"en\">  Voiceless alveolar stop  </Run></AStr>\n</Description>\n<Name>\n<AUni ws=\"fx\">t</AUni>\n</Name>",
    );
    source = source.replace(
        "<Name>\n<AUni ws=\"fx\">d</AUni>\n</Name>",
        "<Description>\n<AStr ws=\"en\"><Run ws=\"en\">   </Run></AStr>\n</Description>\n<Name>\n<AUni ws=\"fx\">d</AUni>\n</Name>",
    );
    source = source.replace(
        "<Name>\n<AUni ws=\"en\">Vowels</AUni>\n</Name>",
        "<Description>\n<AStr ws=\"en\"><Run ws=\"en\">Syllabic nuclei</Run></AStr>\n</Description>\n<Name>\n<AUni ws=\"en\">Vowels</AUni>\n</Name>",
    );
    source = source.replace(
        "<Name>\n<AUni ws=\"en\">Voicing</AUni>\n</Name>",
        "<Description>\n<AStr ws=\"en\"><Run ws=\"en\">Post-vocalic voicing</Run></AStr>\n</Description>\n<Name>\n<AUni ws=\"en\">Voicing</AUni>\n</Name>",
    );
    let path = dir.path().join("fixture.fwdata");
    std::fs::write(&path, source).unwrap();

    let (snapshot, _) = pg_fwdata::import_file(&path).unwrap();
    let expected = std::collections::BTreeMap::from([
        (
            "00000000-0000-0000-0000-000000000012".to_string(),
            "Voiceless alveolar stop".to_string(),
        ),
        (
            "00000000-0000-0000-0000-000000000016".to_string(),
            "Syllabic nuclei".to_string(),
        ),
        (
            "00000000-0000-0000-0000-000000000018".to_string(),
            "Post-vocalic voicing".to_string(),
        ),
    ]);
    assert_eq!(snapshot.phonology.descriptions, expected);
    assert_eq!(snapshot.grammar_digest(), base_snapshot.grammar_digest());
    assert_eq!(snapshot.grammar_hash(), base_snapshot.grammar_hash());
}
